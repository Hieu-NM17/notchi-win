//! Antigravity `hooks.json` surgical merger, path validator, staging helper, and health checker.
//!
//! Strictly follows ADR-003 and `/opt/antigravity/builtin/skills/agy-customizations/docs/hooks.md`:
//! - Primary target: `%USERPROFILE%\.gemini\config\hooks.json` (`USERPROFILE` before `HOME`).
//! - Optional opt-in target: `<workspace>\.agents\hooks.json`.
//! - Read-only stale-shadow check: `%USERPROFILE%\.gemini\antigravity-cli\hooks.json`.
//! - Owns strictly the top-level `"notchi-win"` key; preserves all other user hooks.
//! - Flat arrays for `SessionStart`, `PreInvocation`, `PostInvocation`, `Stop`.
//! - Grouped `[{"matcher": "*", "hooks": [...]}]` for `PreToolUse`, `PostToolUse`.
//! - Rejects `cmd /c` metacharacters `{%, &, <, >, |, ^, !, (, ), ", ;, \r, \n, \0}` —
//!   never uses `%%` escaping and never relies on NTFS 8.3 short names.
//! - Uses `if exist "<safe>" ("<safe>" antigravity ...) else (echo ...)` on Windows
//!   to avoid `cmd /c` outer-quote stripping and `orca#48254` deleted-exe IDE hangs.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::util::{
    backup_once, resolve_home_dir_from, resolve_notchi_data_dir_from, sha256_file_hex, write_atomic,
};

/// Top-level JSON key owned exclusively by `notchi-win` in Antigravity `hooks.json`.
pub const NOTCHI_HOOK_KEY: &str = "notchi-win";

/// Default per-hook execution timeout in seconds (down from Antigravity's 30 s default).
pub const HOOK_TIMEOUT_SECONDS: u64 = 5;

/// Strict forbidden character set for Antigravity hook executable paths on Windows `cmd /c`.
///
/// Explicitly includes `%` (no `%%` batch escaping in `cmd /c` one-liners!) and
/// parentheses `(` / `)` (breaks `if exist ... (...) else (...)` and `Program Files (x86)`).
pub const FORBIDDEN_HOOK_PATH_CHARS: &[char] = &[
    '%', '&', '<', '>', '|', '^', '!', '(', ')', '"', ';', '\r', '\n', '\0',
];

/// Target shell syntax used when generating hook `command` strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HookPlatform {
    /// Windows `cmd /c` command guarded with `if exist "<path>" (...) else (...)`.
    Windows,
    /// POSIX `sh -c` command guarded with `if [ -x '<path>' ]; then ...; else ...; fi`.
    Unix,
}

impl HookPlatform {
    /// Returns the platform matching the current compilation target.
    pub const fn current() -> Self {
        #[cfg(windows)]
        {
            Self::Windows
        }
        #[cfg(not(windows))]
        {
            Self::Unix
        }
    }
}

/// Errors produced by Antigravity hook validation, staging, installation, or removal.
#[derive(Debug)]
pub enum AntigravityInstallError {
    /// Home directory could not be resolved from environment variables.
    MissingHomeDir,
    /// Hook executable path is empty or contains a forbidden `cmd /c` metacharacter.
    ForbiddenPathChar { path: PathBuf, ch: char },
    /// Hook executable path is empty.
    EmptyExePath,
    /// Existing `hooks.json` failed to parse or is not a top-level JSON object.
    UnparseableHooksJson { path: PathBuf, reason: String },
    /// Failed to stage hook binary to a clean directory, or staged path also failed validation.
    UnsafeStagedPath {
        source: PathBuf,
        staged: PathBuf,
        ch: char,
    },
    /// Underlying filesystem error.
    Io(io::Error),
    /// JSON serialization error.
    Json(serde_json::Error),
}

impl fmt::Display for AntigravityInstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingHomeDir => write!(f, "could not resolve USERPROFILE or HOME directory"),
            Self::EmptyExePath => write!(f, "hook executable path must not be empty"),
            Self::ForbiddenPathChar { path, ch } => write!(
                f,
                "hook executable path '{}' contains forbidden character {:?}",
                path.display(),
                ch
            ),
            Self::UnparseableHooksJson { path, reason } => write!(
                f,
                "refusing to overwrite unparseable hooks.json at '{}': {reason}",
                path.display()
            ),
            Self::UnsafeStagedPath { source, staged, ch } => write!(
                f,
                "hook executable '{}' contains forbidden chars and staged fallback '{}' also contains {:?}",
                source.display(),
                staged.display(),
                ch
            ),
            Self::Io(err) => write!(f, "antigravity hook installer I/O error: {err}"),
            Self::Json(err) => write!(f, "antigravity hook JSON error: {err}"),
        }
    }
}

impl std::error::Error for AntigravityInstallError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Json(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for AntigravityInstallError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for AntigravityInstallError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// Outcome of an install or uninstall operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    /// File was created or updated atomically.
    Updated {
        hooks_path: PathBuf,
        command_exe: PathBuf,
        staged: bool,
        backup_path: Option<PathBuf>,
    },
    /// Existing file already matched desired configuration; write skipped.
    NoChange { hooks_path: PathBuf },
}

/// Metadata persisted in `installed_hooks.json` for upgrade sync and clean uninstall.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledHookMetadata {
    /// Schema version (`1`).
    pub v: u8,
    /// Path to `hooks.json` that was updated.
    pub hooks_path: PathBuf,
    /// Final hook executable path embedded into `hooks.json` (may equal `source_exe` or staged copy).
    pub installed_exe: PathBuf,
    /// Original source executable path from which `installed_exe` was copied (if staged).
    pub source_exe: PathBuf,
    /// True if `installed_exe` is a staged copy managed by `notchi-win` and safe to delete on uninstall.
    pub staged: bool,
    /// Lowercase hex SHA-256 hash of `installed_exe` at install time.
    pub sha256: String,
    /// Shell platform format written into `hooks.json`.
    pub platform: HookPlatform,
}

/// Detailed health status for Antigravity hook integration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AntigravityHealth {
    /// Hooks are installed, valid, binary hash matches, and no CLI shadow entry exists.
    Healthy {
        hooks_path: PathBuf,
        installed_exe: PathBuf,
        sha256: String,
        enabled: bool,
    },
    /// `hooks.json` does not exist or does not contain a `"notchi-win"` entry.
    Missing { hooks_path: PathBuf },
    /// Recorded binary SHA-256 no longer matches the file on disk (or file is missing).
    StaleBinaryHash {
        hooks_path: PathBuf,
        installed_exe: PathBuf,
        expected_sha256: String,
        actual_sha256: Option<String>,
    },
    /// `hooks.json` exists but is malformed or not a JSON object.
    CorruptJson { hooks_path: PathBuf, reason: String },
    /// Active config is present, but a stale `"notchi-win"` key exists in `antigravity-cli/hooks.json`.
    CliShadowWarning {
        hooks_path: PathBuf,
        cli_hooks_path: PathBuf,
    },
}

/// Resolved Antigravity hook file locations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AntigravityPaths {
    /// Global target: `<home>/.gemini/config/hooks.json` (or `NOTCHI_ANTIGRAVITY_HOOKS_PATH`).
    pub global_hooks_path: PathBuf,
    /// Diagnostic-only legacy CLI path: `<home>/.gemini/antigravity-cli/hooks.json`.
    pub cli_hooks_path: PathBuf,
    /// Metadata file: `<notchi_data_dir>/installed_hooks.json`.
    pub metadata_path: PathBuf,
    /// Staging dir for clean-path binary copies: `<notchi_data_dir>/bin`.
    pub staging_bin_dir: PathBuf,
}

/// Resolves Antigravity hook paths from an arbitrary env lookup closure (for deterministic tests).
pub fn resolve_antigravity_paths_from<F>(
    get_var: F,
) -> Result<AntigravityPaths, AntigravityInstallError>
where
    F: Fn(&str) -> Option<String>,
{
    let home = resolve_home_dir_from(&get_var).ok_or(AntigravityInstallError::MissingHomeDir)?;
    let override_path = get_var("NOTCHI_ANTIGRAVITY_HOOKS_PATH").filter(|v| !v.trim().is_empty());
    let global_hooks_path = override_path.map_or_else(
        || home.join(".gemini").join("config").join("hooks.json"),
        PathBuf::from,
    );
    let cli_hooks_path = home
        .join(".gemini")
        .join("antigravity-cli")
        .join("hooks.json");
    let data_dir = resolve_notchi_data_dir_from(&get_var)
        .unwrap_or_else(|| home.join(".local").join("state").join("notchi-win"));

    Ok(AntigravityPaths {
        global_hooks_path,
        cli_hooks_path,
        metadata_path: data_dir.join("installed_hooks.json"),
        staging_bin_dir: data_dir.join("bin"),
    })
}

/// Resolves Antigravity hook paths from the current process environment.
pub fn resolve_antigravity_paths() -> Result<AntigravityPaths, AntigravityInstallError> {
    resolve_antigravity_paths_from(|key| std::env::var(key).ok())
}

/// Returns the optional workspace-local `.agents/hooks.json` path.
pub fn workspace_hooks_path(workspace_root: &Path) -> PathBuf {
    workspace_root.join(".agents").join("hooks.json")
}

/// Validates that `exe_path` is non-empty and contains none of [`FORBIDDEN_HOOK_PATH_CHARS`].
pub fn validate_hook_exe_path(exe_path: &Path) -> Result<&str, AntigravityInstallError> {
    let s = exe_path.to_str().unwrap_or_default();
    if s.is_empty() {
        return Err(AntigravityInstallError::EmptyExePath);
    }
    if let Some(ch) = s.chars().find(|c| FORBIDDEN_HOOK_PATH_CHARS.contains(c)) {
        return Err(AntigravityInstallError::ForbiddenPathChar {
            path: exe_path.to_path_buf(),
            ch,
        });
    }
    Ok(s)
}

/// Formats a safe, fail-open shell command string for the given Antigravity event name.
///
/// Always validates `exe_path` strictly against [`FORBIDDEN_HOOK_PATH_CHARS`] first.
/// On Windows, produces:
/// - Non-`Stop`: `if exist "<path>" ("<path>" antigravity) else (echo {})`
/// - `Stop`: `if exist "<path>" ("<path>" antigravity --stop) else (echo {"decision":"stop"})`
pub fn format_hook_command(
    exe_path: &Path,
    event_name: &str,
    platform: HookPlatform,
) -> Result<String, AntigravityInstallError> {
    let safe_path = validate_hook_exe_path(exe_path)?;
    let is_stop = event_name == "Stop";

    Ok(match platform {
        HookPlatform::Windows => {
            if is_stop {
                format!(
                    "if exist \"{safe_path}\" (\"{safe_path}\" antigravity --stop) else (echo {{\"decision\":\"stop\"}})"
                )
            } else {
                format!("if exist \"{safe_path}\" (\"{safe_path}\" antigravity) else (echo {{}})")
            }
        }
        HookPlatform::Unix => {
            let escaped = safe_path.replace('\'', "'\\''");
            if is_stop {
                format!(
                    "if [ -x '{escaped}' ]; then '{escaped}' antigravity --stop; else printf '{{\"decision\":\"stop\"}}'; fi"
                )
            } else {
                format!(
                    "if [ -x '{escaped}' ]; then '{escaped}' antigravity; else printf '{{}}'; fi"
                )
            }
        }
    })
}

/// Builds the complete `"notchi-win"` JSON object with flat arrays for
/// `SessionStart`, `PreInvocation`, `PostInvocation`, `Stop` and grouped
/// `[{"matcher": "*", "hooks": [...]}]` entries for `PreToolUse`, `PostToolUse`.
pub fn build_notchi_hook_entry(
    exe_path: &Path,
    platform: HookPlatform,
    enabled: bool,
) -> Result<Value, AntigravityInstallError> {
    let default_cmd = format_hook_command(exe_path, "PreToolUse", platform)?;
    let stop_cmd = format_hook_command(exe_path, "Stop", platform)?;

    let handler = |cmd: &str| -> Value {
        let mut h = Map::new();
        h.insert("type".to_string(), Value::String("command".to_string()));
        h.insert("command".to_string(), Value::String(cmd.to_string()));
        h.insert("timeout".to_string(), Value::from(HOOK_TIMEOUT_SECONDS));
        Value::Object(h)
    };

    let grouped = |cmd: &str| -> Value {
        let mut g = Map::new();
        g.insert("matcher".to_string(), Value::String("*".to_string()));
        g.insert("hooks".to_string(), Value::Array(vec![handler(cmd)]));
        Value::Array(vec![Value::Object(g)])
    };

    let mut entry = Map::new();
    entry.insert("enabled".to_string(), Value::Bool(enabled));
    entry.insert(
        "SessionStart".to_string(),
        Value::Array(vec![handler(&default_cmd)]),
    );
    entry.insert(
        "PreInvocation".to_string(),
        Value::Array(vec![handler(&default_cmd)]),
    );
    entry.insert(
        "PostInvocation".to_string(),
        Value::Array(vec![handler(&default_cmd)]),
    );
    entry.insert("PreToolUse".to_string(), grouped(&default_cmd));
    entry.insert("PostToolUse".to_string(), grouped(&default_cmd));
    entry.insert("Stop".to_string(), Value::Array(vec![handler(&stop_cmd)]));

    Ok(Value::Object(entry))
}

/// Ensures `source_exe` is safe to embed into `hooks.json`, staging a copy into
/// `staging_bin_dir` if `source_exe` contains a forbidden character (such as `(` or `)`
/// in `C:\Program Files (x86)\...`).
///
/// Re-validates the staged path against [`FORBIDDEN_HOOK_PATH_CHARS`] and refuses to
/// continue if the staged path is also unsafe.
pub fn ensure_safe_hook_exe(
    source_exe: &Path,
    staging_bin_dir: &Path,
) -> Result<(PathBuf, bool, Option<String>), AntigravityInstallError> {
    let source_hash = if source_exe.is_file() {
        Some(sha256_file_hex(source_exe)?)
    } else {
        None
    };

    match validate_hook_exe_path(source_exe) {
        Ok(_) => Ok((source_exe.to_path_buf(), false, source_hash)),
        Err(AntigravityInstallError::ForbiddenPathChar { .. }) => {
            let file_name = source_exe
                .file_name()
                .unwrap_or_else(|| std::ffi::OsStr::new("notchi-hook.exe"));
            let staged_path = staging_bin_dir.join(file_name);
            if let Err(AntigravityInstallError::ForbiddenPathChar { ch, .. }) =
                validate_hook_exe_path(&staged_path)
            {
                return Err(AntigravityInstallError::UnsafeStagedPath {
                    source: source_exe.to_path_buf(),
                    staged: staged_path,
                    ch,
                });
            }
            if source_exe.is_file() {
                fs::create_dir_all(staging_bin_dir)?;
                let bytes = fs::read(source_exe)?;
                write_atomic(&staged_path, &bytes, false)?;
                let staged_hash = sha256_file_hex(&staged_path)?;
                Ok((staged_path, true, Some(staged_hash)))
            } else {
                Ok((staged_path, true, None))
            }
        }
        Err(err) => Err(err),
    }
}

/// Parses an existing `hooks.json` file (treating missing or whitespace-only files as `{}`).
///
/// Never succeeds on malformed JSON or non-object JSON roots.
fn read_hooks_object(path: &Path) -> Result<(Map<String, Value>, bool), AntigravityInstallError> {
    if !path.exists() {
        return Ok((Map::new(), false));
    }
    let raw = fs::read_to_string(path)?;
    if raw.trim().is_empty() {
        return Ok((Map::new(), true));
    }
    let value: Value = serde_json::from_str(&raw).map_err(|err| {
        AntigravityInstallError::UnparseableHooksJson {
            path: path.to_path_buf(),
            reason: err.to_string(),
        }
    })?;
    match value {
        Value::Object(map) => Ok((map, true)),
        _ => Err(AntigravityInstallError::UnparseableHooksJson {
            path: path.to_path_buf(),
            reason: "root JSON value must be an object".to_string(),
        }),
    }
}

/// Surgically installs or updates ONLY the top-level `"notchi-win"` key inside `hooks_path`,
/// preserving all other user hooks untouched.
///
/// If `preserve_disabled` is true and an existing `"notchi-win"` entry explicitly had
/// `"enabled": false`, that flag is kept (useful during automatic repair).
pub fn install_antigravity_hooks(
    hooks_path: &Path,
    exe_path: &Path,
    metadata_path: &Path,
    staging_bin_dir: &Path,
    platform: HookPlatform,
    preserve_disabled: bool,
) -> Result<InstallOutcome, AntigravityInstallError> {
    let (command_exe, staged, maybe_hash) = ensure_safe_hook_exe(exe_path, staging_bin_dir)?;
    let (mut root, existed) = read_hooks_object(hooks_path)?;

    let enabled = if preserve_disabled {
        root.get(NOTCHI_HOOK_KEY)
            .and_then(Value::as_object)
            .and_then(|o| o.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    } else {
        true
    };

    let desired = build_notchi_hook_entry(&command_exe, platform, enabled)?;
    if root.get(NOTCHI_HOOK_KEY) == Some(&desired) {
        if let Some(hash) = maybe_hash {
            save_metadata(
                metadata_path,
                &InstalledHookMetadata {
                    v: 1,
                    hooks_path: hooks_path.to_path_buf(),
                    installed_exe: command_exe,
                    source_exe: exe_path.to_path_buf(),
                    staged,
                    sha256: hash,
                    platform,
                },
            )?;
        }
        return Ok(InstallOutcome::NoChange {
            hooks_path: hooks_path.to_path_buf(),
        });
    }

    let backup = if existed {
        backup_once(hooks_path)?
    } else {
        None
    };

    root.insert(NOTCHI_HOOK_KEY.to_string(), desired);
    let mut rendered = serde_json::to_string_pretty(&Value::Object(root))?;
    rendered.push('\n');
    write_atomic(hooks_path, rendered.as_bytes(), false)?;

    if let Some(hash) = maybe_hash {
        save_metadata(
            metadata_path,
            &InstalledHookMetadata {
                v: 1,
                hooks_path: hooks_path.to_path_buf(),
                installed_exe: command_exe.clone(),
                source_exe: exe_path.to_path_buf(),
                staged,
                sha256: hash,
                platform,
            },
        )?;
    }

    Ok(InstallOutcome::Updated {
        hooks_path: hooks_path.to_path_buf(),
        command_exe,
        staged,
        backup_path: backup,
    })
}

/// Removes ONLY the top-level `"notchi-win"` key from `hooks_path`, preserving all
/// existing user hooks untouched. Follows ADR-003 uninstall order:
/// 1. Strip `"notchi-win"` from `hooks.json` atomically (leaves `{}` if empty).
/// 2. Delete staged hook binary (only if `metadata.staged == true`).
/// 3. Remove `installed_hooks.json`.
pub fn uninstall_antigravity_hooks(
    hooks_path: &Path,
    metadata_path: Option<&Path>,
) -> Result<InstallOutcome, AntigravityInstallError> {
    if !hooks_path.exists() {
        cleanup_staged_and_metadata(metadata_path);
        return Ok(InstallOutcome::NoChange {
            hooks_path: hooks_path.to_path_buf(),
        });
    }

    let (mut root, _) = read_hooks_object(hooks_path)?;
    if root.remove(NOTCHI_HOOK_KEY).is_none() {
        cleanup_staged_and_metadata(metadata_path);
        return Ok(InstallOutcome::NoChange {
            hooks_path: hooks_path.to_path_buf(),
        });
    }

    let mut rendered = serde_json::to_string_pretty(&Value::Object(root))?;
    rendered.push('\n');
    write_atomic(hooks_path, rendered.as_bytes(), false)?;

    // Only delete a staged binary AFTER hooks.json has been cleanly stripped.
    cleanup_staged_and_metadata(metadata_path);

    Ok(InstallOutcome::Updated {
        hooks_path: hooks_path.to_path_buf(),
        command_exe: PathBuf::new(),
        staged: false,
        backup_path: None,
    })
}

fn cleanup_staged_and_metadata(metadata_path: Option<&Path>) {
    let Some(meta_path) = metadata_path else {
        return;
    };
    if let Ok(Some(meta)) = load_metadata(meta_path) {
        if meta.staged && meta.installed_exe.is_file() {
            let _ = fs::remove_file(&meta.installed_exe);
        }
    }
    if meta_path.exists() {
        let _ = fs::remove_file(meta_path);
    }
}

/// Persists `InstalledHookMetadata` atomically.
pub fn save_metadata(
    metadata_path: &Path,
    metadata: &InstalledHookMetadata,
) -> Result<(), AntigravityInstallError> {
    let mut json = serde_json::to_string_pretty(metadata)?;
    json.push('\n');
    write_atomic(metadata_path, json.as_bytes(), false)?;
    Ok(())
}

/// Loads `InstalledHookMetadata` if present.
pub fn load_metadata(
    metadata_path: &Path,
) -> Result<Option<InstalledHookMetadata>, AntigravityInstallError> {
    if !metadata_path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(metadata_path)?;
    let meta: InstalledHookMetadata = serde_json::from_str(&raw)?;
    Ok(Some(meta))
}

/// Returns `true` if `cli_hooks_path` (`~/.gemini/antigravity-cli/hooks.json`) exists,
/// is valid JSON, and contains a stale `"notchi-win"` key (`antigravity-cli#49`).
pub fn has_stale_cli_shadow(cli_hooks_path: &Path) -> bool {
    let Ok((root, true)) = read_hooks_object(cli_hooks_path) else {
        return false;
    };
    root.contains_key(NOTCHI_HOOK_KEY)
}

/// Checks Antigravity hook health for Settings diagnostics.
///
/// Order of checks:
/// 1. `CorruptJson` if `hooks_path` is malformed or not a JSON object.
/// 2. `Missing` if `hooks_path` does not exist or lacks `"notchi-win"`.
/// 3. `StaleBinaryHash` if metadata exists and on-disk binary hash differs or binary is absent.
/// 4. `CliShadowWarning` if `cli_hooks_path` contains a stale `"notchi-win"` key.
/// 5. `Healthy` otherwise.
pub fn check_antigravity_health(
    hooks_path: &Path,
    cli_hooks_path: &Path,
    metadata_path: &Path,
) -> AntigravityHealth {
    let (root, existed) = match read_hooks_object(hooks_path) {
        Ok(res) => res,
        Err(AntigravityInstallError::UnparseableHooksJson { reason, .. }) => {
            return AntigravityHealth::CorruptJson {
                hooks_path: hooks_path.to_path_buf(),
                reason,
            };
        }
        Err(err) => {
            return AntigravityHealth::CorruptJson {
                hooks_path: hooks_path.to_path_buf(),
                reason: err.to_string(),
            };
        }
    };

    if !existed {
        return AntigravityHealth::Missing {
            hooks_path: hooks_path.to_path_buf(),
        };
    }

    let Some(notchi_entry) = root.get(NOTCHI_HOOK_KEY).and_then(Value::as_object) else {
        return AntigravityHealth::Missing {
            hooks_path: hooks_path.to_path_buf(),
        };
    };

    let enabled = notchi_entry
        .get("enabled")
        .and_then(Value::as_bool)
        .unwrap_or(true);

    let meta = load_metadata(metadata_path).unwrap_or_default();

    if let Some(meta) = meta {
        let actual_hash = if meta.installed_exe.is_file() {
            sha256_file_hex(&meta.installed_exe).ok()
        } else {
            None
        };
        if actual_hash.as_deref() != Some(meta.sha256.as_str()) {
            tracing::warn!(
                hooks_path = %hooks_path.display(),
                installed_exe = %meta.installed_exe.display(),
                "antigravity hook binary hash mismatch"
            );
            return AntigravityHealth::StaleBinaryHash {
                hooks_path: hooks_path.to_path_buf(),
                installed_exe: meta.installed_exe,
                expected_sha256: meta.sha256,
                actual_sha256: actual_hash,
            };
        }

        if has_stale_cli_shadow(cli_hooks_path) {
            return AntigravityHealth::CliShadowWarning {
                hooks_path: hooks_path.to_path_buf(),
                cli_hooks_path: cli_hooks_path.to_path_buf(),
            };
        }

        return AntigravityHealth::Healthy {
            hooks_path: hooks_path.to_path_buf(),
            installed_exe: meta.installed_exe,
            sha256: meta.sha256,
            enabled,
        };
    }

    if has_stale_cli_shadow(cli_hooks_path) {
        return AntigravityHealth::CliShadowWarning {
            hooks_path: hooks_path.to_path_buf(),
            cli_hooks_path: cli_hooks_path.to_path_buf(),
        };
    }

    AntigravityHealth::Healthy {
        hooks_path: hooks_path.to_path_buf(),
        installed_exe: PathBuf::new(),
        sha256: String::new(),
        enabled,
    }
}
