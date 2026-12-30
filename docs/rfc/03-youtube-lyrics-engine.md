# RFC 03 — YouTube & Windows Media Synchronized Lyrics Engine

- **Author:** `arch-media` (YouTube & Windows Media Lyrics Engine Architect)
- **Status:** Round 3A Amended (Converged for Round 3B Vote)
- **Target Crates:** `notchi-lyrics` (OS-agnostic, 100% Linux-testable) + shared DTOs in `notchi-protocol` + thin `#[cfg(windows)]` SMTC/window adapters in `notchi-win`
- **Primary References:**
  - `toolbykien/NotchNeik` (MIT), verified at commit `3a256b6804c68b80158672b139ea84d2dd0d8fb0`
  - LRCLIB API Documentation (`https://lrclib.net/docs`, checked 2026-12-30)
  - SponsorBlock K-Anonymity Wiki (`https://github.com/ajayyy/SponsorBlock/wiki/K-Anonymity`)
  - `yt-dlp` PO Token & TimedText HTTP 429 issues (`#13075`, `#13770`, `#13831`, `#17406`, `#18244`)
  - `ureq` 3.6.1 crate docs (`https://crates.io/crates/ureq`) and `aws-lc-rs#512` / `ring#1363`
  - Akamai Research on Windows UI Automation browser-URL inspection (2024-12-11)

---

## Executive Summary & Architecture Overview

`notchi-win` fuses live synchronized lyrics from `NotchNeik` into a Windows 10/11 desktop notch built primarily for Antigravity and OpenCode. Because `notchi-win` is developed and CI-tested on Linux (`x86_64-unknown-linux-gnu`) and cross-compiled to `x86_64-pc-windows-gnu`, **all lyrics parsing, query normalization, lookup orchestration, caching, SponsorBlock interval math, and 60fps timeline interpolation MUST live in the OS-agnostic `notchi-lyrics` crate**, separated from Win32 GSMTC (`Windows.Media.Control`) and window-focusing code by explicit traits.

```mermaid
flowchart LR
    subgraph Win32 ["notchi-win (#[cfg(windows)])"]
        SMTC["GSMTC Session Worker<br/>(MTA thread, coalesced 50/100ms)"]
        WinFocus["WindowLocator<br/>(EnumWindows + bounded UIA Tab Focus)"]
        OptUrl["Optional VideoIdResolver<br/>(Post-v1 Native Messaging / Opt-in UIA / API v3)"]
    end

    subgraph Core ["notchi-lyrics (OS-agnostic, Linux-testable)"]
        NP["Browser/PWA Classifier<br/>worth_lookup + is_wide_art"]
        Norm["O(n) Title Normalizer<br/>& Multi-Hypothesis Parser"]
        Orch["LyricsService Worker<br/>(Single-slot Coalescing + Breaker)"]
        Cache["Atomic Disk Cache<br/>(5 MiB LRU, 14d/3d TTL, Offset ds)"]
        SB["SponsorBlock Resolver<br/>(4-hex SHA-256 Prefix)"]
        TL["PlaybackTimeline + LyricClock<br/>(60fps Drift/Stall/Karaoke)"]
        HTTP["HttpTransport Trait<br/>(ureq =3.6.1 + rustls =0.23.49 / ring)"]
    end

    SMTC -->|"MediaSnapshot"| NP
    NP --> Norm
    Norm --> Orch
    OptUrl -.->|"Option<VideoId>"| Orch
    Orch <--> Cache
    Orch --> HTTP
    HTTP -->|"1. Primary"| LRCLIB["LRCLIB API<br/>(/api/get, /api/search, v2 beta)"]
    HTTP -->|"2. Opt-in (default OFF)"| NetEase["NetEase API<br/>(YRC + LRC + tlyric)"]
    HTTP -->|"3. VideoId only"| SBAPI["SponsorBlock API<br/>(skipSegments/{prefix4})"]
    HTTP -.->|"4. Exp. opt-in + VideoId"| YT["YouTube TimedText<br/>(single-shot json3, no bypass)"]
    SBAPI --> SB
    SB --> Orch
    SMTC -->|"TimelineSnapshot"| TL
    Orch -->|"Lyrics"| TL
    TL -->|"ActiveLyricFrame"| UI["notchi-ui"]
    UI -->|"SeekLine(idx)"| Orch
    Orch -->|"Offset-compensated Seek"| SMTC
    UI -->|"FocusMediaWindow"| WinFocus
```

### Top Design Motions (Amended Round 3A)

- **`M3.1` Privacy-first NetEase default OFF:** Unlike `NotchNeik` (which defaults `netease = true` in `app/src/services/lyrics.rs:148`), `notchi-win` defaults NetEase fallback **OFF** (`false`) because NetEase receives cleartext `(artist, title)` queries over a Chinese third-party API without k-anonymity.
- **`M3.2` Zero HTML scraping, zero PO-token bypass, zero loopback `Origin` weakening:** Reject `NotchNeik`'s `youtube.com/results` HTML scraping (`app/src/services/lyrics.rs:490-514`) and prohibit PO-token/cookie/CAPTCHA bypasses. **Defer** the optional MV3 Companion Extension to **post-v1 via Chrome/Edge Native Messaging Host** (pinned `allowed_origins`, stdio JSON, zero TCP port, zero `ipc.json` exposure — do **NOT** allow `Origin: chrome-extension://` on `/v1/event`!). Keep `IUIAutomation` address-bar inspection strictly opt-in (default OFF) due to EDR heuristics and background-tab failure; keep TimedText single-shot experimental opt-in OFF only with known `video_id`.
- **`M3.3` Per-track persisted manual sync offset (`i32` deciseconds, `0.1s` ticks):** Store `track_offset_ds: i32` (`±300` = `±30.0s`) outside LRU eviction alongside `global_offset_ds: i32` (`±50` = `±5.0s`). UI primary buttons step `±5` (`±0.5s`); `Shift+Click`/wheel steps `±1` (`±0.1s`). Unified sign: `+Xs = delay lyrics`, so SponsorBlock MV intro displays **`MV +26.4s`** (hidden when `0.0`), and click-to-seek (`SeekLine(idx)`) **adds active offset** before calling SMTC `seek`.
- **`M3.4` Pure-Rust `HttpTransport` trait using pinned `ureq = "=3.6.1"` + `rustls = "=0.23.49"` + `ring = "=0.17.14"`:** Zero `openssl-sys`, zero `aws-lc-rs`, zero `curl.exe` subprocess fallback, zero `rand` crate (SplitMix64 jitter). Unify `sha2 = "=0.11.3"` and `image = "=0.25.10"` (`["png","jpeg","webp","bmp"]`, `4 MiB` / `2048×2048` / `16 MiB` alloc). MinGW `-win32` vs `-posix` (`-Wl,-Bstatic -lwinpthread`) decided by Milestone 0 Gate 4 `objdump -p` spike.
- **`M3.5` Strict `O(n)` normalization + shared Vietnamese diacritic-folding fallback tier:** Replace `NotchNeik`'s `continue 'groups` loop (`O(n^2)` worst case) with a single-pass stack scanner (`MAX_TITLE_BYTES = 512`) and share `fold_vietnamese_ascii` + `BROWSER_STEMS` + `strip_invisible_format_chars` in `notchi-protocol` so unaccented YouTube MV titles (`SON TUNG M-TP`) match accented LRCLIB records (`Sơn Tùng M-TP`).
- **`M3.6` LRCLIB v2 beta support & jittered `Retry-After`:** Honor `lrclib.net/docs` (2026) rate tiers (`~90 req/min/IP` with identified `User-Agent`), add `0–30%` SplitMix64 jitter on `Retry-After`, and support lightweight `GET /api/v2/search` + `GET /api/get/{id}` behind a beta toggle with v1 fallback.
- **`M3.7` Named `Utf16Span`, full UI snapshot fields & `FrameDemand::WakeAt`:** Expose `byte_range: (usize, usize)` + `utf16_span: Utf16Span { start, len }`, `line_text`, `next_line_text`, `is_instrumental_break`, `is_buffering`, `source: LyricSource`, `mv_shifted`, `offtopic_total_s`, `is_wide_art`, `art_color_rgb`, and `next_wakeup_s` feeding `notchi-ui`'s `FrameDemand::WakeAt { deadline_mono_s }` for 0% CPU collapsed pill mode.

---

## 1. Windows SMTC Extraction, Browser/PWA Classification & Tab Focusing

### 1.1 Theoretical Proof

1. **GSMTC Information Bound:** Windows Runtime `GlobalSystemMediaTransportControlsSessionMediaProperties` exposes only scalar display metadata (`Title`, `Artist`, `AlbumArtist`, `AlbumTitle`, `Genres`, `PlaybackType`, `Subtitle`, `TrackNumber`, `AlbumTrackCount`) and an opaque thumbnail stream (`IRandomAccessStreamReference`). It carries **no URL, no tab ID, and no YouTube `video_id`** (entropy = 0 bits regarding URL). Therefore, URL-dependent features (SponsorBlock, TimedText) **cannot** be derived purely from SMTC without an auxiliary channel (Section 3.4).
2. **Coalesced Worker Latency & CPU Bound:** Event bursts on track change fire `CurrentSessionChanged`, `SessionsChanged`, `PlaybackInfoChanged`, `MediaPropertiesChanged`, and `TimelinePropertiesChanged` within `< 20 ms`. Coalescing with delay $d_{\text{coal}} = 50\text{ ms}$ and floor interval $d_{\min} = 100\text{ ms}$ strictly caps SMTC COM cross-process IPC reads to $\le 10\text{ reads/s}$ worst case and $0\%$ CPU while blocked on `mpsc::Receiver::recv()`. Bounded async waits ($T_{\text{op}} = 2\text{ s}$) prevent a hung player process from deadlocking the worker or UI thread.
3. **Aspect-Ratio Classification Bound:** Album art covers are $1{:}1$ ($r = 1.0$) or slightly vertical ($r < 1.0$). YouTube video thumbnails are $4{:}3$ ($r = 1.333$) or $16{:}9$ ($r = 1.778$) (scaled Edge thumbnails such as $150 \times 83$ give $r = 1.807$; $110 \times 62$ gives $r = 1.774$). Setting threshold $R_{\text{vid}} = 1.25$ places the decision boundary at the midpoint between $1.0$ and $1.333$ with $25\%$ margin above square art and $6.25\%$ margin below $4{:}3$ video thumbnails.
4. **Notification-Blip Rejection Bound:** Rejecting sessions with $0 < d < 45\text{ s}$ or empty artist with no title separator (`" - "`, `" – "`, `" — "`, `"|"`) eliminates short notification audio (e.g., WhatsApp Web 2–10s clips, Discord chimes, YouTube Shorts under 45s) while admitting $100\%$ of standard tracks where duration is either $\ge 45\text{ s}$ or not yet reported (`None`).
5. **Grace-Period Hysteresis:** Track transitions transiently emit empty sessions or empty titles for $100\text{–}800\text{ ms}$. A grace timer of $T_{\text{grace}} = 1.5\text{ s}$ ensures zero UI flicker for gaps $\le 1.5\text{ s}$ while clearing dead sessions deterministically at $t_0 + 1.5\text{ s}$.

### 1.2 Practical Proof

Every rule below is verified directly against `toolbykien/NotchNeik` (commit `3a256b68`):

- **GSMTC MTA worker & coalescing:** `app/src/services/media.rs:48-95` defines `COALESCE = 50ms`, `MIN_INTERVAL = 100ms`, `OP_TIMEOUT = 2s`, `CONNECT_TIMEOUT = 5s`, `RESYNC_AFTER_CMD = 1200ms`, `NO_ART_AFTER = 1500ms`, `MAX_LENGTH_S = 7 * 86_400.0` (filters livestream `i64::MAX` durations), `SEEK_RECHECK = 300ms`, `PROPS_RETRIES = 3`, `ART_READS_PER_TRACK = 3`, `ART_MAX_BYTES = 16 MiB`, `TICKS_PER_S = 10_000_000.0`, `MAX_SNAPSHOT_AGE_TICKS = 3600s`, `POSITION_TOLERANCE_S = 0.35s`.
- **Track identity excludes album:** `app/src/state.rs:132-134` (`MediaSession::make_track_key`) uses `format!("{}\u{1}{}", title.trim(), artist.trim())`, ignoring `album` because YouTube Music emits `AlbumTitle` slightly after `Title`/`Artist`, which otherwise double-triggers lyrics lookup and art decoding.
- **Browser & PWA AUMID detection:** `core/src/media/nowplaying.rs:62-86` detects `["chrome", "msedge", "microsoftedge", "brave", "opera", "firefox", "vivaldi"]` plus Firefox's 16-hex-digit installation-path hash (`is_firefox_hash`), while returning `false` for `_crx_` PWAs (such as YouTube Music PWA `Chrome._crx_cinhimbnkkaeohfgghhklpknlkffjgod`, `app/src/services/media.rs:1522`) because PWAs report clean `(artist, title)` metadata instead of noisy video titles.
- **Wide-art detection:** `core/src/media/nowplaying.rs:32-48` (`VIDEO_ART_RATIO = 1.25`, `is_wide_art`, `media_kind`). Chromium always reports `MediaPlaybackType::Music` even for YouTube videos, so inspecting thumbnail aspect ratio is mandatory.
- **Notification-blip filter:** `core/src/media/lyrics_lookup.rs:44-56` (`MIN_SONG_S = 45.0`, `worth_lookup`). Verified test cases include `"(29) WhatsApp"` (`Some(10.0)` → rejected) and `"Queen - Bohemian Rhapsody"` (`artist = ""`, `None` → accepted).
- **Session selection & stall detection:** `app/src/services/media.rs:1443-1471` (`session_actively_playing` rejects `rate <= 0.0` or `pos_s >= dur_s - 0.35`; `pick_session` prefers current if playing, else previous if playing, else first playing, never dead sessions).
- **Window & tab focusing:** `core/src/media/nowplaying.rs:100-141` (`pick_window`, `site_from_window_title` — note line 384 proves Microsoft Edge inserts `\u{200b}` zero-width space inside `"Microsoft\u{200b} Edge"`!). `app/src/platform/shell.rs:149-297` (`show_media_window`, `has_audio_indicator` covering English/Vietnamese `"đang phát âm thanh"`/Spanish, `pick_tab_index`, `select_browser_tab` via UIA `UIA_TabItemControlTypeId`, `DWMWA_CLOAKED` and `WS_EX_TOPMOST` PiP deprioritization via `aside`).
- **Missing browser forks in NotchNeik:** `core/src/media/timeline.rs:68` notes Zen browser (Gecko fork) sends blank durations mid-track, yet `"zen"` and `"arc"` are absent from `BROWSERS` (`nowplaying.rs:81`). Also `app/src/services/media.rs:1525-1539` omits `vivaldi`, `zen`, `arc`, `floorp`, and `librewolf` from `KNOWN_APPS`.

### 1.3 Competing Alternatives Evaluated

| Option | Approach | Pros | Cons | Verdict |
|---|---|---|---|---|
| **A. Dedicated MTA Worker + Event Subscriptions (NotchNeik pattern)** | One background `COINIT_MULTITHREADED` thread owns `SessionManager`, coalesced 50/100ms, 2s op timeouts, `0%` idle CPU | Zero UI stalls; resilient to hung players; handles WinRT callbacks cleanly | ~400 LOC Win32/WinRT adapter; COM apartment lifecycle care | **Selected** |
| **B. Periodic Polling on UI/Timer Thread (500ms)** | Call `GetTimelineProperties()` + `TryGetMediaPropertiesAsync()` on timer | Simpler code, no callback tokens | Stalls UI if player IPC hangs; misses rapid pause/seek; wakes CPU continuously | Rejected |
| **C. Browser-Extension-Only (drop SMTC)** | Only track Chrome/Edge/Firefox via MV3 extension | Exact video ID & `currentTime` | Misses Spotify Desktop, VLC, Apple Music, Media Player, YouTube Music Desktop; requires store/side-load install | Rejected (used only as optional Tier A enhancer) |

### 1.4 Concrete Proposed Specification

- **Browser list (shared via `notchi-protocol`):**
  - `BROWSER_STEMS = ["chrome", "msedge", "microsoftedge", "brave", "opera", "firefox", "vivaldi", "zen", "arc", "librewolf", "waterfox", "floorp"]`.
  - `is_firefox_hash(id)`: `id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit())`.
  - `is_browser(app_id)`: returns `false` if lowercased `app_id` contains `"_crx_"`, else `is_firefox_hash(&id) || BROWSER_STEMS.iter().any(|b| id.contains(b))`.
  - `is_browser_or_pwa(app_id)`: `is_browser(app_id) || app_id.to_ascii_lowercase().contains("_crx_")` — used **only** for `playback_rate == 0.0` buffering detection!
  - Share `strip_invisible_format_chars(&str)` in `notchi-protocol` (strips `\u{200b}`, `\u{200c}`, `\u{200d}`, `\u{feff}`) before window-title matching in `site_from_window_title` and `pick_window`.
- **Track key:** `make_track_key(title, artist)` = SHA-256 or `\u{01}`-delimited trimmed `(title, artist)` **excluding `album`**.
- **Art decoding bound (aligned with RFC-05 & RFC-04):** `ART_MAX_BYTES = 4 MiB` (inline SMTC stream only — **zero remote `i.ytimg.com` / `lh3.googleusercontent.com` fetching in MVP!**), `image = "=0.25.10"` with pure-Rust `features = ["png", "jpeg", "webp", "bmp"]` (Chromium/YouTube SMTC thumbnails frequently arrive as WebP!). Enforce `image::Limits`: `max_image_width = 2048`, `max_image_height = 2048`, `max_alloc = 16 MiB` and sniff `into_dimensions()` before decode. Downsample wide MV art immediately to `<= 180 px` short edge (`<= 240 px` at `>= 200%` DPI; `<= 320 px` long edge for `16:9`, cutting texture RAM to `~230 KiB`!).
- **Tab focusing (`WindowLocator::focus_media_window`):**
  1. `EnumWindows` (skipping own PID, invisible, owned, `WS_EX_TOOLWINDOW`), sorting `DWMWA_CLOAKED != 0` and `WS_EX_TOPMOST` (PiP) last.
  2. Match via `pick_window(windows, app_id, media_title)` (exact `app_id` / `_crx_` equality first so a PWA never matches the parent browser window!).
  3. Restore if `IsIconic` (`ShowWindowAsync(hwnd, SW_RESTORE)` — never synchronous `ShowWindow` on foreign windows!), grant `AllowSetForegroundWindow(target_pid)` (scoped to winning PID, never `ASFW_ANY`!), focus `GetLastActivePopup` with `SetForegroundWindow`.
  4. If `is_browser(app_id)`, spawn a bounded worker (`MAX_IN_FLIGHT = 8`) running UIA `UIA_TabItemControlTypeId` **only on explicit user click** (never in background polling!) with **`ConnectionTimeout <= 400 ms`**, **`TransactionTimeout <= 400 ms`**, **`UIA_CacheRequest`** (avoiding per-tab cross-process IPC round-trips!), and `TreeScope_Descendants`, scoring `(title_match, audio_match)` = `3 > 2 > 1 > 0` (`playing audio`, `audio playing`, `sound playing`, `đang phát âm thanh`, `reproduciendo audio`).
- **Grace & filter constants:** `MIN_SONG_S = 45.0`, `NOTHING_GRACE_S = 1.5`, `UNTITLED_GRACE_S = 1.5`, `NO_ART_AFTER = 1.5s`, `MAX_LENGTH_S = 7 * 86_400.0`, `POSITION_TOLERANCE_S = 0.35s`.

---

## 2. Noisy YouTube Title Normalization & Multi-Hypothesis Parser

### 2.1 Theoretical Proof

1. **Worst-Case Time Complexity (ReDoS Elimination):**
   - `NotchNeik`'s `strip_decorations` (`core/src/media/lrclib.rs:702-718`) uses a labeled `loop { ... continue 'groups; }` that restarts from the end of `out` after each bracket removal. On adversarial input `"(mv) ".repeat(k)` (length $n = 5k$), each iteration removes 5 bytes and rescans the remainder, taking $\Theta(n^2)$ time.
   - **Fix:** Truncate input at a UTF-8 char boundary to `MAX_TITLE_BYTES = 512` (and `MAX_ARTIST_BYTES = 256`), then run a **single-pass stack-based bracket matcher** supporting `(...)`, `[...]`, `【...】`, and `（...）`: each byte is pushed/popped at most once, yielding strict **$O(n)$ worst-case time** and $O(n)$ space with **zero regex engine** (provably immune to catastrophic backtracking / ReDoS).
2. **UTF-8 Case-Folding Safety:**
   - Unicode `.to_lowercase()` is NOT byte-length preserving (e.g., Turkish `İ` `U+0130` expands `2 -> 3` bytes; Kelvin sign `K` `U+212A` shrinks `3 -> 1` bytes). Indexing the original `&str` with offsets from a lowercased copy causes panics.
   - **Invariant:** All slice-cutting index searches (`feat.`, `ft.`, `(with `, `NOISE_TAILS`, ` - Remastered`) use **ASCII-only byte comparisons** (`eq_ignore_ascii_case`), guaranteeing every byte index is a valid UTF-8 char boundary of the original string.
3. **Hypothesis Space Bound:**
   - For a split title `(left, right)` and optional channel `artist`, `title_guesses` produces at most **4 unique `(artist, title)` hypotheses**: `[(left, right), (right, left), (artist, left), (artist, right)]`, deduplicated and capped at `MAX_GUESSES = 4`. Combined with `Get { with_album }`, `Get`, `Search`, `SearchTitle`, total LRCLIB requests for a worst-case uncached browser track are bounded by **$2 + 1 + 1 + 4 = 8$ sequential requests** (typically $1\text{–}2$ on hit).
4. **Vietnamese Diacritic Matching Recall vs Precision:**
   - Let $F_{\text{exact}}(s)$ retain Unicode alphanumeric chars (preserving Vietnamese tones `á, à, ả, ã, ạ, đ, ơ, ư`), and let $F_{\text{ascii}}(s)$ apply `đ/Đ -> d` + Unicode NFD decomposition stripping combining marks `U+0300..=U+036F`.
   - Score $F_{\text{exact}}$ at full weight (`40` exact title / `35 * overlap` fuzzy) and $F_{\text{ascii}}$ only when $F_{\text{exact}}$ misses, with a small penalty (`-4` points, e.g., `36` exact / `31 * overlap`) and **requiring artist agreement + duration fit**. Thus `"má"` vs `"ma"` never collides when proper diacritics exist, while `"SON TUNG M-TP | SUPERCAR"` still matches `"Sơn Tùng M-TP - SUPERCAR"`.

### 2.2 Practical Proof

Verified against `toolbykien/NotchNeik`:

- **Channel suffix stripping:** `lrclib.rs:386-390` strips `" - Topic"`, `"VEVO"`, `"Vevo"`, `" Official"` (should also strip case-insensitively `" - official"`, `" music"` only when matching `names_artist`).
- **Separators & pipes:** `lrclib.rs:87, 504-527` splits on `"|"`, `" - "`, `" \u{2013} "` (en dash), `" \u{2014} "` (em dash). Pipe segments matching `is_pipe_noise` (`"album ..."`, `"ep ..."`, `"track ..."`, `"prod ..."`, `"ost"`, `"mv"`, `"teaser"`, `"trailer"`, `"nhạc phim"`, `"nhac phim"`) are stripped first (`lrclib.rs:682-697`). Verified Vietnamese fixtures in `lrclib.rs:1042-1088`:
  - `"JACK - J97 | NGƯỜI DƯNG | Album TAM THÁI TỬ - Track No.2"` → `("JACK - J97", "NGƯỜI DƯNG")`
  - `"SƠN TÙNG M-TP | HÃY TRAO CHO ANH ft. Snoop Dogg | Official MV"` → `("SƠN TÙNG M-TP", "HÃY TRAO CHO ANH")`
  - `"Như Một Người Rưng - Chủ Tịch Mai x Giám Đốc Hà | Official M/V"` (`OSAD Official`) → hypothesis includes `("OSAD", "Như Một Người Rưng")`.
- **Subtitle/language noise tags:** `lrclib.rs:551-669` already covers English (`official`, `video`, `lyric`, `lyrics`, `visualizer`, `audio`, `hd`, `hq`, `4k`, `8k`, `mv`, `explicit`, `slowed`, `reverb`, `nightcore`, `daycore`, `sped`, `performance`, `radio`, `edit`), Vietnamese (`vietsub`, `lời bài hát`, `lyrics + vietsub`, `nhạc phim`, `nhac phim`), Thai (`ซับไทย`, `แปลไทย`, `เนื้อเพลง`), Korean (`자막`, `가사`, `해석`, `번역`), CJK (`字幕`, `中字`, `歌詞`, `歌词`, `和訳`, `翻譯`, `翻译`), Indonesian, Spanish, Portuguese, French, Italian, German.
- **Speed variants:** `lrclib.rs:39-63` detects `SpeedVariant::Slowed` (`slowed`, `daycore`, valid ratio `1.04..=1.50`) and `SpeedVariant::SpedUp` (`sped up`, `speed up`, `nightcore`, valid ratio `0.62..=0.96`).
- **Two verified gaps in NotchNeik to fix in `notchi-win`:**
  1. `"karaoke"` is missing from `NOISE_WORDS` and `NOISE_TAILS` (`lrclib.rs:551-669`).
  2. `app/src/services/lyrics.rs:1141-1152` contains `"SON TUNG M-TP | SUPERCAR | OFFICIAL MUSIC VIDEO"` (unaccented!) while `lrclib.rs:1338` uses `"Sơn Tùng M-TP"` (accented!), which fails `fold()` equality!

### 2.3 Competing Alternatives Evaluated

| Option | Approach | Pros | Cons | Verdict |
|---|---|---|---|---|
| **A. Deterministic `O(n)` Scanner + Multi-Hypothesis Parser (no regex)** | Hand-written ASCII-CI/stack bracket stripper + ≤4 guesses + exact/diacritic-folded dual scorer | Zero regex dep (~1 MB smaller binary), provably `O(n)`, UTF-8 panic-proof, handles EN/VI/CJK/TH | Slightly more test fixtures to maintain manually | **Selected** |
| **B. `regex` crate ruleset** | Compiled `LazyLock<Regex>` patterns | Concise rule authoring | Larger binary (+1.2 MB), Unicode boundary bugs with `İ`/`K`, harder multi-language nested bracket stripping | Rejected |
| **C. Local/Cloud LLM Title Cleaner** | Ask LLM to extract `(artist, title)` | Handles arbitrary prose titles | Adds 300–1500ms latency, API cost/key requirement, privacy leak on every song | Rejected |

### 2.4 Concrete Proposed Specification

1. **Pre-sanitization:** Strip control chars + zero-width format chars (`\u{200b}`, `\u{200c}`, `\u{200d}`, `\u{feff}`), truncate at UTF-8 char boundary (`title <= 512 B`, `artist <= 256 B`, `album <= 256 B`).
2. **Detect variant & performance flags BEFORE stripping:**
   - `SpeedVariant::{Normal, Slowed, SpedUp}` from raw title (`slowed`, `daycore`, `sped up`, `speed up`, `nightcore`).
   - `is_live: bool` (if raw title contains `(live`, `[live`, ` - live`, `live at`, `live session`) — **do NOT strip `"Live"` from title on first query** so live LRCLIB records match first; add a stripped-live fallback guess only as a lower-priority hypothesis **flagged `allow_synced_only_if_duration_fits`** (within `±8s`).
   - `is_karaoke: bool` — strip bracketed `[Karaoke]`/`(Karaoke Version)`/`(Beat)`/`(Instrumental)` tags and tail `" karaoke"`/`" karaoke version"` **for lyrics lookup**, since karaoke tracks use standard vocal timestamps (but retain original title in UI display!).
3. **Single-pass `O(n)` bracket stripper:** Push `(open_char, byte_offset)` onto a `Vec` for `(`, `[`, `【`, `（`. On matching close char, inspect slice `inner`; if `is_noise(inner)` (matching `NOISE_WORDS`, `NOISE_PARTS`, `karaoke`, `lyric video`, `official mv`, `4k remaster`, `vietsub`, `beat`), excise range unless excision would leave the string empty.
4. **Channel suffix cleanup:** Strip trailing `" - Topic"`, `"VEVO"` (ASCII-CI), `" Official"`, `" - Official"`, `" Music"` (only when stripping leaves ≥ 2 chars).
5. **Split & hypothesis generation (`normalize_query` + `title_hypotheses`):**
   - Split on `|` first (discarding `is_pipe_noise` segments), else earliest of `" - "`, `" – "`, `" — "`.
   - Note preservation of hyphenated stage names like `"JACK - J97"` and `"Sơn Tùng M-TP"` (no spaces around `-` in `M-TP`; `|` takes precedence over `" - "`!).
   - Generate up to `MAX_GUESSES = 4` deduplicated `(artist, title)` hypotheses with `clean_title` stripping `feat.`/`ft.`/`(with ` (word-start check) and outer quotes (`'...'`, `"..."`, `“...”`, `「...」`).
6. **Dual-tier scoring (`score_candidate`):**
   - Exact folded `title` (`40`) or token overlap `>= 0.60` (`round(overlap * 35)`).
   - Fallback ASCII diacritic-folded via shared **`notchi_protocol::fold_vietnamese_ascii`** (static table: `đ/Đ -> d` + combining-mark strip `U+0300..=U+036F`, zero extra crate, reused by `notchi-ui`'s EN/VI emotion engine!): `-4` penalty, requires artist match (`shares_artist` or exact/folded match).
   - Artist bonus: exact `+30`, `shares_artist` `+25`, substring `+15`.
   - Duration check: `Normal` rejects `|d - playing_s| > 25.0s`; `<= 2.0s` `+25`, `<= 6.0s` `+10`, `> 15.0s` `-10`. `Slowed`/`SpedUp` checks `speed_scale_ratio` (`+15`).
   - Quality bonuses: `SYNCED_BONUS = +20`, `WORD_SYNCED_BONUS = +15`.
   - Minimum threshold: `MIN_SCORE = 40`. Tie-break: `(-|diff_ms|, album_rank)`.
   - Stub rejection: require `>= MIN_LINES (4)` non-empty text lines unless `instrumental == true`.

---

## 3. Multi-Source Lyrics Lookup Pipeline

### 3.1 Theoretical Proof

1. **Cache Hit Rate & API Rate-Limit Bound:**
   - Under Zipfian listening behavior (repeat listens across a library of $N$ tracks with skew $s \approx 1.0$), a 14-day positive TTL + 5 MiB LRU cache (holding $\approx 5\text{ MiB} / 3.5\text{ KiB} \approx 1{,}460$ average JSON entries with LRC + word timings, or $\sim 600$ full `lyricsfile` entries) yields cache hit rates of $70\text{–}90\%$ for active coding sessions.
   - For uncached misses, strict single-threaded sequential pacing with `MIN_GAP = 1.0s` bounds LRCLIB throughput to $\le 60\text{ req/min/IP}$ — **33% below** LRCLIB's identified-client allowance of `~90 req/min/IP` (`lrclib.net/docs`, 2026-12-30).
   - Adding $0\text{–}30\%$ uniform jitter to `Retry-After` delays ($w' = w \cdot (1 + U(0, 0.3))$) prevents thundering-herd retries across NAT/shared-IP fleets.
   - With `breaker_wait(fails, retry_after)` opening on the 2nd consecutive failure (`[60, 120, 300, 900]s` cap), an outage produces at most **2 requests initially**, then **≤ 1 probe per 15 min** in steady state.
2. **LRU Hysteresis Bound:** Pruning from `100%` (`5 MiB`) down to `80%` (`4 MiB`) ensures at least $1\text{ MiB}$ ($\approx 280$ new tracks) of writes before the next directory scan, eliminating thrashing (`PRUNE_EVERY_WRITES = 25`).
3. **SponsorBlock K-Anonymity Bound:** Sending a 4-hex-char SHA-256 prefix leaks exactly 16 bits ($1/65{,}536$ partition of the hash space). Against a corpus of $M$ indexed videos, expected bucket size is $M / 65{,}536$ (e.g., for $M \approx 10^6$ `music_offtopic` videos, $\mathbb{E}[k] \approx 15$ candidates per bucket). Because SponsorBlock returns the same candidate list whether or not the queried video exists in its DB, uncertainty exceeds $1/k$. Disabling skip-count telemetry POSTs prevents leaking the exact `segmentID` (SponsorBlock Wiki explicitly warns skip-counting breaks k-anonymity for skipped videos!).
4. **LRCLIB v2 Payload Reduction:** On a search returning 20 records with full lyrics (~4 KB each = ~80 KB), `GET /api/v2/search` returns only summaries (~150 B each = ~3 KB) followed by one `GET /api/get/{id}` (~4 KB) — a **~91% bandwidth reduction** on multi-hypothesis misses (`80 KB -> 7 KB`).

### 3.2 Practical Proof

- **LRCLIB live API (`https://lrclib.net/docs`, checked 2026-12-30):**
  - Generic UA: `~45 req/min/IP`; Identified `User-Agent`: `~90 req/min/IP`; Registered `Lrclib-App-Id`: `~180 req/min/IP` (`~6,000 req/min` app-wide).
  - `/api/get` matches duration within **`±2s`**; returns `404` if missing.
  - `/api/search` returns max **20 results**, no pagination; `GET /api/v2/search` (beta) returns summary fields (`id`, `trackName`, `artistName`, `albumName`, `duration`, `instrumental`, `hasWordSync`, `hasPlainLyrics`) without lyrics payloads, paired with `GET /api/get/{id}`.
  - `hasWordSync: true` indicates `lyricsfile` YAML v1.0 containing `lines[].words`.
  - Docs mandate sequential requests, honoring `Retry-After`, and adding up to `30%` random jitter. Non-JSON bodies may be returned by edge throttling (must inspect status + `Retry-After` before parsing JSON).
- **NotchNeik reference implementation:**
  - Cache: `core/src/media/lyrics_cache.rs:13-56` (`POSITIVE_TTL_S = 14d`, `NEGATIVE_TTL_S = 3d`, `CACHE_MAX_BYTES = 5 MiB`, `LOOKUP = 8`, `-24h` future-clock guard), atomic write via `.tmp` rename (`app/src/services/lyrics.rs:1086-1118`).
  - LRC/lyricsfile/YRC parser: `core/src/media/lrc.rs:228-709` supports `[mm:ss.xx]`, `[mm:ss.xxx]`, `[mm:ss:xx]`, `[mm:ss]`, multi-stamps, inline concatenated LRC, `[offset:±ms]`, `<mm:ss.xx>` enhanced words, LRCLIB YAML `lyricsfile`, NetEase YRC, credit filtering (`作词`, `Lyrics by`, `http://`), instrumental breaks (`> 5.0s`), bilingual `tlyric` merge (`±0.25s`).
  - NetEase: `core/src/media/netease.rs:14-46, 250-261` uses `https://music.163.com/api/search/get?type=1&limit=8&s=...` (deliberately avoiding `/api/search/get/web`, which returns encrypted hex when `abroad: true`), `Referer: https://music.163.com/`, and `https://music.163.com/api/song/lyric?id={id}&lv=1&tv=1&yv=1`.
  - Worker coalescing: `app/src/services/lyrics.rs:125-130, 296-316` uses single-slot `pending` + `retry` (`30s`, `120s`, `MAX_RETRIES = 2`), aborting stale jobs immediately when `newest_key != job.track_key`.
  - `NotchNeik` defaults `netease` to `true` (`app/src/services/lyrics.rs:148`) and omits jitter on `Retry-After` (`app/src/services/lyrics.rs:872`).
- **YouTube TimedText / Innertube / PO Token realities (2025–2026):**
  - `yt-dlp` issues `#13075` (May 2025), `#13770` / `#13831` (Jul 2025), `#17406` (Aug 2026), and `#18244` (Dec 2026), plus the `yt-dlp` PO Token Guide (Jul 2026): YouTube now enforces **PO Tokens (`&pot=`)** + `visitorData` on Innertube player requests and certain `timedtext` endpoints, and aggressively triggers **HTTP 429** / bot-check walls on auto-translated tracks and repeated unauthenticated requests.
  - `NotchNeik`'s `app/src/platform/shell.rs:328-395` reads Chrome/Edge address bars via `IUIAutomationValuePattern` (`UIA_EditControlTypeId`), which **fails for background tabs, minimized/cloaked windows, and address-bar-less PWAs**, and triggers EDR suspicion (Akamai, Dec 2024: *"The Dangers of Windows UI Automation"* documents browser-URL harvesting detection).
  - `NotchNeik`'s `app/src/services/lyrics.rs:490-514` scrapes `youtube.com/results` HTML (first 256 KB) for `"videoRenderer":{"videoId":"` — brittle against layout updates, susceptible to IP 429 / consent / CAPTCHA gates, and risks matching the wrong upload.

### 3.3 Competing Alternatives Evaluated

#### A. Lyrics Source Stack

| Option | Sources | Pros | Cons | Verdict |
|---|---|---|---|---|
| **A. Cache → LRCLIB → Opt-in NetEase → Exp. TimedText** | Local + LRCLIB + NetEase (default OFF) + TimedText (default OFF, verified `video_id` only) | High EN/VI/CJK coverage; zero keys required; strong privacy defaults; no scraping | Needs optional `video_id` for TimedText/SponsorBlock | **Selected** |
| **B. LRCLIB Only** | Local + LRCLIB | Minimal surface, zero third-party privacy concerns | Misses CJK/some V-Pop word-synced tracks & bilingual `tlyric` | Rejected (NetEase opt-in strictly improves UX at zero default cost) |
| **C. Scrape Musixmatch / Genius / YouTube HTML** | Unofficial scraping | Broad catalog | Frequent breakage, CAPTCHAs/429s, legal/ToS risk | Rejected |

#### B. YouTube `video_id` Acquisition (when SMTC gives none)

| Option | Mechanism | Background Tabs / PWAs | EDR / ToS Risk | Verdict |
|---|---|---|---|---|
| **A. Optional MV3 Companion Extension → Chrome/Edge Native Messaging (Post-v1)** | OS-launched stdio 4-byte LE JSON locked via `allowed_origins: ["chrome-extension://<exact-id>/"]` — **zero TCP port, zero `ipc.json` token exposure, zero `Origin` exception on `/v1/event`!** | **Works 100%** (exact ID + `video.currentTime`) | **None** (user-installed, local stdio only, no scraping) | **Post-v1 Recommended Tier A** *(deferred; MV3 cannot read `ipc.json`!)* |
| **B. Opt-in `IUIAutomation` Address Bar Read** | Reads `UIA_EditControlTypeId` on matching browser HWND (NotchNeik pattern, `<= 400 ms` timeout, explicit click/opt-in only) | Fails on background tabs, minimized, PWAs | Medium (EDR alerts on UIA URL read) | **Opt-in Tier B (default OFF)** |
| **C. Opt-in YouTube Data API v3 (`search.list`)** | Official REST call with user DPAPI API key | Works for background tabs | Low (ToS-compliant), 100 lookups/day free quota | **Opt-in Tier C (future)** |
| **D. Scrape `youtube.com/results` HTML** | NotchNeik `search_youtube_video_id` (256 KiB prefix) | Works in theory | **High** (brittle, 429/CAPTCHA, wrong upload, ToS gray) | **Rejected** |

### 3.4 Concrete Proposed Specification

1. **Tier 0 — Local Disk Cache (`%LOCALAPPDATA%\NotchiWin\lyrics_cache\<key>.json`):**
   - Key: first 32 lowercase hex chars (128-bit) of `SHA-256(kind | video_id | speed_variant | fold(artist) | fold(title) | duration_s)` using `sha2 = "=0.11.3"` (zero custom FNV-1a).
   - Separate lightweight sidecar `user_offsets.json` mapping `track_key -> i32` **deciseconds (`0.1 s` integer ticks, clamped `[-300, +300]` = `±30.0 s`)**, **immune to cache TTL expiry and 5 MiB LRU eviction** so user-tuned sync offsets are never lost and never suffer binary floating-point drift!
   - `POSITIVE_TTL_S = 14 * 86_400`, `NEGATIVE_TTL_S = 3 * 86_400`, future-clock skew guard (`age < -86_400` → stale), schema `v = 1`, `lookup = 1`.
   - `CACHE_MAX_BYTES = 5 * 1024 * 1024`, pruned to `80%` (`4 MiB`) oldest-mtime-first every `25` writes; delete stray `.tmp` files on prune. Atomic write = write `.tmp` + `sync_all` (optional/Windows best-effort) + `rename`.
   - **Negative-lookup debounce:** In addition to 3-day disk negative TTL, require track metadata to remain active for `1.5s` (or immediately on cache hit) before hitting network, preventing burst calls while rapidly skipping playlists.
   - **Retry & circuit breaker:** `MAX_RETRIES = 2` (`30s`, `120s`), independent circuit breakers per provider (LRCLIB, NetEase, SponsorBlock, TimedText) using `breaker_wait` `[60, 120, 300, 900]s` starting on 2nd failure.
2. **Tier 1 — LRCLIB (Default ON):**
   - `User-Agent: NotchiWin/<version> (https://github.com/<org>/notchi-win; Windows)` (ASCII only, earns `~90 req/min/IP` tier). Optional user-configurable `Lrclib-App-Id` header.
   - Lookup plan (`lookup_plan`): `Cache → Get { with_album: true } (if album non-empty) → Get { with_album: false } → Search → SearchTitle (if artist non-empty, requires shares_artist) → Guess(0..n) (browser only)`.
   - When `v2_search` setting is enabled (beta toggle): `GET /api/v2/search` → score metadata → `GET /api/get/{winner.id}`, auto-falling back to v1 `/api/search` on HTTP `404`/`501`.
   - Format priority: `lyricsfile` YAML v1.0 word-synced → enhanced LRC `<mm:ss.xx>` → line-synced LRC `[mm:ss.xx]` → plain text fallback (never returns stubs `< 4` lines; returns `Instrumental` when `instrumental == true`).
   - Pace: `MIN_GAP = 1.0s`, `MAX_INLINE_WAIT = 5.0s`, `DEFAULT_BACKOFF = 60s`, `MAX_BACKOFF = 900s`, retry `502..=504` once; honor `Retry-After` (delta seconds or HTTP date) multiplied by `1.0 + jitter_0_30()` (**zero `rand` crate**: derive `[0.0..=0.30]` via SplitMix64 seeded from `unix_ns ^ mono_ns ^ pid` or transitive `getrandom`).
   - Post-processing: credit-line filter, `apply_offtopic_segments` (once, guarded by `mv_shifted`), `scale_timing` for `Slowed`/`SpedUp`, `insert_instrumental_breaks` (`> 5.0s` silence inserts empty break line so the closed-notch lyric pill shows `"♪"` / title or collapses cleanly during solos!).
3. **Tier 2 — NetEase Cloud Music (Opt-in Toggle, DEFAULT `false`):**
   - Only invoked when `netease_enabled == true` AND LRCLIB returned `NotFound` or plain-only (if LRCLIB returned plain lyrics, deliver plain immediately while NetEase attempts synced/YRC upgrade!).
   - Endpoints: `https://music.163.com/api/search/get?type=1&limit=8&s=...` and `https://music.163.com/api/song/lyric?id={id}&lv=1&tv=1&yv=1` with `Referer: https://music.163.com/`. Never call `/api/search/get/web`. Reject responses where `result` is an encrypted hex string.
   - Priority: YRC word-synced → LRC line-synced; merge `tlyric` bilingual translation within `±0.25s`. Timeout `4s`.
4. **Tier 3 — YouTube TimedText / Captions (Experimental Opt-in, DEFAULT `false`):**
   - **Preconditions:** All 4 must hold: (a) `experimental_yt_captions == true`, (b) a verified 11-char `video_id` is already known from Tier A/B/C or user paste, (c) LRCLIB + opt-in NetEase missed, (d) TimedText circuit breaker is closed.
   - **Strict anti-bypass & redirect rules:** Single `GET https://www.youtube.com/api/timedtext?v={video_id}&lang={orig_lang}&fmt=json3` request (never auto-translate `tlang=`, never enumerate 50+ languages, never generate/spoof PO Tokens, never read browser cookies from disk, **reject all redirects off `www.youtube.com`**, never attempt CAPTCHA resolution). Parse `events[].tStartMs`, `dDurationMs`, `segs[].utf8` + `tOffsetMs` into `LyricLine` + `LyricWord` (filtering `[Music]`/`[Applause]` cues).
   - On HTTP `403`, `429`, `200` empty body (PO-token gated), redirect, or HTML/CAPTCHA response: silently degrade to `NotFound` and open the TimedText circuit breaker for `15 min` (respecting `Retry-After`).
5. **No-`video_id` MV Resilience:** When no `video_id` is present, SMTC still sends `duration_s`! LRCLIB `Get` checks `±2s` exact match first, which **automatically hits MV-timed LRCLIB records** (e.g., 263s `"Blinding Lights"`) with zero SponsorBlock or `video_id` needed.

---

## 4. SponsorBlock `music_offtopic` MV Offset Resolver

### 4.1 Theoretical Proof

Let the sorted, merged, disjoint SponsorBlock `music_offtopic` intervals for an MV be:
$$S = \bigl[(s_0, e_0), (s_1, e_1), \dots, (s_{m-1}, e_{m-1})\bigr], \quad 0 \le s_0 < e_0 < s_1 < e_1 < \dots, \quad e_i - s_i \ge 1.0\text{ s}$$
(with intervals separated by $\le 0.05\text{ s}$ coalesced by `merge_segments`). Note that SponsorBlock reports interval bounds $(s_i, e_i)$ in **MV timeline coordinates** $t_{\text{mv}}$.

Define the cumulative skipped music-free duration before MV time $x$ as:
$$\Delta(x) = \sum_{i : e_i \le x} (e_i - s_i)$$

For a studio lyric timestamp $t \ge 0$, the exact forward map $f : \mathbb{R}_{\ge 0} \to \mathbb{R}_{\ge 0}$ mapping studio time $t_{\text{studio}}$ onto MV playback time $t_{\text{mv}}$ satisfies $t_{\text{mv}} - \Delta(t_{\text{mv}}) = t_{\text{studio}}$. By induction over the disjoint sorted intervals $S$:
- Initialize $t_0 = t_{\text{studio}}$.
- For $i = 0, 1, \dots, m - 1$: if $t_i \ge s_i - \varepsilon$ (with $\varepsilon = 0.05\text{ s}$ boundary tolerance), set $t_{i+1} = t_i + (e_i - s_i)$; otherwise break.

**Proof of Correctness (Induction):** Suppose $t_i$ correctly accounts for all intervals $0 \dots i-1$, so $t_i - \sum_{j < i}(e_j - s_j) = t_{\text{studio}}$.
- Case 1: $t_i < s_i - \varepsilon$. Then $t_i$ lands strictly before interval $(s_i, e_i)$, so no further interval precedes it; breaking yields $t_{\text{mv}} = t_i$, which satisfies $t_{\text{mv}} - \Delta(t_{\text{mv}}) = t_{\text{studio}}$.
- Case 2: $t_i \ge s_i - \varepsilon$. Then studio time $t_{\text{studio}}$ falls at or after the end of gap $i$ once gap $i$'s duration $(e_i - s_i)$ is inserted, shifting the timestamp to $t_{i+1} = t_i + (e_i - s_i) \ge e_i - \varepsilon$, restoring the invariant for $i + 1$.

**Proof of Monotonicity:** If $a \le b$, the set of intervals triggered by $a$ is a subset of those triggered by $b$, so $f(a) \le f(b)$ (`O(m)` per timestamp, $m \le 10$ typically; binary search not needed).

**Proof of Double-Shift Prevention:** Setting `mv_shifted = true` guarantees idempotence: $f$ is never applied twice. More subtly, if the LRCLIB record itself was already timed to the MV, applying $f$ would shift it by $+2\sum(e_i - s_i)$. The guard `should_apply_offtopic_to_lyrics` rejects shifting when `lyrics_look_mv_timed` returns `true` (record duration matches MV within `±4.0s`, first lyric is $\ge \text{intro\_end} - 1.5\text{ s}$, and no mid-song skit $\ge 4\text{ s}$ contains $\ge 2$ lyric lines inside $[s+1.5, e-1.5]$).

### 4.2 Practical Proof

Verified in `toolbykien/NotchNeik`:
- `core/src/media/sponsorblock.rs:9-11`: `API_BASE = "https://sponsor.ajay.app/api/skipSegments"`, `MIN_SEGMENT_S = 1.0`.
- `core/src/media/sponsorblock.rs:83-86, 142-144`: `GET https://sponsor.ajay.app/api/skipSegments/{prefix4}?category=music_offtopic` (4 lowercase hex chars of SHA-256(`video_id`)).
- `core/src/media/sponsorblock.rs:169-197`: Filters exact `entry.video_id == video_id`, `category == "music_offtopic"`, `votes >= 0`, `actionType` empty or `"skip"`, finite `0 <= s < e`, merges overlapping/adjacent (`<= 0.05s`), drops `< 1.0s`.
- Real verified cases in `core/src/media/sponsorblock.rs:378-406` and `lyrics_cache.rs:503-533`:
  - Avicii *"Wake Me Up"* (`IcrbM1l_BoI`): MV 272s, `offtopic = [(197.363, 209.247), (246.353, 272.461)]` (post-vocal outro) → `lyrics_look_mv_timed == true`, **NOT shifted**.
  - The Weeknd *"Blinding Lights"* MV: 263s, intro `[0..23.09]`, first lyric `35.99s` → **NOT shifted**.
  - Maroon 5 *"Sugar"* / Sơn Tùng M-TP *"Lạc Trôi"*: LRCLIB record mislabeled with MV duration (301s / 272s) while timestamps are studio-timed (first lyric `7.74s < 26.44s` / `27.5s < 33.9s`) → **correctly shifted**!
- `app/src/services/lyrics.rs:633-707` (`fetch_for_mv`): When `offtopic_segments` is non-empty, first probes LRCLIB `/api/get` at full MV duration (`q.duration_s`) to catch native MV-timed word-synced records; only if none passes `lyrics_look_mv_timed` does it run `/api/search` at `effective_duration = playing_s - total_offtopic_s` (skipping `Step::Get` on the estimated studio duration to avoid false ±2s hits).
- **Bug/improvement over NotchNeik:** `NotchNeik` hand-rolls SHA-256 (`sponsorblock.rs:23-80`) despite listing `sha2 = "0.10"` in `app/Cargo.toml:24`. `notchi-win` uses `sha2::Sha256` directly (zero hand-rolled crypto).

### 4.3 Competing Alternatives Evaluated

| Option | Approach | Privacy | Accuracy on MVs | Requires `video_id`? | Verdict |
|---|---|---|---|---|---|
| **A. 4-hex SHA-256 Prefix SponsorBlock + `lyrics_look_mv_timed` Guard** | k-anonymous lookup when `video_id` is known; graceful no-op + MV-duration LRCLIB check when unknown | High (16-bit bucket, no skip-stat POST) | Excellent (fixes intro/skit offsets & avoids double-shift) | Only for shift; duration match works without | **Selected** |
| **B. Direct `?videoID=` SponsorBlock API** | Sends plaintext 11-char video ID | Leaks exact viewing history to third-party server | Same | Yes | Rejected |
| **C. Skip SponsorBlock completely** | Rely solely on LRCLIB MV-timed records | Highest | Poor on mislabeled/studio-only MVs (20–45s off!) | No | Rejected |

### 4.4 Concrete Proposed Specification

- **Setting:** `sponsorblock_enabled: bool` (default **`true`**, k-anonymous read-only `GET`). **Honest v1 default status:** Because post-v1 Native Messaging is deferred and `IUIAutomation` browser URL reading defaults OFF, SponsorBlock is **dormant out-of-the-box** unless the user enables opt-in Browser URL read or pastes a YouTube URL. Settings MUST display the sublabel: *"Requires opt-in Browser URL read or pasted YouTube URL (active when Video ID is known)"*.
- **Exact Endpoint & Query:** `GET https://sponsor.ajay.app/api/skipSegments/{prefix4}?category=music_offtopic` (verified against `NotchNeik/core/src/media/sponsorblock.rs:143`; never send unencoded `[`/`"`/`]` in `?categories=`).
- **Crypto:** Use `sha2 = "=0.11.3"` (`Sha256::digest(video_id.as_bytes())`), format first 2 bytes as `{:02x}{:02x}`.
- **No skip-stat POSTs:** Strictly read-only `GET`; never call `/api/viewedVideoSponsorTime`.
- **Caching:** Store `offtopic_segments: Vec<(f64, f64)>` separately inside `CacheEntry` (never bake shifted times into the persisted `LrclibRecord`), so schema upgrades or manual resets never corrupt timestamps.
- **No-`video_id` behavior:** Do **not** guess a `video_id` via scraping. Simply skip SponsorBlock (`offtopic_segments = []`), execute normal LRCLIB lookup matching full SMTC `duration_s`, and let the user tweak `track_offset_ds` (persisted per track!).
- **UI Transparency Badge:** Expose `mv_shifted: bool` and `offtopic_total_s: f64` in `LyricsMetadata` so `notchi-ui` renders **`MV +26.4s`** (positive sign = lyrics delayed by MV intro!) — and **hides the badge entirely when `offtopic_total_s == 0.0`**.

---

## 5. High-Precision 60fps `PlaybackTimeline` Interpolator

### 5.1 Theoretical Proof

1. **Extrapolation & Stall Freeze:**
   Given GSMTC snapshot $(p_0, D, t_{\text{samp}}, \text{playing}, r)$ evaluated at monotonic time $t \ge t_{\text{samp}}$:
   $$p_{\text{raw}}(t) = \operatorname{clamp}\!\Bigl(p_0 + \mathbf{1}_{\text{playing}} \cdot \max(0, t - t_{\text{samp}}) \cdot r_{\text{eff}},\; 0,\; D_{\max}\Bigr)$$
   where $r_{\text{eff}} = r$ if $r$ is finite and $r \ge 0$, else $1.0$ (with $r = 0.0$ preserved **only** for `is_browser_or_pwa(app_id)` to freeze the timeline during Chromium buffering stalls while ignoring spurious `0.0` defaults from native apps like Spotify).
2. **Exponential Drift-Correction Filter (`LyricClock`):**
   Define frame delta $\Delta t = t_k - t_{k-1}$. On pause, non-finite inputs, or discontinuity ($\Delta t \notin [0, 0.5\text{ s}]$), snap $c_k = p_k$. Otherwise predict $\hat{c}_k = c_{k-1} + r_{\text{eff}} \Delta t$ and compute error $e_k = p_k - \hat{c}_k$:
   - If $|e_k| > J = 1.0\text{ s}$ (seek / track jump): snap $c_k = p_k$.
   - Else (player jitter, e.g., Apple Music Windows `±300ms`): apply exact zero-order-hold first-order exponential smoothing with time constant $\tau = 0.6\text{ s}$:
     $$c_k = \max\!\left(c_{k-1},\; \hat{c}_k + e_k \bigl(1 - e^{-\Delta t / \tau}\bigr)\right)$$
   - **Stability & Monotonicity:** Since $0 < 1 - e^{-\Delta t / \tau} < 1$ for all $\Delta t > 0$, the discrete pole $z = e^{-\Delta t / \tau} \in (0, 1)$ is strictly inside the unit circle (BIBO stable, **zero overshoot**). The `.max(c_{k-1})` clamp guarantees lyrics **never flicker backward** during forward playback even under `±300 ms` alternating player jitter (`timeline.rs:272-288`). Steady-state tracking lag for a constant step offset $\delta$ decays as $\delta e^{-t/\tau}$ (95% converged in $3\tau = 1.8\text{ s}$).
   - **60fps vs 120fps Frame-Rate Invariance:** Because the gain is $1 - e^{-\Delta t / \tau}$ (exact exponential discretization rather than fixed Euler $\alpha$), behavior is mathematically invariant across 30fps, 60fps, and 120fps (`(e^{-\Delta t/\tau})^n = e^{-n\Delta t/\tau}`).
3. **Effective Display Time & Line Lookup Complexity:**
   $$t_{\text{disp}} = \max\!\bigl(0,\; c_k - (\delta_{\text{global}} + \delta_{\text{track}})\bigr)$$
   Active line index uses binary search (`partition_point(|l| l.time_s <= t_disp)`) in **$O(\log L)$** time ($L \le 300 \Rightarrow \le 9$ comparisons/frame).
4. **0%-CPU Idle Wakeup Bound:** Between lines when word-sync is absent and the expanded Lyrics tab is closed (only line-level pill shown), the scheduler sleeps until `next_change_after(t_disp) + (δ_global + δ_track)` — waking only once every 2–5s instead of 60Hz! When actively rendering karaoke word sweeps or smooth-scroll in the expanded panel while `playing && rate > 0.0`, it requests 60fps frames.
5. **Word Karaoke Progress:** For word $w_j$ starting at $t_j$ with duration $d_j$:
   $$\phi_j(t_{\text{disp}}) = \begin{cases} \mathbf{1}_{t_{\text{disp}} \ge t_j} & d_j \le 0 \\ \operatorname{clamp}\!\bigl((t_{\text{disp}} - t_j)/d_j,\; 0,\; 1\bigr) & d_j > 0 \end{cases}$$

### 5.2 Practical Proof

- `core/src/media/timeline.rs:8-194`: Verified unit tests cover `a_stalled_video_does_not_advance` (`rate = 0.0` holds `401.6s` over `3600s`!), `lyric_clock_smooths_jitter_and_never_runs_back` (`±0.3s` jitter produces strictly monotonic output with max error `< 0.3s`), `or_length_of` (Zen/Firefox blank duration mid-track fix), and `PendingSeek` (`CONFIRM_S = 3.0s`, `TOLERANCE_S = 1.5s`).
- `app/src/services/media.rs:1475-1510` (`make_timeline`): Converts WinRT 100ns `TimeSpan`/`FILETIME` ticks into monotonic `f64` seconds, adjusting `sampled_at = now_mono - age_s` (clamped to `[0, 3600s]`).
- `app/src/services/media.rs:1286-1315` (`session_seek`): Sends `TryChangePlaybackPositionAsync(((secs * 1e7).round() as i64).saturating_add(start_ticks))` and sets `PendingSeek::new(secs, now_mono)` to suppress stale pre-seek reports for up to `3.0s`, plus `RESYNC_AFTER_CMD = 1200ms`.
- `app/src/pages/lyrics.rs:62-68, 103-184`: `word_utf16_ranges` handles multi-byte Vietnamese diacritics correctly (verified test `"Uh, áo da, kính"` → `[(0, 4), (4, 3), (7, 4), (11, 4)]`); `word_clip_rects` merges contiguous word boxes per wrapped visual row so DirectWrite performs at most 1 clipped highlight redraw per line!
- **Offset step discrepancy noted:** `NotchNeik` uses `LYRICS_SYNC_STEP_S = 0.1` (`settings.rs:899`, range `±5.0s`, global only). Our `arch-media` brief specifies `+/- 0.25s` manual offset (persisted per track). `arch-ui`'s brief mentions `+/- 0.5s` buttons. Flagged in `M3.3` for Round 2 alignment!

### 5.3 Competing Alternatives Evaluated

| Option | Approach | Smoothness | Seek Flicker | Frame-Rate Invariance | Verdict |
|---|---|---|---|---|---|
| **A. `Timeline` + `LyricClock` Exponential Filter + `PendingSeek`** | Monotonic extrapolation + ZOH `e^{-dt/0.6}` + `3s` seek hold | Excellent (zero backward jump) | Eliminated | Exact | **Selected** |
| **B. Raw GSMTC `Position` Read** | Direct snapshot display | Jerky (Apple Music ±300ms, Chrome ~1–5s updates) | Severe bounce-back | N/A | Rejected |
| **C. Fixed-α Moving Average (`c += 0.1 * err`)** | Simple low-pass filter | Good at 60fps only | Still jumps on stale seek | Breaks at 120fps (2× faster) | Rejected |

### 5.4 Concrete Proposed Specification

- **Types (`notchi-protocol` DTOs):**
  - `PlaybackTimeline` wraps `Timeline` + `LyricClock` + `global_offset_ds: i32` (`[-50, +50]` = `±5.0 s`) + `track_offset_ds: i32` (`[-300, +300]` = `±30.0 s`).
  - UI primary buttons jump **`±5` ticks (`±0.5 s`)**; `Shift+Click`/mouse-wheel steps **`±1` tick (`±0.1 s`)** — zero binary `f64` drift!
  - **Unified sign convention:** Positive offset (`+0.5s`) **delays lyrics display** (`t_disp = (c_k - (global_offset_ds + track_offset_ds) as f64 * 0.1).max(0.0)`), matching `NotchNeik` (`sync_time_with_offset`, `app/src/pages/lyrics.rs:66-68`). UI tooltip: `"+0.5s = delay lyrics"`.
- **Frame & Metadata output (`notchi-protocol`):**
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub struct Utf16Span {
      pub start: u32, // DirectWrite DWRITE_TEXT_RANGE.startPosition
      pub len: u32,   // DirectWrite DWRITE_TEXT_RANGE.length (NOT end!)
  }

  #[derive(Clone, Copy, Debug, PartialEq, Eq)]
  pub enum LyricSource {
      Cache, LrclibWord, LrclibLine, NetEase, YouTubeTimedText, Plain,
  }

  #[derive(Clone, Debug, PartialEq)]
  pub struct ActiveWordState {
      pub word_index: usize,
      pub byte_range: (usize, usize), // UTF-8 range in line.text (OS-agnostic)
      pub utf16_span: Utf16Span,      // UTF-16 (start, len) for DirectWrite
      pub progress: f32,              // [0.0..=1.0]
  }

  #[derive(Clone, Debug, PartialEq)]
  pub struct ActiveLyricFrame {
      pub display_time_s: f64,
      pub current_line: Option<usize>,
      pub line_text: Option<String>,
      pub next_line_text: Option<String>,
      pub is_instrumental_break: bool, // true on >5s silence markers (show "♪" or title)
      pub line_progress: f32,          // [0.0..=1.0] for smooth scrolling
      pub words: Vec<ActiveWordState>, // empty if line-synced only
      pub source: LyricSource,
      pub mv_shifted: bool,
      pub offtopic_total_s: f64,       // >0.0 => badge "MV +Xs"; 0.0 => hide badge
      pub next_wakeup_s: Option<f64>,  // maps into FrameDemand::WakeAt { deadline_mono_s }
      pub is_buffering: bool,          // true when playing && rate == 0.0 (freeze EQ/karaoke)
  }
  ```
- **Click-line-to-seek (`MediaCommand::SeekLine(index)`):** Clicking lyric row `i` emits `SeekLine(i)`; `notchi-lyrics` computes `seek_s = (line.time_s + (global_offset_ds + track_offset_ds) as f64 * 0.1).clamp(0.0, duration_s)` (compensating the active offset so audio lands precisely on the sung line!), calls `MediaBackend::seek(seek_s)`, resets `LyricClock` to `line.time_s`, and arms `PendingSeek::new(seek_s, now_mono)`.

---

## 6. Pure-Rust HTTP/TLS Stack for `x86_64-pc-windows-gnu` Cross-Compilation

### 6.1 Theoretical Proof

1. **Cross-Compilation Dependency Constraint:** On Ubuntu 24.04 targeting `x86_64-pc-windows-gnu`:
   - `openssl-sys` requires cross-compiled OpenSSL C headers/libs and breaks reproducibly.
   - `aws-lc-rs` (now the **default** provider in `ureq 3.x`!) invokes CMake + NASM (`aws-lc-rs#753`, `aws-lc-rs#512`) and frequently fails on Linux→MinGW cross-builds without patched CMake flags and NASM.
   - `ring` (via `rustls`) ships pre-generated assembly; it requires **no CMake and no NASM** when built from crates.io, needing only `mingw-w64` GCC (test **`gcc-mingw-w64-x86-64-win32`** first to avoid `libwinpthread-1.dll`; if `ring` requires pthread symbols, use `-posix` with `-Wl,-Bstatic -lwinpthread -Wl,-Bdynamic` — locked empirically in Milestone 0 Gate 4 `objdump -p`!).
   - **Important nuance (honest check):** Neither `ring` nor `aws-lc-rs` is 100% C-free (`ring` compiles small C/asm files for constant-time primitives). If a **zero-C-compiler** build is ever required, `ureq`'s `native-tls` (Windows **Schannel** via `schannel` crate — pure Rust bindings to OS TLS!) compiles with zero C/asm on Windows and uses the OS certificate store, while Linux tests use `rustls` or a mock `HttpTransport`.
2. **Thread & Binary Size Overhead:** Lyrics/SponsorBlock requests are strictly sequential (≤ 1 in-flight request per track change, ≤ 60 req/min). Pulling in `tokio` + `reqwest` adds ~2–4 MB binary bloat and a multi-threaded async executor for 1 blocking GET/sec. Blocking `ureq 3.x` on a single dedicated worker thread keeps RAM `< 1 MiB` (and drops the `Agent` connection pool after `CLIENT_IDLE = 60s`!).
3. **Security Guarantees:**
   - Strictly enforce `https://` scheme (allow `http://127.0.0.1` **only** in `#[cfg(test)]` or explicit `NOTCHI_LYRICS_API` test override gated to loopback in debug builds!).
   - Allowlist destination hosts (`lrclib.net` `/api/get`, `/api/get/*`, `/api/search`, `/api/v2/search`; `sponsor.ajay.app` `/api/skipSegments/*`; `music.163.com` only if `netease_enabled`; `www.youtube.com/api/timedtext` only if `experimental_yt_captions`) — **eliminates SSRF** and malicious redirect pivoting! Reject **all** redirects off `www.youtube.com` (blocks login/consent/CAPTCHA redirects) and disable cookies.
   - Never disable TLS certificate verification (`danger_accept_invalid_certs` banned).
   - Cap response bodies at `MAX_BODY_BYTES = 1 MiB` (lyrics/SponsorBlock JSON payloads are `< 100 KiB`; prevents OOM DoS) and validate UTF-8 lossily after stripping BOM `\xEF\xBB\xBF`.

### 6.2 Practical Proof

- **`ureq 3.6.1` (`https://crates.io/crates/ureq`, Dec 2026):** Pure-Rust HTTP client (`#![forbid(unsafe_code)]`), blocking I/O, connection pooling in `Agent`, granular timeouts (`timeout_global`, `timeout_connect`, `timeout_recv_response`, etc.). Default `rustls` feature **now pulls `aws-lc-rs`!** Docs explicitly instruct: disable default features, enable `rustls-no-provider` + `rustls-webpki-roots` + `gzip`, and attach `rustls::crypto::ring::default_provider()`.
- **`aws-lc-rs#512` & `#753`:** Verified real build failures with `CMAKE_ASM_NASM_COMPILER` / `jitterentropy` when cross-compiling `aws-lc-sys` to `x86_64-pc-windows-gnu`.
- **`briansmith/ring#1363` & `magma-tubes/docs/platform-support.md` (Dec 2026):** `ring` builds cleanly from crates.io tarballs with `mingw-w64` (no NASM needed), while older issues note `-posix` vs `-win32` thread model differences (`libwinpthread-1.dll` must be checked by Gate 4 `objdump -p`!).
- **VM environment check:** Verified `rustc 1.100.0 (2026-11-09)` on `x86_64-unknown-linux-gnu`; `x86_64-w64-mingw32-gcc` and target `x86_64-pc-windows-gnu` are not yet installed in this sandbox (`arch-sec-qa` owns cross-compile toolchain setup notes in RFC 05).
- **Why NOT NotchNeik's `Windows.Web.Http` + `curl.exe`:** Verified in `app/src/services/http.rs:1-546`: untestable on Linux, depends on COM MTA apartment, spawns `System32\curl.exe` subprocess on TLS `0x80072F8F`, and **silently drops `Retry-After`** (`retry_after_s: None`, line 544)!

### 6.3 Competing Alternatives Evaluated

| Option | Linux Testable | `windows-gnu` Cross-Compile | Zero `openssl-sys` / `aws-lc-rs` | Binary Impact | Verdict |
|---|---|---|---|---|---|
| **A. `ureq =3.6.1` (`default-features = false`, `rustls-no-provider`, `rustls-webpki-roots`, `gzip`) + `rustls =0.23.49` + `ring =0.17.14`** | Yes | Yes (M0 Gate 4 `-win32` vs `-posix` spike) | Yes (pure Rust + tiny `ring` asm) | Small (~600 KB) | **Selected (Primary)** |
| **B. `ureq =3.6.1` + `native-tls` (Schannel on Win, `rustls`/`ring` on Linux)** | Yes (via cfg) | Yes (**zero C compiler needed on Win**) | Yes | Smallest on Win | **Approved Fallback if MinGW lacks `ring` support** |
| **C. `ureq 3.x` default features (`aws-lc-rs`)** | Yes | **Risky/Broken** (CMake+NASM, `#753`) | **No** | Medium | Rejected |
| **D. `reqwest` + `tokio` + `native-tls`/`openssl`** | Yes | Broken w/ OpenSSL; heavy w/ Tokio | No (default OpenSSL on Linux) | Huge (+3–4 MB) | Rejected |
| **E. WinRT `Windows.Web.Http` + `curl.exe` (NotchNeik)** | **No** | Windows-only | N/A | Minimal | Rejected |

### 6.4 Concrete Proposed Specification

```toml
# In notchi-lyrics/Cargo.toml (aligned verbatim with RFC-05 pins!)
[dependencies]
notchi-protocol = { path = "../notchi-protocol" }
serde = { version = "=1.0.230", features = ["derive"] }
serde_json = "=1.0.157"
sha2 = "=0.11.3"
# Zero regex, zero rand, zero tokio, zero openssl-sys, zero aws-lc-rs!

[dependencies.ureq]
version = "=3.6.1"
default-features = false
features = ["rustls-no-provider", "rustls-webpki-roots", "gzip"]
optional = true

[dependencies.rustls]
version = "=0.23.49"
default-features = false
features = ["ring", "std", "tls12", "logging"]
optional = true

[dependencies.ring]
version = "=0.17.14"
optional = true
```

- **Idle pool release:** Drop the `ureq::Agent` after `CLIENT_IDLE = 60s` of inactivity to release socket/TLS memory.
- **Timeouts & Body Cap:** LRCLIB `8s`, SponsorBlock `3s`, NetEase `4s`, Experimental TimedText `3s`; `MAX_BODY_BYTES = 1 MiB` (aligned with RFC-05!).
- **Host allowlist:** Validate every outgoing URL (and redirect target) against `["lrclib.net", "sponsor.ajay.app", "music.163.com", "www.youtube.com"]` (with `music.163.com` only when `netease_enabled == true`, and `www.youtube.com/api/timedtext` only when `experimental_yt_captions == true`, rejecting redirects off `www.youtube.com`).

---

## 7. Exact Trait Boundary (`notchi-lyrics` ↔ `notchi-win` & `notchi-ui`)

### 7.1 Theoretical Proof

Isolating all OS side effects behind 5 small `Send + 'static` traits ensures:
- **100% deterministic Linux testing:** Inject `FakeClock`, `MockHttpTransport`, `InMemoryCacheStore`, and `FakeMediaBackend` to simulate Chromium buffering stalls, rapid playlist skipping, `429 Retry-After` jitter, `502` retries, SponsorBlock double-shift defenses, Vietnamese unaccented MV titles, and click-to-seek `PendingSeek` holds without a Windows VM or live internet!
- **Acyclic Workspace DAG:** `notchi-protocol` ← `notchi-lyrics` ← `notchi-win`; `notchi-ui` consumes `ActiveLyricFrame` & `MediaUiSnapshot` without depending on WinRT or `ureq` (zero network/Win32 leakage into UI crate).

### 7.2 Practical Proof

Mirrors the exact separation proven successful in `toolbykien/NotchNeik` (`core/src/media/*` vs `app/src/services/*`), while fixing the two places `NotchNeik` leaked OS logic into service code (`app/src/services/http.rs` WinRT coupling and `app/src/services/lyrics.rs` direct `crate::shell::active_browser_media_source` call).

### 7.3 Competing Alternatives Evaluated

| Option | Boundary Design | Testability | Coupling | Verdict |
|---|---|---|---|---|
| **A. Trait-Injected Ports (`HttpTransport`, `MediaBackend`, `WindowLocator`, `VideoIdResolver`, `Clock`)** | OS-agnostic `notchi-lyrics` owns worker, cache, parsers, timeline | **100% headless Linux unit + E2E tests** | Clean DAG; swap TLS/OS cleanly | **Selected** |
| **B. `#[cfg(windows)]` Scattered Inside `notchi-lyrics`** | Conditional compilation inside service functions | Poor (Win32 paths untested on Linux) | High | Rejected |
| **C. Pure Functions Only in `notchi-lyrics`, Worker Loop in `notchi-win` (NotchNeik)** | Duplicates retry/breaker/pipeline logic in Win32 crate | Medium (orchestration bugs escape Linux CI) | Medium | Rejected |

### 7.4 Concrete Proposed Specification

```rust
// --- notchi-lyrics/src/ports.rs ---

pub trait Clock: Send + Sync + 'static {
    fn mono_s(&self) -> f64;
    fn unix_s(&self) -> i64;
    fn sleep(&self, dur: std::time::Duration); // interruptible in prod via Condvar
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
    pub retry_after_s: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpError {
    Timeout,
    Network(String),
    BlockedHost(String),
    BodyTooLarge,
    Other(String),
}

/// Implemented by UreqTransport (prod/Linux integration) and MockTransport (tests).
/// MUST enforce HTTPS, host allowlist, strict TLS verification, and <= 1 MiB body cap.
pub trait HttpTransport: Send + 'static {
    fn get(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        timeout: std::time::Duration,
        max_bytes: usize,
    ) -> Result<HttpResponse, HttpError>;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlaybackControls {
    pub prev: bool,
    pub next: bool,
    pub play_pause: bool,
    pub seek: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RawArtBytes {
    pub mime: &'static str,
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MediaSnapshot {
    pub app_id: String,
    pub app_name: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub reported_video: bool,
    pub untitled: bool,
    pub timeline: Timeline,
    pub controls: PlaybackControls,
    pub art_dims: Option<(u32, u32)>,
    pub is_wide_art: bool,                // derived via VIDEO_ART_RATIO = 1.25 (or reported_video)
    pub art_color_rgb: Option<[u8; 3]>,   // dominant accent color for EQ + hairline progress
    pub track_key: String,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MediaEvent {
    SessionChanged(Option<MediaSnapshot>),
    TimelineUpdated { track_key: String, timeline: Timeline },
    ArtUpdated { track_key: String, art: Option<RawArtBytes> },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MediaCommand {
    PlayPause,
    Next,
    Prev,
    Seek(f64),
    /// Offset-compensated line seek handled by notchi-lyrics before forwarding Seek(secs).
    SeekLine(usize),
}

/// Implemented by Win32 GSMTC worker in notchi-win and FakeMediaBackend in tests.
pub trait MediaBackend: Send + Sync + 'static {
    fn send(&self, cmd: MediaCommand);
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoIdHint {
    /// Exact video ID from post-v1 Native Messaging Companion Extension (highest confidence).
    Extension { video_id: String, current_time_s: Option<u32> },
    /// Optional Tier B UIA address bar URL (only if user opted in).
    BrowserAddressBar { video_id: String },
    /// Explicitly confirmed non-YouTube music site (e.g. open.spotify.com).
    NonYouTube,
    Unknown,
}

/// Optional resolver; DefaultNoopResolver always returns VideoIdHint::Unknown.
pub trait VideoIdResolver: Send + Sync + 'static {
    fn resolve(&self, app_id: &str, media_title: &str) -> VideoIdHint;
}

/// Implemented by Win32 EnumWindows + bounded UIA tab activator in notchi-win.
pub trait WindowLocator: Send + Sync + 'static {
    fn focus_media_window(&self, app_id: &str, media_title: &str) -> bool;
}

/// Implemented by LocalAppData atomic file store (prod) and InMemoryCache (tests).
pub trait LyricsCacheStore: Send + Sync + 'static {
    fn read(&self, key: &str) -> Option<CacheEntry>;
    fn write(&self, key: &str, entry: &CacheEntry);
    fn touch(&self, key: &str);
    fn prune(&self, max_bytes: u64);
    /// Persisted in user_offsets.json outside TTL/LRU eviction; unit = 0.1 s deciseconds [-300..=300].
    fn get_track_offset_ds(&self, track_key: &str) -> i32;
    fn set_track_offset_ds(&self, track_key: &str, offset_ds: i32);
}
```

### Runtime Configuration Struct (`LyricsConfig`)

```rust
#[derive(Clone, Debug, PartialEq)]
pub struct LyricsConfig {
    pub online_enabled: bool,            // default: true
    pub sponsorblock_enabled: bool,      // default: true (4-hex SHA-256 prefix; dormant w/o video_id)
    pub netease_enabled: bool,           // default: false (privacy opt-in!)
    pub experimental_yt_captions: bool,  // default: false (single-shot json3, no bypass, no redirects)
    pub lrclib_v2_search: bool,          // default: false (beta toggle w/ v1 fallback)
    pub uia_browser_url_enabled: bool,   // default: false (EDR/bg-tab caveat opt-in)
    pub global_offset_ds: i32,           // default: 0 (0.1 s ticks), clamped [-50, +50]
    pub lrclib_app_id: Option<String>,   // optional registered Lrclib-App-Id header
}
```

### Cross-RFC Integration Checklist (Aligned Round 3A)
- **`arch-win32` (RFC 01):** Provide `Win32GsmtcBackend`, `Win32WindowLocator` (with `<=400 ms` UIA timeouts + `UIA_CacheRequest` + `AllowSetForegroundWindow(target_pid)`), and optional `UiaVideoIdResolver`. Add `measure_word_ranges` (`HitTestTextRange`) consuming `Utf16Span { start, len }`. Run Milestone 0 Gate 4 compile spike comparing `windows = "=0.62.2"` vs `=0.58.0` including `Media_Control` + `Storage_Streams`.
- **`arch-agents` (RFC 02):** Keep `POST /v1/event` **strictly zero-`Origin`**; no `/v1/media/youtube` HTTP endpoint in v1. Post-v1 optional MV3 Companion Extension connects via Chrome/Edge Native Messaging Host (stdio JSON, zero TCP port).
- **`arch-ui` (RFC 04):** Use `i32` decisecond offsets (`±0.5s` primary / `±0.1s` fine, `±30s` track / `±5s` global), emit `MediaCommand::SeekLine(index)`, display **`MV +Xs`** (hide when `0.0`), freeze EQ/karaoke when `is_buffering`, handle `is_instrumental_break`, consume `FrameDemand::WakeAt { deadline_mono_s }`, and add honest SponsorBlock sublabel + opt-in toggles.
- **`arch-sec-qa` (RFC 05):** Enable `image = "=0.25.10"` `features = ["png", "jpeg", "webp", "bmp"]` (`4 MiB` / `2048×2048` / `16 MiB` alloc); enforce `MAX_BODY_BYTES = 1 MiB` / LRCLIB `8 s` / `?category=music_offtopic` / `www.youtube.com` no-redirect; unify `sha2 = "=0.11.3"`, `ureq = "=3.6.1"`, `rustls = "=0.23.49"`, `ring = "=0.17.14"`; verify `-win32` vs `-posix` (`-Wl,-Bstatic -lwinpthread`) in Gate 4; expand Gate 5 Scenario 3 (unaccented Vietnamese title match, `rate==0.0` stall, NetEase default-OFF `0` hits, `429 Retry-After` jitter, `lyrics_look_mv_timed` double-shift guard).

---

## Amendment Log (Round 3A)

All peer objections from Round 2 critiques (`#13` `arch-sec-qa`, `#14` `arch-ui`, `#15` `arch-agents`, `#16` `arch-win32`) targeting RFC-03 are resolved below:

| Critique Ref | Source | Disposition | Summary of Resolution |
| :--- | :--- | :--- | :--- |
| `C-MD-1` / `C2.1` / `§3.3` / `§3.1` | All 4 peers | **CONCEDE & AMEND** | Dropped `Origin: chrome-extension://` loopback HTTP route completely (`/v1/event` remains strictly zero-`Origin`). MV3 extension cannot read `ipc.json`; deferred to post-v1 **Chrome/Edge Native Messaging Host** (stdio, pinned `allowed_origins`, zero TCP port). |
| `C-MD-2` | `arch-win32` | **CONCEDE & AMEND** | Bounded `UIA` tab focus to explicit click-only with `ConnectionTimeout <= 400 ms`, `TransactionTimeout <= 400 ms`, `UIA_CacheRequest`, and `TreeScope_Descendants`. Scoped `AllowSetForegroundWindow(target_pid)`. |
| `C-MD-3` / `C2.3` / `§3.1` / `§3.3` | All 4 peers | **CONCEDE & AMEND** | Switched offset representation from `0.25 s` `f64` to exact **`i32` deciseconds (`0.1 s` ticks)**: `±300` (`±30.0 s`) per track, `±50` (`±5.0 s`) global; UI primary `±0.5 s` (`±5`), `Shift`/wheel `±0.1 s` (`±1`). Unified sign (`+Xs = delay lyrics` → `MV +26.4s`). Added `MediaCommand::SeekLine(usize)` for offset-compensated seeking. |
| `C-MD-3` / `C2.2` / `§3.2` | `arch-win32`, `arch-agents`, `arch-ui` | **CONCEDE & AMEND** | Replaced `(u32, u32)` with named `Utf16Span { start, len }`. Added `line_text`, `next_line_text`, `is_instrumental_break`, `source: LyricSource`, `mv_shifted`, `offtopic_total_s`, `is_wide_art`, `art_color_rgb`. Mapped `next_wakeup_s` into `FrameDemand::WakeAt { deadline_mono_s }`. |
| `C-MD-4` / `§3.4` / `§3.2` | `arch-win32`, `arch-ui`, `arch-sec-qa` | **CONCEDE & AMEND** | Tightened `ART_MAX_BYTES` `16 MiB → 4 MiB`, `image::Limits` `2048×2048` / `16 MiB` alloc, wide-art decode short edge `<= 180 px` (`240 px` @ ≥200% DPI). Dropped remote `i.ytimg.com`/`lh3.googleusercontent.com` fetching for MVP. Kept `["png", "jpeg", "webp", "bmp"]` so Chromium WebP SMTC thumbnails decode cleanly. |
| `C-MD-5` / `C2.2` / `§3.2` | `arch-win32`, `arch-agents`, `arch-sec-qa` | **CONCEDE & AMEND** | Exact pins matching RFC-05: `sha2 = "=0.11.3"`, `ureq = "=3.6.1"`, `rustls = "=0.23.49"`, `ring = "=0.17.14"`. Removed `rand` crate (SplitMix64 jitter). Switched MinGW thread choice to empirical M0 Gate 4 `-win32` vs `-posix` (`-Wl,-Bstatic -lwinpthread`) spike. |
| `§3.2` (TimedText redirects) | `arch-sec-qa` | **CONCEDE & AMEND** | Added strict zero-redirect rule off `www.youtube.com` and cookie-free client for experimental TimedText (`default OFF`). |
| `C2.3` / `§3.3` (SponsorBlock UX) | `arch-agents`, `arch-ui`, `arch-sec-qa` | **CONCEDE & AMEND** | Locked URL to `?category=music_offtopic`. Added honest v1 dormant notice in Settings and hide `MV +Xs` badge when `offtopic_total_s == 0.0`. |
| `§3.4` (Shared helpers) | `arch-ui`, `arch-win32` | **CONCEDE & AMEND** | Moved `fold_vietnamese_ascii`, `BROWSER_STEMS`, `strip_invisible_format_chars`, `Utf16Span`, `LyricSource`, and `ActiveLyricFrame` into `notchi-protocol`. |

**Position on Cross-Cutting Vote Items (for Round 3B):**
- **`windows` crate pin:** Support M0 empirical `objdump -p` spike (`=0.62.2` preferred if clean with `Media_Control` + `Storage_Streams`, fallback `=0.58.0`).
- **IPC transport:** Support **Single Hardened Loopback HTTP/1.1 (`127.0.0.1:<port>`, zero-`Origin`, `128 KiB` cap, `240 req/s` burst `64`)** for v1 MVP (eliminating Named Pipe SDDL `unsafe` surface for `0.07 ms` delta).
- **Hook binary (`notchi-win.exe` vs `notchi-hook.exe`):** Neutral/pragmatic — prefer **single `notchi-win.exe` in MVP** *if* real Win11 `cmd /c` warm hook time stays `<= 25 ms`, splitting to `notchi-hook.exe` (with dual-PE Gate 4!) only if DLL load exceeds `40 ms`.
- **SQLite (`rusqlite`):** Support **`winsqlite3.dll` dynamic loader** (raw `data` TEXT parsed via `serde_json` — zero `json_extract` build skew!) with zero bundled `rusqlite`.
- **Fonts & License:** Support **`GPL-3.0-only`** + **system-first DirectWrite fonts** (`Segoe UI Variable`/`Segoe UI`, `Cascadia Mono`, zero bundled TTFs in v1).
