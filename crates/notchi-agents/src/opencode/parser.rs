//! OpenCode V1 and V2 event normalizer producing canonical [`HookEnvelope`] values
//! and stale-permission clearing rules (ADR-004).

use notchi_protocol::{
    truncate_prompt_head_tail, AgentProvider, Confidence, EventKind, HookEnvelope, SubagentInfo,
    SubagentStatus, ToolCategory, UsageHint, HOOK_ENVELOPE_VERSION, MAX_ERROR_BYTES,
    MAX_TOOL_INPUT_PREVIEW_BYTES, PROMPT_HEAD_CHARS, PROMPT_TAIL_CHARS,
};
use serde_json::Value;

use crate::util::{truncate_chars, truncate_utf8_bytes, MAX_SUBAGENT_LABEL_CHARS};

/// Returns `true` if `event_type` is a high-frequency streaming delta that should be ignored.
pub fn is_streaming_delta_event(event_type: &str) -> bool {
    event_type.ends_with(".delta")
}

/// Returns `true` when an incoming OpenCode event should clear any stale
/// `WaitingPermission` badge (because IPC dispatch is fire-and-forget and a
/// `permission.replied` packet could have been dropped).
pub fn should_clear_stale_permissions(event: EventKind) -> bool {
    matches!(
        event,
        EventKind::PermissionReplied
            | EventKind::PostToolUse
            | EventKind::SessionIdle
            | EventKind::Stop
            | EventKind::PromptSubmit
            | EventKind::SessionEnd
    )
}

/// Maps an OpenCode tool name to a canonical [`ToolCategory`].
pub fn map_opencode_tool(tool_name: &str) -> ToolCategory {
    let lower = tool_name.trim().to_ascii_lowercase();
    match lower.as_str() {
        "read" | "glob" | "grep" | "list" | "ls" | "view_file" | "find_by_name" => {
            ToolCategory::Read
        }
        "write" | "edit" | "multiedit" | "patch" | "apply_patch" => ToolCategory::Write,
        "bash" | "shell" | "exec" | "run_command" => ToolCategory::Exec,
        "webfetch" | "websearch" | "browser" | "search_web" => ToolCategory::Browser,
        "task" | "subagent" | "agent" => ToolCategory::Subagent,
        "question" | "ask_question" => ToolCategory::AskQuestion,
        _ => ToolCategory::Other,
    }
}

/// Normalizes a raw OpenCode V1 or V2 event JSON object into a canonical [`HookEnvelope`].
///
/// Returns `Ok(None)` for intentionally ignored events (such as `*.delta` streaming chunks
/// or unrecognized event types).
pub fn normalize_opencode_event(
    raw: &Value,
    ts_ms: u64,
    default_cwd: Option<&str>,
    is_shared_v2_daemon: bool,
    hook_pid: Option<u32>,
) -> Option<HookEnvelope> {
    let obj = raw.as_object()?;
    let event_type = obj.get("type").and_then(Value::as_str)?;
    if is_streaming_delta_event(event_type) {
        return None;
    }

    let props = obj
        .get("properties")
        .or_else(|| obj.get("data"))
        .and_then(Value::as_object)
        .unwrap_or(obj);

    let session_id = extract_session_id(props)?;
    let cwd = props
        .get("directory")
        .or_else(|| props.get("cwd"))
        .or_else(|| {
            props
                .get("info")
                .and_then(Value::as_object)
                .and_then(|i| i.get("directory"))
        })
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| default_cwd.map(str::to_string));

    let model = props
        .get("model")
        .and_then(Value::as_object)
        .and_then(|m| m.get("id"))
        .or_else(|| props.get("modelID"))
        .or_else(|| {
            props
                .get("info")
                .and_then(Value::as_object)
                .and_then(|i| i.get("model"))
                .and_then(Value::as_object)
                .and_then(|m| m.get("id"))
        })
        .or_else(|| {
            props
                .get("info")
                .and_then(Value::as_object)
                .and_then(|i| i.get("modelID"))
        })
        .and_then(Value::as_str)
        .map(str::to_string);

    let mut prompt_snippet = None;
    let mut tool_name = None;
    let mut tool_category = None;
    let mut tool_call_id = None;
    let mut tool_input_summary = None;
    let mut error = None;
    let mut subagent = None;
    let mut usage_hint = None;

    let event = match event_type {
        "session.created" => {
            let parent_id = props
                .get("info")
                .and_then(Value::as_object)
                .and_then(|i| i.get("parentID"))
                .or_else(|| props.get("parentID"))
                .and_then(Value::as_str);
            if let Some(pid) = parent_id {
                let role = props
                    .get("info")
                    .and_then(Value::as_object)
                    .and_then(|i| i.get("agent").or_else(|| i.get("title")))
                    .and_then(Value::as_str)
                    .unwrap_or("subagent");
                subagent = Some(SubagentInfo {
                    id: session_id.clone(),
                    parent_id: Some(pid.to_string()),
                    role: truncate_chars(role, MAX_SUBAGENT_LABEL_CHARS),
                    status: SubagentStatus::Running,
                    started_ms: ts_ms,
                    ended_ms: None,
                });
            }
            EventKind::SessionStart
        }
        "session.status" => {
            let status_type = props
                .get("status")
                .and_then(Value::as_object)
                .and_then(|s| s.get("type"))
                .or_else(|| props.get("status"))
                .and_then(Value::as_str)?;
            match status_type {
                "busy" => EventKind::Thinking,
                "retry" => {
                    error = props
                        .get("status")
                        .and_then(Value::as_object)
                        .and_then(|s| s.get("message"))
                        .or_else(|| props.get("message"))
                        .and_then(Value::as_str)
                        .map(|s| truncate_utf8_bytes(s, MAX_ERROR_BYTES));
                    EventKind::Thinking
                }
                "idle" => EventKind::SessionIdle,
                _ => return None,
            }
        }
        "session.execution.started" | "session.retry.scheduled" => {
            if event_type == "session.retry.scheduled" {
                error = props
                    .get("message")
                    .and_then(Value::as_str)
                    .map(|s| truncate_utf8_bytes(s, MAX_ERROR_BYTES));
            }
            EventKind::Thinking
        }
        "session.idle" | "session.execution.succeeded" => EventKind::SessionIdle,
        "session.execution.interrupted" => EventKind::Stop,
        "session.compacted" | "experimental.session.compacting" | "session.compaction.started" => {
            EventKind::Compacting
        }
        "session.compaction.ended" => {
            usage_hint = extract_usage_hint(props);
            EventKind::Thinking
        }
        "session.error" | "session.execution.failed" | "session.compaction.failed" => {
            error = extract_error(props);
            EventKind::Error
        }
        "session.deleted" => EventKind::SessionEnd,
        "tool.execute.before" | "session.tool.called" => {
            tool_name = props
                .get("tool")
                .or_else(|| props.get("name"))
                .and_then(Value::as_str)
                .map(str::to_string);
            tool_category = tool_name.as_deref().map(map_opencode_tool);
            tool_call_id = props
                .get("callID")
                .or_else(|| props.get("call_id"))
                .or_else(|| props.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            tool_input_summary = props
                .get("args")
                .or_else(|| props.get("input"))
                .and_then(|v| serde_json::to_string(v).ok())
                .map(|s| truncate_utf8_bytes(&s, MAX_TOOL_INPUT_PREVIEW_BYTES));
            EventKind::PreToolUse
        }
        "tool.execute.after" | "session.tool.success" | "session.tool.failed" => {
            tool_name = props
                .get("tool")
                .or_else(|| props.get("name"))
                .and_then(Value::as_str)
                .map(str::to_string);
            tool_category = tool_name.as_deref().map(map_opencode_tool);
            tool_call_id = props
                .get("callID")
                .or_else(|| props.get("call_id"))
                .or_else(|| props.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            error = extract_error(props);
            EventKind::PostToolUse
        }
        "permission.asked" | "permission.updated" => {
            tool_name = props
                .get("action")
                .or_else(|| props.get("permission"))
                .and_then(Value::as_str)
                .map(str::to_string);
            tool_call_id = props
                .get("id")
                .or_else(|| props.get("requestID"))
                .and_then(Value::as_str)
                .map(str::to_string);
            tool_input_summary = props
                .get("message")
                .or_else(|| props.get("resources"))
                .or_else(|| props.get("patterns"))
                .and_then(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    other => serde_json::to_string(other).ok(),
                })
                .map(|s| truncate_utf8_bytes(&s, MAX_TOOL_INPUT_PREVIEW_BYTES));
            EventKind::PermissionAsked
        }
        "permission.replied" => {
            tool_call_id = props
                .get("requestID")
                .or_else(|| props.get("id"))
                .and_then(Value::as_str)
                .map(str::to_string);
            EventKind::PermissionReplied
        }
        "session.step.started" => {
            let text = props
                .get("text")
                .or_else(|| {
                    props
                        .get("info")
                        .and_then(Value::as_object)
                        .and_then(|i| i.get("text"))
                })
                .and_then(Value::as_str);
            prompt_snippet =
                text.map(|t| truncate_prompt_head_tail(t, PROMPT_HEAD_CHARS, PROMPT_TAIL_CHARS));
            EventKind::PromptSubmit
        }
        "message.updated" => {
            let info = props
                .get("info")
                .and_then(Value::as_object)
                .unwrap_or(props);
            if info.get("role").and_then(Value::as_str) == Some("user") {
                let text = info
                    .get("text")
                    .or_else(|| props.get("text"))
                    .and_then(Value::as_str);
                prompt_snippet = text
                    .map(|t| truncate_prompt_head_tail(t, PROMPT_HEAD_CHARS, PROMPT_TAIL_CHARS));
                EventKind::PromptSubmit
            } else {
                usage_hint = Some(extract_usage_hint(props)?);
                EventKind::Heartbeat
            }
        }
        "message.part.updated" | "session.usage.updated" | "session.step.ended" => {
            usage_hint = Some(extract_usage_hint(props)?);
            EventKind::Heartbeat
        }
        _ => return None,
    };

    Some(HookEnvelope {
        v: HOOK_ENVELOPE_VERSION,
        provider: AgentProvider::OpenCode,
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
        subagent,
        hook_pid: if is_shared_v2_daemon { None } else { hook_pid },
        daemon_started_ms: None,
        confidence: Confidence::Exact,
        usage_hint,
    })
}

fn extract_session_id(props: &serde_json::Map<String, Value>) -> Option<String> {
    let direct = props
        .get("sessionID")
        .or_else(|| props.get("sessionId"))
        .or_else(|| {
            props
                .get("info")
                .and_then(Value::as_object)
                .and_then(|i| i.get("sessionID").or_else(|| i.get("id")))
        })
        .or_else(|| {
            props
                .get("part")
                .and_then(Value::as_object)
                .and_then(|p| p.get("sessionID"))
        })
        .or_else(|| {
            props
                .get("session")
                .and_then(Value::as_object)
                .and_then(|s| s.get("id"))
        })
        .and_then(Value::as_str)?;
    let trimmed = direct.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn extract_error(props: &serde_json::Map<String, Value>) -> Option<String> {
    let val = props.get("error").or_else(|| props.get("message"))?;
    let raw = match val {
        Value::String(s) => s.clone(),
        Value::Object(o) => o
            .get("message")
            .and_then(Value::as_str)
            .map(str::to_string)
            .or_else(|| serde_json::to_string(val).ok())?,
        _ => serde_json::to_string(val).ok()?,
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(truncate_utf8_bytes(trimmed, MAX_ERROR_BYTES))
    }
}

fn extract_usage_hint(props: &serde_json::Map<String, Value>) -> Option<UsageHint> {
    let info = props.get("info").and_then(Value::as_object);
    let part = props.get("part").and_then(Value::as_object);

    let tokens = props
        .get("tokens")
        .or_else(|| info.and_then(|i| i.get("tokens")))
        .or_else(|| part.and_then(|p| p.get("tokens")))
        .and_then(Value::as_object);

    let cost_usd = props
        .get("cost")
        .or_else(|| info.and_then(|i| i.get("cost")))
        .or_else(|| part.and_then(|p| p.get("cost")))
        .and_then(Value::as_f64)
        .filter(|c| c.is_finite() && *c >= 0.0);

    if tokens.is_none() && cost_usd.is_none() {
        return None;
    }

    let cache = tokens
        .and_then(|t| t.get("cache"))
        .and_then(Value::as_object);

    Some(UsageHint {
        input_tokens: tokens
            .and_then(|t| t.get("input"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        output_tokens: tokens
            .and_then(|t| t.get("output"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_read_tokens: cache
            .and_then(|c| c.get("read"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cache_write_tokens: cache
            .and_then(|c| c.get("write"))
            .and_then(Value::as_u64)
            .unwrap_or(0),
        cost_usd,
    })
}
