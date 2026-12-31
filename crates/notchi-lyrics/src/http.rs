//! Trait-injected HTTP transport, strict URL allowlisting, SplitMix64 jitter,
//! sequential rate limiting, circuit breaker, and `ureq 3.6.1` + `rustls`/`ring` backend.
//!
//! Adapted in part from `toolbykien/NotchNeik` (MIT, commit `3a256b68`),
//! replacing WinRT `Windows.Web.Http` + `curl.exe` with pure-Rust `ureq` + `rustls`/`ring`.

use std::sync::Mutex;
use std::time::Duration;

use crate::error::HttpError;

/// Maximum allowed HTTP response body size (1 MiB).
pub const MAX_RESPONSE_BYTES: usize = 1_048_576;

/// Default HTTP request timeout for LRCLIB lookups (8 seconds).
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(8);

/// Identified `User-Agent` earning LRCLIB's ~90 req/min/IP rate tier.
pub const USER_AGENT: &str = "NotchiWin/0.1 (https://github.com/Hieu-NM17/notchi-win; Windows)";

/// Strict HTTPS host allowlist enforced for outgoing requests and redirects.
pub const ALLOWED_HTTPS_HOSTS: &[&str] = &[
    "lrclib.net",
    "music.163.com",
    "sponsor.ajay.app",
    "www.youtube.com",
];

/// Maximum number of allowlisted redirects for non-TimedText endpoints.
pub const MAX_ALLOWLISTED_REDIRECTS: u32 = 3;

/// Idle duration after which the `ureq::Agent` connection pool is dropped.
pub const CLIENT_IDLE_S: f64 = 60.0;

/// Minimum sequential gap between LRCLIB requests (bounds throughput to <= 60 req/min).
pub const LRCLIB_MIN_GAP_S: f64 = 1.0;

/// Exponential circuit-breaker backoff schedule (in seconds), starting on the 2nd failure.
pub const BREAKER_STEPS_S: &[u64] = &[60, 120, 300, 900];

/// Default rate-limit backoff when no `Retry-After` header is present (seconds).
pub const DEFAULT_BACKOFF_S: u64 = 60;

/// Maximum backoff ceiling for `Retry-After` or breaker waits (seconds).
pub const MAX_BACKOFF_S: u64 = 900;

/// Redirect policy for an outgoing HTTP request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RedirectPolicy {
    /// Follow up to `max_redirects` only if every hop stays on HTTPS & [`ALLOWED_HTTPS_HOSTS`].
    Allowlisted {
        /// Maximum redirects to follow.
        max_redirects: u32,
    },
    /// Forbid all redirects (mandatory for YouTube TimedText).
    Forbid,
}

impl Default for RedirectPolicy {
    fn default() -> Self {
        Self::Allowlisted {
            max_redirects: MAX_ALLOWLISTED_REDIRECTS,
        }
    }
}

/// Request options passed to [`HttpTransport`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequestOptions {
    /// Per-request global timeout.
    pub timeout: Duration,
    /// Maximum response body size in bytes.
    pub max_bytes: usize,
    /// Redirect handling policy.
    pub redirects: RedirectPolicy,
    /// When `true`, truncate responses exceeding `max_bytes` instead of returning `BodyTooLarge`.
    pub truncate_on_max_bytes: bool,
}

impl Default for HttpRequestOptions {
    fn default() -> Self {
        Self {
            timeout: DEFAULT_TIMEOUT,
            max_bytes: MAX_RESPONSE_BYTES,
            redirects: RedirectPolicy::default(),
            truncate_on_max_bytes: false,
        }
    }
}

/// Decoded UTF-8 HTTP response returned by [`HttpTransport::get_text`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Response body (BOM stripped, UTF-8 lossy decoded).
    pub body: String,
    /// Parsed `Retry-After` delay in seconds, if present.
    pub retry_after_s: Option<u64>,
}

/// Raw byte HTTP response returned by [`HttpTransport::get_bytes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpBytesResponse {
    /// HTTP status code.
    pub status: u16,
    /// Raw response bytes (capped at `max_bytes`).
    pub bytes: Vec<u8>,
    /// Parsed `Retry-After` delay in seconds, if present.
    pub retry_after_s: Option<u64>,
}

/// OS-agnostic HTTP GET transport trait allowing offline tests via mocks or loopback servers.
pub trait HttpTransport: Send + Sync + 'static {
    /// Performs an HTTP GET request and returns raw response bytes.
    fn get_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        options: &HttpRequestOptions,
    ) -> Result<HttpBytesResponse, HttpError>;

    /// Performs an HTTP GET request and returns UTF-8 text (stripping any leading UTF-8 BOM).
    fn get_text(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        options: &HttpRequestOptions,
    ) -> Result<HttpResponse, HttpError> {
        let resp = self.get_bytes(url, headers, options)?;
        let body = decode_body_utf8_lossy(&resp.bytes);
        Ok(HttpResponse {
            status: resp.status,
            body,
            retry_after_s: resp.retry_after_s,
        })
    }
}

/// Strips a leading UTF-8 BOM (`\xEF\xBB\xBF`) and converts bytes to UTF-8 lossily.
pub fn decode_body_utf8_lossy(bytes: &[u8]) -> String {
    let trimmed = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    match std::str::from_utf8(trimmed) {
        Ok(s) => s.to_owned(),
        Err(_) => String::from_utf8_lossy(trimmed).into_owned(),
    }
}

/// Parsed URL authority used for strict host allowlist validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl<'a> {
    /// Lowercased scheme (`"https"` or `"http"`).
    pub scheme: String,
    /// Lowercased host without brackets or port.
    pub host: String,
    /// Path and optional query portion.
    pub rest: &'a str,
}

/// Parses a minimal RFC-3986 URL without allocating a heavy URL crate.
pub fn parse_url_authority(url: &str) -> Result<ParsedUrl<'_>, HttpError> {
    let url = url.trim();
    if url.is_empty() || url.bytes().any(|b| b < 0x20 || b == 0x7F) {
        return Err(HttpError::BlockedUrl(
            "empty or control character in URL".to_owned(),
        ));
    }
    let Some((scheme_raw, after_scheme)) = url.split_once("://") else {
        return Err(HttpError::BlockedUrl("missing URL scheme".to_owned()));
    };
    let scheme = scheme_raw.to_ascii_lowercase();
    let (authority, rest) = match after_scheme.find(['/', '?', '#']) {
        Some(idx) => (&after_scheme[..idx], &after_scheme[idx..]),
        None => (after_scheme, ""),
    };
    if authority.is_empty() {
        return Err(HttpError::BlockedUrl("missing URL host".to_owned()));
    }
    if authority.contains('@') {
        return Err(HttpError::BlockedUrl(
            "userinfo not permitted in URL".to_owned(),
        ));
    }
    let host = if let Some(after_open) = authority.strip_prefix('[') {
        let Some((ipv6, tail)) = after_open.split_once(']') else {
            return Err(HttpError::BlockedUrl("unclosed IPv6 literal".to_owned()));
        };
        if !tail.is_empty() && !is_valid_port_suffix(tail) {
            return Err(HttpError::BlockedUrl("invalid port suffix".to_owned()));
        }
        ipv6.to_ascii_lowercase()
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return Err(HttpError::BlockedUrl("invalid port".to_owned()));
        }
        h.to_ascii_lowercase()
    } else {
        authority.to_ascii_lowercase()
    };
    if host.is_empty() {
        return Err(HttpError::BlockedUrl("empty host".to_owned()));
    }
    Ok(ParsedUrl { scheme, host, rest })
}

fn is_valid_port_suffix(tail: &str) -> bool {
    tail.strip_prefix(':')
        .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Returns `true` if `host` is a strict loopback literal (`127.0.0.1` or `::1`).
pub fn is_loopback_host(host: &str) -> bool {
    host == "127.0.0.1" || host == "::1"
}

/// Validates an outgoing URL against the strict HTTPS allowlist (and optional loopback HTTP test flag).
pub fn validate_request_url(
    url: &str,
    allow_http_loopback: bool,
) -> Result<ParsedUrl<'_>, HttpError> {
    let parsed = parse_url_authority(url)?;
    if parsed.scheme == "https" {
        if ALLOWED_HTTPS_HOSTS.contains(&parsed.host.as_str()) {
            return Ok(parsed);
        }
        if allow_http_loopback && is_loopback_host(&parsed.host) {
            return Ok(parsed);
        }
        return Err(HttpError::BlockedUrl(format!(
            "host '{}' is not in HTTPS allowlist",
            parsed.host
        )));
    }
    if parsed.scheme == "http" && allow_http_loopback && is_loopback_host(&parsed.host) {
        return Ok(parsed);
    }
    Err(HttpError::BlockedUrl(format!(
        "disallowed scheme '{}' for host '{}'",
        parsed.scheme, parsed.host
    )))
}

/// Resolves a relative or absolute `Location` header against `current_url`.
pub fn resolve_redirect_url(current_url: &str, location: &str) -> Result<String, HttpError> {
    let loc = location.trim();
    if loc.is_empty() {
        return Err(HttpError::RedirectBlocked(
            "empty Location header".to_owned(),
        ));
    }
    if loc.contains("://") {
        return Ok(loc.to_owned());
    }
    let parsed = parse_url_authority(current_url)?;
    let origin_end = current_url
        .find("://")
        .map(|p| p + 3)
        .and_then(|start| {
            current_url[start..]
                .find(['/', '?', '#'])
                .map(|rel| start + rel)
        })
        .unwrap_or(current_url.len());
    let origin = &current_url[..origin_end];
    // Leading '/' (including scheme-relative "//host") stays pinned to `origin` (fail-closed).
    if loc.starts_with('/') {
        return Ok(format!("{origin}{loc}"));
    }
    let base_path = parsed.rest.split(['?', '#']).next().unwrap_or("/");
    let dir = match base_path.rfind('/') {
        Some(idx) => &base_path[..=idx],
        None => "/",
    };
    Ok(format!("{origin}{dir}{loc}"))
}

/// Deterministic SplitMix64 PRNG (zero `rand` crate dependency).
#[derive(Clone, Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    /// Creates a generator from an explicit seed.
    pub const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// Creates a non-cryptographic seed from current system time and process ID.
    pub fn from_system_entropy() -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64 ^ (d.as_nanos() >> 64) as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        let pid = u64::from(std::process::id());
        Self::new(nanos ^ pid.rotate_left(17) ^ 0xA076_1D64_78BD_642F)
    }

    /// Returns the next pseudo-random `u64`.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Returns a uniform float in `[0.0, 1.0)`.
    pub fn next_unit_f64(&mut self) -> f64 {
        let upper_53 = self.next_u64() >> 11;
        (upper_53 as f64) * (1.0 / ((1_u64 << 53) as f64))
    }

    /// Returns a jitter fraction in `[0.0, 0.30]` for `Retry-After` backoff spreading.
    pub fn next_jitter_0_30(&mut self) -> f64 {
        self.next_unit_f64() * 0.30
    }
}

/// Applies deterministic `0–30%` jitter to a base retry delay in seconds.
pub fn jittered_retry_delay_s(base_s: u64, rng: &mut SplitMix64) -> f64 {
    let clamped = base_s.min(MAX_BACKOFF_S) as f64;
    let factor = 1.0 + rng.next_jitter_0_30();
    (clamped * factor).min(MAX_BACKOFF_S as f64 * 1.30)
}

/// Parses an HTTP `Retry-After` header (delta-seconds or IMF-fixdate HTTP-date).
pub fn parse_retry_after(value: &str, now_unix_s: i64) -> Option<u64> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(secs) = trimmed.parse::<u64>() {
        return Some(secs.min(MAX_BACKOFF_S));
    }
    let target_unix_s = parse_http_date_unix_s(trimmed)?;
    let delta = target_unix_s.saturating_sub(now_unix_s);
    if delta <= 0 {
        Some(0)
    } else {
        Some((delta as u64).min(MAX_BACKOFF_S))
    }
}

/// Parses an RFC 9110 IMF-fixdate (`"Wed, 21 Oct 2015 07:28:00 GMT"`) to Unix seconds.
fn parse_http_date_unix_s(input: &str) -> Option<i64> {
    let parts: Vec<&str> = input.split_whitespace().collect();
    if parts.len() != 6 || parts[5] != "GMT" {
        return None;
    }
    let day: i64 = parts[1].parse().ok()?;
    let month: i64 = match parts[2] {
        "Jan" => 1,
        "Feb" => 2,
        "Mar" => 3,
        "Apr" => 4,
        "May" => 5,
        "Jun" => 6,
        "Jul" => 7,
        "Aug" => 8,
        "Sep" => 9,
        "Oct" => 10,
        "Nov" => 11,
        "Dec" => 12,
        _ => return None,
    };
    let year: i64 = parts[3].parse().ok()?;
    let mut hms = parts[4].split(':');
    let hour: i64 = hms.next()?.parse().ok()?;
    let minute: i64 = hms.next()?.parse().ok()?;
    let second: i64 = hms.next()?.parse().ok()?;
    if hms.next().is_some()
        || !(1..=31).contains(&day)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=60).contains(&second)
    {
        return None;
    }
    let days = days_from_civil(year, month, day)?;
    Some(days * 86_400 + hour * 3_600 + minute * 60 + second)
}

/// Howard Hinnant's civil-to-days algorithm (days since 1970-01-01).
fn days_from_civil(y: i64, m: i64, d: i64) -> Option<i64> {
    if !(1970..=9999).contains(&y) || !(1..=12).contains(&m) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

/// Sliding token-bucket + minimum-gap rate limiter respecting LRCLIB's ~90 req/min/IP cap.
#[derive(Clone, Debug)]
pub struct RateLimiter {
    capacity: f64,
    tokens: f64,
    refill_per_s: f64,
    min_gap_s: f64,
    last_refill_s: Option<f64>,
    last_request_s: Option<f64>,
}

impl RateLimiter {
    /// Creates a rate limiter with `capacity` burst, `refill_per_min` sustained rate, and `min_gap_s`.
    pub fn new(capacity: f64, refill_per_min: f64, min_gap_s: f64) -> Self {
        let cap = capacity.max(1.0);
        Self {
            capacity: cap,
            tokens: cap,
            refill_per_s: (refill_per_min / 60.0).max(0.01),
            min_gap_s: min_gap_s.max(0.0),
            last_refill_s: None,
            last_request_s: None,
        }
    }

    /// Default LRCLIB limiter: 60 req/min sustained (33% below ~90 req/min limit), 1.0s min gap.
    pub fn for_lrclib() -> Self {
        Self::new(6.0, 60.0, LRCLIB_MIN_GAP_S)
    }

    /// Computes how many seconds the caller must wait before making a request at `now_mono_s`.
    /// Returns `0.0` and consumes one token if allowed immediately.
    pub fn try_acquire(&mut self, now_mono_s: f64) -> f64 {
        self.refill(now_mono_s);
        let gap_wait = match self.last_request_s {
            Some(prev) => (self.min_gap_s - (now_mono_s - prev)).max(0.0),
            None => 0.0,
        };
        let token_wait = if self.tokens >= 1.0 {
            0.0
        } else {
            (1.0 - self.tokens) / self.refill_per_s
        };
        let wait = gap_wait.max(token_wait);
        if wait <= 1e-9 {
            self.tokens = (self.tokens - 1.0).max(0.0);
            self.last_request_s = Some(now_mono_s);
            0.0
        } else {
            wait
        }
    }

    /// Records a token consumed after waiting until `now_mono_s`.
    pub fn commit_at(&mut self, now_mono_s: f64) {
        self.refill(now_mono_s);
        self.tokens = (self.tokens - 1.0).max(0.0);
        self.last_request_s = Some(now_mono_s);
    }

    fn refill(&mut self, now_mono_s: f64) {
        if let Some(prev) = self.last_refill_s {
            let dt = (now_mono_s - prev).max(0.0);
            self.tokens = (self.tokens + dt * self.refill_per_s).min(self.capacity);
        }
        self.last_refill_s = Some(now_mono_s);
    }
}

/// Per-provider circuit breaker opening on the 2nd consecutive failure (`[60, 120, 300, 900]s`).
#[derive(Clone, Debug)]
pub struct CircuitBreaker {
    consecutive_failures: u32,
    open_until_s: Option<f64>,
    rng: SplitMix64,
}

impl CircuitBreaker {
    /// Creates a closed circuit breaker using the supplied SplitMix64 seed.
    pub const fn new(seed: u64) -> Self {
        Self {
            consecutive_failures: 0,
            open_until_s: None,
            rng: SplitMix64::new(seed),
        }
    }

    /// Returns `Some(remaining_s)` if open, or `None` if requests are permitted.
    pub fn remaining_wait_s(&self, now_mono_s: f64) -> Option<f64> {
        let until = self.open_until_s?;
        let rem = until - now_mono_s;
        if rem > 0.0 {
            Some(rem)
        } else {
            None
        }
    }

    /// Resets failure count and closes the breaker on success.
    pub fn record_success(&mut self) {
        self.consecutive_failures = 0;
        self.open_until_s = None;
    }

    /// Manually resets the breaker (e.g. explicit user Retry).
    pub fn reset(&mut self) {
        self.record_success();
    }

    /// Records a failure and returns the applied wait duration (if the breaker opened).
    pub fn record_failure(&mut self, now_mono_s: f64, retry_after_s: Option<u64>) -> Option<f64> {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        if self.consecutive_failures < 2 && retry_after_s.is_none() {
            return None;
        }
        let step_base = if self.consecutive_failures >= 2 {
            let idx = ((self.consecutive_failures - 2) as usize).min(BREAKER_STEPS_S.len() - 1);
            BREAKER_STEPS_S[idx]
        } else {
            0
        };
        let base = retry_after_s.unwrap_or(0).max(step_base).max(1);
        let wait_s = jittered_retry_delay_s(base, &mut self.rng);
        self.open_until_s = Some(now_mono_s + wait_s);
        Some(wait_s)
    }

    /// Forces the breaker open for at least `min_wait_s` (e.g., TimedText 15m gate on 429/CAPTCHA).
    pub fn trip_for(
        &mut self,
        now_mono_s: f64,
        min_wait_s: u64,
        retry_after_s: Option<u64>,
    ) -> f64 {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        let base = retry_after_s.unwrap_or(0).max(min_wait_s);
        let wait_s = jittered_retry_delay_s(base, &mut self.rng);
        self.open_until_s = Some(now_mono_s + wait_s);
        wait_s
    }

    /// Returns the number of consecutive failures recorded.
    pub fn failures(&self) -> u32 {
        self.consecutive_failures
    }
}

/// Configuration for the production [`UreqTransport`].
#[derive(Clone, Debug)]
pub struct UreqTransportConfig {
    /// Strict test-only escape hatch allowing plain HTTP strictly to `127.0.0.1` / `::1`.
    pub allow_http_loopback: bool,
    /// User-Agent sent on every request unless overridden in `headers`.
    pub user_agent: String,
    /// Drop pooled TLS sockets after this many idle seconds.
    pub idle_drop_s: f64,
}

impl Default for UreqTransportConfig {
    fn default() -> Self {
        Self {
            allow_http_loopback: false,
            user_agent: USER_AGENT.to_owned(),
            idle_drop_s: CLIENT_IDLE_S,
        }
    }
}

#[cfg(feature = "net")]
struct PooledAgent {
    agent: ureq::Agent,
    last_used: std::time::Instant,
}

/// Production HTTP transport backed by `ureq 3.6.1` + `rustls 0.23.49` (`ring`) + `webpki-roots`.
#[cfg(feature = "net")]
pub struct UreqTransport {
    config: UreqTransportConfig,
    pool: Mutex<Option<PooledAgent>>,
}

#[cfg(feature = "net")]
impl UreqTransport {
    /// Constructs a new `UreqTransport`, ensuring the `ring` TLS provider is installed.
    pub fn new(config: UreqTransportConfig) -> Self {
        let _ = crate::install_crypto_provider();
        Self {
            config,
            pool: Mutex::new(None),
        }
    }

    /// Returns a pooled `ureq::Agent` or builds a fresh one if idle timeout expired.
    fn acquire_agent(&self) -> ureq::Agent {
        let now = std::time::Instant::now();
        if let Ok(mut guard) = self.pool.lock() {
            if let Some(entry) = guard.as_mut() {
                if now.duration_since(entry.last_used).as_secs_f64() < self.config.idle_drop_s {
                    entry.last_used = now;
                    return entry.agent.clone();
                }
            }
            let agent = build_ureq_agent();
            *guard = Some(PooledAgent {
                agent: agent.clone(),
                last_used: now,
            });
            return agent;
        }
        build_ureq_agent()
    }

    /// Drops the pooled agent immediately if idle beyond `idle_drop_s`.
    pub fn evict_if_idle(&self) {
        if let Ok(mut guard) = self.pool.lock() {
            if let Some(entry) = guard.as_ref() {
                if entry.last_used.elapsed().as_secs_f64() >= self.config.idle_drop_s {
                    *guard = None;
                }
            }
        }
    }
}

#[cfg(feature = "net")]
impl Default for UreqTransport {
    fn default() -> Self {
        Self::new(UreqTransportConfig::default())
    }
}

#[cfg(feature = "net")]
fn build_ureq_agent() -> ureq::Agent {
    let _ = crate::install_crypto_provider();
    let cfg = ureq::Agent::config_builder()
        .http_status_as_error(false)
        // We validate every redirect hop manually against the strict host allowlist.
        .max_redirects(0)
        .user_agent(USER_AGENT)
        .tls_config(
            ureq::tls::TlsConfig::builder()
                .provider(ureq::tls::TlsProvider::Rustls)
                .root_certs(ureq::tls::RootCerts::WebPki)
                .build(),
        )
        .build();
    cfg.into()
}

#[cfg(feature = "net")]
impl HttpTransport for UreqTransport {
    fn get_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        options: &HttpRequestOptions,
    ) -> Result<HttpBytesResponse, HttpError> {
        use std::io::Read;

        let agent = self.acquire_agent();
        let mut current_url = url.to_owned();
        let max_hops = match options.redirects {
            RedirectPolicy::Allowlisted { max_redirects } => max_redirects,
            RedirectPolicy::Forbid => 0,
        };
        let mut hops_used: u32 = 0;

        loop {
            validate_request_url(&current_url, self.config.allow_http_loopback)?;

            let mut req = agent
                .get(&current_url)
                .config()
                .timeout_global(Some(options.timeout))
                .http_status_as_error(false)
                .max_redirects(0)
                .build();

            let has_ua = headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("user-agent"));
            if !has_ua {
                req = req.header("User-Agent", &self.config.user_agent);
            }
            for &(name, value) in headers {
                req = req.header(name, value);
            }

            let response = req.call().map_err(map_ureq_error)?;
            let status = response.status().as_u16();
            let now_unix = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let retry_after_s = response
                .headers()
                .get("retry-after")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| parse_retry_after(v, now_unix));

            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let location = response
                    .headers()
                    .get("location")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or("");
                if matches!(options.redirects, RedirectPolicy::Forbid) {
                    return Err(HttpError::RedirectBlocked(format!(
                        "redirect ({status}) forbidden for {current_url}"
                    )));
                }
                if hops_used >= max_hops {
                    return Err(HttpError::RedirectBlocked(format!(
                        "exceeded max redirects ({max_hops})"
                    )));
                }
                let next_url = resolve_redirect_url(&current_url, location)?;
                validate_request_url(&next_url, self.config.allow_http_loopback)?;
                hops_used = hops_used.saturating_add(1);
                current_url = next_url;
                continue;
            }

            let cap = options.max_bytes.min(MAX_RESPONSE_BYTES);
            let mut body_reader = response.into_body().into_reader().take((cap + 1) as u64);
            let mut buf = Vec::new();
            body_reader
                .read_to_end(&mut buf)
                .map_err(|e| HttpError::Network(e.to_string()))?;
            if buf.len() > cap {
                if options.truncate_on_max_bytes {
                    buf.truncate(cap);
                } else {
                    return Err(HttpError::BodyTooLarge);
                }
            }
            return Ok(HttpBytesResponse {
                status,
                bytes: buf,
                retry_after_s,
            });
        }
    }
}

#[cfg(feature = "net")]
fn map_ureq_error(err: ureq::Error) -> HttpError {
    match err {
        ureq::Error::Timeout(_) => HttpError::Timeout,
        other => HttpError::Network(other.to_string()),
    }
}

/// Keeps `Mutex` used even when compiled with `--no-default-features`.
#[allow(dead_code)]
fn _assert_sync<T: Send + Sync>() {}
#[allow(dead_code)]
fn _keep_mutex_import() {
    _assert_sync::<Mutex<()>>();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_allowlist_accepts_https_and_rejects_others() {
        assert!(validate_request_url("https://lrclib.net/api/get?a=1", false).is_ok());
        assert!(validate_request_url("https://music.163.com/api/search/get", false).is_ok());
        assert!(
            validate_request_url("https://sponsor.ajay.app/api/skipSegments/abcd", false).is_ok()
        );
        assert!(validate_request_url("https://www.youtube.com/api/timedtext?v=abc", false).is_ok());

        assert!(validate_request_url("http://lrclib.net/api/get", false).is_err());
        assert!(validate_request_url("https://evil.example/api/get", false).is_err());
        assert!(validate_request_url("https://user@lrclib.net/api/get", false).is_err());
        assert!(validate_request_url("http://127.0.0.1:8080/api/get", false).is_err());
        assert!(validate_request_url("http://127.0.0.1:8080/api/get", true).is_ok());
        assert!(validate_request_url("http://[::1]:8080/api/get", true).is_ok());
        assert!(validate_request_url("http://192.168.1.1:8080/api/get", true).is_err());
        assert!(validate_request_url("https://lrclib.net\r\nEvil: 1", false).is_err());
    }

    #[test]
    fn resolve_redirect_handles_relative_and_absolute() {
        let abs = resolve_redirect_url(
            "https://lrclib.net/api/get",
            "https://lrclib.net/api/v2/get",
        );
        assert_eq!(abs.as_deref(), Ok("https://lrclib.net/api/v2/get"));
        let rel = resolve_redirect_url("https://lrclib.net/api/get", "/api/other");
        assert_eq!(rel.as_deref(), Ok("https://lrclib.net/api/other"));
        let sub = resolve_redirect_url("https://lrclib.net/api/v1/get", "next");
        assert_eq!(sub.as_deref(), Ok("https://lrclib.net/api/v1/next"));
    }

    #[test]
    fn splitmix64_jitter_bounds_and_determinism() {
        let mut a = SplitMix64::new(42);
        let mut b = SplitMix64::new(42);
        for _ in 0..200 {
            let ja = a.next_jitter_0_30();
            let jb = b.next_jitter_0_30();
            assert_eq!(ja, jb);
            assert!((0.0..=0.30).contains(&ja));
            let d = jittered_retry_delay_s(60, &mut a);
            assert!((60.0..=78.0).contains(&d));
            let _ = jittered_retry_delay_s(60, &mut b);
        }
    }

    #[test]
    fn retry_after_parses_delta_and_http_date() {
        assert_eq!(parse_retry_after("12", 1_000), Some(12));
        assert_eq!(parse_retry_after("9999", 1_000), Some(MAX_BACKOFF_S));
        assert_eq!(parse_retry_after("bad", 1_000), None);
        // 2026-12-30T17:20:00Z = 1798651200
        let now = days_from_civil(2026, 12, 30).unwrap_or(0) * 86_400 + 17 * 3_600 + 20 * 60;
        assert_eq!(
            parse_retry_after("Wed, 30 Dec 2026 17:21:00 GMT", now),
            Some(60)
        );
        assert_eq!(
            parse_retry_after("Wed, 30 Dec 2026 17:19:00 GMT", now),
            Some(0)
        );
    }

    #[test]
    fn rate_limiter_enforces_min_gap_and_burst() {
        let mut rl = RateLimiter::new(2.0, 60.0, 1.0);
        assert_eq!(rl.try_acquire(10.0), 0.0);
        assert!((rl.try_acquire(10.2) - 0.8).abs() < 1e-6);
        assert_eq!(rl.try_acquire(11.0), 0.0);
        // Tokens exhausted (refilled 1.0 over 1.0s => 0 left after 2nd acquire).
        let wait = rl.try_acquire(11.1);
        assert!((0.89..=1.0).contains(&wait));
        assert_eq!(rl.try_acquire(12.2), 0.0);
    }

    #[test]
    fn circuit_breaker_opens_on_second_failure_and_escalates() {
        let mut cb = CircuitBreaker::new(7);
        assert_eq!(cb.remaining_wait_s(0.0), None);
        assert_eq!(cb.record_failure(1.0, None), None);
        assert_eq!(cb.remaining_wait_s(2.0), None);
        let w1 = cb.record_failure(2.0, None).unwrap_or(0.0);
        assert!((60.0..=78.0).contains(&w1));
        assert!(cb.remaining_wait_s(10.0).is_some());
        let w2 = cb.record_failure(100.0, None).unwrap_or(0.0);
        assert!((120.0..=156.0).contains(&w2));
        cb.record_success();
        assert_eq!(cb.failures(), 0);
        assert_eq!(cb.remaining_wait_s(101.0), None);
    }

    #[cfg(feature = "net")]
    #[test]
    fn ureq_transport_reads_local_loopback_and_blocks_disallowed_redirect() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let Ok(listener) = TcpListener::bind("127.0.0.1:0") else {
            return;
        };
        let Ok(addr) = listener.local_addr() else {
            return;
        };
        let handle = std::thread::spawn(move || {
            for idx in 0..2 {
                if let Ok((mut stream, _)) = listener.accept() {
                    let mut buf = [0_u8; 1024];
                    let _ = stream.read(&mut buf);
                    let resp = if idx == 0 {
                        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 5\r\nContent-Length: 4\r\nConnection: close\r\n\r\nwait"
                    } else {
                        "HTTP/1.1 302 Found\r\nLocation: https://evil.example/x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                    };
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
        });

        let transport = UreqTransport::new(UreqTransportConfig {
            allow_http_loopback: true,
            ..Default::default()
        });
        let opts = HttpRequestOptions::default();
        let url = format!("http://127.0.0.1:{}/api/get", addr.port());
        let r1 = transport.get_text(&url, &[], &opts);
        assert_eq!(
            r1,
            Ok(HttpResponse {
                status: 429,
                body: "wait".to_owned(),
                retry_after_s: Some(5),
            })
        );
        let r2 = transport.get_text(&url, &[], &opts);
        assert!(matches!(r2, Err(HttpError::BlockedUrl(_))));
        let _ = handle.join();
    }
}
