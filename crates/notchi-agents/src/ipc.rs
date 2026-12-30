//! Loopback HTTP/1.1 IPC security validator, token-bucket rate limiter,
//! and atomic `ipc.json` discovery file helpers (ADR-002).

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use notchi_protocol::{IpcDiscovery, MAX_IPC_BODY_BYTES};

use crate::util::{resolve_notchi_data_dir_from, write_atomic};

/// Maximum accepted HTTP request body size (`128 KiB`, ADR-002).
pub const MAX_BODY_BYTES: usize = MAX_IPC_BODY_BYTES;

/// Maximum accepted HTTP header block size (`8 KiB`, ADR-002).
pub const MAX_HEADER_BYTES: usize = 8_192;

/// Sustained request rate for the IPC token bucket (requests per second).
pub const RATE_LIMIT_PER_SEC: f64 = 240.0;

/// Maximum burst capacity for the IPC token bucket.
pub const RATE_LIMIT_BURST: f64 = 64.0;

/// Expected IPC HTTP endpoint path.
pub const IPC_EVENT_PATH: &str = "/v1/event";

/// Compares two byte slices in constant time (does not short-circuit on the first mismatch).
///
/// Length mismatch returns `false` while still folding over the shorter slice.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff: u8 = u8::from(a.len() != b.len());
    let min_len = a.len().min(b.len());
    for i in 0..min_len {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

/// Verifies an `Authorization` header value against `expected_token` in constant time.
///
/// Requires the `"Bearer "` scheme prefix (case-insensitive per RFC 7235)
/// followed by the non-empty bearer token.
pub fn verify_bearer_header(header_value: Option<&str>, expected_token: &str) -> bool {
    if expected_token.is_empty() {
        return false;
    }
    let Some(raw) = header_value else {
        return false;
    };
    let trimmed = raw.trim();
    if trimmed.len() < 7 {
        return false;
    }
    let (scheme, rest) = trimmed.split_at(7);
    if !scheme.eq_ignore_ascii_case("bearer ") {
        return false;
    }
    let token = rest.trim();
    constant_time_eq(token.as_bytes(), expected_token.as_bytes())
}

/// Strictly verifies that `Host` matches `127.0.0.1:<expected_port>`.
///
/// Rejects `localhost`, `[::1]`, missing port, wrong port, whitespace, or path suffixes.
pub fn is_valid_loopback_host(host_header: Option<&str>, expected_port: u16) -> bool {
    let Some(raw) = host_header else {
        return false;
    };
    let expected = format!("127.0.0.1:{expected_port}");
    raw.trim() == expected
}

/// HTTP rejection mapped directly to status code and reason phrase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IpcReject {
    /// Non-`/v1/event` route (`404 Not Found`).
    NotFound,
    /// Non-`POST` method (`405 Method Not Allowed`).
    MethodNotAllowed,
    /// Browser origin/CSRF header present or invalid `Host` header (`403 Forbidden`).
    Forbidden(String),
    /// Missing or invalid bearer token (`401 Unauthorized`).
    Unauthorized,
    /// `Transfer-Encoding: chunked`, duplicate critical header, or malformed `Content-Length` (`400 Bad Request`).
    BadRequest(String),
    /// Missing or non-`application/json` `Content-Type` (`415 Unsupported Media Type`).
    UnsupportedMediaType,
    /// Header block exceeds `MAX_HEADER_BYTES` or body exceeds `MAX_BODY_BYTES` (`413 Payload Too Large`).
    PayloadTooLarge,
    /// Token bucket exhausted (`429 Too Many Requests`).
    RateLimited,
}

impl IpcReject {
    /// Returns the HTTP status code and reason phrase for this rejection.
    pub const fn status(&self) -> (u16, &'static str) {
        match self {
            Self::NotFound => (404, "Not Found"),
            Self::MethodNotAllowed => (405, "Method Not Allowed"),
            Self::Forbidden(_) => (403, "Forbidden"),
            Self::Unauthorized => (401, "Unauthorized"),
            Self::BadRequest(_) => (400, "Bad Request"),
            Self::UnsupportedMediaType => (415, "Unsupported Media Type"),
            Self::PayloadTooLarge => (413, "Payload Too Large"),
            Self::RateLimited => (429, "Too Many Requests"),
        }
    }
}

impl fmt::Display for IpcReject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (code, reason) = self.status();
        match self {
            Self::Forbidden(msg) | Self::BadRequest(msg) => write!(f, "{code} {reason}: {msg}"),
            _ => write!(f, "{code} {reason}"),
        }
    }
}

impl std::error::Error for IpcReject {}

/// Validates an incoming loopback HTTP request according to ADR-002's fail-fast order:
/// 1. Method `POST` (`405`; `OPTIONS` -> `403`), path `/v1/event` (`404`).
/// 2. Reject any `Origin`, `Referer`, or `Sec-Fetch-Site` header (`403`).
/// 3. Strictly require a single `Host: 127.0.0.1:<bound_port>` header (`403`).
/// 4. Require a single `Authorization: Bearer <token>` matching in constant time (`401`).
/// 5. Reject `Transfer-Encoding: chunked` (or any non-identity transfer encoding) (`400`).
/// 6. Require `Content-Type` starting with `application/json` (`415`).
/// 7. Enforce `Content-Length <= MAX_BODY_BYTES` (`413`) and reject duplicate `Content-Length` (`400`).
///
/// Returns the validated `Content-Length` in bytes.
pub fn validate_http_request<'a>(
    method: &str,
    path: &str,
    headers: &[(&'a str, &'a str)],
    bound_port: u16,
    expected_token: &str,
) -> Result<usize, IpcReject> {
    if !method.eq_ignore_ascii_case("POST") {
        if method.eq_ignore_ascii_case("OPTIONS") {
            return Err(IpcReject::Forbidden(
                "OPTIONS preflight disallowed".to_string(),
            ));
        }
        return Err(IpcReject::MethodNotAllowed);
    }
    if path != IPC_EVENT_PATH {
        return Err(IpcReject::NotFound);
    }

    let mut host: Option<&str> = None;
    let mut authorization: Option<&str> = None;
    let mut content_type: Option<&str> = None;
    let mut content_length: Option<&str> = None;

    for &(name, value) in headers {
        if name.eq_ignore_ascii_case("origin") {
            return Err(IpcReject::Forbidden("Origin header rejected".to_string()));
        }
        if name.eq_ignore_ascii_case("referer") {
            return Err(IpcReject::Forbidden("Referer header rejected".to_string()));
        }
        if name.eq_ignore_ascii_case("sec-fetch-site") {
            return Err(IpcReject::Forbidden(
                "Sec-Fetch-Site header rejected".to_string(),
            ));
        }
        if name.eq_ignore_ascii_case("host") {
            if host.is_some() {
                return Err(IpcReject::BadRequest("duplicate Host header".to_string()));
            }
            host = Some(value);
        } else if name.eq_ignore_ascii_case("authorization") {
            if authorization.is_some() {
                return Err(IpcReject::BadRequest(
                    "duplicate Authorization header".to_string(),
                ));
            }
            authorization = Some(value);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            let lower = value.to_ascii_lowercase();
            if lower.contains("chunked") || lower.trim() != "identity" {
                return Err(IpcReject::BadRequest(
                    "Transfer-Encoding: chunked is rejected".to_string(),
                ));
            }
        } else if name.eq_ignore_ascii_case("content-type") {
            content_type = Some(value);
        } else if name.eq_ignore_ascii_case("content-length") {
            if content_length.is_some() {
                return Err(IpcReject::BadRequest(
                    "duplicate Content-Length header".to_string(),
                ));
            }
            content_length = Some(value);
        }
    }

    if !is_valid_loopback_host(host, bound_port) {
        return Err(IpcReject::Forbidden(
            "Host must equal 127.0.0.1:<port>".to_string(),
        ));
    }

    if !verify_bearer_header(authorization, expected_token) {
        return Err(IpcReject::Unauthorized);
    }

    let ct_ok = content_type.is_some_and(|ct| {
        let trimmed = ct.trim();
        let prefix = "application/json";
        trimmed.len() >= prefix.len()
            && trimmed[..prefix.len()].eq_ignore_ascii_case(prefix)
            && (trimmed.len() == prefix.len()
                || matches!(
                    trimmed.as_bytes().get(prefix.len()),
                    Some(b';') | Some(b' ') | Some(b'\t')
                ))
    });
    if !ct_ok {
        return Err(IpcReject::UnsupportedMediaType);
    }

    let len_raw = content_length
        .map(str::trim)
        .ok_or_else(|| IpcReject::BadRequest("missing Content-Length header".to_string()))?;
    let len: usize = len_raw
        .parse()
        .map_err(|_| IpcReject::BadRequest("invalid Content-Length header".to_string()))?;
    if len > MAX_BODY_BYTES {
        return Err(IpcReject::PayloadTooLarge);
    }

    Ok(len)
}

/// Validates that a raw body slice does not exceed [`MAX_BODY_BYTES`].
pub fn validate_body_len(len: usize) -> Result<(), IpcReject> {
    if len > MAX_BODY_BYTES {
        return Err(IpcReject::PayloadTooLarge);
    }
    Ok(())
}

/// Validates that a raw header block does not exceed [`MAX_HEADER_BYTES`].
pub fn validate_header_len(len: usize) -> Result<(), IpcReject> {
    if len > MAX_HEADER_BYTES {
        return Err(IpcReject::PayloadTooLarge);
    }
    Ok(())
}

/// Deterministic token-bucket rate limiter (`240 req/s` sustained, `burst = 64`).
#[derive(Debug, Clone)]
pub struct RateLimiter {
    rate_per_sec: f64,
    burst: f64,
    tokens: f64,
    last_refill: Instant,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(RATE_LIMIT_PER_SEC, RATE_LIMIT_BURST, Instant::now())
    }
}

impl RateLimiter {
    /// Creates a new token bucket filled to `burst` capacity at `now`.
    pub fn new(rate_per_sec: f64, burst: f64, now: Instant) -> Self {
        let clamped_rate = if rate_per_sec.is_finite() && rate_per_sec > 0.0 {
            rate_per_sec
        } else {
            RATE_LIMIT_PER_SEC
        };
        let clamped_burst = if burst.is_finite() && burst >= 1.0 {
            burst
        } else {
            RATE_LIMIT_BURST
        };
        Self {
            rate_per_sec: clamped_rate,
            burst: clamped_burst,
            tokens: clamped_burst,
            last_refill: now,
        }
    }

    /// Attempts to consume one token using the current monotonic clock.
    pub fn try_acquire(&mut self) -> bool {
        self.try_acquire_at(Instant::now())
    }

    /// Attempts to consume one token at caller-supplied monotonic timestamp `now`
    /// (enables deterministic unit tests without sleeping).
    pub fn try_acquire_at(&mut self, now: Instant) -> bool {
        let elapsed = now.saturating_duration_since(self.last_refill);
        self.refill(elapsed);
        self.last_refill = now;
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }

    /// Returns currently available fractional tokens without mutating state.
    pub fn available_tokens(&self) -> f64 {
        self.tokens
    }

    fn refill(&mut self, elapsed: Duration) {
        let add = elapsed.as_secs_f64() * self.rate_per_sec;
        self.tokens = (self.tokens + add).min(self.burst);
    }
}

/// Validates that `doc` satisfies ADR-002 invariants (`v == 1`, `port > 0`,
/// 64 lowercase hex bearer token).
pub fn is_valid_discovery(doc: &IpcDiscovery) -> bool {
    doc.version == 1 && doc.port > 0 && is_valid_token_hex(&doc.token)
}

/// Returns the strict loopback endpoint URL for `doc`.
pub fn discovery_event_url(doc: &IpcDiscovery) -> String {
    format!("http://127.0.0.1:{}{IPC_EVENT_PATH}", doc.port)
}

/// Resolves the default `ipc.json` discovery file path from env lookup.
///
/// Priority:
/// 1. `NOTCHI_IPC_DISCOVERY`
/// 2. `%LOCALAPPDATA%\NotchiWin\ipc.json`
/// 3. `$XDG_RUNTIME_DIR/notchi-win/ipc.json`
/// 4. `$XDG_STATE_HOME/notchi-win/ipc.json` or `$HOME/.local/state/notchi-win/ipc.json`
pub fn resolve_ipc_discovery_path_from<F>(get_var: F) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(override_path) = get_var("NOTCHI_IPC_DISCOVERY").filter(|v| !v.trim().is_empty()) {
        return Some(PathBuf::from(override_path));
    }
    if let Some(local) = get_var("LOCALAPPDATA").filter(|v| !v.trim().is_empty()) {
        return Some(PathBuf::from(local).join("NotchiWin").join("ipc.json"));
    }
    if let Some(runtime) = get_var("XDG_RUNTIME_DIR").filter(|v| !v.trim().is_empty()) {
        return Some(PathBuf::from(runtime).join("notchi-win").join("ipc.json"));
    }
    resolve_notchi_data_dir_from(get_var).map(|d| d.join("ipc.json"))
}

/// Resolves the default `ipc.json` discovery path from the current process environment.
pub fn resolve_ipc_discovery_path() -> Option<PathBuf> {
    resolve_ipc_discovery_path_from(|key| std::env::var(key).ok())
}

/// Reads, parses, and validates `ipc.json` from `path`.
///
/// Accepts ADR-002's `{ v, port, token, started_ms, pid }` shape (via [`IpcDiscovery`])
/// and falls back to transitional `{ http_url, http_token }` fields when present.
pub fn read_ipc_discovery(path: &Path) -> io::Result<IpcDiscovery> {
    let raw = fs::read_to_string(path)?;
    if let Ok(parsed) = serde_json::from_str::<IpcDiscovery>(&raw) {
        if is_valid_discovery(&parsed) {
            return Ok(parsed);
        }
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ipc.json failed schema validation",
        ));
    }

    let val: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    let obj = val
        .as_object()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "ipc.json must be an object"))?;
    let version = obj
        .get("v")
        .or_else(|| obj.get("version"))
        .and_then(serde_json::Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(0);
    let pid = obj
        .get("pid")
        .and_then(serde_json::Value::as_u64)
        .and_then(|p| u32::try_from(p).ok())
        .unwrap_or(0);
    let started_ms = obj
        .get("started_ms")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let port = obj
        .get("port")
        .and_then(serde_json::Value::as_u64)
        .and_then(|p| u16::try_from(p).ok())
        .or_else(|| {
            obj.get("http_url")
                .and_then(serde_json::Value::as_str)
                .and_then(parse_loopback_port_from_url)
        })
        .unwrap_or(0);
    let token = obj
        .get("token")
        .or_else(|| obj.get("http_token"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string();
    let opencode_enabled = obj
        .get("opencode_enabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let antigravity_enabled = obj
        .get("antigravity_enabled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);

    let doc = IpcDiscovery {
        version,
        port,
        token,
        started_ms,
        pid,
        opencode_enabled,
        antigravity_enabled,
    };
    if !is_valid_discovery(&doc) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "ipc.json failed schema validation",
        ));
    }
    Ok(doc)
}

fn parse_loopback_port_from_url(url: &str) -> Option<u16> {
    let rest = url.strip_prefix("http://127.0.0.1:")?;
    let port_str = rest.split('/').next()?;
    port_str.parse::<u16>().ok()
}

/// Atomically writes `ipc.json` with restrictive `0600` (dir `0700`) permissions on Unix.
///
/// On Windows, the caller (`notchi-win`) should apply the owner+SYSTEM NTFS DACL
/// (`D:P(A;;FA;;;<USER_SID>)(A;;FA;;;SY)`) to `path` after writing.
pub fn write_ipc_discovery_atomic(path: &Path, doc: &IpcDiscovery) -> io::Result<()> {
    if !is_valid_discovery(doc) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "refusing to write invalid ipc.json",
        ));
    }
    let mut json = serde_json::to_string_pretty(doc)
        .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
    json.push('\n');
    write_atomic(path, json.as_bytes(), true)
}

/// Removes `ipc.json` if present (ignores `NotFound`).
pub fn remove_ipc_discovery(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Formats raw bytes into a lowercase hex string (useful for 256-bit bearer tokens).
pub fn bytes_to_lower_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Returns `true` if `token` is a valid 64-character lowercase hex 256-bit bearer token.
pub fn is_valid_token_hex(token: &str) -> bool {
    token.len() == 64
        && token
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
