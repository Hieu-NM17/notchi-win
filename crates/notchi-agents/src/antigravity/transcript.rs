//! Hardened incremental `transcript.jsonl` tailer for Antigravity sessions.
//!
//! Security rules (ADR-003):
//! - Accept `.jsonl` files ONLY when canonicalized strictly inside
//!   `<home>/.gemini/{antigravity,antigravity-cli,antigravity-ide,jetski}/`.
//! - Reject `..` path traversal components and any symlink/reparse component.
//! - Cap individual lines at `1 MiB` (`1_048_576` bytes).
//! - Open with shared read/write/delete flags on Windows, read complete
//!   `\n`-terminated lines only, and close the handle immediately after each poll.
//! - Track byte offsets per file and reset automatically on truncation or rotation.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::fs;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

use notchi_protocol::{truncate_prompt_head_tail, PROMPT_HEAD_CHARS, PROMPT_TAIL_CHARS};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::util::{
    has_symlink_or_reparse_component, open_readonly_shared, resolve_home_dir, sha256_hex,
    truncate_chars,
};

/// Maximum byte length allowed for a single `transcript.jsonl` line (`1 MiB`).
pub const MAX_TRANSCRIPT_LINE_BYTES: usize = 1_048_576;

/// Allowed product subdirectories directly under `<home>/.gemini/`.
pub const ALLOWED_GEMINI_PRODUCTS: &[&str] = &[
    "antigravity",
    "antigravity-cli",
    "antigravity-ide",
    "jetski",
];

/// Maximum number of recent line hashes kept per transcript for duplicate filtering.
const MAX_SEEN_HASHES: usize = 256;

/// Errors returned while validating or reading a transcript path.
#[derive(Debug)]
pub enum TranscriptError {
    /// Path contains parent-directory traversal (`..`).
    TraversalRejected(PathBuf),
    /// Path does not have a `.jsonl` extension.
    InvalidExtension(PathBuf),
    /// Path contains a symlink or Windows reparse point.
    SymlinkOrReparseRejected(PathBuf),
    /// Canonicalized path lies outside the allowed `.gemini/<product>/` roots.
    OutsideAllowedRoot(PathBuf),
    /// Home directory could not be resolved when no explicit home root was supplied.
    MissingHomeDir,
    /// Underlying filesystem error.
    Io(io::Error),
}

impl fmt::Display for TranscriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TraversalRejected(p) => {
                write!(
                    f,
                    "transcript path contains '..' traversal: {}",
                    p.display()
                )
            }
            Self::InvalidExtension(p) => {
                write!(f, "transcript path must end with .jsonl: {}", p.display())
            }
            Self::SymlinkOrReparseRejected(p) => {
                write!(
                    f,
                    "transcript path rejected due to symlink or reparse point: {}",
                    p.display()
                )
            }
            Self::OutsideAllowedRoot(p) => {
                write!(
                    f,
                    "transcript path is outside allowed .gemini product directories: {}",
                    p.display()
                )
            }
            Self::MissingHomeDir => write!(f, "could not resolve user home directory"),
            Self::Io(err) => write!(f, "transcript I/O error: {err}"),
        }
    }
}

impl std::error::Error for TranscriptError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for TranscriptError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Validates that `raw_path` is a safe, non-symlink `.jsonl` file strictly inside
/// `<home>/.gemini/{antigravity,antigravity-cli,antigravity-ide,jetski}/`.
///
/// Returns the canonicalized path when valid.
pub fn validate_transcript_path(
    raw_path: &Path,
    home_dir: &Path,
) -> Result<PathBuf, TranscriptError> {
    if raw_path
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(TranscriptError::TraversalRejected(raw_path.to_path_buf()));
    }

    let is_jsonl = raw_path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jsonl"));
    if !is_jsonl {
        return Err(TranscriptError::InvalidExtension(raw_path.to_path_buf()));
    }

    if has_symlink_or_reparse_component(raw_path) {
        return Err(TranscriptError::SymlinkOrReparseRejected(
            raw_path.to_path_buf(),
        ));
    }

    let canonical_target = fs::canonicalize(raw_path)?;
    let gemini_dir = home_dir.join(".gemini");
    if has_symlink_or_reparse_component(&gemini_dir) {
        return Err(TranscriptError::SymlinkOrReparseRejected(gemini_dir));
    }

    let mut allowed_match = false;
    for product in ALLOWED_GEMINI_PRODUCTS {
        let candidate_root = gemini_dir.join(product);
        if has_symlink_or_reparse_component(&candidate_root) {
            continue;
        }
        if let Ok(canonical_root) = fs::canonicalize(&candidate_root) {
            if canonical_target.starts_with(&canonical_root) && canonical_target != canonical_root {
                allowed_match = true;
                break;
            }
        }
    }

    if !allowed_match {
        return Err(TranscriptError::OutsideAllowedRoot(canonical_target));
    }

    Ok(canonical_target)
}

/// Extracted marker describing a subagent invocation or completion inside the transcript.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubagentMarker {
    /// Raw marker kind (`"spawn"`, `"completion"`, `"tool_call"`).
    pub kind: String,
    /// Optional subagent or tool name.
    pub name: Option<String>,
    /// Optional correlation ID (e.g., `tool_use_id` or conversation ID).
    pub id: Option<String>,
    /// Short human-readable summary.
    pub summary: Option<String>,
}

/// Incremental digest extracted from newly appended transcript lines.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptDelta {
    /// Number of newly processed complete JSON lines in this poll.
    pub new_lines: usize,
    /// Cumulative processed step/entry count observed for this transcript.
    pub total_steps: u64,
    /// Most recent model identifier observed in the transcript, if any.
    pub model_name: Option<String>,
    /// Newly discovered subagent markers.
    pub subagent_markers: Vec<SubagentMarker>,
    /// Newly observed user input summaries (head 1500 + tail 500 chars).
    pub user_inputs: Vec<String>,
    /// Most recent assistant snippet seen in this poll (truncated).
    pub latest_assistant_snippet: Option<String>,
    /// True if the transcript shrunk or rotated and the byte cursor reset to 0.
    pub reset_occurred: bool,
    /// Number of lines skipped because they exceeded `MAX_TRANSCRIPT_LINE_BYTES`.
    pub oversized_lines_skipped: usize,
    /// Number of complete lines skipped because they were not valid JSON objects.
    pub malformed_lines_skipped: usize,
}

#[derive(Debug, Default)]
struct FileCursor {
    offset: u64,
    total_steps: u64,
    model_name: Option<String>,
    seen_hashes: VecDeque<String>,
    /// Tracks whether the previous read aborted mid-oversized line and must discard until `\n`.
    discard_until_newline: bool,
    /// First-bytes prefix (up to 256 B) to detect file replacement without false
    /// positives when a small transcript grows past 256 bytes.
    header_prefix: Vec<u8>,
}

impl FileCursor {
    fn reset(&mut self) {
        self.offset = 0;
        self.total_steps = 0;
        self.seen_hashes.clear();
        self.discard_until_newline = false;
        self.header_prefix.clear();
    }

    fn record_hash(&mut self, hash: String) -> bool {
        if self.seen_hashes.iter().any(|h| h == &hash) {
            return false;
        }
        if self.seen_hashes.len() >= MAX_SEEN_HASHES {
            self.seen_hashes.pop_front();
        }
        self.seen_hashes.push_back(hash);
        true
    }
}

/// Stateful incremental reader for one or more Antigravity `transcript.jsonl` files.
///
/// Handles are never held open between calls to [`Self::poll_with_home`] / [`Self::poll`].
#[derive(Debug, Default)]
pub struct TranscriptTailer {
    cursors: HashMap<PathBuf, FileCursor>,
}

impl TranscriptTailer {
    /// Creates an empty tailer with no tracked cursors.
    pub fn new() -> Self {
        Self {
            cursors: HashMap::new(),
        }
    }

    /// Returns the current byte offset cursor for `path`, if tracked.
    pub fn byte_offset(&self, path: &Path) -> Option<u64> {
        self.cursors.get(path).map(|c| c.offset)
    }

    /// Returns the cumulative step count tracked for `path`, if tracked.
    pub fn total_steps(&self, path: &Path) -> u64 {
        self.cursors.get(path).map_or(0, |c| c.total_steps)
    }

    /// Drops the cursor state for `path`.
    pub fn remove(&mut self, path: &Path) {
        self.cursors.remove(path);
    }

    /// Polls `transcript_path` using the process environment's home directory.
    pub fn poll(&mut self, transcript_path: &Path) -> Result<TranscriptDelta, TranscriptError> {
        let home = resolve_home_dir().ok_or(TranscriptError::MissingHomeDir)?;
        self.poll_with_home(transcript_path, &home)
    }

    /// Validates `transcript_path` against `home_dir/.gemini/<product>/` and reads
    /// any newly appended complete `\n`-terminated lines.
    pub fn poll_with_home(
        &mut self,
        transcript_path: &Path,
        home_dir: &Path,
    ) -> Result<TranscriptDelta, TranscriptError> {
        let canonical = validate_transcript_path(transcript_path, home_dir)?;
        let mut file = open_readonly_shared(&canonical)?;
        let meta = file.metadata()?;
        let file_len = meta.len();

        // Peek up to 256 prefix bytes to detect silent rotation/replacement cleanly.
        let current_prefix = read_header_prefix(&mut file)?;

        let cursor = self.cursors.entry(canonical).or_default();
        let mut delta = TranscriptDelta::default();

        let rotated = !cursor.header_prefix.is_empty() && {
            let cmp_len = cursor.header_prefix.len().min(current_prefix.len());
            cursor.header_prefix[..cmp_len] != current_prefix[..cmp_len]
                || current_prefix.len() < cursor.header_prefix.len()
        };

        if file_len < cursor.offset || rotated {
            cursor.reset();
            delta.reset_occurred = true;
        }
        if current_prefix.len() > cursor.header_prefix.len() {
            cursor.header_prefix = current_prefix;
        }

        if file_len == cursor.offset {
            delta.total_steps = cursor.total_steps;
            delta.model_name = cursor.model_name.clone();
            return Ok(delta);
        }

        file.seek(SeekFrom::Start(cursor.offset))?;

        let mut remaining = file_len.saturating_sub(cursor.offset);
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];

        while remaining > 0 {
            let to_read = (remaining as usize).min(chunk.len());
            let n = file.read(&mut chunk[..to_read])?;
            if n == 0 {
                break;
            }
            remaining = remaining.saturating_sub(n as u64);

            let mut slice = &chunk[..n];
            while !slice.is_empty() {
                if cursor.discard_until_newline {
                    if let Some(pos) = slice.iter().position(|&b| b == b'\n') {
                        cursor.offset = cursor.offset.saturating_add((pos + 1) as u64);
                        cursor.discard_until_newline = false;
                        slice = &slice[pos + 1..];
                    } else {
                        cursor.offset = cursor.offset.saturating_add(slice.len() as u64);
                        break;
                    }
                    continue;
                }

                if let Some(pos) = slice.iter().position(|&b| b == b'\n') {
                    let line_bytes = pos + 1;
                    let total_consumed = buf.len().saturating_add(line_bytes);
                    if buf.len().saturating_add(pos) > MAX_TRANSCRIPT_LINE_BYTES {
                        delta.oversized_lines_skipped += 1;
                        tracing::warn!(
                            max_bytes = MAX_TRANSCRIPT_LINE_BYTES,
                            "skipping oversized Antigravity transcript line"
                        );
                    } else {
                        buf.extend_from_slice(&slice[..pos]);
                        process_complete_line(&buf, cursor, &mut delta);
                    }
                    buf.clear();
                    cursor.offset = cursor.offset.saturating_add(total_consumed as u64);
                    slice = &slice[line_bytes..];
                } else {
                    if buf.len().saturating_add(slice.len()) > MAX_TRANSCRIPT_LINE_BYTES {
                        let consumed = buf.len().saturating_add(slice.len());
                        cursor.offset = cursor.offset.saturating_add(consumed as u64);
                        cursor.discard_until_newline = true;
                        buf.clear();
                        delta.oversized_lines_skipped += 1;
                        tracing::warn!(
                            max_bytes = MAX_TRANSCRIPT_LINE_BYTES,
                            "discarding oversized Antigravity transcript line"
                        );
                    } else {
                        buf.extend_from_slice(slice);
                    }
                    break;
                }
            }
        }

        // File handle closes immediately here on drop.
        drop(file);

        delta.total_steps = cursor.total_steps;
        delta.model_name = cursor.model_name.clone();
        Ok(delta)
    }
}

fn read_header_prefix(file: &mut fs::File) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(0))?;
    let mut prefix = [0u8; 256];
    let n = file.read(&mut prefix)?;
    Ok(prefix[..n].to_vec())
}

fn process_complete_line(raw: &[u8], cursor: &mut FileCursor, delta: &mut TranscriptDelta) {
    let trimmed = trim_ascii_whitespace(raw);
    if trimmed.is_empty() {
        return;
    }
    let line_str = match std::str::from_utf8(trimmed) {
        Ok(s) => s,
        Err(_) => {
            delta.malformed_lines_skipped += 1;
            return;
        }
    };

    let value: Value = match serde_json::from_str(line_str) {
        Ok(v) => v,
        Err(_) => {
            delta.malformed_lines_skipped += 1;
            return;
        }
    };

    let Some(obj) = value.as_object() else {
        delta.malformed_lines_skipped += 1;
        return;
    };

    let line_hash = sha256_hex(trimmed);
    if !cursor.record_hash(line_hash) {
        return;
    }

    delta.new_lines += 1;
    cursor.total_steps = cursor.total_steps.saturating_add(1);

    if let Some(step_idx) = obj
        .get("stepIdx")
        .or_else(|| obj.get("step_idx"))
        .and_then(Value::as_u64)
    {
        cursor.total_steps = cursor.total_steps.max(step_idx.saturating_add(1));
    }

    if let Some(model) = obj
        .get("modelName")
        .or_else(|| obj.get("model"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        cursor.model_name = Some(model.trim().to_string());
    }

    if let Some(user_input) = obj
        .get("lastUserInput")
        .or_else(|| obj.get("userInput"))
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
    {
        delta.user_inputs.push(truncate_prompt_head_tail(
            user_input,
            PROMPT_HEAD_CHARS,
            PROMPT_TAIL_CHARS,
        ));
    }

    if let Some(role) = obj.get("role").and_then(Value::as_str) {
        if role.eq_ignore_ascii_case("user") {
            if let Some(text) = extract_text_field(obj) {
                delta.user_inputs.push(truncate_prompt_head_tail(
                    &text,
                    PROMPT_HEAD_CHARS,
                    PROMPT_TAIL_CHARS,
                ));
            }
        } else if role.eq_ignore_ascii_case("assistant") || role.eq_ignore_ascii_case("model") {
            if let Some(text) = extract_text_field(obj) {
                delta.latest_assistant_snippet = Some(truncate_chars(&text, 240));
            }
        }
    }

    extract_subagent_markers(obj, &mut delta.subagent_markers);
}

fn extract_text_field(obj: &serde_json::Map<String, Value>) -> Option<String> {
    for key in ["content", "text", "message"] {
        if let Some(s) = obj.get(key).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return Some(s.to_string());
            }
        }
    }
    None
}

fn extract_subagent_markers(
    obj: &serde_json::Map<String, Value>,
    markers: &mut Vec<SubagentMarker>,
) {
    if let Some(tc) = obj
        .get("toolCall")
        .or_else(|| obj.get("tool_call"))
        .and_then(Value::as_object)
    {
        let name = tc.get("name").and_then(Value::as_str).unwrap_or_default();
        if matches!(name, "invoke_subagent" | "swarm") {
            let id = tc.get("id").and_then(Value::as_str).map(str::to_string);
            let summary = tc
                .get("args")
                .and_then(Value::as_object)
                .and_then(|args| {
                    args.get("Role")
                        .or_else(|| args.get("name"))
                        .or_else(|| args.get("Prompt"))
                        .or_else(|| args.get("action"))
                        .and_then(Value::as_str)
                })
                .map(|s| truncate_chars(s, 120));
            markers.push(SubagentMarker {
                kind: "spawn".to_string(),
                name: Some(name.to_string()),
                id,
                summary,
            });
        }
    }

    if let Some(event_type) = obj
        .get("type")
        .or_else(|| obj.get("event"))
        .and_then(Value::as_str)
    {
        let lower = event_type.to_ascii_lowercase();
        if lower.contains("subagent") {
            let kind =
                if lower.contains("complete") || lower.contains("done") || lower.contains("stop") {
                    "completion"
                } else {
                    "subagent"
                };
            let id = obj
                .get("id")
                .or_else(|| obj.get("conversationId"))
                .or_else(|| obj.get("subagentId"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let name = obj
                .get("name")
                .or_else(|| obj.get("role"))
                .and_then(Value::as_str)
                .map(str::to_string);
            let summary = obj
                .get("summary")
                .or_else(|| obj.get("status"))
                .and_then(Value::as_str)
                .map(|s| truncate_chars(s, 120));
            markers.push(SubagentMarker {
                kind: kind.to_string(),
                name,
                id,
                summary,
            });
        }
    }
}

fn trim_ascii_whitespace(mut bytes: &[u8]) -> &[u8] {
    while let Some(&first) = bytes.first() {
        if first == b' ' || first == b'\t' || first == b'\r' || first == b'\n' {
            bytes = &bytes[1..];
        } else {
            break;
        }
    }
    while let Some(&last) = bytes.last() {
        if last == b' ' || last == b'\t' || last == b'\r' || last == b'\n' {
            bytes = &bytes[..bytes.len() - 1];
        } else {
            break;
        }
    }
    bytes
}
