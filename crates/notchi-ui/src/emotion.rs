//! Dual-tier bilingual English + Vietnamese emotion engine.
//!
//! Tier 1 is a zero-latency (`<0.1 ms`), zero-network local heuristic using
//! `notchi_protocol::fold_vietnamese_ascii` and `truncate_prompt_head_tail`
//! (`1500` head + `500` tail chars) with NFC/ASCII-folded lexicons, Vietnamese
//! teencode, a 3-token negation window, ALL-CAPS/intensifier boosts, and
//! coding-instruction false-positive guards.
//!
//! Tier 2 defines an opt-in async-ready [`EmotionProvider`] trait gated by
//! [`EmotionConsentConfig`] with strict HTTPS-only and SSRF/metadata-IP guards.

use core::fmt;
use std::net::IpAddr;
use std::sync::atomic::AtomicBool;

use notchi_protocol::{
    fold_vietnamese_ascii, truncate_prompt_head_tail, EmotionState, PROMPT_HEAD_CHARS,
    PROMPT_TAIL_CHARS,
};
use serde::{Deserialize, Serialize};

use crate::sprites::VisorOverlay;

/// Asymmetric momentum & decay constants from ADR-006 / `sk-ruban/notchi`.
pub const SAD_THRESHOLD: f32 = 0.45;
pub const HAPPY_THRESHOLD: f32 = 0.60;
pub const ELATED_THRESHOLD: f32 = 0.90;
pub const SOB_THRESHOLD: f32 = 0.90;
pub const INTENSITY_DAMPEN: f32 = 0.50;
pub const DECAY_RATE_PER_MIN: f32 = 0.92;
pub const INTER_EMOTION_DECAY: f32 = 0.90;
pub const NEUTRAL_COUNTER_DECAY: f32 = 0.85;
pub const DECAY_INTERVAL_S: f64 = 60.0;
pub const DECAY_FLOOR: f32 = 0.01;
/// Exponential decay half-life in minutes (`ln(0.5) / ln(0.92) ≈ 8.31 min`).
pub const HALF_LIFE_MIN: f64 = 8.312_95;

/// Broad sentiment category emitted by local heuristic or remote LLM.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EmotionCategory {
    Calm,
    Focus,
    Curiosity,
    GratitudeOrExcited,
    Frustrated,
}

/// Origin of an [`EmotionSample`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EmotionSource {
    LocalHeuristic,
    RemoteLlm,
}

/// Single analyzed prompt emotion sample.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EmotionSample {
    pub category: EmotionCategory,
    /// Clamped strength in `0.0..=1.0`.
    pub intensity: f32,
    pub source: EmotionSource,
}

/// Error returned by an opt-in remote [`EmotionProvider`] or SSRF validation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EmotionError {
    ConsentRequired,
    InsecureScheme(String),
    InvalidUrl(String),
    BlockedHost(String),
    Cancelled,
    Network(String),
    Parse(String),
}

impl fmt::Display for EmotionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ConsentRequired => {
                f.write_str("explicit user consent is required before sending prompts off-machine")
            }
            Self::InsecureScheme(url) => {
                write!(f, "emotion endpoint must use https:// (got: {url})")
            }
            Self::InvalidUrl(msg) => write!(f, "invalid emotion endpoint URL: {msg}"),
            Self::BlockedHost(host) => {
                write!(f, "emotion endpoint host blocked by SSRF guard: {host}")
            }
            Self::Cancelled => f.write_str("emotion request cancelled"),
            Self::Network(msg) => write!(f, "emotion provider network error: {msg}"),
            Self::Parse(msg) => write!(f, "emotion provider parse error: {msg}"),
        }
    }
}

impl std::error::Error for EmotionError {}

/// Supported opt-in remote LLM providers for Tier-2 emotion refinement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum EmotionLlmProvider {
    #[default]
    None,
    Gemini,
    OpenAiCompatible,
    Anthropic,
}

/// Opt-in consent and endpoint configuration for remote [`EmotionProvider`] calls.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmotionConsentConfig {
    /// Master opt-in switch (default `false`: local heuristic only).
    pub remote_enabled: bool,
    /// Must be explicitly `true` after displaying the off-machine prompt notice.
    pub consent_granted: bool,
    pub provider: EmotionLlmProvider,
    /// Custom HTTPS endpoint (required only for `OpenAiCompatible`).
    pub endpoint_url: String,
    pub model: String,
    /// Explicit opt-in allowing `http://127.0.0.1` / `localhost` / `[::1]` for Ollama.
    pub allow_local_http_loopback: bool,
    /// Request timeout in seconds (ADR-006: `15 s`).
    pub timeout_s: u32,
}

impl Default for EmotionConsentConfig {
    fn default() -> Self {
        Self {
            remote_enabled: false,
            consent_granted: false,
            provider: EmotionLlmProvider::None,
            endpoint_url: String::new(),
            model: String::new(),
            allow_local_http_loopback: false,
            timeout_s: 15,
        }
    }
}

impl EmotionConsentConfig {
    /// Validates explicit consent and enforces HTTPS + SSRF/loopback/metadata-IP guards.
    pub fn validate_endpoint(&self) -> Result<(), EmotionError> {
        if !self.remote_enabled || !self.consent_granted {
            return Err(EmotionError::ConsentRequired);
        }
        let default_url = match self.provider {
            EmotionLlmProvider::None => {
                return Err(EmotionError::InvalidUrl("no provider selected".to_owned()))
            }
            EmotionLlmProvider::Gemini => "https://generativelanguage.googleapis.com/v1beta/models",
            EmotionLlmProvider::Anthropic => "https://api.anthropic.com/v1/messages",
            EmotionLlmProvider::OpenAiCompatible => self.endpoint_url.trim(),
        };
        validate_emotion_endpoint_url(default_url, self.allow_local_http_loopback)
    }
}

/// Validates a Tier-2 emotion endpoint URL against SSRF, plaintext HTTP, and metadata IPs.
pub fn validate_emotion_endpoint_url(
    raw_url: &str,
    allow_local_http_loopback: bool,
) -> Result<(), EmotionError> {
    let url = raw_url.trim();
    if url.is_empty() {
        return Err(EmotionError::InvalidUrl("empty URL".to_owned()));
    }
    let (is_https, rest) = if let Some(r) = url.strip_prefix("https://") {
        (true, r)
    } else if let Some(r) = url.strip_prefix("http://") {
        (false, r)
    } else {
        return Err(EmotionError::InsecureScheme(url.to_owned()));
    };

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return Err(EmotionError::InvalidUrl("missing host".to_owned()));
    }
    if authority.contains('@') {
        return Err(EmotionError::InvalidUrl(
            "userinfo not permitted".to_owned(),
        ));
    }
    let host_raw = if let Some(after_bracket) = authority.strip_prefix('[') {
        let Some((ipv6_host, _)) = after_bracket.split_once(']') else {
            return Err(EmotionError::InvalidUrl("unclosed IPv6 literal".to_owned()));
        };
        ipv6_host
    } else {
        authority.split(':').next().unwrap_or("")
    };
    let host = host_raw.trim().to_ascii_lowercase();
    if host.is_empty() {
        return Err(EmotionError::InvalidUrl("empty host".to_owned()));
    }

    let is_localhost_name = host == "localhost" || host.ends_with(".localhost");
    if let Ok(ip) = host.parse::<IpAddr>() {
        if is_metadata_or_unspecified_ip(ip) {
            return Err(EmotionError::BlockedHost(host));
        }
        if ip.is_loopback() {
            if !is_https && !allow_local_http_loopback {
                return Err(EmotionError::InsecureScheme(url.to_owned()));
            }
            if is_https {
                // HTTPS loopback is fine only if explicitly configured for local LLM.
                if !allow_local_http_loopback {
                    return Err(EmotionError::BlockedHost(host));
                }
            }
            return Ok(());
        }
        if is_private_or_link_local_ip(ip) {
            return Err(EmotionError::BlockedHost(host));
        }
        if !is_https {
            return Err(EmotionError::InsecureScheme(url.to_owned()));
        }
        return Ok(());
    }

    if is_localhost_name {
        if allow_local_http_loopback {
            return Ok(());
        }
        return Err(EmotionError::BlockedHost(host));
    }

    if !is_https {
        return Err(EmotionError::InsecureScheme(url.to_owned()));
    }
    if host == "metadata.google.internal" || host.ends_with(".internal") {
        return Err(EmotionError::BlockedHost(host));
    }
    Ok(())
}

fn is_metadata_or_unspecified_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let oct = v4.octets();
            v4.is_unspecified() || (oct[0] == 169 && oct[1] == 254)
        }
        IpAddr::V6(v6) => {
            v6.is_unspecified()
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_metadata_or_unspecified_ip(IpAddr::V4(v4)))
        }
    }
}

fn is_private_or_link_local_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_broadcast(),
        IpAddr::V6(v6) => {
            let seg0 = v6.segments()[0];
            (seg0 & 0xfe00) == 0xfc00 // fc00::/7 ULA
                || (seg0 & 0xffc0) == 0xfe80 // fe80::/10 link-local
                || v6
                    .to_ipv4_mapped()
                    .is_some_and(|v4| is_private_or_link_local_ip(IpAddr::V4(v4)))
        }
    }
}

/// Optional async-ready remote emotion analyzer trait (executed off the UI thread).
pub trait EmotionProvider: Send + Sync {
    /// Stable provider identifier (`"gemini"`, `"openai"`, `"anthropic"`).
    fn provider_id(&self) -> &'static str;

    /// Analyzes a head+tail truncated prompt. Returning `Err` or `Ok(None)`
    /// falls back silently to the local heuristic result.
    fn analyze(
        &self,
        truncated_prompt: &str,
        cancel: &AtomicBool,
    ) -> Result<Option<EmotionSample>, EmotionError>;
}

/// Accumulated scores and exponential-decay bilingual emotion engine.
#[derive(Clone, Debug, PartialEq)]
pub struct EmotionEngine {
    pub frustrated: f32,
    pub gratitude: f32,
    pub curiosity: f32,
    pub focus: f32,
    pub last_decay_mono_s: Option<f64>,
    pub generation_id: u64,
    pub last_source: EmotionSource,
}

impl Default for EmotionEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl EmotionEngine {
    /// Creates a calm/neutral emotion engine.
    pub const fn new() -> Self {
        Self {
            frustrated: 0.0,
            gratitude: 0.0,
            curiosity: 0.0,
            focus: 0.0,
            last_decay_mono_s: None,
            generation_id: 0,
            last_source: EmotionSource::LocalHeuristic,
        }
    }

    /// Analyzes a user prompt synchronously via Tier-1 EN+VI heuristic and updates momentum.
    ///
    /// Returns `(sample, generation_id)` so an optional background Tier-2 LLM
    /// call can correlate its result and avoid overwriting newer prompts.
    pub fn ingest_prompt(&mut self, prompt: &str, now_mono_s: f64) -> (EmotionSample, u64) {
        self.tick(now_mono_s);
        let sample = analyze_local_bilingual(prompt);
        self.apply_sample(sample);
        self.generation_id = self.generation_id.wrapping_add(1);
        (sample, self.generation_id)
    }

    /// Applies a Tier-2 remote LLM result only if `gen_id` matches the latest prompt.
    pub fn apply_remote_if_current(&mut self, gen_id: u64, sample: EmotionSample) -> bool {
        if gen_id != self.generation_id {
            return false;
        }
        self.apply_sample(EmotionSample {
            intensity: sample.intensity.clamp(0.0, 1.0),
            source: EmotionSource::RemoteLlm,
            ..sample
        });
        true
    }

    /// Applies an [`EmotionSample`] using the ADR-006 momentum accumulation formula.
    pub fn apply_sample(&mut self, sample: EmotionSample) {
        let strength = sample.intensity.clamp(0.0, 1.0) * INTENSITY_DAMPEN;
        self.last_source = sample.source;
        match sample.category {
            EmotionCategory::Calm => {
                self.frustrated *= NEUTRAL_COUNTER_DECAY;
                self.gratitude *= NEUTRAL_COUNTER_DECAY;
                self.curiosity *= NEUTRAL_COUNTER_DECAY;
                self.focus *= NEUTRAL_COUNTER_DECAY;
            }
            EmotionCategory::Frustrated => {
                self.frustrated = (self.frustrated + strength).min(1.0);
                self.gratitude *= INTER_EMOTION_DECAY;
                self.curiosity *= INTER_EMOTION_DECAY;
                self.focus *= INTER_EMOTION_DECAY;
            }
            EmotionCategory::GratitudeOrExcited => {
                self.gratitude = (self.gratitude + strength).min(1.0);
                self.frustrated *= INTER_EMOTION_DECAY;
                self.curiosity *= INTER_EMOTION_DECAY;
                self.focus *= INTER_EMOTION_DECAY;
            }
            EmotionCategory::Curiosity => {
                self.curiosity = (self.curiosity + strength).min(1.0);
                self.frustrated *= INTER_EMOTION_DECAY;
                self.gratitude *= INTER_EMOTION_DECAY;
                self.focus *= INTER_EMOTION_DECAY;
            }
            EmotionCategory::Focus => {
                self.focus = (self.focus + strength).min(1.0);
                self.frustrated *= INTER_EMOTION_DECAY;
                self.gratitude *= INTER_EMOTION_DECAY;
                self.curiosity *= INTER_EMOTION_DECAY;
            }
        }
        self.prune_floor();
    }

    /// Advances exponential decay (`0.92` per `60 s`, half-life `8.31 min`).
    pub fn tick(&mut self, now_mono_s: f64) {
        if !now_mono_s.is_finite() {
            return;
        }
        let Some(prev) = self.last_decay_mono_s else {
            self.last_decay_mono_s = Some(now_mono_s);
            return;
        };
        let elapsed_s = (now_mono_s - prev).max(0.0);
        if elapsed_s <= 0.0 {
            return;
        }
        let minutes = elapsed_s / DECAY_INTERVAL_S;
        let factor = (DECAY_RATE_PER_MIN as f64).powf(minutes) as f32;
        self.frustrated *= factor;
        self.gratitude *= factor;
        self.curiosity *= factor;
        self.focus *= factor;
        self.prune_floor();
        self.last_decay_mono_s = Some(now_mono_s);
    }

    fn prune_floor(&mut self) {
        if self.frustrated < DECAY_FLOOR {
            self.frustrated = 0.0;
        }
        if self.gratitude < DECAY_FLOOR {
            self.gratitude = 0.0;
        }
        if self.curiosity < DECAY_FLOOR {
            self.curiosity = 0.0;
        }
        if self.focus < DECAY_FLOOR {
            self.focus = 0.0;
        }
    }

    /// Projects accumulated scores into the shared [`EmotionState`] enum.
    pub fn current_state(&self) -> EmotionState {
        if self.frustrated >= SAD_THRESHOLD {
            EmotionState::Frustrated
        } else if self.gratitude >= ELATED_THRESHOLD {
            EmotionState::Excited
        } else if self.gratitude >= HAPPY_THRESHOLD {
            EmotionState::Happy
        } else if self.curiosity >= 0.35 {
            EmotionState::Curious
        } else if self.focus >= 0.35 {
            EmotionState::Focused
        } else if self.frustrated == 0.0
            && self.gratitude == 0.0
            && self.curiosity == 0.0
            && self.focus == 0.0
        {
            EmotionState::Neutral
        } else {
            EmotionState::Calm
        }
    }

    /// Projects accumulated scores directly to a `12x6` [`VisorOverlay`].
    pub fn current_visor(&self) -> VisorOverlay {
        if self.frustrated >= SOB_THRESHOLD {
            VisorOverlay::Sob
        } else if self.frustrated >= SAD_THRESHOLD {
            VisorOverlay::Sad
        } else if self.gratitude >= ELATED_THRESHOLD {
            VisorOverlay::Elated
        } else if self.gratitude >= HAPPY_THRESHOLD {
            VisorOverlay::Happy
        } else if self.curiosity >= 0.35 {
            VisorOverlay::Curiosity
        } else if self.focus >= 0.35 {
            VisorOverlay::Focus
        } else {
            VisorOverlay::Calm
        }
    }

    /// Peak score magnitude across active categories (`0.0..=1.0`).
    pub fn peak_score(&self) -> f32 {
        self.frustrated
            .max(self.gratitude)
            .max(self.curiosity)
            .max(self.focus)
    }

    /// Calls an optional Tier-2 [`EmotionProvider`] safely if consent & SSRF checks pass.
    pub fn try_remote_analyze(
        provider: &dyn EmotionProvider,
        config: &EmotionConsentConfig,
        raw_prompt: &str,
        cancel: &AtomicBool,
    ) -> Result<Option<EmotionSample>, EmotionError> {
        config.validate_endpoint()?;
        let truncated = truncate_prompt_head_tail(raw_prompt, PROMPT_HEAD_CHARS, PROMPT_TAIL_CHARS);
        provider.analyze(&truncated, cancel)
    }
}

/// Pure, synchronous EN+VI local heuristic classifier (`<0.1 ms`, zero allocations beyond folding).
pub fn analyze_local_bilingual(raw_prompt: &str) -> EmotionSample {
    let trimmed = raw_prompt.trim();
    if trimmed.is_empty() {
        return EmotionSample {
            category: EmotionCategory::Calm,
            intensity: 0.0,
            source: EmotionSource::LocalHeuristic,
        };
    }

    // Anti-false-positive guard 1: slash commands.
    if trimmed.starts_with('/') && !trimmed.contains(' ') {
        return calm_sample();
    }
    let first_line = trimmed.lines().next().unwrap_or("");
    if first_line.starts_with('/')
        && matches!(
            first_line.split_whitespace().next(),
            Some("/plan" | "/clear" | "/help" | "/compact" | "/status" | "/exit" | "/quit")
        )
        && trimmed.lines().count() == 1
    {
        return calm_sample();
    }

    // Truncate to head 1500 + tail 500 chars matching ADR-003/ADR-006.
    let bounded = truncate_prompt_head_tail(trimmed, PROMPT_HEAD_CHARS, PROMPT_TAIL_CHARS);

    // Anti-false-positive guard 2: bare code pastes (>80% code-symbol lines).
    if looks_like_bare_code_paste(&bounded) {
        return calm_sample();
    }

    let folded = fold_vietnamese_ascii(&bounded);
    let tokens: Vec<&str> = folded
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '\'')
        .filter(|t| !t.is_empty())
        .collect();

    // Anti-false-positive guard 3: short bare confirmations.
    if tokens.len() <= 2 {
        let joined = tokens.join(" ");
        if matches!(
            joined.as_str(),
            "ok" | "yes" | "yep" | "sure" | "tiep" | "continue" | "go" | "done" | "k"
        ) {
            return calm_sample();
        }
    }

    // Notice "ok chot" is positive/decisive!
    let mut frustrated_score = 0.0_f32;
    let mut gratitude_score = 0.0_f32;
    let mut curiosity_score = 0.0_f32;
    let mut focus_score = 0.0_f32;

    const NEGATIONS: &[&str] = &[
        "not", "don't", "dont", "never", "no", "cannot", "cant", "won't", "wont", "khong", "ko",
        "k", "chua", "dung", "deo", "cha", "chang",
    ];

    const FRUSTRATED_PHRASES: &[(&str, f32)] = &[
        ("still failing", 0.90),
        ("keeps crashing", 0.90),
        ("why won't", 0.85),
        ("why wont", 0.85),
        ("error again", 0.85),
        ("not working", 0.85),
        ("doesnt work", 0.85),
        ("doesn't work", 0.85),
        ("loi roi", 0.90),
        ("van loi", 0.90),
        ("fix mai", 0.85),
        ("buc minh", 0.90),
        ("bo tay", 0.85),
        ("uc che", 0.90),
        ("chet roi", 0.85),
        ("khong chay", 0.85),
        ("ko chay", 0.85),
        ("ko on", 0.70),
        ("khong on", 0.70),
        ("kho qua", 0.75),
        ("sao lai", 0.70),
        ("chan qua", 0.80),
        ("khong hieu sao", 0.75),
        ("ko hieu sao", 0.75),
    ];

    const FRUSTRATED_WORDS: &[(&str, f32)] = &[
        ("broken", 0.90),
        ("bug", 0.65),
        ("stuck", 0.75),
        ("wtf", 0.95),
        ("ugh", 0.70),
        ("annoying", 0.80),
        ("frustrating", 0.90),
        ("frustrated", 0.90),
        ("crash", 0.75),
        ("crashed", 0.80),
        ("fail", 0.60),
        ("failed", 0.70),
        ("failing", 0.75),
        ("chan", 0.65),
        ("toang", 0.85),
        ("loi", 0.60),
    ];

    const GRATITUDE_PHRASES: &[(&str, f32)] = &[
        ("great job", 0.85),
        ("love this", 0.85),
        ("nailed it", 0.90),
        ("well done", 0.80),
        ("thank you", 0.80),
        ("cam on", 0.80),
        ("tuyet voi", 0.90),
        ("qua dinh", 0.90),
        ("dinh cua chop", 0.95),
        ("xin qua", 0.88),
        ("ngon lanh", 0.85),
        ("on ap", 0.80),
        ("hay qua", 0.85),
        ("gioi qua", 0.85),
        ("da fix duoc", 0.85),
        ("ok chot", 0.75),
    ];

    const GRATITUDE_WORDS: &[(&str, f32)] = &[
        ("thanks", 0.75),
        ("thank", 0.75),
        ("tks", 0.75),
        ("ty", 0.65),
        ("awesome", 0.88),
        ("amazing", 0.88),
        ("perfect", 0.85),
        ("brilliant", 0.85),
        ("lfg", 0.85),
        ("woohoo", 0.90),
        ("nice", 0.65),
        ("xin", 0.78),
        ("tot", 0.60),
        ("on", 0.55),
        ("chot", 0.65),
    ];

    const CURIOSITY_PHRASES: &[(&str, f32)] = &[
        ("why does", 0.75),
        ("how does", 0.72),
        ("what happens if", 0.72),
        ("tai sao", 0.75),
        ("vi sao", 0.75),
        ("lam sao", 0.72),
        ("giai thich", 0.70),
        ("cho hoi", 0.65),
        ("so sanh", 0.68),
        ("nghia la gi", 0.75),
        ("nhu the nao", 0.70),
        ("sao vay", 0.70),
    ];

    const CURIOSITY_WORDS: &[(&str, f32)] = &[
        ("why", 0.70),
        ("explain", 0.68),
        ("curious", 0.72),
        ("compare", 0.65),
        ("wonder", 0.65),
        ("giup", 0.55),
        ("ha", 0.50),
    ];

    const FOCUS_PHRASES: &[(&str, f32)] = &[
        ("step by step", 0.68),
        ("deep dive", 0.70),
        ("verify all", 0.68),
        ("can than", 0.65),
        ("tung buoc", 0.65),
        ("chi tiet", 0.60),
        ("kiem tra ky", 0.70),
        ("toi uu", 0.65),
        ("kien truc", 0.62),
    ];

    const FOCUS_WORDS: &[(&str, f32)] = &[
        ("carefully", 0.65),
        ("strict", 0.62),
        ("refactor", 0.58),
        ("benchmark", 0.62),
        ("audit", 0.66),
        ("proof", 0.64),
    ];

    const VI_INTENSIFIERS: &[&str] = &["qua", "cuc", "sieu", "mai", "lam", "vl", "vkl", "rat"];

    // Phrase scans (using normalized single-space string).
    let normalized = tokens.join(" ");
    for &(phrase, w) in FRUSTRATED_PHRASES {
        if normalized.contains(phrase) {
            frustrated_score = frustrated_score.max(w);
        }
    }
    for &(phrase, w) in GRATITUDE_PHRASES {
        if let Some(pos) = normalized.find(phrase) {
            let negated = phrase_preceded_by_negation(&normalized[..pos], NEGATIONS);
            if negated {
                frustrated_score = frustrated_score.max(0.55);
            } else {
                gratitude_score = gratitude_score.max(w);
            }
        }
    }
    for &(phrase, w) in CURIOSITY_PHRASES {
        if normalized.contains(phrase) {
            curiosity_score = curiosity_score.max(w);
        }
    }
    for &(phrase, w) in FOCUS_PHRASES {
        if normalized.contains(phrase) {
            focus_score = focus_score.max(w);
        }
    }

    // Token scans with 3-token negation lookback.
    let mut has_vi_intensifier = false;
    for (idx, &tok) in tokens.iter().enumerate() {
        if VI_INTENSIFIERS.contains(&tok) {
            has_vi_intensifier = true;
        }
        let start = idx.saturating_sub(3);
        let negated = tokens[start..idx]
            .iter()
            .any(|prev| NEGATIONS.contains(prev));

        if let Some(&(_, w)) = FRUSTRATED_WORDS.iter().find(|&&(k, _)| k == tok) {
            if negated {
                // "no bug" / "khong loi" flips to mild calm/relief rather than frustrated.
                gratitude_score = gratitude_score.max(0.30);
            } else {
                frustrated_score = frustrated_score.max(w);
            }
        }
        if let Some(&(_, w)) = GRATITUDE_WORDS.iter().find(|&&(k, _)| k == tok) {
            if negated {
                if matches!(tok, "tot" | "on" | "good" | "great" | "nice" | "ok") {
                    frustrated_score = frustrated_score.max(0.55);
                }
            } else {
                // Guard bare "on" (English preposition "on") unless paired with Vietnamese markers.
                if tok == "on"
                    && !tokens
                        .iter()
                        .any(|t| matches!(*t, "ap" | "roi" | "lam" | "qua" | "ko" | "khong"))
                {
                    continue;
                }
                // Guard bare "xin" meaning "please" ("xin vui long" / "xin loi") vs "xịn" (awesome).
                if tok == "xin"
                    && !raw_prompt.contains("xịn")
                    && !raw_prompt.contains("Xịn")
                    && !tokens.iter().any(|t| matches!(*t, "qua" | "vcl" | "so"))
                {
                    continue;
                }
                gratitude_score = gratitude_score.max(w);
            }
        }
        if let Some(&(_, w)) = CURIOSITY_WORDS.iter().find(|&&(k, _)| k == tok) {
            curiosity_score = curiosity_score.max(w);
        }
        if let Some(&(_, w)) = FOCUS_WORDS.iter().find(|&&(k, _)| k == tok) {
            focus_score = focus_score.max(w);
        }
    }

    if bounded.trim_end().ends_with("??") {
        curiosity_score = curiosity_score.max(0.65);
    }

    // Intensifier boosts.
    let mut boost = 0.0_f32;
    let (upper_cnt, alpha_cnt) = bounded.chars().fold((0_usize, 0_usize), |(u, a), ch| {
        if ch.is_alphabetic() {
            (u + usize::from(ch.is_uppercase()), a + 1)
        } else {
            (u, a)
        }
    });
    if alpha_cnt >= 8 && (upper_cnt as f32 / alpha_cnt as f32) >= 0.60 {
        boost += 0.20;
    }
    let punct_burst = bounded.chars().filter(|&c| c == '!' || c == '?').count();
    if punct_burst >= 3 {
        boost += 0.10;
    }
    if has_vi_intensifier {
        boost += 0.15;
    }

    // Pick dominant category (frustration breaks ties slightly ahead per UX empathy rule).
    let (category, raw) = [
        (EmotionCategory::Frustrated, frustrated_score),
        (EmotionCategory::GratitudeOrExcited, gratitude_score),
        (EmotionCategory::Curiosity, curiosity_score),
        (EmotionCategory::Focus, focus_score),
    ]
    .into_iter()
    .fold((EmotionCategory::Calm, 0.0_f32), |best, cand| {
        if cand.1 > best.1 {
            cand
        } else {
            best
        }
    });

    if raw <= 0.0 {
        calm_sample()
    } else {
        EmotionSample {
            category,
            intensity: (raw + boost).clamp(0.0, 1.0),
            source: EmotionSource::LocalHeuristic,
        }
    }
}

fn calm_sample() -> EmotionSample {
    EmotionSample {
        category: EmotionCategory::Calm,
        intensity: 0.0,
        source: EmotionSource::LocalHeuristic,
    }
}

fn phrase_preceded_by_negation(prefix: &str, negations: &[&str]) -> bool {
    prefix
        .split_whitespace()
        .rev()
        .take(3)
        .any(|w| negations.contains(&w))
}

fn looks_like_bare_code_paste(text: &str) -> bool {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines.len() < 4 {
        return false;
    }
    let code_lines = lines
        .iter()
        .filter(|l| {
            l.ends_with(';')
                || l.ends_with('{')
                || l.ends_with('}')
                || l.starts_with("fn ")
                || l.starts_with("let ")
                || l.starts_with("const ")
                || l.starts_with("import ")
                || l.starts_with("def ")
                || l.starts_with("class ")
                || l.contains("::")
                || l.contains("=>")
                || l.contains("->")
        })
        .count();
    (code_lines as f32 / lines.len() as f32) > 0.80
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilingual_english_and_vietnamese_detection() {
        assert_eq!(
            analyze_local_bilingual("This build is awesome, thank you!").category,
            EmotionCategory::GratitudeOrExcited
        );
        assert_eq!(
            analyze_local_bilingual("Tuyệt vời, code xịn quá cảm ơn bạn!").category,
            EmotionCategory::GratitudeOrExcited
        );
        assert_eq!(
            analyze_local_bilingual("ok chốt luôn nha").category,
            EmotionCategory::GratitudeOrExcited
        );
        assert_eq!(
            analyze_local_bilingual("Lỗi rồi sao vẫn fail, chán quá").category,
            EmotionCategory::Frustrated
        );
        assert_eq!(
            analyze_local_bilingual("Why is this broken again?!").category,
            EmotionCategory::Frustrated
        );
        assert_eq!(
            analyze_local_bilingual("Sao lại chạy kiểu này vậy??").category,
            EmotionCategory::Frustrated
        );
        assert_eq!(
            analyze_local_bilingual("Khó quá, giúp mình với").category,
            EmotionCategory::Frustrated
        );
        assert_eq!(
            analyze_local_bilingual("Tại sao Rust borrow checker lại báo lỗi?").category,
            EmotionCategory::Curiosity
        );
        assert_eq!(
            analyze_local_bilingual("Please refactor carefully step by step").category,
            EmotionCategory::Focus
        );
        // Negation flips positive to frustration/calm instead of gratitude.
        assert_ne!(
            analyze_local_bilingual("không tốt chút nào").category,
            EmotionCategory::GratitudeOrExcited
        );
        // Slash command and bare code paste stay calm.
        assert_eq!(
            analyze_local_bilingual("/plan").category,
            EmotionCategory::Calm
        );
        assert_eq!(
            analyze_local_bilingual(
                "fn main() {\nlet x = 1;\nlet y = 2;\nprintln!(\"{}\", x);\n}\n"
            )
            .category,
            EmotionCategory::Calm
        );
    }

    #[test]
    fn emotion_decay_half_life_is_8_31_minutes() {
        let mut engine = EmotionEngine::new();
        engine.ingest_prompt("This is STILL BROKEN wtf!", 0.0);
        let peak = engine.frustrated;
        assert!(peak >= SAD_THRESHOLD);
        assert_eq!(engine.current_state(), EmotionState::Frustrated);

        engine.tick(HALF_LIFE_MIN * 60.0);
        let half = engine.frustrated;
        assert!(
            (half - peak * 0.5).abs() < 0.02,
            "expected ~half peak ({}), got {}",
            peak * 0.5,
            half
        );
        // Fully clears well within 60 minutes.
        engine.tick(60.0 * 60.0);
        assert_eq!(engine.current_state(), EmotionState::Neutral);
    }

    #[test]
    fn emotion_tail_sentiment_survives_long_pasted_prompt() {
        let noise = "a ".repeat(1200);
        let prompt = format!("{noise} cảm ơn bạn rất nhiều, tuyệt vời quá!");
        let sample = analyze_local_bilingual(&prompt);
        assert_eq!(sample.category, EmotionCategory::GratitudeOrExcited);
    }

    #[test]
    fn emotion_ssrf_guard_blocks_http_private_and_metadata_ips() {
        assert!(
            validate_emotion_endpoint_url("https://api.openai.com/v1/chat/completions", false)
                .is_ok()
        );
        assert!(
            validate_emotion_endpoint_url("http://api.openai.com/v1/chat/completions", false)
                .is_err()
        );
        assert!(
            validate_emotion_endpoint_url("https://169.254.169.254/latest/meta-data", true)
                .is_err()
        );
        assert!(validate_emotion_endpoint_url("https://10.0.0.5/v1/chat", false).is_err());
        assert!(validate_emotion_endpoint_url("https://192.168.1.10/v1/chat", false).is_err());
        assert!(validate_emotion_endpoint_url("http://127.0.0.1:11434/v1/chat", false).is_err());
        assert!(validate_emotion_endpoint_url("http://127.0.0.1:11434/v1/chat", true).is_ok());
        assert!(
            validate_emotion_endpoint_url("https://user:pass@api.openai.com/v1", false).is_err()
        );

        let mut cfg = EmotionConsentConfig::default();
        assert_eq!(cfg.validate_endpoint(), Err(EmotionError::ConsentRequired));
        cfg.remote_enabled = true;
        cfg.consent_granted = true;
        cfg.provider = EmotionLlmProvider::Gemini;
        assert!(cfg.validate_endpoint().is_ok());
    }
}
