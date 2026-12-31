//! OpenCode plugin path resolution, API version detection, hot-reload-safe installer,
//! and SHA-256 integrity metadata tracking (`installed_plugins.json`).
//!
//! Strictly follows ADR-004:
//! - Config root: `OPENCODE_CONFIG_DIR` -> `XDG_CONFIG_HOME/opencode` ->
//!   `%USERPROFILE%\.config\opencode` (`USERPROFILE` before `HOME`).
//! - NEVER writes to `%APPDATA%\opencode\plugins\` (diagnostic warning only).
//! - Removes stale singular `<config_dir>/plugin/notchi-win.js` if present and owned.
//! - Skips writes when existing plugin bytes already match (avoids spurious hot-reload
//!   cancelling active interactive forms!).
//! - Refuses to overwrite or delete user-modified plugin files unless `force == true`.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use notchi_protocol::OpenCodeApiVersion;
use serde::{Deserialize, Serialize};

use crate::opencode::plugin_templates::{
    effective_api_version, plugin_template_for_version, OPENCODE_PLUGIN_FILENAME,
};
use crate::opencode::storage::OpenCodeDbSource;
use crate::util::{resolve_home_dir_from, resolve_notchi_data_dir_from, sha256_hex, write_atomic};

/// Errors produced by OpenCode plugin installation, upgrade, or removal.
#[derive(Debug)]
pub enum OpenCodeInstallError {
    /// Neither `USERPROFILE` nor `HOME` nor `OPENCODE_CONFIG_DIR` / `XDG_CONFIG_HOME` was set.
    MissingConfigRoot,
    /// Target plugin file exists and its SHA-256 differs from recorded metadata (user modified).
    UserModifiedFile {
        path: PathBuf,
        expected_sha256: Option<String>,
        actual_sha256: String,
    },
    /// Underlying filesystem error.
    Io(io::Error),
    /// JSON serialization error.
    Json(serde_json::Error),
}

impl fmt::Display for OpenCodeInstallError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingConfigRoot => {
                write!(f, "could not resolve OpenCode config directory")
            }
            Self::UserModifiedFile {
                path,
                expected_sha256,
                actual_sha256,
            } => write!(
                f,
                "refusing to modify user-edited OpenCode plugin '{}' (expected sha256 {:?}, found {actual_sha256}); pass force=true to overwrite",
                path.display(),
                expected_sha256
            ),
            Self::Io(err) => write!(f, "OpenCode installer I/O error: {err}"),
            Self::Json(err) => write!(f, "OpenCode installer JSON error: {err}"),
        }
    }
}

impl std::error::Error for OpenCodeInstallError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::Json(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for OpenCodeInstallError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<serde_json::Error> for OpenCodeInstallError {
    fn from(value: serde_json::Error) -> Self {
        Self::Json(value)
    }
}

/// Resolved OpenCode plugin installation paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenCodePaths {
    /// Active config root (`OPENCODE_CONFIG_DIR` -> `XDG_CONFIG_HOME/opencode` -> `<home>/.config/opencode`).
    pub config_dir: PathBuf,
    /// Target plugin file: `<config_dir>/plugins/notchi-win.js`.
    pub plugin_path: PathBuf,
    /// Legacy singular plugin path cleaned up if owned: `<config_dir>/plugin/notchi-win.js`.
    pub legacy_singular_plugin_path: PathBuf,
    /// Tracking metadata file: `<notchi_data_dir>/installed_plugins.json`.
    pub metadata_path: PathBuf,
    /// Diagnostic-only legacy `%APPDATA%\opencode\plugins` directory (NEVER written!).
    pub legacy_appdata_plugins_dir: Option<PathBuf>,
}

/// Resolves OpenCode paths using a custom environment lookup closure (for unit tests).
///
/// Strictly avoids `%APPDATA%\opencode\plugins\` for writes; only surfaces it in
/// `legacy_appdata_plugins_dir` as a read-only diagnostic path if `APPDATA` is set.
pub fn resolve_opencode_paths_from<F>(get_var: F) -> Result<OpenCodePaths, OpenCodeInstallError>
where
    F: Fn(&str) -> Option<String>,
{
    let config_dir =
        if let Some(cfg) = get_var("OPENCODE_CONFIG_DIR").filter(|v| !v.trim().is_empty()) {
            PathBuf::from(cfg)
        } else if let Some(xdg) = get_var("XDG_CONFIG_HOME").filter(|v| !v.trim().is_empty()) {
            PathBuf::from(xdg).join("opencode")
        } else {
            let home =
                resolve_home_dir_from(&get_var).ok_or(OpenCodeInstallError::MissingConfigRoot)?;
            home.join(".config").join("opencode")
        };

    let data_dir = resolve_notchi_data_dir_from(&get_var)
        .or_else(|| {
            resolve_home_dir_from(&get_var)
                .map(|h| h.join(".local").join("state").join("notchi-win"))
        })
        .unwrap_or_else(|| config_dir.join(".notchi-win"));

    let legacy_appdata_plugins_dir = get_var("APPDATA")
        .filter(|v| !v.trim().is_empty())
        .map(|a| PathBuf::from(a).join("opencode").join("plugins"));

    Ok(OpenCodePaths {
        plugin_path: config_dir.join("plugins").join(OPENCODE_PLUGIN_FILENAME),
        legacy_singular_plugin_path: config_dir.join("plugin").join(OPENCODE_PLUGIN_FILENAME),
        config_dir,
        metadata_path: data_dir.join("installed_plugins.json"),
        legacy_appdata_plugins_dir,
    })
}

/// Resolves OpenCode paths from the current process environment.
pub fn resolve_opencode_paths() -> Result<OpenCodePaths, OpenCodeInstallError> {
    resolve_opencode_paths_from(|key| std::env::var(key).ok())
}

/// Metadata persisted in `installed_plugins.json` per ADR-004.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstalledPluginMetadata {
    /// Plugin API version string (`"v1"` or `"v2"`).
    pub api_version: OpenCodeApiVersion,
    /// Full path to the installed plugin JS file.
    pub path: PathBuf,
    /// Lowercase hex SHA-256 hash of the bytes written by `notchi-win`.
    pub sha256: String,
}

/// Outcome of an OpenCode plugin install or uninstall operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginInstallOutcome {
    /// Plugin file was written/updated atomically.
    Installed {
        path: PathBuf,
        api_version: OpenCodeApiVersion,
        sha256: String,
        removed_legacy_singular: bool,
    },
    /// Existing bytes already matched the target template; write skipped to avoid hot-reload.
    SkippedUnchanged {
        path: PathBuf,
        api_version: OpenCodeApiVersion,
        sha256: String,
        removed_legacy_singular: bool,
    },
    /// Plugin file was removed.
    Removed { path: PathBuf },
    /// Nothing was present to remove.
    NotPresent { path: PathBuf },
}

/// Parses `opencode --version` stdout to determine major API generation (`V1` or `V2`).
pub fn parse_opencode_version_output(stdout: &str) -> Option<OpenCodeApiVersion> {
    for token in stdout.split_whitespace() {
        let trimmed = token.trim_start_matches(['v', 'V']);
        let major_str = trimmed.split('.').next()?;
        if let Ok(major) = major_str.parse::<u32>() {
            return match major {
                1 => Some(OpenCodeApiVersion::V1),
                m if m >= 2 => Some(OpenCodeApiVersion::V2),
                _ => None,
            };
        }
    }
    None
}

/// Detects the installed OpenCode API generation using:
/// 1. Explicit `override_version` (if `V1` or `V2`).
/// 2. `opencode --version` (2 s timeout) if `probe_cli` is true.
/// 3. Read-only `OpenCodeDbSource` schema probe (`session_v2` vs `session`).
/// 4. Fallback default: `OpenCodeApiVersion::V2`.
pub fn detect_opencode_api_version(
    override_version: OpenCodeApiVersion,
    probe_cli: bool,
    db_source: Option<&dyn OpenCodeDbSource>,
) -> OpenCodeApiVersion {
    if matches!(
        override_version,
        OpenCodeApiVersion::V1 | OpenCodeApiVersion::V2
    ) {
        return override_version;
    }

    if probe_cli {
        if let Some(detected) = run_opencode_version_probe(Duration::from_secs(2)) {
            return detected;
        }
    }

    if let Some(db) = db_source {
        if db.is_available() {
            if db.has_v2_schema() {
                return OpenCodeApiVersion::V2;
            }
            if db.has_v1_schema() {
                return OpenCodeApiVersion::V1;
            }
        }
    }

    OpenCodeApiVersion::V2
}

/// Resolves the `opencode` executable strictly from absolute `PATH` directories,
/// skipping empty, relative, or `.` entries to prevent CWD binary planting.
fn resolve_opencode_in_path() -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    let dirs = std::env::split_paths(&path_var);
    resolve_executable_in_dirs("opencode", dirs, cfg!(windows))
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111) != 0)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

fn resolve_executable_in_dirs<I>(name: &str, dirs: I, is_windows: bool) -> Option<PathBuf>
where
    I: IntoIterator<Item = PathBuf>,
{
    let win_exts: Vec<String> = if is_windows {
        let raw = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".to_owned());
        let mut exts: Vec<String> = raw
            .split(';')
            .map(str::trim)
            .filter(|e| e.starts_with('.') && e.len() > 1)
            .map(|e| e.to_ascii_lowercase())
            .collect();
        for fallback in [".exe", ".cmd", ".bat"] {
            if !exts.iter().any(|e| e == fallback) {
                exts.push(fallback.to_owned());
            }
        }
        exts
    } else {
        Vec::new()
    };

    for dir in dirs {
        if dir.as_os_str().is_empty() || !dir.is_absolute() {
            continue;
        }
        if is_windows {
            for ext in &win_exts {
                let candidate = dir.join(format!("{name}{ext}"));
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        } else {
            let candidate = dir.join(name);
            if is_executable_file(&candidate) {
                return Some(candidate);
            }
        }
    }
    None
}

fn run_opencode_version_probe(timeout: Duration) -> Option<OpenCodeApiVersion> {
    let exe_path = resolve_opencode_in_path()?;
    let mut cmd = Command::new(exe_path);
    cmd.arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout_pipe = child.stdout.take()?;

    // Drain stdout concurrently on a bounded reader thread to avoid pipe-buffer deadlocks.
    const MAX_PROBE_STDOUT: usize = 64 * 1024;
    let reader = std::thread::Builder::new()
        .name("notchi-oc-probe".to_owned())
        .spawn(move || {
            use std::io::Read as _;
            let mut buf = Vec::with_capacity(256);
            let mut tmp = [0u8; 1024];
            loop {
                match stdout_pipe.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let rem = MAX_PROBE_STDOUT.saturating_sub(buf.len());
                        if rem > 0 {
                            buf.extend_from_slice(&tmp[..n.min(rem)]);
                        }
                    }
                }
            }
            buf
        })
        .ok()?;

    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) if start.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    }?;
    if !status.success() {
        return None;
    }
    let join_deadline = Instant::now() + Duration::from_millis(250);
    while !reader.is_finished() && Instant::now() < join_deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    if !reader.is_finished() {
        return None;
    }
    let raw = reader.join().ok()?;
    let stdout = String::from_utf8_lossy(&raw);
    parse_opencode_version_output(&stdout)
}

/// Renders the OpenCode plugin template for `api_version`, optionally baking in
/// a custom `ipc.json` discovery path (used by portable mode installs).
pub fn render_plugin_template(
    api_version: OpenCodeApiVersion,
    custom_ipc_path: Option<&Path>,
) -> String {
    let base = plugin_template_for_version(api_version);
    let Some(ipc_path) = custom_ipc_path else {
        return base.to_string();
    };
    let encoded = serde_json::to_string(&ipc_path.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "null".to_string());
    let replacement = format!("const CUSTOM_IPC_DISCOVERY = {encoded};");
    base.replacen("const CUSTOM_IPC_DISCOVERY = null;", &replacement, 1)
}

/// Installs the OpenCode plugin matching `requested_version` (`Unknown` defaults to `V2`).
///
/// Guarantees:
/// - Skips disk write when existing plugin bytes match exactly (prevents hot-reload cancellation).
/// - Refuses to overwrite a file modified externally unless `force == true`.
/// - Removes stale singular `<config_dir>/plugin/notchi-win.js` if present and matching
///   known templates/metadata (or `force == true`).
/// - Persists `{ api_version, path, sha256 }` in `installed_plugins.json`.
pub fn install_opencode_plugin(
    paths: &OpenCodePaths,
    requested_version: OpenCodeApiVersion,
    force: bool,
) -> Result<PluginInstallOutcome, OpenCodeInstallError> {
    install_opencode_plugin_with_ipc(paths, requested_version, force, None)
}

/// Installs the OpenCode plugin with an optional baked-in `custom_ipc_path` for portable setups.
pub fn install_opencode_plugin_with_ipc(
    paths: &OpenCodePaths,
    requested_version: OpenCodeApiVersion,
    force: bool,
    custom_ipc_path: Option<&Path>,
) -> Result<PluginInstallOutcome, OpenCodeInstallError> {
    let api_version = effective_api_version(requested_version);
    let template = render_plugin_template(api_version, custom_ipc_path);
    let desired_bytes = template.as_bytes();
    let desired_sha = sha256_hex(desired_bytes);

    let removed_legacy_singular = cleanup_legacy_singular_plugin(
        &paths.legacy_singular_plugin_path,
        &paths.metadata_path,
        force,
    );

    let existing_meta = load_plugin_metadata(&paths.metadata_path).ok().flatten();

    if paths.plugin_path.exists() {
        let existing_bytes = fs::read(&paths.plugin_path)?;
        if existing_bytes == desired_bytes {
            save_plugin_metadata(
                &paths.metadata_path,
                &InstalledPluginMetadata {
                    api_version,
                    path: paths.plugin_path.clone(),
                    sha256: desired_sha.clone(),
                },
            )?;
            return Ok(PluginInstallOutcome::SkippedUnchanged {
                path: paths.plugin_path.clone(),
                api_version,
                sha256: desired_sha,
                removed_legacy_singular,
            });
        }

        let actual_sha = sha256_hex(&existing_bytes);
        let is_managed =
            is_known_managed_plugin_bytes(&existing_bytes, &actual_sha, existing_meta.as_ref());
        if !force && !is_managed {
            return Err(OpenCodeInstallError::UserModifiedFile {
                path: paths.plugin_path.clone(),
                expected_sha256: existing_meta.map(|m| m.sha256),
                actual_sha256: actual_sha,
            });
        }
    }

    write_atomic(&paths.plugin_path, desired_bytes, false)?;
    save_plugin_metadata(
        &paths.metadata_path,
        &InstalledPluginMetadata {
            api_version,
            path: paths.plugin_path.clone(),
            sha256: desired_sha.clone(),
        },
    )?;

    Ok(PluginInstallOutcome::Installed {
        path: paths.plugin_path.clone(),
        api_version,
        sha256: desired_sha,
        removed_legacy_singular,
    })
}

/// Removes the managed OpenCode plugin file if it matches recorded metadata (or `force == true`).
pub fn uninstall_opencode_plugin(
    paths: &OpenCodePaths,
    force: bool,
) -> Result<PluginInstallOutcome, OpenCodeInstallError> {
    let existing_meta = load_plugin_metadata(&paths.metadata_path).ok().flatten();

    if !paths.plugin_path.exists() {
        let _ = cleanup_legacy_singular_plugin(
            &paths.legacy_singular_plugin_path,
            &paths.metadata_path,
            force,
        );
        if paths.metadata_path.exists() {
            let _ = fs::remove_file(&paths.metadata_path);
        }
        return Ok(PluginInstallOutcome::NotPresent {
            path: paths.plugin_path.clone(),
        });
    }

    let existing_bytes = fs::read(&paths.plugin_path)?;
    let actual_sha = sha256_hex(&existing_bytes);
    if !force
        && !is_known_managed_plugin_bytes(&existing_bytes, &actual_sha, existing_meta.as_ref())
    {
        return Err(OpenCodeInstallError::UserModifiedFile {
            path: paths.plugin_path.clone(),
            expected_sha256: existing_meta.map(|m| m.sha256),
            actual_sha256: actual_sha,
        });
    }

    fs::remove_file(&paths.plugin_path)?;
    let _ = cleanup_legacy_singular_plugin(
        &paths.legacy_singular_plugin_path,
        &paths.metadata_path,
        force,
    );
    if paths.metadata_path.exists() {
        let _ = fs::remove_file(&paths.metadata_path);
    }

    Ok(PluginInstallOutcome::Removed {
        path: paths.plugin_path.clone(),
    })
}

fn cleanup_legacy_singular_plugin(legacy_path: &Path, metadata_path: &Path, force: bool) -> bool {
    if !legacy_path.is_file() {
        return false;
    }
    let meta = load_plugin_metadata(metadata_path).ok().flatten();
    let Ok(existing_bytes) = fs::read(legacy_path) else {
        return false;
    };
    let actual_sha = sha256_hex(&existing_bytes);
    if force || is_known_managed_plugin_bytes(&existing_bytes, &actual_sha, meta.as_ref()) {
        return fs::remove_file(legacy_path).is_ok();
    }
    false
}

fn normalize_custom_ipc_line(bytes: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(bytes).ok()?;
    const PREFIX: &str = "const CUSTOM_IPC_DISCOVERY = ";
    let mut found = false;
    let mut out = String::with_capacity(text.len());
    for chunk in text.split_inclusive('\n') {
        let (line, eol) = if let Some(s) = chunk.strip_suffix("\r\n") {
            (s, "\r\n")
        } else if let Some(s) = chunk.strip_suffix('\n') {
            (s, "\n")
        } else {
            (chunk, "")
        };
        if !found {
            if let Some(rest) = line.strip_prefix(PREFIX) {
                if let Some(val) = rest.strip_suffix(';') {
                    // Only normalize a pure JSON string literal so user edits are never masked.
                    if serde_json::from_str::<String>(val).is_ok() {
                        out.push_str(PREFIX);
                        out.push_str("null;");
                        out.push_str(eol);
                        found = true;
                        continue;
                    }
                }
            }
        }
        out.push_str(chunk);
    }
    found.then_some(out)
}

fn is_known_managed_plugin_bytes(
    bytes: &[u8],
    actual_sha: &str,
    meta: Option<&InstalledPluginMetadata>,
) -> bool {
    if let Some(m) = meta {
        if m.sha256 == actual_sha {
            return true;
        }
    }
    let v1_sha = sha256_hex(plugin_template_for_version(OpenCodeApiVersion::V1).as_bytes());
    let v2_sha = sha256_hex(plugin_template_for_version(OpenCodeApiVersion::V2).as_bytes());
    if actual_sha == v1_sha || actual_sha == v2_sha {
        return true;
    }
    if let Some(normalized) = normalize_custom_ipc_line(bytes) {
        let norm_sha = sha256_hex(normalized.as_bytes());
        return norm_sha == v1_sha || norm_sha == v2_sha;
    }
    false
}

/// Persists `InstalledPluginMetadata` atomically.
pub fn save_plugin_metadata(
    metadata_path: &Path,
    metadata: &InstalledPluginMetadata,
) -> Result<(), OpenCodeInstallError> {
    let mut json = serde_json::to_string_pretty(metadata)?;
    json.push('\n');
    write_atomic(metadata_path, json.as_bytes(), false)?;
    Ok(())
}

/// Loads `InstalledPluginMetadata` if present.
pub fn load_plugin_metadata(
    metadata_path: &Path,
) -> Result<Option<InstalledPluginMetadata>, OpenCodeInstallError> {
    if !metadata_path.exists() {
        return Ok(None);
    }
    let raw = fs::read_to_string(metadata_path)?;
    let meta: InstalledPluginMetadata = serde_json::from_str(&raw)?;
    Ok(Some(meta))
}

/// Returns a diagnostic note if legacy `%APPDATA%\opencode\plugins\` exists on disk.
///
/// `notchi-win` NEVER writes to `%APPDATA%` for OpenCode plugins (ADR-004).
pub fn legacy_appdata_warning(paths: &OpenCodePaths) -> Option<PathBuf> {
    paths
        .legacy_appdata_plugins_dir
        .as_ref()
        .filter(|p| p.exists())
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn path_lookup_skips_relative_and_cwd_entries() {
        let relative = vec![PathBuf::from("."), PathBuf::from("./bin"), PathBuf::new()];
        assert!(resolve_executable_in_dirs("opencode", relative, false).is_none());
        assert!(resolve_executable_in_dirs("opencode", vec![PathBuf::from(".")], true).is_none());
    }

    #[test]
    fn managed_plugin_recognizes_portable_custom_ipc_without_metadata() {
        let custom = Path::new("/tmp/portable/data/ipc.json");
        let rendered = render_plugin_template(OpenCodeApiVersion::V2, Some(custom));
        let sha = sha256_hex(rendered.as_bytes());
        assert!(is_known_managed_plugin_bytes(
            rendered.as_bytes(),
            &sha,
            None
        ));

        let tampered = rendered.replace(
            "const CUSTOM_IPC_DISCOVERY = \"/tmp/portable/data/ipc.json\";",
            "const CUSTOM_IPC_DISCOVERY = \"/tmp/x\"; console.log(1);",
        );
        let tampered_sha = sha256_hex(tampered.as_bytes());
        assert!(!is_known_managed_plugin_bytes(
            tampered.as_bytes(),
            &tampered_sha,
            None
        ));
    }
}
