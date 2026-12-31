//! Persistent configuration, path resolution, and explicit consent gating.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(windows)]
use std::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use notchi_ui::NotchSettings;
use serde::{Deserialize, Serialize};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Settings schema version written to `settings.json`.
pub const SETTINGS_SCHEMA_VERSION: u32 = 1;

/// Filename storing user settings inside the data directory.
pub const SETTINGS_FILENAME: &str = "settings.json";

/// Glass surface rendering mode (`Smoke` default per ADR-001).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlassMode {
    /// Opaque/translucent dark smoke fill (default; zero DWM Acrylic cost).
    #[default]
    Smoke,
    /// Opt-in expanded-only DWM Acrylic backdrop blur.
    AcrylicExpanded,
}

/// Persisted top-level daemon configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AppConfig {
    /// Config schema version.
    #[serde(default = "default_schema_version")]
    pub v: u32,
    /// Enable Antigravity hook IPC ingestion.
    #[serde(default = "default_true")]
    pub antigravity_enabled: bool,
    /// Enable OpenCode plugin IPC ingestion.
    #[serde(default = "default_true")]
    pub opencode_enabled: bool,
    /// Expanded panel glass material preference.
    #[serde(default)]
    pub glass_mode: GlassMode,
    /// Persisted UI/lyrics/privacy settings.
    #[serde(default)]
    pub ui: NotchSettings,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            v: SETTINGS_SCHEMA_VERSION,
            antigravity_enabled: true,
            opencode_enabled: true,
            glass_mode: GlassMode::Smoke,
            ui: NotchSettings::default(),
        }
    }
}

const fn default_schema_version() -> u32 {
    SETTINGS_SCHEMA_VERSION
}

const fn default_true() -> bool {
    true
}

impl AppConfig {
    /// Returns `true` when at least one agent integration requires the loopback IPC server.
    #[cfg_attr(not(windows), allow(dead_code))]
    #[must_use]
    pub const fn ipc_needed(&self) -> bool {
        self.antigravity_enabled || self.opencode_enabled
    }

    /// Loads `settings.json` from `data_dir`, backing up corrupt files before defaulting.
    #[must_use]
    pub fn load_from_dir(data_dir: &Path) -> Self {
        let path = data_dir.join(SETTINGS_FILENAME);
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut cfg: Self = match serde_json::from_str(&raw) {
            Ok(parsed) => parsed,
            Err(err) => {
                let ts = current_epoch_ms();
                let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
                let backup = data_dir.join(format!("{SETTINGS_FILENAME}.corrupt.{ts}.{seq}"));
                let _ = write_atomic_file(&backup, raw.as_bytes());
                tracing::warn!(
                    %err,
                    backup = %backup.display(),
                    "corrupt settings.json backed up; resetting to defaults"
                );
                return Self::default();
            }
        };
        // Never allow persisted JSON alone to silently claim consent without remote enabled
        // being explicitly verified; keep remote disabled if consent wasn't granted.
        if !cfg.ui.emotion_config.consent_granted {
            cfg.ui.emotion_config.remote_enabled = false;
        }
        cfg
    }

    /// Persists `settings.json` atomically inside `data_dir`.
    pub fn save_to_dir(&self, data_dir: &Path) -> io::Result<()> {
        let path = data_dir.join(SETTINGS_FILENAME);
        let mut json = serde_json::to_string_pretty(self)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        json.push('\n');
        write_atomic_file(&path, json.as_bytes())
    }
}

/// Resolves the default `notchi-win` state/data directory.
#[must_use]
pub fn resolve_data_dir() -> PathBuf {
    resolve_data_dir_from(|key| std::env::var(key).ok())
}

/// Resolves the `notchi-win` data directory using a custom env lookup function.
#[must_use]
pub fn resolve_data_dir_from<F>(get_var: F) -> PathBuf
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(override_dir) = get_var("NOTCHI_WIN_DATA_DIR").filter(|s| !s.trim().is_empty()) {
        return PathBuf::from(override_dir);
    }
    if let Some(local) = get_var("LOCALAPPDATA").filter(|s| !s.trim().is_empty()) {
        return PathBuf::from(local).join("NotchiWin");
    }
    if let Some(state) = get_var("XDG_STATE_HOME").filter(|s| !s.trim().is_empty()) {
        return PathBuf::from(state).join("notchi-win");
    }
    if let Some(home) = get_var("USERPROFILE")
        .or_else(|| get_var("HOME"))
        .filter(|s| !s.trim().is_empty())
    {
        return PathBuf::from(home)
            .join(".local")
            .join("state")
            .join("notchi-win");
    }
    std::env::temp_dir().join("notchi-win")
}

/// Marker filenames enabling portable mode when placed beside `notchi-win.exe`.
pub const PORTABLE_MARKERS: [&str; 2] = ["portable.mode", "portable.txt"];

/// Returns `true` when running in portable mode (CLI flag, Cargo `portable` feature,
/// `NOTCHI_PORTABLE=1|true`, or marker file beside the executable).
#[must_use]
pub fn is_portable_mode(cli_portable: bool) -> bool {
    let env_val = std::env::var("NOTCHI_PORTABLE").ok();
    let exe_path = std::env::current_exe().ok();
    is_portable_mode_from(
        cli_portable,
        cfg!(feature = "portable"),
        env_val.as_deref(),
        exe_path.as_deref(),
    )
}

/// Pure testable helper deciding whether portable mode is active.
#[must_use]
pub fn is_portable_mode_from(
    cli_portable: bool,
    feature_portable: bool,
    env_portable: Option<&str>,
    exe_path: Option<&Path>,
) -> bool {
    if cli_portable || feature_portable {
        return true;
    }
    if let Some(val) = env_portable {
        let lower = val.trim().to_ascii_lowercase();
        if lower == "1" || lower == "true" {
            return true;
        }
    }
    if let Some(dir) = exe_path.and_then(Path::parent) {
        if PORTABLE_MARKERS.iter().any(|m| dir.join(m).is_file()) {
            return true;
        }
    }
    false
}

/// Resolves the portable data directory relative to `exe_path`.
///
/// Uses `<exe_dir>/data` when a portable marker or existing `data/settings.json` is present
/// (portable `.zip` folder layout), and `<exe_dir>/notchi-win-data` for standalone single-file
/// `*-portable.exe` runs.
#[must_use]
pub fn resolve_portable_data_dir(exe_path: &Path) -> PathBuf {
    let dir = exe_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let has_marker = PORTABLE_MARKERS.iter().any(|m| dir.join(m).is_file());
    if has_marker || dir.join("data").join(SETTINGS_FILENAME).is_file() {
        dir.join("data")
    } else {
        dir.join("notchi-win-data")
    }
}

/// Resolves `(data_dir, is_portable)` honoring `NOTCHI_WIN_DATA_DIR`, portable mode,
/// and standard `%LOCALAPPDATA%` / XDG paths.
#[must_use]
pub fn resolve_effective_data_dir(cli_portable: bool) -> (PathBuf, bool) {
    let portable = is_portable_mode(cli_portable);
    if let Ok(override_dir) = std::env::var("NOTCHI_WIN_DATA_DIR") {
        if !override_dir.trim().is_empty() {
            return (PathBuf::from(override_dir), portable);
        }
    }
    if portable {
        let dir = std::env::current_exe()
            .ok()
            .map(|p| resolve_portable_data_dir(&p))
            .unwrap_or_else(resolve_data_dir);
        return (dir, true);
    }
    (resolve_data_dir(), false)
}

/// Resolves the effective `ipc.json` path honoring `NOTCHI_IPC_DISCOVERY`,
/// portable mode (`<data_dir>/ipc.json`), and standard platform locations.
#[must_use]
pub fn resolve_effective_ipc_path(data_dir: &Path, portable: bool) -> PathBuf {
    if let Ok(override_ipc) = std::env::var("NOTCHI_IPC_DISCOVERY") {
        if !override_ipc.trim().is_empty() {
            return PathBuf::from(override_ipc);
        }
    }
    if portable {
        return data_dir.join("ipc.json");
    }
    notchi_agents::resolve_ipc_discovery_path().unwrap_or_else(|| data_dir.join("ipc.json"))
}

/// Resolves the default lyrics cache directory under `data_dir`.
#[must_use]
pub fn lyrics_cache_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("lyrics_cache")
}

/// Returns current wall-clock Unix epoch timestamp in milliseconds.
#[must_use]
pub fn current_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

/// Atomically writes `bytes` to `path` via a unique `create_new` temp file in the same directory.
/// On Windows, replaces `path` via `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`
/// without ever deleting `path` first.
pub fn write_atomic_file(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
    }

    let file_name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("file.tmp");
    let pid = std::process::id();

    let (tmp_path, mut file) = {
        let mut attempt = 0u32;
        loop {
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let candidate = parent.join(format!(".{file_name}.{pid}.{nanos}.{seq}.tmp"));
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            match opts.open(&candidate) {
                Ok(f) => break (candidate, f),
                Err(err) if err.kind() == io::ErrorKind::AlreadyExists && attempt < 16 => {
                    attempt += 1;
                }
                Err(err) => return Err(err),
            }
        }
    };

    let write_res = (|| -> io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        replace_file_atomic(&tmp_path, path)
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

#[cfg(windows)]
fn replace_file_atomic(src: &Path, dst: &Path) -> io::Result<()> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let wide_src: Vec<u16> = src
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let wide_dst: Vec<u16> = dst
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;

    const MAX_ATTEMPTS: usize = 6;
    let mut delay = Duration::from_millis(10);
    for attempt in 0..MAX_ATTEMPTS {
        // SAFETY: Both paths are valid NUL-terminated UTF-16 strings; `MOVEFILE_REPLACE_EXISTING`
        // atomically replaces `dst` without a delete-before-rename data-loss window.
        match unsafe { MoveFileExW(PCWSTR(wide_src.as_ptr()), PCWSTR(wide_dst.as_ptr()), flags) } {
            Ok(()) => return Ok(()),
            Err(err) if attempt + 1 < MAX_ATTEMPTS => {
                let code = (err.code().0 as u32) & 0xFFFF;
                if matches!(code, 5 | 32 | 33) {
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(Duration::from_millis(160));
                    continue;
                }
                return Err(io::Error::from_raw_os_error(code as i32));
            }
            Err(err) => return Err(io::Error::other(format!("MoveFileExW failed: {err}"))),
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace_file_atomic(src: &Path, dst: &Path) -> io::Result<()> {
    fs::rename(src, dst)
}

/// Enforces explicit consent gating on `EmotionRemote` toggles.
///
/// If remote emotion was enabled without confirmed explicit consent, reverts both
/// `remote_enabled` and `consent_granted` back to `false`.
pub fn enforce_emotion_consent(settings: &mut NotchSettings, confirmed_consent: bool) -> bool {
    if settings.emotion_config.remote_enabled && !confirmed_consent {
        settings.emotion_config.remote_enabled = false;
        settings.emotion_config.consent_granted = false;
        return false;
    }
    if settings.emotion_config.remote_enabled && confirmed_consent {
        settings.emotion_config.consent_granted = true;
    }
    true
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn consent_gate_blocks_unconfirmed_remote_emotion() {
        let mut settings = NotchSettings::default();
        settings.emotion_config.remote_enabled = true;
        settings.emotion_config.consent_granted = true;
        assert!(!enforce_emotion_consent(&mut settings, false));
        assert!(!settings.emotion_config.remote_enabled);
        assert!(!settings.emotion_config.consent_granted);

        settings.emotion_config.remote_enabled = true;
        assert!(enforce_emotion_consent(&mut settings, true));
        assert!(settings.emotion_config.remote_enabled);
        assert!(settings.emotion_config.consent_granted);
    }

    #[test]
    fn default_config_disables_opt_in_privacy_toggles() {
        let cfg = AppConfig::default();
        assert!(!cfg.ui.netease_enabled);
        assert!(!cfg.ui.timedtext_enabled);
        assert!(!cfg.ui.uia_browser_url_enabled);
        assert!(!cfg.ui.emotion_config.remote_enabled);
        assert!(!cfg.ui.emotion_config.consent_granted);
        assert_eq!(cfg.glass_mode, GlassMode::Smoke);
    }

    #[test]
    fn data_dir_respects_override_before_localappdata() {
        let dir = resolve_data_dir_from(|k| match k {
            "NOTCHI_WIN_DATA_DIR" => Some("/tmp/override-notchi".to_owned()),
            "LOCALAPPDATA" => Some("C:\\Users\\Me\\AppData\\Local".to_owned()),
            _ => None,
        });
        assert_eq!(dir, PathBuf::from("/tmp/override-notchi"));
    }

    #[test]
    fn portable_detection_and_data_dir_layouts() {
        let base = std::env::temp_dir().join(format!("notchi-cfg-port-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let zip_dir = base.join("zip-bundle");
        let single_dir = base.join("single-exe");
        fs::create_dir_all(&zip_dir).unwrap();
        fs::create_dir_all(&single_dir).unwrap();

        let zip_exe = zip_dir.join("notchi-win.exe");
        let single_exe = single_dir.join("notchi-win-portable.exe");

        assert!(!is_portable_mode_from(false, false, None, Some(&zip_exe)));
        assert!(is_portable_mode_from(true, false, None, Some(&zip_exe)));
        assert!(is_portable_mode_from(false, true, None, Some(&zip_exe)));
        assert!(is_portable_mode_from(
            false,
            false,
            Some("true"),
            Some(&zip_exe)
        ));
        assert_eq!(
            resolve_portable_data_dir(&single_exe),
            single_dir.join("notchi-win-data")
        );

        fs::write(zip_dir.join("portable.mode"), b"").unwrap();
        assert!(is_portable_mode_from(false, false, None, Some(&zip_exe)));
        assert_eq!(resolve_portable_data_dir(&zip_exe), zip_dir.join("data"));

        let data_dir = zip_dir.join("data");
        if std::env::var_os("NOTCHI_IPC_DISCOVERY").is_none() {
            assert_eq!(
                resolve_effective_ipc_path(&data_dir, true),
                data_dir.join("ipc.json")
            );
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn corrupt_settings_json_is_backed_up_before_defaulting() {
        let dir = std::env::temp_dir().join(format!(
            "notchi-cfg-corrupt-{}-{}",
            std::process::id(),
            current_epoch_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join(SETTINGS_FILENAME);
        fs::write(&path, b"{ not valid json !!!").unwrap();

        let cfg = AppConfig::load_from_dir(&dir);
        assert_eq!(cfg.glass_mode, GlassMode::Smoke);
        let backups: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("settings.json.corrupt.")
            })
            .collect();
        assert_eq!(backups.len(), 1);
        assert_eq!(
            fs::read_to_string(backups[0].path()).unwrap(),
            "{ not valid json !!!"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
