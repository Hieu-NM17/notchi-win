//! Agent provider identifiers, IPC envelopes, session state/emotion enums,
//! health status, secret redaction wrapper, clock port, and prompt truncation.

use core::fmt;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Current wire version for [`HookEnvelope`].
pub const HOOK_ENVELOPE_VERSION: u8 = 1;

/// Default leading character budget for [`truncate_prompt_head_tail`].
pub const PROMPT_HEAD_CHARS: usize = 1500;

/// Default trailing character budget for [`truncate_prompt_head_tail`].
pub const PROMPT_TAIL_CHARS: usize = 500;

/// Maximum UTF-8 bytes allowed for `tool_input_summary` (ADR-003/ADR-004).
pub const MAX_TOOL_INPUT_PREVIEW_BYTES: usize = 2000;

/// Maximum UTF-8 bytes allowed for `error` fields (ADR-003).
pub const MAX_ERROR_BYTES: usize = 1024;

/// Maximum HTTP request body accepted on `POST /v1/event` (128 KiB, ADR-002).
pub const MAX_IPC_BODY_BYTES: usize = 131_072;

/// Protocol-level serialization and validation errors.
#[derive(Debug, Error)]
pub enum ProtocolError {
    /// Envelope failed semantic validation.
    #[error("invalid hook envelope: {0}")]
    InvalidEnvelope(String),
    /// Envelope schema version is not supported.
    #[error("unsupported envelope version: {0}")]
    UnsupportedVersion(u8),
    /// JSON serialization or deserialization failure.
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Supported coding-agent providers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentProvider {
    /// Google Antigravity IDE / CLI hooks.
    Antigravity,
    /// OpenCode V1/V2 JS plugins and SQLite usage store.
    OpenCode,
}

impl AgentProvider {
    /// Returns the canonical lowercase wire identifier.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::OpenCode => "open_code",
        }
    }

    /// Returns the human-readable provider label for UI badges.
    #[must_use]
    pub const fn display_name(&self) -> &'static str {
        match self {
            Self::Antigravity => "Antigravity",
            Self::OpenCode => "OpenCode",
        }
    }
}

impl fmt::Display for AgentProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Globally unique session identifier scoped by [`AgentProvider`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProviderSessionKey {
    /// Originating provider.
    pub provider: AgentProvider,
    /// Provider-native conversation/session identifier.
    pub session_id: String,
}

impl ProviderSessionKey {
    /// Constructs a new session key.
    #[must_use]
    pub fn new(provider: AgentProvider, session_id: impl Into<String>) -> Self {
        Self {
            provider,
            session_id: session_id.into(),
        }
    }

    /// Returns a stable colon-delimited key suitable for maps and logs.
    #[must_use]
    pub fn stable_id(&self) -> String {
        format!("{}:{}", self.provider.as_str(), self.session_id)
    }
}

impl fmt::Display for ProviderSessionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.provider.as_str(), self.session_id)
    }
}

/// Normalized lifecycle event kinds emitted by hooks and plugins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    /// New agent session initialized.
    SessionStart,
    /// User submitted a new prompt.
    PromptSubmit,
    /// Agent entered reasoning / invocation turn.
    Thinking,
    /// Agent is about to execute a tool.
    PreToolUse,
    /// Agent finished executing a tool.
    PostToolUse,
    /// Exact permission confirmation requested (e.g., OpenCode `permission.asked`).
    PermissionAsked,
    /// Permission request was answered.
    PermissionReplied,
    /// Deterministic interactive user question (e.g., Antigravity `ask_question`).
    QuestionAsked,
    /// User question completed.
    QuestionAnswered,
    /// Context window compaction in progress.
    Compacting,
    /// Error encountered during turn or tool execution.
    Error,
    /// Turn stopped cleanly.
    Stop,
    /// Session transitioned to idle.
    SessionIdle,
    /// Session terminated.
    SessionEnd,
    /// Keepalive heartbeat from hook or plugin.
    Heartbeat,
}

/// Coarse tool category used for state mapping and UI activity chips.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolCategory {
    /// File viewing or directory inspection.
    Read,
    /// File creation or modification.
    Write,
    /// Shell or command execution.
    Exec,
    /// Text or file search.
    Search,
    /// Web browsing or URL fetching.
    Browser,
    /// Spawning or coordinating subagents / swarm workers.
    Subagent,
    /// Interactive question prompt (`ask_question`).
    AskQuestion,
    /// Uncategorized tool.
    Other,
}

/// Lifecycle status of a spawned subagent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubagentStatus {
    /// Actively executing.
    #[default]
    Running,
    /// Finished successfully.
    Completed,
    /// Terminated with an error.
    Failed,
    /// Cancelled or killed by parent/user.
    Killed,
}

/// Metadata tracking a child subagent or swarm worker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentInfo {
    /// Unique subagent identifier (or correlated `tool_call_id`).
    pub id: String,
    /// Optional parent session or subagent identifier.
    pub parent_id: Option<String>,
    /// Display role or worker name.
    pub role: String,
    /// Current lifecycle status.
    pub status: SubagentStatus,
    /// Epoch start timestamp in milliseconds.
    pub started_ms: u64,
    /// Optional epoch completion timestamp in milliseconds.
    pub ended_ms: Option<u64>,
}

/// Indicates whether an event signal is exact or heuristically inferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confidence {
    /// Directly observed structured provider event.
    #[default]
    Exact,
    /// Inferred from timing, transcript tailing, or fallback heuristics.
    Heuristic,
}

/// Optional inline token/cost telemetry carried inside a [`HookEnvelope`].
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct UsageHint {
    /// Non-cached input tokens.
    #[serde(default)]
    pub input_tokens: u64,
    /// Generated output tokens.
    #[serde(default)]
    pub output_tokens: u64,
    /// Cached input tokens read.
    #[serde(default)]
    pub cache_read_tokens: u64,
    /// Input tokens written into cache.
    #[serde(default)]
    pub cache_write_tokens: u64,
    /// Optional provider-reported USD cost.
    #[serde(default)]
    pub cost_usd: Option<f64>,
}

impl UsageHint {
    /// Returns the saturating sum across all four token buckets.
    #[must_use]
    pub const fn total_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }
}

/// Normalized IPC event envelope posted to `POST /v1/event` (ADR-002).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookEnvelope {
    /// Wire schema version (currently [`HOOK_ENVELOPE_VERSION`]).
    #[serde(default = "default_envelope_version")]
    pub v: u8,
    /// Originating coding-agent provider.
    pub provider: AgentProvider,
    /// Provider-native conversation/session identifier.
    pub session_id: String,
    /// Normalized event kind.
    pub event: EventKind,
    /// Event timestamp in Unix epoch milliseconds.
    pub ts_ms: u64,
    /// Optional workspace / working directory path.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Optional model identifier.
    #[serde(default)]
    pub model: Option<String>,
    /// Optional head+tail truncated user prompt snippet.
    #[serde(default)]
    pub prompt_snippet: Option<String>,
    /// Optional provider tool name.
    #[serde(default)]
    pub tool_name: Option<String>,
    /// Optional classified tool category.
    #[serde(default)]
    pub tool_category: Option<ToolCategory>,
    /// Optional correlation ID linking `PreToolUse`/`PostToolUse` or subagents.
    #[serde(default)]
    pub tool_call_id: Option<String>,
    /// Optional bounded preview of tool input arguments.
    #[serde(default)]
    pub tool_input_summary: Option<String>,
    /// Optional bounded error description.
    #[serde(default)]
    pub error: Option<String>,
    /// Optional subagent metadata when spawning or updating a child worker.
    #[serde(default)]
    pub subagent: Option<SubagentInfo>,
    /// Optional ancestor process ID captured at session start or daemon rotation.
    #[serde(default)]
    pub hook_pid: Option<u32>,
    /// Optional daemon `started_ms` observed by the sender to detect restarts.
    #[serde(default)]
    pub daemon_started_ms: Option<u64>,
    /// Whether this event is exact or heuristic.
    #[serde(default)]
    pub confidence: Confidence,
    /// Optional inline token/cost hint.
    #[serde(default)]
    pub usage_hint: Option<UsageHint>,
}

impl HookEnvelope {
    /// Returns the provider-scoped [`ProviderSessionKey`] for this envelope.
    #[must_use]
    pub fn session_key(&self) -> ProviderSessionKey {
        ProviderSessionKey::new(self.provider, self.session_id.clone())
    }
}

const fn default_envelope_version() -> u8 {
    HOOK_ENVELOPE_VERSION
}

const fn default_true() -> bool {
    true
}

/// Discovery record written atomically to `ipc.json` (ADR-002).
///
/// Serializes `version` as `"v"` to match ADR-002 while also accepting `"version"`
/// during deserialization. Its [`fmt::Debug`] implementation redacts `token`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpcDiscovery {
    /// IPC discovery schema version.
    #[serde(rename = "v", alias = "version")]
    pub version: u32,
    /// Loopback TCP port bound strictly on `127.0.0.1`.
    pub port: u16,
    /// 64-char lowercase hex 256-bit bearer token.
    pub token: String,
    /// Daemon launch time in Unix epoch milliseconds.
    pub started_ms: u64,
    /// Daemon OS process identifier.
    pub pid: u32,
    /// Whether OpenCode plugin ingestion is enabled.
    #[serde(default = "default_true")]
    pub opencode_enabled: bool,
    /// Whether Antigravity hook ingestion is enabled.
    #[serde(default = "default_true")]
    pub antigravity_enabled: bool,
}

impl fmt::Debug for IpcDiscovery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IpcDiscovery")
            .field("version", &self.version)
            .field("port", &self.port)
            .field("token", &"[REDACTED]")
            .field("started_ms", &self.started_ms)
            .field("pid", &self.pid)
            .field("opencode_enabled", &self.opencode_enabled)
            .field("antigravity_enabled", &self.antigravity_enabled)
            .finish()
    }
}

/// Wrapper that prevents accidental logging of secrets via `Debug` or `Display`.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct SecretRedacted<T>(T);

impl<T> SecretRedacted<T> {
    /// Wraps a secret value.
    #[must_use]
    pub const fn new(inner: T) -> Self {
        Self(inner)
    }

    /// Explicitly borrows the inner secret.
    #[must_use]
    pub const fn expose(&self) -> &T {
        &self.0
    }

    /// Unwraps and returns the inner secret.
    #[must_use]
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for SecretRedacted<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

impl<T> fmt::Debug for SecretRedacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl<T> fmt::Display for SecretRedacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

/// The 8 canonical mascot/session activity states (ADR-006).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotchiState {
    /// Ready and waiting for input.
    #[default]
    Idle,
    /// Executing commands, edits, or general work.
    Working,
    /// Reading files or searching the repository.
    Reading,
    /// Reasoning / generating a response.
    Thinking,
    /// Blocked on an exact provider permission confirmation (OpenCode `permission.asked`).
    WaitingPermission,
    /// Waiting on a deterministic interactive question (Antigravity `ask_question`).
    AskingQuestion,
    /// Compacting conversation context.
    Compacting,
    /// Inactive past the sleep delay threshold.
    Sleeping,
}

impl NotchiState {
    /// Returns `true` for alert states requiring elevated visual attention.
    #[must_use]
    pub const fn is_alert(&self) -> bool {
        matches!(self, Self::WaitingPermission | Self::AskingQuestion)
    }

    /// Returns the canonical lowercase identifier.
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Reading => "reading",
            Self::Thinking => "thinking",
            Self::WaitingPermission => "waiting_permission",
            Self::AskingQuestion => "asking_question",
            Self::Compacting => "compacting",
            Self::Sleeping => "sleeping",
        }
    }
}

/// Emotional tone tracked for mascot visors and particles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EmotionState {
    /// Default neutral expression.
    #[default]
    Neutral,
    /// Positive / pleased expression.
    Happy,
    /// High-energy gratitude or excitement.
    Excited,
    /// Deep task concentration.
    Focused,
    /// Inquisitive / questioning tone.
    Curious,
    /// Error or user frustration detected.
    Frustrated,
    /// Calm / steady tone.
    Calm,
}

/// Detected or overridden OpenCode plugin API version (ADR-004).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenCodeApiVersion {
    /// OpenCode V1 named factory export API.
    V1,
    /// OpenCode V2 default `{ id, setup }` export API.
    V2,
    /// Not yet detected or unrecognized version.
    #[default]
    Unknown,
}

impl fmt::Display for OpenCodeApiVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::V1 => f.write_str("v1"),
            Self::V2 => f.write_str("v2"),
            Self::Unknown => f.write_str("unknown"),
        }
    }
}

/// Integration health status reported in Settings LEDs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookHealth {
    /// Integration is installed, current, and reachable.
    Healthy,
    /// Hook or plugin entry has not been installed yet.
    #[default]
    Missing,
    /// Installed binary/plugin hash does not match the bundled version.
    Outdated,
    /// Target config JSON or plugin file is unparseable or modified unexpectedly.
    Corrupt,
    /// Stale `notchi-win` key found in `antigravity-cli/hooks.json`.
    CliShadowWarning,
    /// Integration disabled by user preference.
    Disabled,
}

impl HookHealth {
    /// Returns `true` when the integration requires no repair action.
    #[must_use]
    pub const fn is_healthy(&self) -> bool {
        matches!(self, Self::Healthy | Self::Disabled)
    }
}

/// Deterministic clock port injected into state machines and timelines.
pub trait Clock {
    /// Returns a monotonic timestamp in seconds.
    fn now_mono_s(&self) -> f64;
    /// Returns the wall-clock Unix epoch timestamp in milliseconds.
    fn now_epoch_ms(&self) -> u64;
}

/// Truncates `s` to at most `head_chars` leading and `tail_chars` trailing Unicode
/// scalar values joined by `"\n…\n"`, preserving UTF-8 char boundaries.
///
/// Strings whose character count is less than or equal to
/// `head_chars.saturating_add(tail_chars)` are returned unchanged.
#[must_use]
pub fn truncate_prompt_head_tail(s: &str, head_chars: usize, tail_chars: usize) -> String {
    let total_chars = s.chars().count();
    if total_chars <= head_chars.saturating_add(tail_chars) {
        return s.to_owned();
    }

    let head_end = if head_chars == 0 {
        0
    } else {
        s.char_indices()
            .nth(head_chars)
            .map_or(s.len(), |(idx, _)| idx)
    };

    let tail_start = if tail_chars == 0 {
        s.len()
    } else {
        let keep_from_char = total_chars.saturating_sub(tail_chars);
        s.char_indices()
            .nth(keep_from_char)
            .map_or(s.len(), |(idx, _)| idx)
    };

    let separator = "\n…\n";
    let head = s.get(..head_end).unwrap_or("");
    let tail = s.get(tail_start..).unwrap_or("");
    let mut out = String::with_capacity(head.len() + separator.len() + tail.len());
    out.push_str(head);
    out.push_str(separator);
    out.push_str(tail);
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn provider_session_key_stable_id_and_display() {
        let key_ag = ProviderSessionKey::new(AgentProvider::Antigravity, "conv-42");
        assert_eq!(key_ag.stable_id(), "antigravity:conv-42");
        assert_eq!(key_ag.to_string(), "antigravity:conv-42");
        assert_eq!(AgentProvider::Antigravity.display_name(), "Antigravity");

        let key_oc = ProviderSessionKey::new(AgentProvider::OpenCode, "ses-9");
        assert_eq!(key_oc.stable_id(), "open_code:ses-9");
        assert_eq!(key_oc.to_string(), "open_code:ses-9");
        assert_eq!(AgentProvider::OpenCode.display_name(), "OpenCode");
    }

    #[test]
    fn hook_envelope_roundtrip_and_defaults() {
        let minimal = r#"{
            "provider": "antigravity",
            "session_id": "abc-123",
            "event": "pre_tool_use",
            "ts_ms": 1798649400000,
            "tool_name": "ask_question",
            "tool_category": "ask_question"
        }"#;
        let env: HookEnvelope = serde_json::from_str(minimal).unwrap();
        assert_eq!(env.v, HOOK_ENVELOPE_VERSION);
        assert_eq!(env.confidence, Confidence::Exact);
        assert_eq!(env.tool_category, Some(ToolCategory::AskQuestion));
        assert_eq!(env.session_key().stable_id(), "antigravity:abc-123");

        let full = HookEnvelope {
            subagent: Some(SubagentInfo {
                id: "sub-1".to_owned(),
                parent_id: Some("abc-123".to_owned()),
                role: "verifier".to_owned(),
                status: SubagentStatus::Running,
                started_ms: 100,
                ended_ms: None,
            }),
            usage_hint: Some(UsageHint {
                input_tokens: 10,
                output_tokens: 20,
                cache_read_tokens: 30,
                cache_write_tokens: 40,
                cost_usd: Some(0.12),
            }),
            ..env
        };
        assert_eq!(full.usage_hint.unwrap().total_tokens(), 100);
        let json = serde_json::to_string(&full).unwrap();
        let back: HookEnvelope = serde_json::from_str(&json).unwrap();
        assert_eq!(full, back);
    }

    #[test]
    fn ipc_discovery_uses_v_field_alias_and_redacts_token_in_debug() {
        let adr_json = r#"{
            "v": 1,
            "pid": 19432,
            "started_ms": 1798649400000,
            "port": 54321,
            "token": "deadbeef01234567"
        }"#;
        let disc: IpcDiscovery = serde_json::from_str(adr_json).unwrap();
        assert_eq!(disc.version, 1);
        assert!(disc.opencode_enabled);
        assert!(disc.antigravity_enabled);

        let serialized = serde_json::to_value(&disc).unwrap();
        assert_eq!(serialized.get("v").and_then(|v| v.as_u64()), Some(1));

        let dbg = format!("{disc:?}");
        assert!(dbg.contains("[REDACTED]"));
        assert!(!dbg.contains("deadbeef01234567"));

        let alt_json = r#"{
            "version": 2,
            "pid": 7,
            "started_ms": 1,
            "port": 40000,
            "token": "tok",
            "opencode_enabled": false,
            "antigravity_enabled": true
        }"#;
        let alt: IpcDiscovery = serde_json::from_str(alt_json).unwrap();
        assert_eq!(alt.version, 2);
        assert!(!alt.opencode_enabled);
    }

    #[test]
    fn secret_redacted_hides_value_in_debug_and_display() {
        let s = SecretRedacted::from("sk-super-secret".to_owned());
        assert_eq!(format!("{s:?}"), "[REDACTED]");
        assert_eq!(format!("{s}"), "[REDACTED]");
        assert_eq!(s.expose(), "sk-super-secret");
        assert_eq!(s.into_inner(), "sk-super-secret");
    }

    #[test]
    fn truncate_prompt_head_tail_short_and_exact_unchanged() {
        let short = "Xin chào";
        assert_eq!(truncate_prompt_head_tail(short, 1500, 500), short);

        let exact = "ế".repeat(2000);
        assert_eq!(truncate_prompt_head_tail(&exact, 1500, 500), exact);
    }

    #[test]
    fn truncate_prompt_head_tail_preserves_utf8_vietnamese_and_emoji() {
        let head = "ế".repeat(1500);
        let mid = "🎵".repeat(200);
        let tail = "đẹp quá".repeat(100); // 700 chars; last 500 kept.
        let full = format!("{head}{mid}{tail}");

        let truncated = truncate_prompt_head_tail(&full, PROMPT_HEAD_CHARS, PROMPT_TAIL_CHARS);
        assert!(truncated.contains("\n…\n"));
        assert!(truncated.starts_with(&head));
        let expected_tail: String = tail.chars().skip(tail.chars().count() - 500).collect();
        assert!(truncated.ends_with(&expected_tail));
        assert_eq!(truncated.chars().count(), 1500 + 3 + 500);
    }

    #[test]
    fn truncate_prompt_head_tail_zero_head_or_tail() {
        assert_eq!(truncate_prompt_head_tail("abcdef", 0, 2), "\n…\nef");
        assert_eq!(truncate_prompt_head_tail("abcdef", 2, 0), "ab\n…\n");
    }

    #[test]
    fn all_event_kinds_roundtrip_serde() {
        let events = [
            EventKind::SessionStart,
            EventKind::PromptSubmit,
            EventKind::Thinking,
            EventKind::PreToolUse,
            EventKind::PostToolUse,
            EventKind::PermissionAsked,
            EventKind::PermissionReplied,
            EventKind::QuestionAsked,
            EventKind::QuestionAnswered,
            EventKind::Compacting,
            EventKind::Error,
            EventKind::Stop,
            EventKind::SessionIdle,
            EventKind::SessionEnd,
            EventKind::Heartbeat,
        ];
        for ev in events {
            let s = serde_json::to_string(&ev).unwrap();
            let back: EventKind = serde_json::from_str(&s).unwrap();
            assert_eq!(ev, back);
        }
    }

    #[test]
    fn notchi_state_alerts_and_health_helpers() {
        assert!(NotchiState::WaitingPermission.is_alert());
        assert!(NotchiState::AskingQuestion.is_alert());
        assert!(!NotchiState::Working.is_alert());
        assert!(!NotchiState::Sleeping.is_alert());
        assert_eq!(
            NotchiState::WaitingPermission.as_str(),
            "waiting_permission"
        );

        assert!(HookHealth::Healthy.is_healthy());
        assert!(HookHealth::Disabled.is_healthy());
        assert!(!HookHealth::Missing.is_healthy());
        assert!(!HookHealth::Corrupt.is_healthy());
        assert!(!HookHealth::CliShadowWarning.is_healthy());
        assert_eq!(OpenCodeApiVersion::V1.to_string(), "v1");
        assert_eq!(OpenCodeApiVersion::V2.to_string(), "v2");
        assert_eq!(OpenCodeApiVersion::Unknown.to_string(), "unknown");
    }
}
