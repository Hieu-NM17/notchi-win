//! Internal filesystem, hashing, and UTF-8 truncation helpers.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use sha2::{Digest, Sha256};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Maximum UTF-8 byte length allowed for subagent display labels.
pub const MAX_SUBAGENT_LABEL_CHARS: usize = 120;

/// Computes the lowercase hexadecimal SHA-256 digest of `bytes`.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Computes the SHA-256 hex digest of a file on disk.
pub fn sha256_file_hex(path: &Path) -> io::Result<String> {
    let data = fs::read(path)?;
    Ok(sha256_hex(&data))
}

/// Truncates `text` to at most `max_bytes` UTF-8 bytes without splitting a
/// multi-byte character. Appends `"…"` only if space permits and truncation occurred.
pub fn truncate_utf8_bytes(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    if max_bytes == 0 {
        return String::new();
    }
    let ellipsis = "…";
    if max_bytes <= ellipsis.len() {
        let mut end = max_bytes;
        while end > 0 && !text.is_char_boundary(end) {
            end -= 1;
        }
        return text[..end].to_string();
    }
    let limit = max_bytes - ellipsis.len();
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = String::with_capacity(end + ellipsis.len());
    out.push_str(&text[..end]);
    out.push_str(ellipsis);
    out
}

/// Truncates `text` to at most `max_chars` Unicode scalar values, appending `"…"`
/// when truncated.
pub fn truncate_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let mut out = String::new();
    for ch in text.chars().take(max_chars.saturating_sub(1)) {
        out.push(ch);
    }
    out.push('…');
    out
}

/// Writes `bytes` atomically to `target` using a sibling temporary file,
/// `sync_all()`, and rename with brief busy-retry (for Windows AV/reader contention).
///
/// On Unix, if `restrict_mode_0600` is true, creates parent directories with `0700`
/// and writes the temp file with `0600`.
pub fn write_atomic(target: &Path, bytes: &[u8], restrict_mode_0600: bool) -> io::Result<()> {
    #[cfg(not(unix))]
    let _ = restrict_mode_0600;
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
            #[cfg(unix)]
            if restrict_mode_0600 {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }
    }

    let tmp_path = sibling_temp_path(target);
    let write_res = (|| -> io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if restrict_mode_0600 {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut file: File = opts.open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        rename_with_busy_retry(&tmp_path, target)
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

/// Creates `<path>.notchi-win.bak` once if `path` exists and the backup does not yet exist.
pub fn backup_once(path: &Path) -> io::Result<Option<PathBuf>> {
    if !path.exists() {
        return Ok(None);
    }
    let backup = backup_path(path);
    if backup.exists() {
        return Ok(Some(backup));
    }
    fs::copy(path, &backup)?;
    Ok(Some(backup))
}

/// Returns the one-time backup path for `path` (`<filename>.notchi-win.bak`).
pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".notchi-win.bak");
    path.with_file_name(name)
}

/// Generates a sibling temporary path with PID, timestamp, and monotonic counter.
fn sibling_temp_path(target: &Path) -> PathBuf {
    let pid = std::process::id();
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let mut name = target.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{pid}.{nanos}.{seq}.tmp"));
    target.with_file_name(name)
}

/// Renames `src` over `dst` with bounded retries for transient sharing violations on Windows.
fn rename_with_busy_retry(src: &Path, dst: &Path) -> io::Result<()> {
    const MAX_ATTEMPTS: usize = 6;
    let mut delay = Duration::from_millis(10);
    for attempt in 0..MAX_ATTEMPTS {
        match fs::rename(src, dst) {
            Ok(()) => return Ok(()),
            Err(err) if attempt + 1 < MAX_ATTEMPTS && is_transient_busy_error(&err) => {
                #[cfg(windows)]
                {
                    if dst.exists() {
                        let _ = fs::remove_file(dst);
                    }
                }
                thread::sleep(delay);
                delay = (delay * 2).min(Duration::from_millis(160));
            }
            Err(err) => return Err(err),
        }
    }
    fs::rename(src, dst)
}

fn is_transient_busy_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::PermissionDenied | io::ErrorKind::WouldBlock
    ) || matches!(err.raw_os_error(), Some(5) | Some(32) | Some(33))
}

/// Resolves the user's home directory, preferring `USERPROFILE` over `HOME`
/// (prevents Git Bash/MSYS mismatch on Windows).
pub fn resolve_home_dir_from<F>(get_var: F) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(up) = get_var("USERPROFILE").filter(|v| !v.trim().is_empty()) {
        return Some(PathBuf::from(up));
    }
    if let Some(home) = get_var("HOME").filter(|v| !v.trim().is_empty()) {
        return Some(PathBuf::from(home));
    }
    None
}

/// Resolves the user's home directory from the current process environment.
pub fn resolve_home_dir() -> Option<PathBuf> {
    resolve_home_dir_from(|key| std::env::var(key).ok())
}

/// Resolves the NotchiWin state/metadata directory (`%LOCALAPPDATA%\NotchiWin`
/// on Windows, `$XDG_STATE_HOME/notchi-win` or `$HOME/.local/state/notchi-win` on Unix).
pub fn resolve_notchi_data_dir_from<F>(get_var: F) -> Option<PathBuf>
where
    F: Fn(&str) -> Option<String>,
{
    if let Some(local) = get_var("LOCALAPPDATA").filter(|v| !v.trim().is_empty()) {
        return Some(PathBuf::from(local).join("NotchiWin"));
    }
    if let Some(xdg) = get_var("XDG_STATE_HOME").filter(|v| !v.trim().is_empty()) {
        return Some(PathBuf::from(xdg).join("notchi-win"));
    }
    resolve_home_dir_from(get_var).map(|h| h.join(".local").join("state").join("notchi-win"))
}

/// Returns current Unix epoch time in milliseconds.
pub fn now_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Checks whether a path is a symlink or (on Windows) a reparse point.
pub fn is_symlink_or_reparse(meta: &fs::Metadata) -> bool {
    let is_sym = meta.file_type().is_symlink();
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        is_sym || (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        is_sym
    }
}

/// Checks that no existing prefix component of `path` is a symlink or reparse point.
///
/// For relative paths or paths with `..` components, callers must reject those before
/// calling or canonicalize carefully.
pub fn has_symlink_or_reparse_component(path: &Path) -> bool {
    let mut accum = PathBuf::new();
    for comp in path.components() {
        accum.push(comp.as_os_str());
        if let Ok(meta) = fs::symlink_metadata(&accum) {
            if is_symlink_or_reparse(&meta) {
                return true;
            }
        }
    }
    false
}

/// Suppresses unused-warning helper on Unix where `is_symlink_or_reparse` is always used.
#[allow(dead_code)]
pub fn open_readonly_shared(path: &Path) -> io::Result<File> {
    let mut opts = OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_SHARE_WRITE: u32 = 0x2;
        const FILE_SHARE_DELETE: u32 = 0x4;
        opts.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE);
    }
    opts.open(path)
}
