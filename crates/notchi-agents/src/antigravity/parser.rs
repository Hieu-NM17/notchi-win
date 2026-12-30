//! Antigravity camelCase protojson event parser and strict stdout response formatter.
//!
//! Matches `/opt/antigravity/builtin/skills/agy-customizations/docs/hooks.md` and ADR-003:
//! - Parses strict camelCase fields: `conversationId`, `workspacePaths`, `transcriptPath`,
//!   `artifactDirectoryPath`, `modelName`, `lastUserInput`, `hookEventName`, `cwd`,
//!   `toolCall` (`id`, `name`, `args`), `stepIdx`, `error`, `invocationNum`,
//!   `terminationReason`, `fullyIdle`, `continuationActive`.
//! - Never emits `"decision":"allow"` on `PreToolUse` (would bypass permission prompts!).
//! - Emits exact `"{}"` on `SessionStart`, `PreInvocation`, `PostInvocation`,
//!   `PreToolUse`, and `PostToolUse`, and exact `"{\"decision\":\"stop\"}"` on `Stop`.

use std::fmt;

use notchi_protocol::{
    truncate_prompt_head_tail, AgentProvider, Confidence, EventKind, HookEnvelope, SubagentInfo,
    SubagentStatus, ToolCategory, HOOK_ENVELOPE_VERSION, MAX_ERROR_BYTES,
    MAX_TOOL_INPUT_PREVIEW_BYTES, PROMPT_HEAD_CHARS, PROMPT_TAIL_CHARS,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::util::{now_unix_ms, truncate_chars, truncate_utf8_bytes, MAX_SUBAGENT_LABEL_CHARS};

/// Errors produced when parsing an Antigravity hook stdin payload.
#[derive(Debug)]
pub enum AntigravityParseError {
    /// Stdin payload exceeded the IPC body limit or was invalid JSON.
    Json(serde_json::Error),
    /// Required `conversationId` or `hookEventName` field was missing or empty.
    MissingField(&'static str),
    /// `hookEventName` did not match any supported Antigravity lifecycle event.
    UnsupportedEvent(String),
}

impl fmt::Display for AntigravityParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Json(err) => write!(f, "invalid Antigravity protojson payload: {err}"),
            Self::MissingField(field) => {
                write!(f, "missing required Antigravity hook field '{field}'")
            }
            Self::UnsupportedEvent(ev) => {
                write!(f, "unsupported Antigravity hookEventName '{ev}'")
            }
        }
    }
}

impl std::error::Error for AntigravityParseError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(err) => Some(err),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for AntigravityParseError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// Raw camelCase `toolCall` object inside Antigravity `PreToolUse` / `PostToolUse` payloads.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityToolCall {
    /// Correlation ID shared between `PreToolUse` and `PostToolUse`.
    #[serde(default)]
    pub id: Option<String>,
    /// Lowercased tool name (e.g., `run_command`, `view_file`, `ask_question`, `swarm`).
    #[serde(default)]
    pub name: Option<String>,
    /// Raw tool call argument object.
    #[serde(default)]
    pub args: Option<Value>,
}

/// Raw camelCase protojson payload delivered by Antigravity on hook `stdin`.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityHookPayload {
    /// Unique conversation/session identifier.
    #[serde(default)]
    pub conversation_id: Option<String>,
    /// Active workspace roots.
    #[serde(default)]
    pub workspace_paths: Vec<String>,
    /// Product-specific path to `transcript.jsonl`.
    #[serde(default)]
    pub transcript_path: Option<String>,
    /// Product-specific artifact directory path.
    #[serde(default)]
    pub artifact_directory_path: Option<String>,
    /// Active model name.
    #[serde(default)]
    pub model_name: Option<String>,
    /// Most recent user prompt string.
    #[serde(default)]
    pub last_user_input: Option<String>,
    /// Hook event name (`SessionStart`, `PreInvocation`, `PostInvocation`, `PreToolUse`, `PostToolUse`, `Stop`).
    #[serde(default)]
    pub hook_event_name: Option<String>,
    /// Agent working directory.
    #[serde(default)]
    pub cwd: Option<String>,
    /// Tool call payload (present on `PreToolUse` / `PostToolUse`).
    #[serde(default)]
    pub tool_call: Option<AntigravityToolCall>,
    /// Trajectory step index.
    #[serde(default)]
    pub step_idx: Option<u64>,
    /// Error summary string (present on failed `PostToolUse` or `Stop`).
    #[serde(default)]
    pub error: Option<String>,
    /// Zero-based model invocation index within the current turn.
    #[serde(default)]
    pub invocation_num: Option<u64>,
    /// Executor termination reason on `Stop`.
    #[serde(default)]
    pub termination_reason: Option<String>,
    /// Whether all background tasks are done on `Stop`.
    #[serde(default)]
    pub fully_idle: Option<bool>,
    /// Whether the agent is executing a `Stop`-hook continuation.
    #[serde(default)]
    pub continuation_active: Option<bool>,
}

/// Rich parse output containing the normalized [`HookEnvelope`] plus any
/// extra Antigravity-specific correlation signals (`swarm` fan-out, `fullyIdle` reap,
/// transcript path for tailing).
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedAntigravityEvent {
    /// Canonical envelope ready for IPC submission.
    pub envelope: HookEnvelope,
    /// Additional subagents spawned or updated (e.g., `swarm` `add` with `n > 1` or `tasks`).
    pub subagents: Vec<SubagentInfo>,
    /// True on `Stop` when `fullyIdle == Some(true)` (parent should reap leftover sync subagents).
    pub reap_subagents: bool,
    /// Raw `transcriptPath` supplied by Antigravity (must be validated by `transcript.rs` before opening!).
    pub transcript_path: Option<String>,
    /// Raw `terminationReason` supplied on `Stop`.
    pub termination_reason: Option<String>,
    /// Raw `continuationActive` supplied on `Stop`.
    pub continuation_active: Option<bool>,
    /// Raw `stepIdx` supplied on tool events.
    pub step_idx: Option<u64>,
}

/// Formats the exact protojson response required on `stdout` for `event_name`.
///
/// # Security invariant (ADR-003)
/// NEVER emits `"decision":"allow"` on `PreToolUse` — returning `"{}"` preserves
/// Antigravity's native user permission prompt behavior.
/// Returns `"{\"decision\":\"stop\"}"` on `Stop` and `"{}"` for all other events.
pub fn format_hook_response(event_name: &str) -> &'static str {
    if event_name == "Stop" {
        "{\"decision\":\"stop\"}"
    } else {
        "{}"
    }
}

/// Maps an Antigravity tool name to a canonical [`ToolCategory`].
pub fn map_antigravity_tool(tool_name: &str) -> ToolCategory {
    let lower = tool_name.trim().to_ascii_lowercase();
    match lower.as_str() {
        "view_file" | "grep_search" | "find_by_name" | "list_dir" | "view_code_item" => {
            ToolCategory::Read
        }
        "write_to_file" | "replace_file_content" | "multi_replace_file_content" => {
            ToolCategory::Write
        }
        "run_command" | "command_status" | "send_command_input" => ToolCategory::Exec,
        "ask_question" => ToolCategory::AskQuestion,
        "invoke_subagent" | "swarm" => ToolCategory::Subagent,
        "search_web" | "read_url_content" => ToolCategory::Browser,
        name if name.starts_with("browser_") => ToolCategory::Browser,
        _ => ToolCategory::Other,
    }
}

/// Parses raw Antigravity protojson bytes/text into a [`HookEnvelope`].
pub fn parse_antigravity_event(
    raw_json: &str,
    hook_pid: Option<u32>,
    daemon_started_ms: Option<u64>,
) -> Result<HookEnvelope, AntigravityParseError> {
    let parsed =
        parse_antigravity_event_detailed(raw_json, now_unix_ms(), hook_pid, daemon_started_ms)?;
    Ok(parsed.envelope)
}

/// Parses raw Antigravity protojson with an explicit timestamp `ts_ms` and returns
/// both the normalized [`HookEnvelope`] and subagent/reap metadata.
pub fn parse_antigravity_event_detailed(
    raw_json: &str,
    ts_ms: u64,
    hook_pid: Option<u32>,
    daemon_started_ms: Option<u64>,
) -> Result<ParsedAntigravityEvent, AntigravityParseError> {
    let payload: AntigravityHookPayload = serde_json::from_str(raw_json)?;
    normalize_antigravity_payload(payload, ts_ms, hook_pid, daemon_started_ms)
}

/// Normalizes a pre-deserialized [`AntigravityHookPayload`].
pub fn normalize_antigravity_payload(
    payload: AntigravityHookPayload,
    ts_ms: u64,
    hook_pid: Option<u32>,
    daemon_started_ms: Option<u64>,
) -> Result<ParsedAntigravityEvent, AntigravityParseError> {
    let session_id = payload
        .conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(AntigravityParseError::MissingField("conversationId"))?
        .to_string();

    let event_name = payload
        .hook_event_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(AntigravityParseError::MissingField("hookEventName"))?;

    let cwd = payload
        .cwd
        .filter(|s| !s.trim().is_empty())
        .or_else(|| payload.workspace_paths.first().cloned());

    let model = payload
        .model_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let mut prompt_snippet = None;
    let mut tool_name = None;
    let mut tool_category = None;
    let mut tool_call_id = None;
    let mut tool_input_summary = None;
    let mut subagents = Vec::new();
    let mut reap_subagents = false;

    let error = payload
        .error
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| truncate_utf8_bytes(s, MAX_ERROR_BYTES));

    let event = match event_name {
        "SessionStart" => EventKind::SessionStart,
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
                EventKind::PromptSubmit
            } else {
                // Omit prompt snippet on follow-up invocations to avoid duplicate emotion analysis.
                EventKind::Thinking
            }
        }
        "PostInvocation" => EventKind::Thinking,
        "PreToolUse" => {
            if let Some(tc) = payload.tool_call.as_ref() {
                let name = tc
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_ascii_lowercase);
                tool_call_id = tc
                    .id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if let Some(args) = tc.args.as_ref() {
                    tool_input_summary = preview_json_value(args);
                }
                if let Some(ref n) = name {
                    let cat = map_antigravity_tool(n);
                    tool_category = Some(cat);
                    tool_name = Some(n.clone());
                    if n == "invoke_subagent" || n == "swarm" {
                        subagents = extract_pre_tool_subagents(
                            n,
                            tool_call_id.as_deref(),
                            tc.args.as_ref(),
                            &session_id,
                            ts_ms,
                        );
                    }
                    if cat == ToolCategory::AskQuestion {
                        EventKind::QuestionAsked
                    } else {
                        EventKind::PreToolUse
                    }
                } else {
                    EventKind::PreToolUse
                }
            } else {
                EventKind::PreToolUse
            }
        }
        "PostToolUse" => {
            if let Some(tc) = payload.tool_call.as_ref() {
                let name = tc
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_ascii_lowercase);
                tool_call_id = tc
                    .id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                if let Some(ref n) = name {
                    let cat = map_antigravity_tool(n);
                    tool_category = Some(cat);
                    tool_name = Some(n.clone());
                    if n == "invoke_subagent" || n == "swarm" {
                        subagents = extract_post_tool_subagents(
                            n,
                            tool_call_id.as_deref(),
                            tc.args.as_ref(),
                            &session_id,
                            ts_ms,
                            error.is_some(),
                        );
                    }
                    if cat == ToolCategory::AskQuestion {
                        EventKind::QuestionAnswered
                    } else {
                        EventKind::PostToolUse
                    }
                } else {
                    EventKind::PostToolUse
                }
            } else {
                EventKind::PostToolUse
            }
        }
        "Stop" => {
            reap_subagents = payload.fully_idle.unwrap_or(false);
            EventKind::Stop
        }
        other => return Err(AntigravityParseError::UnsupportedEvent(other.to_string())),
    };

    let primary_subagent = subagents.first().cloned();
    // Send ancestor PID on SessionStart or whenever daemon_started_ms is supplied (rotation tracking).
    let effective_pid = if matches!(event, EventKind::SessionStart) || daemon_started_ms.is_some() {
        hook_pid
    } else {
        None
    };

    let envelope = HookEnvelope {
        v: HOOK_ENVELOPE_VERSION,
        provider: AgentProvider::Antigravity,
        session_id,
        event,
        ts_ms,
        cwd,
        model,
        prompt_snippet,
        tool_name,
        tool_category,
        tool_call_id,
        tool_input_summary,
        error,
        subagent: primary_subagent,
        hook_pid: effective_pid,
        daemon_started_ms,
        confidence: Confidence::Exact,
        usage_hint: None,
    };

    Ok(ParsedAntigravityEvent {
        envelope,
        subagents,
        reap_subagents,
        transcript_path: payload.transcript_path,
        termination_reason: payload.termination_reason,
        continuation_active: payload.continuation_active,
        step_idx: payload.step_idx,
    })
}

fn preview_json_value(value: &Value) -> Option<String> {
    serde_json::to_string(value)
        .ok()
        .map(|s| truncate_utf8_bytes(&s, MAX_TOOL_INPUT_PREVIEW_BYTES))
}

fn extract_pre_tool_subagents(
    tool_name: &str,
    tool_call_id: Option<&str>,
    args: Option<&Value>,
    parent_session_id: &str,
    ts_ms: u64,
) -> Vec<SubagentInfo> {
    let base_id = tool_call_id.unwrap_or("unknown").to_string();
    let args_obj = args.and_then(Value::as_object);

    if tool_name == "invoke_subagent" {
        let role = args_obj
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
                || "subagent".to_string(),
                |s| truncate_chars(s.trim(), MAX_SUBAGENT_LABEL_CHARS),
            );
        return vec![SubagentInfo {
            id: base_id,
            parent_id: Some(parent_session_id.to_string()),
            role,
            status: SubagentStatus::Running,
            started_ms: ts_ms,
            ended_ms: None,
        }];
    }

    // `swarm` tool: only `add` spawns new worker sprites.
    let Some(obj) = args_obj else {
        return Vec::new();
    };
    let action = obj
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if action != "add" {
        return Vec::new();
    }

    let base_name = obj
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("worker");

    let tasks_len = obj.get("tasks").and_then(Value::as_array).map(Vec::len);
    let count_n = obj
        .get("n")
        .and_then(Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .unwrap_or(1);

    let total = tasks_len.unwrap_or(count_n).clamp(1, 20);
    if total == 1 && tasks_len.is_none() {
        return vec![SubagentInfo {
            id: base_id,
            parent_id: Some(parent_session_id.to_string()),
            role: truncate_chars(base_name, MAX_SUBAGENT_LABEL_CHARS),
            status: SubagentStatus::Running,
            started_ms: ts_ms,
            ended_ms: None,
        }];
    }

    let mut out = Vec::with_capacity(total);
    for idx in 1..=total {
        let worker_name = format!("{base_name}-{idx}");
        out.push(SubagentInfo {
            id: format!("{base_id}:{idx}"),
            parent_id: Some(parent_session_id.to_string()),
            role: truncate_chars(&worker_name, MAX_SUBAGENT_LABEL_CHARS),
            status: SubagentStatus::Running,
            started_ms: ts_ms,
            ended_ms: None,
        });
    }
    out
}

fn extract_post_tool_subagents(
    tool_name: &str,
    tool_call_id: Option<&str>,
    args: Option<&Value>,
    parent_session_id: &str,
    ts_ms: u64,
    has_error: bool,
) -> Vec<SubagentInfo> {
    let base_id = tool_call_id.unwrap_or("unknown").to_string();
    let args_obj = args.and_then(Value::as_object);

    if tool_name == "invoke_subagent" {
        let role = args_obj
            .and_then(|o| {
                o.get("Role")
                    .or_else(|| o.get("Name"))
                    .or_else(|| o.get("role"))
                    .or_else(|| o.get("name"))
                    .and_then(Value::as_str)
            })
            .map_or_else(
                || "subagent".to_string(),
                |s| truncate_chars(s.trim(), MAX_SUBAGENT_LABEL_CHARS),
            );
        return vec![SubagentInfo {
            id: base_id,
            parent_id: Some(parent_session_id.to_string()),
            role,
            status: if has_error {
                SubagentStatus::Failed
            } else {
                SubagentStatus::Completed
            },
            started_ms: ts_ms,
            ended_ms: Some(ts_ms),
        }];
    }

    let Some(obj) = args_obj else {
        return Vec::new();
    };
    let action = obj
        .get("action")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match action {
        "kill" => {
            let role = obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("worker");
            vec![SubagentInfo {
                id: base_id,
                parent_id: Some(parent_session_id.to_string()),
                role: truncate_chars(role, MAX_SUBAGENT_LABEL_CHARS),
                status: if has_error {
                    SubagentStatus::Failed
                } else {
                    SubagentStatus::Killed
                },
                started_ms: ts_ms,
                ended_ms: Some(ts_ms),
            }]
        }
        "add" if has_error => {
            let role = obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("worker");
            vec![SubagentInfo {
                id: base_id,
                parent_id: Some(parent_session_id.to_string()),
                role: truncate_chars(role, MAX_SUBAGENT_LABEL_CHARS),
                status: SubagentStatus::Failed,
                started_ms: ts_ms,
                ended_ms: Some(ts_ms),
            }]
        }
        _ => Vec::new(),
    }
}
