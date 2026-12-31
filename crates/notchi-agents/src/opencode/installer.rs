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
use crate::util::{
    resolve_home_dir_from, resolve_notchi_data_dir_from, sha256_file_hex, sha256_hex, write_atomic,
};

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

fn run_opencode_version_probe(timeout: Duration) -> Option<OpenCodeApiVersion> {
    let mut child = Command::new("opencode")
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                if !status.success() {
                    return None;
                }
                let output = child.wait_with_output().ok()?;
                let stdout = String::from_utf8_lossy(&output.stdout);
                return parse_opencode_version_output(&stdout);
            }
            Ok(None) if start.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(25));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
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
        let is_managed = is_known_managed_hash(&actual_sha, existing_meta.as_ref());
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

    let actual_sha = sha256_file_hex(&paths.plugin_path)?;
    if !force && !is_known_managed_hash(&actual_sha, existing_meta.as_ref()) {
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
    let Ok(actual_sha) = sha256_file_hex(legacy_path) else {
        return false;
    };
    if force || is_known_managed_hash(&actual_sha, meta.as_ref()) {
        return fs::remove_file(legacy_path).is_ok();
    }
    false
}

fn is_known_managed_hash(actual_sha: &str, meta: Option<&InstalledPluginMetadata>) -> bool {
    if let Some(m) = meta {
        if m.sha256 == actual_sha {
            return true;
        }
    }
    let v1_sha = sha256_hex(plugin_template_for_version(OpenCodeApiVersion::V1).as_bytes());
    let v2_sha = sha256_hex(plugin_template_for_version(OpenCodeApiVersion::V2).as_bytes());
    actual_sha == v1_sha || actual_sha == v2_sha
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
