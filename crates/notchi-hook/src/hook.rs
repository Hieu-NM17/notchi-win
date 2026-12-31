//! Hook payload parsing, `HookEnvelope` serialization, and `ipc.json` discovery.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::client::{is_valid_token_hex, MAX_BODY_BYTES};
use crate::json::{
    self, truncate_chars, truncate_prompt_head_tail, truncate_utf8_bytes, JsonObjectBuilder, Value,
};

/// Current wire version for `HookEnvelope` and `ipc.json`.
pub const HOOK_ENVELOPE_VERSION: u64 = 1;

/// Leading character budget for `lastUserInput` -> `prompt_snippet` (ADR-003).
pub const PROMPT_HEAD_CHARS: usize = 1500;

/// Trailing character budget for `lastUserInput` -> `prompt_snippet` (ADR-003).
pub const PROMPT_TAIL_CHARS: usize = 500;

/// Maximum UTF-8 bytes allowed for `tool_input_summary` (ADR-003).
pub const MAX_TOOL_INPUT_PREVIEW_BYTES: usize = 2000;

/// Maximum UTF-8 bytes allowed for `error` fields (ADR-003).
pub const MAX_ERROR_BYTES: usize = 1024;

/// Maximum character length for subagent labels (matching `notchi-agents`).
const MAX_SUBAGENT_LABEL_CHARS: usize = 120;

/// Maximum bytes read from `ipc.json` discovery file.
const MAX_IPC_FILE_BYTES: u64 = 16 * 1024;

/// Supported agent provider identifiers matching `notchi_protocol::AgentProvider`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// Google Antigravity IDE / CLI hooks.
    Antigravity,
    /// OpenCode plugin events.
    OpenCode,
}

impl Provider {
    /// Canonical snake_case wire string matching `notchi_protocol::AgentProvider::as_str`.
    pub const fn as_wire_str(self) -> &'static str {
        match self {
            Self::Antigravity => "antigravity",
            Self::OpenCode => "open_code",
        }
    }

    /// Parses a provider name from CLI flags.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "antigravity" => Some(Self::Antigravity),
            "opencode" | "open_code" => Some(Self::OpenCode),
            _ => None,
        }
    }
}

/// Parsed subset of `ipc.json` required to reach the loopback IPC server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcDiscovery {
    /// Loopback TCP port (`1..=65535`).
    pub port: u16,
    /// 64-char lowercase hex bearer token (redacted in any diagnostic output).
    pub token: String,
    /// Daemon launch epoch timestamp in milliseconds.
    pub started_ms: u64,
    /// Whether Antigravity event ingestion is enabled.
    pub antigravity_enabled: bool,
    /// Whether OpenCode event ingestion is enabled.
    pub opencode_enabled: bool,
}

impl IpcDiscovery {
    /// Returns whether events for `provider` should be forwarded to the daemon.
    pub const fn is_provider_enabled(&self, provider: Provider) -> bool {
        match provider {
            Provider::Antigravity => self.antigravity_enabled,
            Provider::OpenCode => self.opencode_enabled,
        }
    }
}

/// Subagent spawn/update metadata matching `notchi_protocol::SubagentInfo`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentInfo {
    pub id: String,
    pub parent_id: Option<String>,
    pub role: String,
    pub status: &'static str,
    pub started_ms: u64,
    pub ended_ms: Option<u64>,
}

impl SubagentInfo {
    fn to_json(&self) -> String {
        let mut b = JsonObjectBuilder::with_capacity(160);
        b.str_field("id", &self.id);
        b.opt_str_field("parent_id", self.parent_id.as_deref());
        b.str_field("role", &self.role);
        b.str_field("status", self.status);
        b.u64_field("started_ms", self.started_ms);
        b.opt_u64_field("ended_ms", self.ended_ms);
        b.finish()
    }
}

/// Extracted Antigravity/OpenCode hook fields prior to wire serialization.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPayload {
    pub conversation_id: Option<String>,
    pub hook_event_name: Option<String>,
    pub cwd: Option<String>,
    pub transcript_path: Option<String>,
    pub model_name: Option<String>,
    pub last_user_input: Option<String>,
    pub tool_call_id: Option<String>,
    pub tool_name: Option<String>,
    pub tool_args: Option<Value>,
    pub error: Option<String>,
    pub invocation_num: Option<u64>,
    pub termination_reason: Option<String>,
    pub fully_idle: Option<bool>,
}

/// Normalized `HookEnvelope` ready for JSON serialization to `POST /v1/event`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookEnvelope {
    pub v: u64,
    pub provider: Provider,
    pub session_id: String,
    pub event: &'static str,
    pub ts_ms: u64,
    pub cwd: Option<String>,
    pub model: Option<String>,
    pub prompt_snippet: Option<String>,
    pub tool_name: Option<String>,
    pub tool_category: Option<&'static str>,
    pub tool_call_id: Option<String>,
    pub tool_input_summary: Option<String>,
    pub error: Option<String>,
    pub subagent: Option<SubagentInfo>,
    pub hook_pid: u32,
    pub daemon_started_ms: Option<u64>,
    pub confidence: &'static str,
}

impl HookEnvelope {
    /// Serializes to exact `notchi_protocol::HookEnvelope` wire JSON, bounded to 128 KiB.
    pub fn to_json(&self) -> String {
        let full = self.encode_with(true, true);
        if full.len() <= MAX_BODY_BYTES {
            return full;
        }
        let no_args = self.encode_with(false, true);
        if no_args.len() <= MAX_BODY_BYTES {
            return no_args;
        }
        self.encode_with(false, false)
    }

    fn encode_with(&self, include_tool_input: bool, include_prompt: bool) -> String {
        let mut b = JsonObjectBuilder::with_capacity(512);
        b.u64_field("v", self.v);
        b.str_field("provider", self.provider.as_wire_str());
        b.str_field("session_id", &self.session_id);
        b.str_field("event", self.event);
        b.u64_field("ts_ms", self.ts_ms);
        b.opt_str_field("cwd", self.cwd.as_deref());
        b.opt_str_field("model", self.model.as_deref());
        b.opt_str_field(
            "prompt_snippet",
            if include_prompt {
                self.prompt_snippet.as_deref()
            } else {
                None
            },
        );
        b.opt_str_field("tool_name", self.tool_name.as_deref());
        b.opt_str_field("tool_category", self.tool_category);
        b.opt_str_field("tool_call_id", self.tool_call_id.as_deref());
        b.opt_str_field(
            "tool_input_summary",
            if include_tool_input {
                self.tool_input_summary.as_deref()
            } else {
                None
            },
        );
        b.opt_str_field("error", self.error.as_deref());
        if let Some(sub) = self.subagent.as_ref() {
            b.raw_field("subagent", &sub.to_json());
        }
        b.opt_u32_field("hook_pid", Some(self.hook_pid));
        if let Some(started_ms) = self.daemon_started_ms {
            b.opt_u64_field("daemon_started_ms", Some(started_ms));
        }
        b.str_field("confidence", self.confidence);
        b.finish()
    }
}

/// Returns the exact protojson response required on `stdout` (ADR-003).
///
/// Security invariant: NEVER emits `"decision":"allow"` on `PreToolUse`.
pub const fn format_hook_response(event_name: &str, force_stop: bool) -> &'static str {
    if force_stop || str_eq(event_name, "Stop") {
        "{\"decision\":\"stop\"}"
    } else {
        "{}"
    }
}

const fn str_eq(a: &str, b: &str) -> bool {
    let ab = a.as_bytes();
    let bb = b.as_bytes();
    if ab.len() != bb.len() {
        return false;
    }
    let mut i = 0;
    while i < ab.len() {
        if ab[i] != bb[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Maps an Antigravity tool name to a canonical `ToolCategory` wire string.
pub fn map_antigravity_tool(tool_name: &str) -> &'static str {
    let lower = tool_name.trim().to_ascii_lowercase();
    match lower.as_str() {
        "view_file" | "grep_search" | "find_by_name" | "list_dir" | "view_code_item" => "read",
        "write_to_file" | "replace_file_content" | "multi_replace_file_content" => "write",
        "run_command" | "command_status" | "send_command_input" => "exec",
        "ask_question" => "ask_question",
        "invoke_subagent" | "swarm" => "subagent",
        "search_web" | "read_url_content" => "browser",
        name if name.starts_with("browser_") => "browser",
        _ => "other",
    }
}

/// Parses raw JSON bytes into [`ParsedPayload`].
pub fn parse_payload(bytes: &[u8]) -> Result<ParsedPayload, json::JsonError> {
    let root = json::parse_bytes(bytes)?;
    if !matches!(root, Value::Object(_)) {
        return Err(json::JsonError::InvalidSyntax(0));
    }

    let conversation_id = non_empty_string(&root, "conversationId")
        .or_else(|| non_empty_string(&root, "sessionId"))
        .or_else(|| non_empty_string(&root, "session_id"));
    let hook_event_name = non_empty_string(&root, "hookEventName");
    let cwd = non_empty_string(&root, "cwd").or_else(|| {
        root.get("workspacePaths")
            .and_then(Value::as_array)
            .and_then(|arr| arr.first())
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
    });
    let transcript_path = non_empty_string(&root, "transcriptPath");
    let model_name = non_empty_string(&root, "modelName");
    let last_user_input = root
        .get("lastUserInput")
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned);
    let error = non_empty_string(&root, "error");
    let invocation_num = root.get("invocationNum").and_then(Value::as_u64);
    let termination_reason = non_empty_string(&root, "terminationReason");
    let fully_idle = root.get("fullyIdle").and_then(Value::as_bool);

    let (tool_call_id, tool_name, tool_args) = match root.get("toolCall") {
        Some(tc) => (
            non_empty_string(tc, "id"),
            non_empty_string(tc, "name"),
            tc.get("args").cloned(),
        ),
        None => (None, None, None),
    };

    Ok(ParsedPayload {
        conversation_id,
        hook_event_name,
        cwd,
        transcript_path,
        model_name,
        last_user_input,
        tool_call_id,
        tool_name,
        tool_args,
        error,
        invocation_num,
        termination_reason,
        fully_idle,
    })
}

/// Resolves the effective event name from CLI flags and parsed payload.
pub fn resolve_event_name<'a>(
    cli_event: Option<&'a str>,
    force_stop: bool,
    payload: Option<&'a ParsedPayload>,
) -> &'a str {
    if let Some(ev) = cli_event.map(str::trim).filter(|s| !s.is_empty()) {
        return ev;
    }
    if force_stop {
        return "Stop";
    }
    payload
        .and_then(|p| p.hook_event_name.as_deref())
        .map(str::trim)
        .unwrap_or("")
}

/// Builds a normalized [`HookEnvelope`] from a parsed payload and event name.
///
/// Returns `None` if `conversationId` is missing or `event_name` is unsupported.
pub fn build_envelope(
    provider: Provider,
    event_name: &str,
    payload: &ParsedPayload,
    ts_ms: u64,
    hook_pid: u32,
    daemon_started_ms: Option<u64>,
) -> Option<HookEnvelope> {
    let session_id = payload
        .conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_owned();

    let error = payload
        .error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_utf8_bytes(s, MAX_ERROR_BYTES));

    let mut prompt_snippet = None;
    let mut tool_name = None;
    let mut tool_category = None;
    let mut tool_call_id = None;
    let mut tool_input_summary = None;
    let mut subagent = None;

    let event = match event_name {
        "SessionStart" | "session.created" | "session_start" => "session_start",
        "PreInvocation" => {
            if payload.invocation_num.unwrap_or(0) == 0 {
                if let Some(input) = payload
                    .last_user_input
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                {
                    prompt_snippet = Some(truncate_prompt_head_tail(
                        input,
                        PROMPT_HEAD_CHARS,
                        PROMPT_TAIL_CHARS,
                    ));
                }
                "prompt_submit"
            } else {
                // Omit prompt snippet on follow-up invocations to avoid duplicate emotion analysis.
                "thinking"
            }
        }
        "PostInvocation" => "thinking",
        "PreToolUse" | "tool.execute.before" | "pre_tool_use" => {
            let lower_name = payload
                .tool_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase);
            tool_call_id = payload
                .tool_call_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if let Some(args) = payload.tool_args.as_ref() {
                tool_input_summary = Some(truncate_utf8_bytes(
                    &args.to_compact_json(),
                    MAX_TOOL_INPUT_PREVIEW_BYTES,
                ));
            }
            if let Some(name) = lower_name {
                let cat = map_antigravity_tool(&name);
                if name == "invoke_subagent" || name == "swarm" {
                    subagent = extract_pre_tool_subagent(
                        &name,
                        tool_call_id.as_deref(),
                        payload.tool_args.as_ref(),
                        &session_id,
                        ts_ms,
                    );
                }
                tool_category = Some(cat);
                tool_name = Some(name);
                if cat == "ask_question" {
                    "question_asked"
                } else {
                    "pre_tool_use"
                }
            } else {
                "pre_tool_use"
            }
        }
        "PostToolUse" | "tool.execute.after" | "post_tool_use" => {
            let lower_name = payload
                .tool_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_ascii_lowercase);
            tool_call_id = payload
                .tool_call_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_owned);
            if let Some(name) = lower_name {
                let cat = map_antigravity_tool(&name);
                if name == "invoke_subagent" || name == "swarm" {
                    subagent = extract_post_tool_subagent(
                        &name,
                        tool_call_id.as_deref(),
                        payload.tool_args.as_ref(),
                        &session_id,
                        ts_ms,
                        error.is_some(),
                    );
                }
                tool_category = Some(cat);
                tool_name = Some(name);
                if cat == "ask_question" {
                    "question_answered"
                } else {
                    "post_tool_use"
                }
            } else {
                "post_tool_use"
            }
        }
        "Stop" | "stop" => "stop",
        "permission.asked" | "permission_asked" if provider == Provider::OpenCode => {
            "permission_asked"
        }
        "permission.replied" | "permission_replied" if provider == Provider::OpenCode => {
            "permission_replied"
        }
        "session.idle" | "session_idle" if provider == Provider::OpenCode => "session_idle",
        "session.deleted" | "session.end" | "session_end" if provider == Provider::OpenCode => {
            "session_end"
        }
        "session.compacted" | "compacting" if provider == Provider::OpenCode => "compacting",
        "session.error" | "error" if provider == Provider::OpenCode => "error",
        _ => return None,
    };

    Some(HookEnvelope {
        v: HOOK_ENVELOPE_VERSION,
        provider,
        session_id,
        event,
        ts_ms,
        cwd: payload.cwd.clone(),
        model: payload.model_name.clone(),
        prompt_snippet,
        tool_name,
        tool_category,
        tool_call_id,
        tool_input_summary,
        error,
        subagent,
        hook_pid,
        daemon_started_ms,
        confidence: "exact",
    })
}

fn extract_pre_tool_subagent(
    tool_name: &str,
    tool_call_id: Option<&str>,
    args: Option<&Value>,
    parent_session_id: &str,
    ts_ms: u64,
) -> Option<SubagentInfo> {
    let base_id = tool_call_id.unwrap_or("unknown");
    if tool_name == "invoke_subagent" {
        let role = args
            .and_then(|o| {
                o.get("Role")
                    .or_else(|| o.get("Name"))
                    .or_else(|| o.get("role"))
                    .or_else(|| o.get("name"))
                    .or_else(|| o.get("Prompt"))
                    .or_else(|| o.get("description"))
                    .and_then(Value::as_str)
            })
            .map_or_else(
                || "subagent".to_owned(),
                |s| truncate_chars(s.trim(), MAX_SUBAGENT_LABEL_CHARS),
            );
        return Some(SubagentInfo {
            id: base_id.to_owned(),
            parent_id: Some(parent_session_id.to_owned()),
            role,
            status: "running",
            started_ms: ts_ms,
            ended_ms: None,
        });
    }

    let obj = args?;
    if obj.get("action").and_then(Value::as_str) != Some("add") {
        return None;
    }
    let base_name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("worker");
    let tasks_len = obj
        .get("tasks")
        .and_then(Value::as_array)
        .map(<[Value]>::len);
    let count_n = obj
        .get("n")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(1);
    let total = tasks_len.unwrap_or(count_n).clamp(1, 20);
    if total == 1 && tasks_len.is_none() {
        Some(SubagentInfo {
            id: base_id.to_owned(),
            parent_id: Some(parent_session_id.to_owned()),
            role: truncate_chars(base_name, MAX_SUBAGENT_LABEL_CHARS),
            status: "running",
            started_ms: ts_ms,
            ended_ms: None,
        })
    } else {
        Some(SubagentInfo {
            id: format!("{base_id}:1"),
            parent_id: Some(parent_session_id.to_owned()),
            role: truncate_chars(&format!("{base_name}-1"), MAX_SUBAGENT_LABEL_CHARS),
            status: "running",
            started_ms: ts_ms,
            ended_ms: None,
        })
    }
}

fn extract_post_tool_subagent(
    tool_name: &str,
    tool_call_id: Option<&str>,
    args: Option<&Value>,
    parent_session_id: &str,
    ts_ms: u64,
    has_error: bool,
) -> Option<SubagentInfo> {
    let base_id = tool_call_id.unwrap_or("unknown");
    if tool_name == "invoke_subagent" {
        let role = args
            .and_then(|o| {
                o.get("Role")
                    .or_else(|| o.get("Name"))
                    .or_else(|| o.get("role"))
                    .or_else(|| o.get("name"))
                    .and_then(Value::as_str)
            })
            .map_or_else(
                || "subagent".to_owned(),
                |s| truncate_chars(s.trim(), MAX_SUBAGENT_LABEL_CHARS),
            );
        return Some(SubagentInfo {
            id: base_id.to_owned(),
            parent_id: Some(parent_session_id.to_owned()),
            role,
            status: if has_error { "failed" } else { "completed" },
            started_ms: ts_ms,
            ended_ms: Some(ts_ms),
        });
    }

    let obj = args?;
    let action = obj.get("action").and_then(Value::as_str).unwrap_or("");
    let status = match action {
        "kill" => {
            if has_error {
                "failed"
            } else {
                "killed"
            }
        }
        "add" if has_error => "failed",
        _ => return None,
    };
    let role = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("worker");
    Some(SubagentInfo {
        id: base_id.to_owned(),
        parent_id: Some(parent_session_id.to_owned()),
        role: truncate_chars(role, MAX_SUBAGENT_LABEL_CHARS),
        status,
        started_ms: ts_ms,
        ended_ms: Some(ts_ms),
    })
}

/// Parses and validates `ipc.json` bytes according to ADR-002.
pub fn parse_ipc_discovery(bytes: &[u8]) -> Result<IpcDiscovery, &'static str> {
    let root = json::parse_bytes(bytes).map_err(|_| "invalid ipc.json syntax")?;
    if !matches!(root, Value::Object(_)) {
        return Err("ipc.json root must be an object");
    }
    let version = root
        .get("v")
        .or_else(|| root.get("version"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if version != 1 {
        return Err("unsupported ipc.json version");
    }
    let port_u64 = root.get("port").and_then(Value::as_u64).unwrap_or(0);
    let port = u16::try_from(port_u64)
        .ok()
        .filter(|&p| p > 0)
        .ok_or("invalid ipc.json port")?;
    let token = root
        .get("token")
        .and_then(Value::as_str)
        .filter(|t| is_valid_token_hex(t))
        .ok_or("invalid ipc.json bearer token")?
        .to_owned();
    let started_ms = root.get("started_ms").and_then(Value::as_u64).unwrap_or(0);
    let antigravity_enabled = root
        .get("antigravity_enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let opencode_enabled = root
        .get("opencode_enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    Ok(IpcDiscovery {
        port,
        token,
        started_ms,
        antigravity_enabled,
        opencode_enabled,
    })
}

/// Resolves ordered `ipc.json` candidate paths from an env lookup closure.
///
/// If `--ipc-file` or `NOTCHI_IPC_DISCOVERY` is set, returns only that single path
/// so isolated E2E tests never leak into a live user daemon.
pub fn resolve_ipc_candidates_from<F>(cli_ipc_file: Option<&Path>, get_var: F) -> Vec<PathBuf>
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(explicit) = cli_ipc_file {
        return vec![explicit.to_path_buf()];
    }
    if let Some(override_path) = get_var("NOTCHI_IPC_DISCOVERY").filter(|v| !v.trim().is_empty()) {
        return vec![PathBuf::from(override_path)];
    }

    let mut paths = Vec::with_capacity(5);
    if let Some(local) = get_var("LOCALAPPDATA").filter(|v| !v.trim().is_empty()) {
        paths.push(PathBuf::from(local).join("NotchiWin").join("ipc.json"));
    }
    if let Some(runtime) = get_var("XDG_RUNTIME_DIR").filter(|v| !v.trim().is_empty()) {
        paths.push(PathBuf::from(runtime).join("notchi-win").join("ipc.json"));
    }
    if let Some(state) = get_var("XDG_STATE_HOME").filter(|v| !v.trim().is_empty()) {
        paths.push(PathBuf::from(state).join("notchi-win").join("ipc.json"));
    }
    if let Some(home) = get_var("HOME").filter(|v| !v.trim().is_empty()) {
        let h = PathBuf::from(home);
        paths.push(
            h.join(".local")
                .join("state")
                .join("notchi-win")
                .join("ipc.json"),
        );
        paths.push(
            h.join(".local")
                .join("share")
                .join("notchi-win")
                .join("ipc.json"),
        );
    }
    paths
}

/// Resolves ordered `ipc.json` candidate paths including portable sibling/parent locations.
///
/// When `cli_ipc_file` is `None` and `NOTCHI_IPC_DISCOVERY` is unset, prepends:
/// - `<exe_dir>/data/ipc.json` (portable `.zip` folder layout)
/// - `<exe_dir>/notchi-win-data/ipc.json` (standalone single-file portable layout)
/// - `<exe_dir_parent>/ipc.json` when `<exe_dir>` is named `bin` (extracted `<data_dir>/bin/notchi-hook`)
pub fn resolve_ipc_candidates_with_exe<F>(
    cli_ipc_file: Option<&Path>,
    exe_path: Option<&Path>,
    get_var: F,
) -> Vec<PathBuf>
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(explicit) = cli_ipc_file {
        return vec![explicit.to_path_buf()];
    }
    if let Some(override_path) = get_var("NOTCHI_IPC_DISCOVERY").filter(|v| !v.trim().is_empty()) {
        return vec![PathBuf::from(override_path)];
    }

    let mut paths = Vec::with_capacity(8);
    if let Some(exe_dir) = exe_path.and_then(Path::parent) {
        if !exe_dir.as_os_str().is_empty() {
            paths.push(exe_dir.join("data").join("ipc.json"));
            paths.push(exe_dir.join("notchi-win-data").join("ipc.json"));
            if exe_dir.file_name().and_then(|n| n.to_str()) == Some("bin") {
                if let Some(parent_dir) = exe_dir.parent() {
                    if !parent_dir.as_os_str().is_empty() {
                        paths.push(parent_dir.join("ipc.json"));
                    }
                }
            }
        }
    }
    paths.extend(resolve_ipc_candidates_from(None, get_var));
    paths
}

/// Reads and validates the first existing `ipc.json` from `candidates`.
pub fn load_ipc_discovery(candidates: &[PathBuf]) -> Result<(PathBuf, IpcDiscovery), &'static str> {
    if candidates.is_empty() {
        return Err("no ipc.json candidate path available");
    }
    let mut last_err = "ipc.json not found";
    for path in candidates {
        let Ok(file) = File::open(path) else {
            continue;
        };
        let mut buf = Vec::with_capacity(512);
        if file
            .take(MAX_IPC_FILE_BYTES.saturating_add(1))
            .read_to_end(&mut buf)
            .is_err()
        {
            last_err = "failed reading ipc.json";
            continue;
        }
        if buf.len() as u64 > MAX_IPC_FILE_BYTES {
            last_err = "ipc.json exceeded 16 KiB limit";
            continue;
        }
        match parse_ipc_discovery(&buf) {
            Ok(doc) => return Ok((path.clone(), doc)),
            Err(err) => last_err = err,
        }
    }
    Err(last_err)
}

/// Current Unix epoch timestamp in milliseconds (`0` if system clock precedes 1970).
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn non_empty_string(obj: &Value, key: &str) -> Option<String> {
    obj.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    const TOKEN: &str = "abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789";

    #[test]
    fn stdout_contract_stop_vs_all_other_events() {
        assert_eq!(
            format_hook_response("Stop", false),
            "{\"decision\":\"stop\"}"
        );
        assert_eq!(
            format_hook_response("PreToolUse", true),
            "{\"decision\":\"stop\"}"
        );
        for ev in [
            "SessionStart",
            "PreInvocation",
            "PostInvocation",
            "PreToolUse",
            "PostToolUse",
            "UnknownEvent",
            "",
        ] {
            let out = format_hook_response(ev, false);
            assert_eq!(out, "{}");
            assert!(!out.contains("allow"));
        }
    }

    #[test]
    fn parses_ipc_discovery_and_rejects_invalid_shapes() {
        let raw = format!(
            r#"{{"v":1,"pid":42,"started_ms":1798649400000,"port":54321,"token":"{TOKEN}","antigravity_enabled":true,"opencode_enabled":false}}"#
        );
        let disc = parse_ipc_discovery(raw.as_bytes()).unwrap();
        assert_eq!(disc.port, 54321);
        assert_eq!(disc.started_ms, 1798649400000);
        assert!(disc.is_provider_enabled(Provider::Antigravity));
        assert!(!disc.is_provider_enabled(Provider::OpenCode));

        // Defaults enabled flags to true when omitted (ADR-002 minimal form).
        let min = format!(r#"{{"v":1,"port":8080,"token":"{TOKEN}"}}"#);
        let min_disc = parse_ipc_discovery(min.as_bytes()).unwrap();
        assert!(min_disc.antigravity_enabled);
        assert!(min_disc.opencode_enabled);

        assert!(parse_ipc_discovery(
            format!(r#"{{"v":2,"port":8080,"token":"{TOKEN}"}}"#).as_bytes()
        )
        .is_err());
        assert!(
            parse_ipc_discovery(format!(r#"{{"v":1,"port":0,"token":"{TOKEN}"}}"#).as_bytes())
                .is_err()
        );
        assert!(parse_ipc_discovery(
            format!(r#"{{"v":1,"port":70000,"token":"{TOKEN}"}}"#).as_bytes()
        )
        .is_err());
        assert!(parse_ipc_discovery(br#"{"v":1,"port":8080,"token":"bad"}"#).is_err());
        assert!(parse_ipc_discovery(br#"[]"#).is_err());
    }

    #[test]
    fn resolves_ipc_candidates_with_strict_override_precedence() {
        let explicit = resolve_ipc_candidates_from(Some(Path::new("/tmp/e2e.json")), |_| {
            Some("/should/not/use".to_owned())
        });
        assert_eq!(explicit, vec![PathBuf::from("/tmp/e2e.json")]);

        let env_override = resolve_ipc_candidates_from(None, |k| {
            (k == "NOTCHI_IPC_DISCOVERY").then(|| "/custom/ipc.json".to_owned())
        });
        assert_eq!(env_override, vec![PathBuf::from("/custom/ipc.json")]);

        let fallback = resolve_ipc_candidates_from(None, |k| match k {
            "XDG_RUNTIME_DIR" => Some("/run/user/1000".to_owned()),
            "HOME" => Some("/home/alice".to_owned()),
            _ => None,
        });
        assert_eq!(
            fallback,
            vec![
                PathBuf::from("/run/user/1000/notchi-win/ipc.json"),
                PathBuf::from("/home/alice/.local/state/notchi-win/ipc.json"),
                PathBuf::from("/home/alice/.local/share/notchi-win/ipc.json"),
            ]
        );
    }

    #[test]
    fn maps_pre_invocation_prompt_truncation_and_follow_up_thinking() {
        let long_prompt = format!(
            "{}{}{}",
            "đ".repeat(1500),
            "x".repeat(300),
            "vui".repeat(200)
        );
        let raw = format!(
            r#"{{
                "conversationId": "conv-1",
                "hookEventName": "PreInvocation",
                "workspacePaths": ["/proj"],
                "transcriptPath": "/home/u/.gemini/jetski/t.jsonl",
                "modelName": "gemini-test",
                "lastUserInput": "{long_prompt}",
                "invocationNum": 0
            }}"#
        );
        let parsed = parse_payload(raw.as_bytes()).unwrap();
        assert_eq!(
            parsed.transcript_path.as_deref(),
            Some("/home/u/.gemini/jetski/t.jsonl")
        );
        let env = build_envelope(
            Provider::Antigravity,
            "PreInvocation",
            &parsed,
            1_000,
            777,
            Some(900),
        )
        .unwrap();
        assert_eq!(env.event, "prompt_submit");
        assert_eq!(env.cwd.as_deref(), Some("/proj"));
        assert_eq!(env.hook_pid, 777);
        assert_eq!(env.daemon_started_ms, Some(900));
        let snippet = env.prompt_snippet.as_deref().unwrap();
        assert_eq!(snippet.chars().count(), 1500 + 3 + 500);
        assert!(snippet.contains("\n…\n"));

        // invocationNum > 0 becomes thinking with omitted prompt_snippet.
        let follow = parse_payload(
            br#"{"conversationId":"conv-1","hookEventName":"PreInvocation","lastUserInput":"ignored","invocationNum":2}"#,
        )
        .unwrap();
        let env2 = build_envelope(
            Provider::Antigravity,
            "PreInvocation",
            &follow,
            2_000,
            777,
            None,
        )
        .unwrap();
        assert_eq!(env2.event, "thinking");
        assert_eq!(env2.prompt_snippet, None);
    }

    #[test]
    fn maps_tools_ask_question_and_subagents_and_matches_envelope_schema() {
        let pre_ask = parse_payload(
            br#"{
                "conversationId": "conv-2",
                "hookEventName": "PreToolUse",
                "cwd": "/repo",
                "toolCall": {"id": "tc-1", "name": "ask_question", "args": {"questions": []}}
            }"#,
        )
        .unwrap();
        let ask_env = build_envelope(
            Provider::Antigravity,
            "PreToolUse",
            &pre_ask,
            5_000,
            1234,
            Some(100),
        )
        .unwrap();
        assert_eq!(ask_env.event, "question_asked");
        assert_eq!(ask_env.tool_category, Some("ask_question"));

        let wire = ask_env.to_json();
        let reparsed = json::parse(&wire).unwrap();
        // Verify exact field names required by notchi_protocol::HookEnvelope.
        assert_eq!(reparsed.get("v").and_then(Value::as_u64), Some(1));
        assert_eq!(
            reparsed.get("provider").and_then(Value::as_str),
            Some("antigravity")
        );
        assert_eq!(
            reparsed.get("session_id").and_then(Value::as_str),
            Some("conv-2")
        );
        assert_eq!(
            reparsed.get("event").and_then(Value::as_str),
            Some("question_asked")
        );
        assert_eq!(reparsed.get("ts_ms").and_then(Value::as_u64), Some(5_000));
        assert_eq!(reparsed.get("cwd").and_then(Value::as_str), Some("/repo"));
        assert_eq!(reparsed.get("model"), Some(&Value::Null));
        assert_eq!(reparsed.get("prompt_snippet"), Some(&Value::Null));
        assert_eq!(
            reparsed.get("tool_name").and_then(Value::as_str),
            Some("ask_question")
        );
        assert_eq!(
            reparsed.get("tool_category").and_then(Value::as_str),
            Some("ask_question")
        );
        assert_eq!(
            reparsed.get("tool_call_id").and_then(Value::as_str),
            Some("tc-1")
        );
        assert_eq!(
            reparsed.get("tool_input_summary").and_then(Value::as_str),
            Some(r#"{"questions":[]}"#)
        );
        assert_eq!(reparsed.get("error"), Some(&Value::Null));
        assert_eq!(reparsed.get("hook_pid").and_then(Value::as_u64), Some(1234));
        assert_eq!(
            reparsed.get("daemon_started_ms").and_then(Value::as_u64),
            Some(100)
        );
        assert_eq!(
            reparsed.get("confidence").and_then(Value::as_str),
            Some("exact")
        );

        // invoke_subagent PreToolUse -> running, PostToolUse -> completed
        let pre_sub = parse_payload(
            br#"{"conversationId":"c","hookEventName":"PreToolUse","toolCall":{"id":"sub-7","name":"invoke_subagent","args":{"Role":"verifier"}}}"#,
        )
        .unwrap();
        let sub_env =
            build_envelope(Provider::Antigravity, "PreToolUse", &pre_sub, 10, 99, None).unwrap();
        let sub_json = json::parse(&sub_env.to_json()).unwrap();
        let sub_obj = sub_json.get("subagent").unwrap();
        assert_eq!(sub_obj.get("id").and_then(Value::as_str), Some("sub-7"));
        assert_eq!(sub_obj.get("parent_id").and_then(Value::as_str), Some("c"));
        assert_eq!(
            sub_obj.get("role").and_then(Value::as_str),
            Some("verifier")
        );
        assert_eq!(
            sub_obj.get("status").and_then(Value::as_str),
            Some("running")
        );
        assert_eq!(sub_obj.get("ended_ms"), Some(&Value::Null));

        let post_sub = parse_payload(
            br#"{"conversationId":"c","hookEventName":"PostToolUse","toolCall":{"id":"sub-7","name":"invoke_subagent","args":{"Role":"verifier"}}}"#,
        )
        .unwrap();
        let post_env = build_envelope(
            Provider::Antigravity,
            "PostToolUse",
            &post_sub,
            20,
            99,
            None,
        )
        .unwrap();
        let post_sub_info = post_env.subagent.unwrap();
        assert_eq!(post_sub_info.status, "completed");
        assert_eq!(post_sub_info.ended_ms, Some(20));
    }

    #[test]
    fn opencode_provider_serializes_as_open_code_and_truncates_error_and_args() {
        let big_err = "ế".repeat(500); // 1500 bytes -> capped at 1024 bytes
        let big_arg = "a".repeat(3000);
        let raw = format!(
            r#"{{
                "conversationId": "ses-1",
                "hookEventName": "PreToolUse",
                "error": "{big_err}",
                "toolCall": {{"id": "t1", "name": "browser_click", "args": {{"v": "{big_arg}"}}}}
            }}"#
        );
        let parsed = parse_payload(raw.as_bytes()).unwrap();
        let env = build_envelope(Provider::OpenCode, "PreToolUse", &parsed, 1, 2, None).unwrap();
        assert_eq!(env.provider.as_wire_str(), "open_code");
        assert_eq!(env.tool_category, Some("browser"));
        assert!(env.error.as_deref().unwrap().len() <= MAX_ERROR_BYTES);
        assert!(env.tool_input_summary.as_deref().unwrap().len() <= MAX_TOOL_INPUT_PREVIEW_BYTES);
    }

    #[test]
    fn returns_none_for_missing_session_or_unknown_event() {
        let no_sid = parse_payload(br#"{"hookEventName":"Stop"}"#).unwrap();
        assert!(build_envelope(Provider::Antigravity, "Stop", &no_sid, 1, 2, None).is_none());

        let unknown_ev =
            parse_payload(br#"{"conversationId":"c1","hookEventName":"FutureEvent"}"#).unwrap();
        assert!(build_envelope(
            Provider::Antigravity,
            "FutureEvent",
            &unknown_ev,
            1,
            2,
            None
        )
        .is_none());
    }

    #[test]
    fn stop_metadata_fields_are_extracted() {
        let raw = br#"{
            "conversationId": "conv-stop",
            "hookEventName": "Stop",
            "terminationReason": "completed",
            "fullyIdle": true
        }"#;
        let parsed = parse_payload(raw).unwrap();
        assert_eq!(parsed.termination_reason.as_deref(), Some("completed"));
        assert_eq!(parsed.fully_idle, Some(true));
        let env = build_envelope(Provider::Antigravity, "Stop", &parsed, 42, 7, None).unwrap();
        assert_eq!(env.event, "stop");
    }

    #[test]
    fn portable_ipc_candidates_include_data_and_bin_parent() {
        let portable_exe = Path::new("/opt/NotchiWin/notchi-hook");
        let cands = resolve_ipc_candidates_with_exe(None, Some(portable_exe), |k| match k {
            "HOME" => Some("/home/tester".to_owned()),
            _ => None,
        });
        assert_eq!(cands[0], PathBuf::from("/opt/NotchiWin/data/ipc.json"));
        assert_eq!(
            cands[1],
            PathBuf::from("/opt/NotchiWin/notchi-win-data/ipc.json")
        );
        assert!(cands.contains(&PathBuf::from(
            "/home/tester/.local/state/notchi-win/ipc.json"
        )));

        let extracted_exe = Path::new("/opt/NotchiWin/notchi-win-data/bin/notchi-hook");
        let cands_bin = resolve_ipc_candidates_with_exe(None, Some(extracted_exe), |_| None);
        assert_eq!(
            cands_bin[0],
            PathBuf::from("/opt/NotchiWin/notchi-win-data/bin/data/ipc.json")
        );
        assert_eq!(
            cands_bin[1],
            PathBuf::from("/opt/NotchiWin/notchi-win-data/bin/notchi-win-data/ipc.json")
        );
        assert_eq!(
            cands_bin[2],
            PathBuf::from("/opt/NotchiWin/notchi-win-data/ipc.json")
        );

        let explicit = Path::new("/tmp/custom-ipc.json");
        let cands_exp =
            resolve_ipc_candidates_with_exe(Some(explicit), Some(portable_exe), |_| None);
        assert_eq!(cands_exp, vec![explicit.to_path_buf()]);
    }
}
