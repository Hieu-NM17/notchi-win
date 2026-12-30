//! Atomic SHA-256 keyed lyrics disk cache with TTL expiry, LRU cap, negative-lookup
//! debounce, and eviction-protected user sync offsets (`i32` deciseconds).
//!
//! Adapted from `toolbykien/NotchNeik` (`core/src/media/lyrics_cache.rs`, MIT, commit `3a256b68`).

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use notchi_protocol::lyrics::{
    LyricSource, GLOBAL_OFFSET_MAX_DS, GLOBAL_OFFSET_MIN_DS, TRACK_OFFSET_MAX_DS,
    TRACK_OFFSET_MIN_DS,
};
use serde::{Deserialize, Serialize};
use sha2::Digest;

use crate::error::CacheError;
use crate::normalize::{fold_ascii, SpeedVariant};

/// Current disk cache entry schema version.
pub const CACHE_SCHEMA_VERSION: u32 = 1;

/// Lookup algorithm revision marker (bump to invalidate stale results).
pub const CACHE_LOOKUP_REVISION: u32 = 1;

/// Default maximum disk cache size (5 MiB per ADR-005).
pub const CACHE_MAX_BYTES: u64 = 5 * 1024 * 1024;

/// Default prune hysteresis target (4 MiB per ADR-005).
pub const CACHE_PRUNE_TARGET_BYTES: u64 = 4 * 1024 * 1024;

/// Number of writes between automatic LRU prune scans.
pub const PRUNE_EVERY_WRITES: u32 = 25;

/// Default positive entry TTL (14 days per ADR-005).
pub const POSITIVE_TTL_S: i64 = 14 * 86_400;

/// Default negative (`not_found`) entry TTL (3 days per ADR-005).
pub const NEGATIVE_TTL_S: i64 = 3 * 86_400;

/// Future-clock skew tolerance (24 hours; entries further in future are treated stale).
pub const FUTURE_SKEW_GUARD_S: i64 = 86_400;

/// Default track-stability debounce before initiating uncached network lookup (1.5s per ADR-005).
pub const NEGATIVE_DEBOUNCE_S: f64 = 1.5;

/// Sidecar filename storing user sync offsets immune to cache TTL and LRU eviction.
pub const USER_OFFSETS_FILENAME: &str = "user_offsets.json";

/// Configurable cache policy limits.
#[derive(Clone, Debug, PartialEq)]
pub struct CacheConfig {
    /// Positive entry TTL in seconds.
    pub positive_ttl_s: i64,
    /// Negative entry (`not_found`) TTL in seconds.
    pub negative_ttl_s: i64,
    /// Maximum total cache bytes before LRU eviction runs.
    pub max_bytes: u64,
    /// Target cache bytes retained after pruning.
    pub prune_target_bytes: u64,
    /// Minimum dwell time (seconds) before querying network for an uncached track.
    pub negative_debounce_s: f64,
}

impl Default for CacheConfig {
    fn default() -> Self {
        Self {
            positive_ttl_s: POSITIVE_TTL_S,
            negative_ttl_s: NEGATIVE_TTL_S,
            max_bytes: CACHE_MAX_BYTES,
            prune_target_bytes: CACHE_PRUNE_TARGET_BYTES,
            negative_debounce_s: NEGATIVE_DEBOUNCE_S,
        }
    }
}

/// Persisted cache record keyed by SHA-256.
///
/// SponsorBlock `offtopic_segments` are stored separately from raw LRC text so schema
/// upgrades or manual resets never corrupt original timestamps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CacheEntry {
    /// Schema version (`CACHE_SCHEMA_VERSION`).
    pub v: u32,
    /// Lookup revision (`CACHE_LOOKUP_REVISION`).
    pub lookup: u32,
    /// Unix timestamp (seconds) when written.
    pub fetched_at_s: i64,
    /// `true` for a cached negative miss.
    #[serde(default)]
    pub not_found: bool,
    /// Lyrics origin source.
    #[serde(default)]
    pub source: LyricSource,
    /// `true` if track was reported instrumental.
    #[serde(default)]
    pub instrumental: bool,
    /// `true` if only unsynced plain lyrics are stored.
    #[serde(default)]
    pub plain_only: bool,
    /// Raw synced LRC or YRC text (unshifted).
    #[serde(default)]
    pub raw_synced: Option<String>,
    /// Raw plain lyrics fallback.
    #[serde(default)]
    pub raw_plain: Option<String>,
    /// Raw LRCLIB YAML `lyricsfile` text (word-sync).
    #[serde(default)]
    pub raw_lyricsfile: Option<String>,
    /// Matched track title.
    #[serde(default)]
    pub track_name: String,
    /// Matched artist name.
    #[serde(default)]
    pub artist_name: String,
    /// Matched album name.
    #[serde(default)]
    pub album_name: String,
    /// Matched duration in seconds.
    #[serde(default)]
    pub duration_s: Option<f64>,
    /// Cached SponsorBlock `music_offtopic` segments (unbaked).
    #[serde(default)]
    pub offtopic_segments: Vec<(f64, f64)>,
}

impl CacheEntry {
    /// Returns `true` when this entry is still valid at `now_unix_s` under `cfg`.
    #[must_use]
    pub fn is_fresh(&self, now_unix_s: i64, cfg: &CacheConfig) -> bool {
        if self.v != CACHE_SCHEMA_VERSION || self.lookup != CACHE_LOOKUP_REVISION {
            return false;
        }
        let age = now_unix_s.saturating_sub(self.fetched_at_s);
        if age < -FUTURE_SKEW_GUARD_S {
            return false;
        }
        let ttl = if self.not_found {
            cfg.negative_ttl_s
        } else {
            cfg.positive_ttl_s
        };
        age <= ttl
    }
}

/// Separate eviction-protected user offset sidecar (`user_offsets.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserOffsets {
    /// Global user offset in deciseconds (`[-50, +50]`, `+1` = `+0.1 s` delays lyrics).
    #[serde(default)]
    pub global_offset_ds: i32,
    /// Per-track user offsets keyed by `track_key` (`[-300, +300]`).
    #[serde(default)]
    pub tracks: BTreeMap<String, i32>,
}

impl UserOffsets {
    /// Clamps a track offset into `[-300, +300]` (`±30.0 s`).
    #[must_use]
    pub const fn clamp_track_ds(ds: i32) -> i32 {
        if ds < TRACK_OFFSET_MIN_DS {
            TRACK_OFFSET_MIN_DS
        } else if ds > TRACK_OFFSET_MAX_DS {
            TRACK_OFFSET_MAX_DS
        } else {
            ds
        }
    }

    /// Clamps a global offset into `[-50, +50]` (`±5.0 s`).
    #[must_use]
    pub const fn clamp_global_ds(ds: i32) -> i32 {
        if ds < GLOBAL_OFFSET_MIN_DS {
            GLOBAL_OFFSET_MIN_DS
        } else if ds > GLOBAL_OFFSET_MAX_DS {
            GLOBAL_OFFSET_MAX_DS
        } else {
            ds
        }
    }
}

/// Computes the 32-lowercase-hex-char SHA-256 cache key (128-bit prefix).
#[must_use]
pub fn compute_cache_key(
    kind: &str,
    video_id: &str,
    speed_variant: SpeedVariant,
    artist: &str,
    title: &str,
    duration_s: Option<f64>,
) -> String {
    let dur_bucket = duration_s
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|d| d.round() as i64)
        .unwrap_or(0);
    let material = format!(
        "{}|{}|{}|{}|{}|{}",
        kind.trim().to_ascii_lowercase(),
        video_id.trim(),
        speed_variant.as_str(),
        fold_ascii(artist),
        fold_ascii(title),
        dur_bucket
    );
    let digest = sha2::Sha256::digest(material.as_bytes());
    let mut hex = String::with_capacity(32);
    for byte in &digest[..16] {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Validates a cache key strictly as lowercase ASCII hex (`16..=64` chars) to block path traversal.
pub fn validate_cache_key(key: &str) -> Result<(), CacheError> {
    if key.is_empty()
        || key.len() > 64
        || !key
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(CacheError::InvalidKey(key.to_owned()));
    }
    Ok(())
}

/// Returns the default platform cache directory (`%LOCALAPPDATA%\NotchiWin\lyrics_cache` on Windows).
#[must_use]
pub fn default_cache_dir() -> PathBuf {
    if let Some(local_app_data) = std::env::var_os("LOCALAPPDATA") {
        if !local_app_data.is_empty() {
            return PathBuf::from(local_app_data)
                .join("NotchiWin")
                .join("lyrics_cache");
        }
    }
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME") {
        if !xdg.is_empty() {
            return PathBuf::from(xdg).join("notchi-win").join("lyrics_cache");
        }
    }
    if let Some(home) = std::env::var_os("HOME") {
        if !home.is_empty() {
            return PathBuf::from(home)
                .join(".cache")
                .join("notchi-win")
                .join("lyrics_cache");
        }
    }
    PathBuf::from("lyrics_cache")
}

/// Storage abstraction for cached lyrics entries and eviction-protected user offsets.
pub trait LyricsCacheStore: Send + Sync + 'static {
    /// Reads a cache entry by validated key.
    fn read(&self, key: &str) -> Option<CacheEntry>;
    /// Persists a cache entry atomically.
    fn write(&self, key: &str, entry: &CacheEntry);
    /// Updates last-access/modification time for LRU tracking.
    fn touch(&self, key: &str);
    /// Evicts oldest cache entries down to `prune_target_bytes` (never touching `user_offsets.json`).
    fn prune(&self, max_bytes: u64);
    /// Returns persisted per-track offset in deciseconds (`[-300, +300]`).
    fn get_track_offset_ds(&self, track_key: &str) -> i32;
    /// Persists per-track offset in deciseconds (`[-300, +300]`) outside LRU eviction.
    fn set_track_offset_ds(&self, track_key: &str, offset_ds: i32);
    /// Returns persisted global offset in deciseconds (`[-50, +50]`).
    fn get_global_offset_ds(&self) -> i32;
    /// Persists global offset in deciseconds (`[-50, +50]`).
    fn set_global_offset_ds(&self, offset_ds: i32);
}

struct DiskCacheInner {
    writes_since_prune: u32,
    offsets: UserOffsets,
    offsets_loaded: bool,
}

/// Atomic filesystem-backed lyrics cache rooted at a configurable directory.
pub struct DiskCacheStore {
    dir: PathBuf,
    config: CacheConfig,
    state: Mutex<DiskCacheInner>,
}

impl DiskCacheStore {
    /// Opens or initializes a disk cache in `dir`.
    pub fn new(dir: PathBuf, config: CacheConfig) -> Self {
        Self {
            dir,
            config,
            state: Mutex::new(DiskCacheInner {
                writes_since_prune: 0,
                offsets: UserOffsets::default(),
                offsets_loaded: false,
            }),
        }
    }

    /// Returns the cache directory path.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn entry_path(&self, key: &str) -> Result<PathBuf, CacheError> {
        validate_cache_key(key)?;
        Ok(self.dir.join(format!("{key}.json")))
    }

    fn offsets_path(&self) -> PathBuf {
        self.dir.join(USER_OFFSETS_FILENAME)
    }

    fn ensure_offsets_loaded(inner: &mut DiskCacheInner, path: &Path) {
        if inner.offsets_loaded {
            return;
        }
        inner.offsets_loaded = true;
        if let Ok(bytes) = fs::read(path) {
            if let Ok(mut parsed) = serde_json::from_slice::<UserOffsets>(&bytes) {
                parsed.global_offset_ds = UserOffsets::clamp_global_ds(parsed.global_offset_ds);
                for v in parsed.tracks.values_mut() {
                    *v = UserOffsets::clamp_track_ds(*v);
                }
                inner.offsets = parsed;
            }
        }
    }

    /// Writes `bytes` atomically via `.tmp` sibling + `sync_all` + `rename`.
    fn atomic_write(&self, target: &Path, bytes: &[u8]) -> Result<(), CacheError> {
        fs::create_dir_all(&self.dir).map_err(|e| CacheError::Io(e.to_string()))?;
        let file_name = target
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("entry");
        let tmp_path = self
            .dir
            .join(format!("{file_name}.{}.tmp", std::process::id()));
        let mut file = fs::File::create(&tmp_path).map_err(|e| CacheError::Io(e.to_string()))?;
        if let Err(e) = file.write_all(bytes).and_then(|()| file.sync_all()) {
            let _ = fs::remove_file(&tmp_path);
            return Err(CacheError::Io(e.to_string()));
        }
        drop(file);
        if let Err(e) = fs::rename(&tmp_path, target) {
            let _ = fs::remove_file(&tmp_path);
            return Err(CacheError::Io(e.to_string()));
        }
        Ok(())
    }

    fn prune_internal(&self, max_bytes: u64, target_bytes: u64) {
        let Ok(read_dir) = fs::read_dir(&self.dir) else {
            return;
        };
        let mut files: Vec<(PathBuf, u64, SystemTime)> = Vec::new();
        let mut total: u64 = 0;

        for item in read_dir.flatten() {
            let path = item.path();
            let name = item.file_name();
            let name_str = name.to_string_lossy();
            // Never touch user_offsets.json (eviction-protected!).
            if name_str == USER_OFFSETS_FILENAME {
                continue;
            }
            if name_str.ends_with(".tmp") {
                let _ = fs::remove_file(&path);
                continue;
            }
            if !name_str.ends_with(".json") {
                continue;
            }
            let Ok(meta) = item.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let len = meta.len();
            let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
            total = total.saturating_add(len);
            files.push((path, len, mtime));
        }

        if total <= max_bytes {
            return;
        }
        files.sort_by_key(|(_, _, mtime)| *mtime);
        for (path, len, _) in files {
            if total <= target_bytes {
                break;
            }
            if fs::remove_file(&path).is_ok() {
                total = total.saturating_sub(len);
            }
        }
    }
}

impl LyricsCacheStore for DiskCacheStore {
    fn read(&self, key: &str) -> Option<CacheEntry> {
        let path = self.entry_path(key).ok()?;
        let bytes = fs::read(path).ok()?;
        serde_json::from_slice::<CacheEntry>(&bytes).ok()
    }

    fn write(&self, key: &str, entry: &CacheEntry) {
        let Ok(path) = self.entry_path(key) else {
            return;
        };
        let Ok(bytes) = serde_json::to_vec(entry) else {
            return;
        };
        if self.atomic_write(&path, &bytes).is_err() {
            return;
        }
        let should_prune = if let Ok(mut guard) = self.state.lock() {
            guard.writes_since_prune = guard.writes_since_prune.saturating_add(1);
            if guard.writes_since_prune >= PRUNE_EVERY_WRITES {
                guard.writes_since_prune = 0;
                true
            } else {
                false
            }
        } else {
            false
        };
        if should_prune {
            self.prune(self.config.max_bytes);
        }
    }

    fn touch(&self, key: &str) {
        let Ok(path) = self.entry_path(key) else {
            return;
        };
        if let Ok(file) = fs::OpenOptions::new().write(true).open(&path) {
            let _ = file.set_modified(SystemTime::now());
        }
    }

    fn prune(&self, max_bytes: u64) {
        let target = if max_bytes == self.config.max_bytes {
            self.config.prune_target_bytes.min(max_bytes)
        } else {
            (max_bytes * 4) / 5
        };
        self.prune_internal(max_bytes, target);
    }

    fn get_track_offset_ds(&self, track_key: &str) -> i32 {
        let Ok(mut guard) = self.state.lock() else {
            return 0;
        };
        Self::ensure_offsets_loaded(&mut guard, &self.offsets_path());
        guard.offsets.tracks.get(track_key).copied().unwrap_or(0)
    }

    fn set_track_offset_ds(&self, track_key: &str, offset_ds: i32) {
        let clamped = UserOffsets::clamp_track_ds(offset_ds);
        let serialized = {
            let Ok(mut guard) = self.state.lock() else {
                return;
            };
            Self::ensure_offsets_loaded(&mut guard, &self.offsets_path());
            if clamped == 0 {
                guard.offsets.tracks.remove(track_key);
            } else {
                guard.offsets.tracks.insert(track_key.to_owned(), clamped);
            }
            serde_json::to_vec(&guard.offsets).ok()
        };
        if let Some(bytes) = serialized {
            let _ = self.atomic_write(&self.offsets_path(), &bytes);
        }
    }

    fn get_global_offset_ds(&self) -> i32 {
        let Ok(mut guard) = self.state.lock() else {
            return 0;
        };
        Self::ensure_offsets_loaded(&mut guard, &self.offsets_path());
        guard.offsets.global_offset_ds
    }

    fn set_global_offset_ds(&self, offset_ds: i32) {
        let clamped = UserOffsets::clamp_global_ds(offset_ds);
        let serialized = {
            let Ok(mut guard) = self.state.lock() else {
                return;
            };
            Self::ensure_offsets_loaded(&mut guard, &self.offsets_path());
            guard.offsets.global_offset_ds = clamped;
            serde_json::to_vec(&guard.offsets).ok()
        };
        if let Some(bytes) = serialized {
            let _ = self.atomic_write(&self.offsets_path(), &bytes);
        }
    }
}

struct MemCacheInner {
    entries: BTreeMap<String, (u64, CacheEntry)>,
    seq: u64,
    offsets: UserOffsets,
}

/// Deterministic in-memory cache store for headless Linux unit tests.
pub struct InMemoryCacheStore {
    inner: Mutex<MemCacheInner>,
}

impl InMemoryCacheStore {
    /// Creates an empty in-memory cache store.
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(MemCacheInner {
                entries: BTreeMap::new(),
                seq: 0,
                offsets: UserOffsets::default(),
            }),
        }
    }

    /// Returns the current number of cached entries.
    #[must_use]
    pub fn len(&self) -> usize {
        self.inner.lock().map(|g| g.entries.len()).unwrap_or(0)
    }

    /// Returns `true` if no entries are cached.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Default for InMemoryCacheStore {
    fn default() -> Self {
        Self::new()
    }
}

impl LyricsCacheStore for InMemoryCacheStore {
    fn read(&self, key: &str) -> Option<CacheEntry> {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.entries.get(key).map(|(_, e)| e.clone()))
    }

    fn write(&self, key: &str, entry: &CacheEntry) {
        if let Ok(mut g) = self.inner.lock() {
            g.seq = g.seq.saturating_add(1);
            let seq = g.seq;
            g.entries.insert(key.to_owned(), (seq, entry.clone()));
        }
    }

    fn touch(&self, key: &str) {
        if let Ok(mut g) = self.inner.lock() {
            g.seq = g.seq.saturating_add(1);
            let seq = g.seq;
            if let Some((old_seq, _)) = g.entries.get_mut(key) {
                *old_seq = seq;
            }
        }
    }

    fn prune(&self, max_bytes: u64) {
        if let Ok(mut g) = self.inner.lock() {
            let mut items: Vec<(String, u64, u64)> = g
                .entries
                .iter()
                .map(|(k, (seq, e))| {
                    let sz = serde_json::to_vec(e).map(|b| b.len() as u64).unwrap_or(0);
                    (k.clone(), *seq, sz)
                })
                .collect();
            let mut total: u64 = items.iter().map(|(_, _, sz)| *sz).sum();
            if total <= max_bytes {
                return;
            }
            let target = (max_bytes * 4) / 5;
            items.sort_by_key(|(_, seq, _)| *seq);
            for (k, _, sz) in items {
                if total <= target {
                    break;
                }
                g.entries.remove(&k);
                total = total.saturating_sub(sz);
            }
        }
    }

    fn get_track_offset_ds(&self, track_key: &str) -> i32 {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.offsets.tracks.get(track_key).copied())
            .unwrap_or(0)
    }

    fn set_track_offset_ds(&self, track_key: &str, offset_ds: i32) {
        if let Ok(mut g) = self.inner.lock() {
            let clamped = UserOffsets::clamp_track_ds(offset_ds);
            if clamped == 0 {
                g.offsets.tracks.remove(track_key);
            } else {
                g.offsets.tracks.insert(track_key.to_owned(), clamped);
            }
        }
    }

    fn get_global_offset_ds(&self) -> i32 {
        self.inner
            .lock()
            .ok()
            .map(|g| g.offsets.global_offset_ds)
            .unwrap_or(0)
    }

    fn set_global_offset_ds(&self, offset_ds: i32) {
        if let Ok(mut g) = self.inner.lock() {
            g.offsets.global_offset_ds = UserOffsets::clamp_global_ds(offset_ds);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_cache_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "notchi_lyrics_cache_{label}_{}_{nanos}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        dir
    }

    fn sample_entry(fetched_at_s: i64, not_found: bool, pad: usize) -> CacheEntry {
        CacheEntry {
            v: CACHE_SCHEMA_VERSION,
            lookup: CACHE_LOOKUP_REVISION,
            fetched_at_s,
            not_found,
            source: LyricSource::LrcLib,
            instrumental: false,
            plain_only: false,
            raw_synced: Some(format!("[00:01.00]{}", "x".repeat(pad))),
            raw_plain: None,
            raw_lyricsfile: None,
            track_name: "Song".to_owned(),
            artist_name: "Artist".to_owned(),
            album_name: String::new(),
            duration_s: Some(200.0),
            offtopic_segments: vec![],
        }
    }

    #[test]
    fn cache_key_is_sha256_hex_and_rejects_traversal() {
        let k1 = compute_cache_key(
            "audio",
            "",
            SpeedVariant::Normal,
            "Sơn Tùng M-TP",
            "Lạc Trôi",
            Some(233.2),
        );
        let k2 = compute_cache_key(
            "audio",
            "",
            SpeedVariant::Normal,
            "SON TUNG M-TP",
            "LAC TROI",
            Some(233.0),
        );
        assert_eq!(k1.len(), 32);
        assert_eq!(k1, k2);
        assert!(validate_cache_key(&k1).is_ok());
        assert!(validate_cache_key("../escape").is_err());
        assert!(validate_cache_key("UPPERHEX0123456789").is_err());
    }

    #[test]
    fn ttl_and_future_clock_skew_guard() {
        let cfg = CacheConfig::default();
        let now = 1_700_000_000;
        assert!(sample_entry(now - 100, false, 1).is_fresh(now, &cfg));
        assert!(!sample_entry(now - POSITIVE_TTL_S - 1, false, 1).is_fresh(now, &cfg));
        assert!(sample_entry(now - NEGATIVE_TTL_S + 10, true, 1).is_fresh(now, &cfg));
        assert!(!sample_entry(now - NEGATIVE_TTL_S - 1, true, 1).is_fresh(now, &cfg));
        assert!(!sample_entry(now + FUTURE_SKEW_GUARD_S + 10, false, 1).is_fresh(now, &cfg));
    }

    #[test]
    fn disk_cache_lru_eviction_protects_user_offsets_and_removes_tmp() {
        let dir = temp_cache_dir("evict");
        let cfg = CacheConfig {
            max_bytes: 700,
            prune_target_bytes: 400,
            ..Default::default()
        };
        let store = DiskCacheStore::new(dir.clone(), cfg);
        store.set_track_offset_ds("my\u{01}track", 264);
        store.set_global_offset_ds(-15);
        assert_eq!(store.get_track_offset_ds("my\u{01}track"), 264);
        assert_eq!(store.get_global_offset_ds(), -15);
        // Clamp checks
        store.set_track_offset_ds("clamped", 999);
        assert_eq!(store.get_track_offset_ds("clamped"), 300);
        store.set_global_offset_ds(-999);
        assert_eq!(store.get_global_offset_ds(), -50);

        let k1 = compute_cache_key("audio", "", SpeedVariant::Normal, "a", "one", Some(100.0));
        let k2 = compute_cache_key("audio", "", SpeedVariant::Normal, "a", "two", Some(101.0));
        let k3 = compute_cache_key("audio", "", SpeedVariant::Normal, "a", "three", Some(102.0));
        store.write(&k1, &sample_entry(100, false, 200));
        std::thread::sleep(std::time::Duration::from_millis(15));
        store.write(&k2, &sample_entry(100, false, 200));
        std::thread::sleep(std::time::Duration::from_millis(15));
        store.write(&k3, &sample_entry(100, false, 200));
        let _ = fs::write(dir.join("stale.tmp"), b"leftover");

        store.prune(700);
        assert!(store.read(&k1).is_none());
        assert!(!dir.join("stale.tmp").exists());
        assert!(dir.join(USER_OFFSETS_FILENAME).exists());

        // Reload fresh store to prove persistence across restarts.
        let reloaded = DiskCacheStore::new(dir.clone(), CacheConfig::default());
        assert_eq!(reloaded.get_track_offset_ds("my\u{01}track"), 264);
        assert_eq!(reloaded.get_track_offset_ds("clamped"), 300);
        assert_eq!(reloaded.get_global_offset_ds(), -50);
        let _ = fs::remove_dir_all(&dir);
    }
}
