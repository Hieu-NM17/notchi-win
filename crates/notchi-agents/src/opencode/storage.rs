//! OpenCode WAL-safe storage abstraction (`OpenCodeDbSource`), pure-Rust `serde_json`
//! row parsers for V1 (`session`/`message`) and V2 (`session_v2`/`session_message`),
//! database path resolution, and legacy `<data_dir>/storage/` JSON fallback scanner.
//!
//! Keeps `notchi-agents` 100% `#![forbid(unsafe_code)]` with zero bundled `rusqlite`.
//! Runtime `System32\winsqlite3.dll` (Windows) / `libsqlite3.so.0` (Linux) loaders
//! live in `notchi-win` and implement [`OpenCodeDbSource`].

use std::collections::HashSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use notchi_protocol::{AgentProvider, UsageRecord};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::util::{is_symlink_or_reparse, resolve_home_dir_from};

/// Channels that use un-suffixed `opencode.db` (per `anomalyco/opencode` `database-path.ts`).
const DEFAULT_DB_CHANNELS: &[&str] = &["latest", "dev", "beta", "next", "prod"];

/// Raw SQLite message row carrying the unparsed JSON `data` TEXT column
/// (avoids SQL `json_extract()` so Windows 10 `winsqlite3.dll` JSON1 skew never breaks us!).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawDbMessage {
    /// Primary message ID (`session_message.id` or `message.id`).
    pub id: String,
    /// Owning session ID (`session_id` column, if queried separately).
    pub session_id: Option<String>,
    /// Row type column (`"assistant"`, `"user"`, etc., for V2 `session_message`).
    pub row_type: Option<String>,
    /// Timestamp in Unix epoch milliseconds (`time_created` / `time_updated`).
    pub time_created_ms: u64,
    /// Raw JSON `data` TEXT column parsed in pure Rust via `serde_json`.
    pub data_json: String,
}

/// Errors returned by [`OpenCodeDbSource`] implementations or fallback storage scans.
#[derive(Debug)]
pub enum StorageError {
    /// System SQLite library or database file is unavailable.
    Unavailable(String),
    /// Database query failed.
    QueryFailed(String),
    /// Underlying filesystem error.
    Io(io::Error),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(msg) => write!(f, "OpenCode DB unavailable: {msg}"),
            Self::QueryFailed(msg) => write!(f, "OpenCode DB query failed: {msg}"),
            Self::Io(err) => write!(f, "OpenCode storage I/O error: {err}"),
        }
    }
}

impl std::error::Error for StorageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for StorageError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Safe abstraction over OpenCode's SQLite database (zero `rusqlite` dependency).
///
/// Implemented in `notchi-win` via runtime-loaded `System32\winsqlite3.dll` (Windows)
/// or `libsqlite3.so.0` (Linux CI tests).
pub trait OpenCodeDbSource {
    /// Returns `true` if the backing SQLite library and database file can be queried.
    fn is_available(&self) -> bool;

    /// Returns `true` if the database contains the V2 `session_v2` table.
    fn has_v2_schema(&self) -> bool {
        false
    }

    /// Returns `true` if the database contains the V1 `session` table.
    fn has_v1_schema(&self) -> bool {
        false
    }

    /// Reads raw V2 `session_message` rows with `time_updated > since_ms`.
    fn read_v2_messages(&self, since_ms: u64) -> Result<Vec<RawDbMessage>, StorageError>;

    /// Reads raw V1 `message` rows with `time_updated > since_ms`.
    fn read_v1_messages(&self, since_ms: u64) -> Result<Vec<RawDbMessage>, StorageError>;
}

/// Resolves OpenCode's SQLite database path and legacy JSON storage directory
/// following `anomalyco/opencode` `paths.rs` and `database-path.ts`.
///
/// Returns `(db_path, legacy_storage_dir)` where `db_path` is `None` when
/// `OPENCODE_DB` is set to `":memory:"` or home cannot be resolved.
pub fn resolve_opencode_storage_paths_from<F>(get_var: F) -> (Option<PathBuf>, Option<PathBuf>)
where
    F: Fn(&str) -> Option<String>,
{
    let data_dir = if let Some(xdg) = get_var("XDG_DATA_HOME").filter(|v| !v.trim().is_empty()) {
        Some(PathBuf::from(xdg).join("opencode"))
    } else {
        resolve_home_dir_from(&get_var).map(|h| h.join(".local").join("share").join("opencode"))
    };

    let Some(data_dir) = data_dir else {
        return (None, None);
    };

    let legacy_storage_dir = data_dir.join("storage");

    if let Some(explicit_db) = get_var("OPENCODE_DB").filter(|v| !v.trim().is_empty()) {
        let trimmed = explicit_db.trim();
        if trimmed == ":memory:" {
            return (None, Some(legacy_storage_dir));
        }
        let path = PathBuf::from(trimmed);
        let resolved = if path.is_absolute() {
            path
        } else {
            data_dir.join(path)
        };
        return (Some(resolved), Some(legacy_storage_dir));
    }

    let disable_channel_db = get_var("OPENCODE_DISABLE_CHANNEL_DB").is_some_and(|v| {
        let lower = v.trim().to_ascii_lowercase();
        lower == "1" || lower == "true"
    });

    let channel = get_var("OPENCODE_CHANNEL")
        .map(|v| v.trim().to_ascii_lowercase())
        .unwrap_or_default();

    let db_filename = if disable_channel_db
        || channel.is_empty()
        || DEFAULT_DB_CHANNELS.contains(&channel.as_str())
    {
        "opencode.db".to_string()
    } else {
        let sanitized: String = channel
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
            .collect();
        if sanitized.is_empty() {
            "opencode.db".to_string()
        } else {
            format!("opencode-{sanitized}.db")
        }
    };

    (Some(data_dir.join(db_filename)), Some(legacy_storage_dir))
}

/// Resolves OpenCode storage paths from the current process environment.
pub fn resolve_opencode_storage_paths() -> (Option<PathBuf>, Option<PathBuf>) {
    resolve_opencode_storage_paths_from(|key| std::env::var(key).ok())
}

/// Parses a single OpenCode V2 `session_message` raw JSON `data` row into a [`UsageRecord`].
///
/// Filters to assistant messages carrying token or cost telemetry and ignores malformed rows.
pub fn parse_v2_message_row(row: &RawDbMessage) -> Option<UsageRecord> {
    if let Some(ref rt) = row.row_type {
        if !rt.eq_ignore_ascii_case("assistant") {
            return None;
        }
    }
    parse_message_json(row, true)
}

/// Parses a single OpenCode V1 `message` raw JSON `data` row into a [`UsageRecord`].
///
/// Filters to `role == "assistant"` messages carrying token or cost telemetry.
pub fn parse_v1_message_row(row: &RawDbMessage) -> Option<UsageRecord> {
    parse_message_json(row, false)
}

fn parse_message_json(row: &RawDbMessage, allow_missing_role: bool) -> Option<UsageRecord> {
    let value: Value = serde_json::from_str(&row.data_json).ok()?;
    let obj = value.as_object()?;

    match obj.get("role").and_then(Value::as_str) {
        Some(role) if role.eq_ignore_ascii_case("assistant") => {}
        Some(_) => return None,
        None if allow_missing_role => {}
        None => return None,
    }

    let tokens_obj = obj.get("tokens").and_then(Value::as_object);
    let reported_cost_usd = obj
        .get("cost")
        .and_then(Value::as_f64)
        .filter(|c| c.is_finite() && *c >= 0.0);

    let input_tokens = tokens_obj
        .and_then(|t| t.get("input"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let output_tokens = tokens_obj
        .and_then(|t| t.get("output"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let reasoning_tokens = tokens_obj
        .and_then(|t| t.get("reasoning"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_obj = tokens_obj
        .and_then(|t| t.get("cache"))
        .and_then(Value::as_object);
    let cache_read_tokens = cache_obj
        .and_then(|c| c.get("read"))
        .and_then(Value::as_u64)
        .unwrap_or(0);
    let cache_write_tokens = cache_obj
        .and_then(|c| c.get("write"))
        .and_then(Value::as_u64)
        .unwrap_or(0);

    // Fold reasoning tokens into output_tokens only when output_tokens itself doesn't already cover them.
    let combined_output = output_tokens.saturating_add(reasoning_tokens);
    let has_tokens = tokens_obj.is_some();
    if !has_tokens && reported_cost_usd.is_none() {
        return None;
    }

    let session_id = row
        .session_id
        .clone()
        .or_else(|| {
            obj.get("sessionID")
                .or_else(|| obj.get("sessionId"))
                .or_else(|| obj.get("session_id"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| "unknown".to_string());

    let model = extract_model_identifier(obj);
    let ts_ms = obj
        .get("time")
        .and_then(Value::as_object)
        .and_then(|t| t.get("completed").or_else(|| t.get("created")))
        .and_then(Value::as_u64)
        .or_else(|| (row.time_created_ms > 0).then_some(row.time_created_ms))
        .unwrap_or(0);

    let message_id = if row.id.trim().is_empty() {
        obj.get("id").and_then(Value::as_str).map(str::to_string)
    } else {
        Some(row.id.clone())
    };

    Some(UsageRecord {
        provider: AgentProvider::OpenCode,
        session_id,
        message_id,
        model,
        ts_ms,
        input_tokens,
        output_tokens: combined_output,
        cache_read_tokens,
        cache_write_tokens,
        reported_cost_usd,
        tokens_available: has_tokens,
        tool_calls: 0,
    })
}

fn extract_model_identifier(obj: &serde_json::Map<String, Value>) -> Option<String> {
    if let Some(model_obj) = obj.get("model").and_then(Value::as_object) {
        let provider_id = model_obj
            .get("providerID")
            .or_else(|| model_obj.get("provider_id"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let model_id = model_obj
            .get("id")
            .or_else(|| model_obj.get("modelID"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty());
        return match (provider_id, model_id) {
            (Some(p), Some(m)) => Some(format!("{p}/{m}")),
            (None, Some(m)) => Some(m.to_string()),
            _ => None,
        };
    }
    if let Some(model_str) = obj.get("model").and_then(Value::as_str) {
        let trimmed = model_str.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let provider_id = obj
        .get("providerID")
        .or_else(|| obj.get("provider_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let model_id = obj
        .get("modelID")
        .or_else(|| obj.get("model_id"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (provider_id, model_id) {
        (Some(p), Some(m)) => Some(format!("{p}/{m}")),
        (None, Some(m)) => Some(m.to_string()),
        _ => None,
    }
}

/// Loads deduplicated [`UsageRecord`] entries from `db_source` (prefers V2, falls back to V1),
/// parsing raw JSON `data` TEXT rows in pure Rust.
pub fn collect_usage_from_db(
    db_source: &dyn OpenCodeDbSource,
    since_ms: u64,
) -> Result<Vec<UsageRecord>, StorageError> {
    if !db_source.is_available() {
        return Err(StorageError::Unavailable(
            "database source reports unavailable".to_string(),
        ));
    }

    let mut records = Vec::new();
    let mut seen_ids = HashSet::new();

    let v2_rows = db_source.read_v2_messages(since_ms);
    let use_v1 = match v2_rows {
        Ok(rows) if !rows.is_empty() || db_source.has_v2_schema() => {
            for row in rows {
                if let Some(rec) = parse_v2_message_row(&row) {
                    push_deduped(&mut records, &mut seen_ids, rec);
                }
            }
            false
        }
        Ok(_) => true,
        Err(_) => true,
    };

    if use_v1 {
        let v1_rows = db_source.read_v1_messages(since_ms)?;
        for row in v1_rows {
            if let Some(rec) = parse_v1_message_row(&row) {
                push_deduped(&mut records, &mut seen_ids, rec);
            }
        }
    }

    Ok(records)
}

fn push_deduped(out: &mut Vec<UsageRecord>, seen: &mut HashSet<String>, rec: UsageRecord) {
    if let Some(ref id) = rec.message_id {
        if !seen.insert(id.clone()) {
            return;
        }
    }
    out.push(rec);
}

/// Fallback JSON scanner for legacy pre-SQLite `<data_dir>/storage/` directories.
///
/// Recursively visits `.json` files under `storage_dir` (preferring `storage/message/`
/// when present), skipping symlinks/reparse points and malformed files, and deduplicates
/// records by `message_id`.
pub fn scan_legacy_storage_dir(storage_dir: &Path) -> Result<Vec<UsageRecord>, StorageError> {
    if !storage_dir.exists() {
        return Ok(Vec::new());
    }
    let meta = fs::symlink_metadata(storage_dir)?;
    if is_symlink_or_reparse(&meta) || !meta.is_dir() {
        return Ok(Vec::new());
    }

    let message_root = storage_dir.join("message");
    let scan_root = if message_root.is_dir() {
        message_root
    } else {
        storage_dir.to_path_buf()
    };

    let mut records = Vec::new();
    let mut seen_ids = HashSet::new();
    let mut stack = vec![scan_root];
    const MAX_JSON_FILE_BYTES: u64 = 4 * 1024 * 1024;
    const MAX_DIRS_VISITED: usize = 4_096;
    let mut dirs_visited = 0usize;

    while let Some(dir) = stack.pop() {
        if dirs_visited >= MAX_DIRS_VISITED {
            break;
        }
        dirs_visited += 1;

        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(entry_meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if is_symlink_or_reparse(&entry_meta) {
                continue;
            }
            if entry_meta.is_dir() {
                stack.push(path);
                continue;
            }
            if !entry_meta.is_file() || entry_meta.len() > MAX_JSON_FILE_BYTES {
                continue;
            }
            let is_json = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("json"));
            if !is_json {
                continue;
            }
            let Ok(data_json) = fs::read_to_string(&path) else {
                continue;
            };
            let fallback_id = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default()
                .to_string();
            let mtime_ms = entry_meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .and_then(|d| u64::try_from(d.as_millis()).ok())
                .unwrap_or(0);
            let row = RawDbMessage {
                id: fallback_id,
                session_id: None,
                row_type: None,
                time_created_ms: mtime_ms,
                data_json,
            };
            if let Some(rec) = parse_v1_message_row(&row) {
                push_deduped(&mut records, &mut seen_ids, rec);
            }
        }
    }

    Ok(records)
}
