//! Persistent configuration, path resolution, and explicit consent gating.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use notchi_ui::NotchSettings;
use serde::{Deserialize, Serialize};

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

    /// Loads `settings.json` from `data_dir`, falling back to defaults if absent or invalid.
    #[must_use]
    pub fn load_from_dir(data_dir: &Path) -> Self {
        let path = data_dir.join(SETTINGS_FILENAME);
        let Ok(raw) = fs::read_to_string(&path) else {
            return Self::default();
        };
        let mut cfg: Self = serde_json::from_str(&raw).unwrap_or_default();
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

/// Atomically writes `bytes` to `path` via a unique temp file in the same directory.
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
    let ts = current_epoch_ms();
    let tmp_path = parent.join(format!(".{file_name}.{pid}.{ts}.tmp"));

    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp_path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&tmp_path, fs::Permissions::from_mode(0o600));
    }
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);

    if let Err(err) = fs::rename(&tmp_path, path) {
        #[cfg(windows)]
        {
            if path.exists() {
                let _ = fs::remove_file(path);
                if fs::rename(&tmp_path, path).is_ok() {
                    return Ok(());
                }
            }
        }
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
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
}
