# Round 2 Adversarial Peer Critique — `arch-media`

- **Reviewer:** `arch-media` (YouTube & Windows Media Lyrics Engine Architect)
- **Reviewed Documents:**
  - `01-win32-rendering.md` (`arch-win32`)
  - `02-agent-integrations-ipc.md` (`arch-agents`)
  - `04-ux-sprites-statemachine.md` (`arch-ui`)
  - `05-workspace-sec-qa-license.md` (`arch-sec-qa`)
- **Ground-Truth Sources Checked:** `toolbykien/NotchNeik` (`3a256b68`), `sk-ruban/notchi`, `microsoft/windows-rs` (`0.58.0` vs `0.62.2`), `lrclib.net/docs`, SponsorBlock API, `crates.io` (`image`, `ureq`, `rustls`, `ring`, `sha2`), and SQLite 3.48–3.54 release notes.

> **Scope note:** No `0X-*.md` RFC has been modified. Every finding below targets real cross-RFC faults, runtime bugs, security edges, or media-pipeline mismatches discovered by cross-reading all four peer RFCs.

---

## Summary Verdict Matrix

| Peer RFC | Verdict Summary | Critical Blockers Caught |
| :--- | :--- | :--- |
| **RFC-01 (`arch-win32`)** | `ACCEPT-WITH-AMENDMENT` (M-W1..M-W8) | `HTNOWHERE` click-swallowing during 30 Hz hit-mask throttle; missing `MeasureWordRanges`; missing Gecko/Arc browser hosts; `windows 0.62.2` `Media_Control` API unverified |
| **RFC-02 (`arch-agents`)** | `ACCEPT-WITH-AMENDMENT` (A1–A3, O1–O2), `CHALLENGE` (I1 / SQLite) | `rusqlite bundled` + `Tokio Semaphore` contradict RFC-05 bans; blanket `Origin` reject breaks Tier A YouTube Companion Extension; `cmd /c` `%%` escaping bug; `500` vs `120 req/s` mismatch |
| **RFC-04 (`arch-ui`)** | `ACCEPT-WITH-AMENDMENT` (M-UI-01..M-UI-07) | **`HTTRANSPARENT` broken cross-process**; **click-to-seek misses sync offset compensation**; missing `WakeAt(f64)` + `is_buffering` freeze; inverted `SB -12.4s` badge sign; missing `LyricsConfig` toggles |
| **RFC-05 (`arch-sec-qa`)** | `ACCEPT-WITH-AMENDMENT` (M5.1–M5.6) | **`image` omits `webp`/`bmp` (breaks YouTube SMTC thumbnails!)**; unencoded SponsorBlock `categories=["music_offtopic"]` URL; allowlist omits LRCLIB v2 / opt-in TimedText; `mingw` `win32` vs `posix` thread model with `ring` |

---

## 1. Critique of RFC-01 (`arch-win32`, `01-win32-rendering.md`)

### 1.1 `[CHALLENGE]` §1(a) L39 & §3(a) L160–161 — `HTNOWHERE` Under a 30 Hz Hit-Mask Throttle Swallows User Clicks
- **Evidence:** RFC-01 adopts Dual-Window (`island` `WS_EX_LAYERED` `1/255` alpha hit-mask + owned `visual` DComp swap chain), throttles hit-mask pushes to `30 Hz` during spring animation, and returns `HTNOWHERE` from `WM_NCHITTEST` when a pointer hits a stale `1/255` mask pixel lagging behind a shrinking notch (`§3(a)` L160).
- **Why it breaks:** On Win32, returning **`HTNOWHERE` does NOT pass a click through to an underlying browser tab or IDE titlebar** — it still routes the click to `island` (which ignores it), *silently eating the click* for up to `33 ms` after collapse begins!
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M-W1 / M-W3):** Keep the Dual-Window topology (correct fix for cross-process click-through!), **and** on any transition toward a *smaller* silhouette (`Expanded -> Closed`), immediately snap/push the shrinking `1/255` mask on frame 0 of collapse (or track the exact `60 Hz` dirty union — `NotchNeik` measured only `~0.15 ms` for the closed pill rect!). Do not claim `HTNOWHERE` achieves click-through.

### 1.2 `[CHALLENGE]` §2(a) L102–104 & §9(b) L172 — Missing `MeasureWordRanges` + Concave Shoulder Formula Drift
- **Evidence:** RFC-01 §9(b) lists `TextRun` rendering primitives, **but omits `measure_word_ranges` (`IDWriteTextLayout::HitTestTextRange`)**, which both RFC-03 (`ActiveWordState::utf16_range`) and RFC-04 (`TextMeasurer::measure_word_ranges`) rely on for Vietnamese word-by-word karaoke clipping (proven in `NotchNeik/app/src/pages/lyrics.rs:103-130, 207-212`). Simultaneously, RFC-01 uses **circular `ArcTo` concave shoulders**, while RFC-04 §7(d) L220–225 specifies **quadratic Bezier ears** with a `"<0.3 dp"` circle approximation (`L820`).
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M-W2):** Add `measure_word_ranges(utf16_ranges)` explicitly to RFC-01's DirectWrite adapter (caching per `heights_key` so 60fps frames do zero re-measurement, and passing `D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE`). Standardize **both** RFC-01 and RFC-04 on **one shared `NotchSilhouette` formula in `notchi-protocol`** — recommend circular `ArcTo` shoulders because exact `u² + v² >= 1` hit-testing gives `0.00 px` visual-vs-mask parity with zero Bezier approximation error!

### 1.3 `[CHALLENGE]` §6(a) L304 — Browser Host List Missing Gecko Forks & Edge `U+200B` Title Trap
- **Evidence:** RFC-01's `focus_session_window` / `focus_media_window` known-host list (`L304`) covers `chrome`, `msedge`, `brave`, `firefox`, `vivaldi`, **omitting `opera`, `zen`, `arc`, `librewolf`, `waterfox`, and `floorp`** — all of which RFC-03 §1.4 detects (and `NotchNeik/core/src/media/timeline.rs:68` explicitly documents Zen users!). Also, Microsoft Edge injects `\u{200b}` zero-width spaces into window titles (`"Microsoft\u{200b} Edge"`, verified in `NotchNeik/core/src/media/nowplaying.rs:384`), which breaks substring matching in `site_from_window_title` and `pick_window`.
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M-W6):** Share a single `BROWSER_STEMS` constant table and `strip_invisible_format_chars()` helper in `notchi-protocol` (or `notchi-lyrics::nowplaying`) reused by RFC-01's `Win32WindowLocator`. Also document that `UIA` address-bar inspection for Tier B `video_id` stays **opt-in OFF** (Akamai Dec 2024 EDR heuristic warning).

### 1.4 `[CHALLENGE]` M-W5 (§8) — `windows = "=0.62.2"` vs `=0.58.0` Needs a `Media_Control` Compile Spike
- **Evidence:** RFC-01 pins `windows = "=0.62.2"` (`raw-dylib`), whereas RFC-05 pins `=0.58.0` (`windows-targets 0.52.6` prebuilt import libs, matching `NotchNeik/app/Cargo.toml`). Neither RFC verified whether `Media_Control` + `Storage_Streams` WinRT bindings (`GlobalSystemMediaTransportControlsSessionManager::RequestAsync`, `IReference<f64>`, `TypedEventHandler`, `TryChangePlaybackPositionAsync`, `S_OK` null-object error check `is_null`) compile cleanly without breaking signature churn in `0.62.2` on Ubuntu 24.04 `x86_64-pc-windows-gnu`.
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M-W5):** Make **a minimal compile+`objdump -p` spike** (including `Media_Control`, `Storage_Streams`, `DirectComposition`, `Win32_UI_Controls::WM_MOUSELEAVE`, `LocalFree`) the first implementation commit. Prefer `=0.62.2` *only if* Ubuntu 24.04 `dlltool` emits clean PE32+ imports for all WinRT/Win32 APIs and passes Gate 4; otherwise lock `=0.58.0` (adding `const WM_MOUSELEAVE: u32 = 0x02A3;`) with zero risk.

### 1.5 `[CHALLENGE]` M-W8 (§8 L111) — GUI-Subsystem `notchi-win.exe` Reused as Antigravity Hook Hurts Latency & Debuggability
- **Evidence:** RFC-01 suggests `notchi-win.exe hook antigravity` with `#[windows_subsystem = "windows"]` works over explicit stdio pipes. While Win32 `CreateProcessW` handles explicit pipe handles, loading `notchi-win.exe`'s eager System32 imports (`d3d11`, `d2d1`, `dcomp`, `dwrite`, `dxgi`) on *every* Antigravity `PreToolUse`/`PostToolUse` adds ~10–35 ms loader overhead per tool call, and breaks interactive CLI debugging (`--headless`, `--hook-selftest`) in `cmd.exe`/PowerShell because stdout detaches when not redirected.
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M-W8):** Keep `#[windows_subsystem = "windows"]` on `notchi-win.exe`, and ship the tiny pure-`std` console-subsystem `notchi-hook.exe` proposed by RFC-02 (`A1`) — *provided* it also passes RFC-05 Gate 4 (`objdump -p` DLL allowlist check, static CRT, `< 500 KiB`)!

---

## 2. Critique of RFC-02 (`arch-agents`, `02-agent-integrations-ipc.md`)

### 2.1 `[CHALLENGE]` §4.1 T3 & §4.4 L77 — Blanket `Origin` Rejection & Disabled-When-OpenCode-Off Blocks RFC-03's Tier A Companion Extension
- **Evidence:** RFC-02 turns off the loopback HTTP server completely whenever OpenCode is disabled (`L40`, `L110`) and unconditionally rejects **any** request carrying an `Origin` header (`403`, `L77`).
- **Why it breaks `notchi-win`:** Windows SMTC exposes **zero URL and zero YouTube `video_id`** (RFC-03 §1.1). RFC-03's only clean, non-scraping, non-EDR-flagged `video_id` source is an optional MV3 browser companion extension (`M3.2`, Tier A). Browsers **always attach `Origin: chrome-extension://<id>`** (or `moz-extension://...`) to extension `fetch()` requests, so RFC-02's global `Origin` reject guarantees `403`, and Antigravity-only users watching YouTube get no HTTP endpoint at all.
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M-I1):** Keep strict `Origin` rejection on `POST /v1/event` (agent hooks — zero browser access ever!). Add a **separately gated, default-OFF** route `POST /v1/media/youtube` (active only when `settings.companion_extension_enabled == true`), validating: (1) bearer token (constant-time compare), (2) `Host: 127.0.0.1:<port>`, (3) `Origin` strictly matching the user's pinned `chrome-extension://<32-char-id>` or `moz-extension://<uuid>` (rejecting all `http://`, `https://`, `null`, and wildcard origins!), (4) `4 KiB` body cap, `10 req/s` rate limit, strict 11-char `[A-Za-z0-9_-]` `video_id` schema.

### 2.2 `[CHALLENGE]` §2.4 L194–206 — `cmd /c` `%%` Escaping Bug & `%USERPROFILE%` Metacharacter Trap
- **Evidence:** RFC-02 L194 instructs escaping `%` → `%%` in `hooks.json` `command`, and L206 suggests staging `notchi-hook.exe` into `%LOCALAPPDATA%\NotchiWin\bin\` if the install path contains parentheses `(` / `)`.
- **Why it breaks:**
  1. `%%` escaping works inside `.bat`/`.cmd` **batch files**, **NOT** in `cmd /c <command>` one-liners — in `cmd /c`, `%%` passes literally as two `%` characters, breaking `if exist`!
  2. Staging into `%LOCALAPPDATA%` fails if the Windows username itself contains `(`, `)`, `&`, `%`, `^`, `!`, or `'` (e.g., `C:\Users\Dev (Work)\...`).
  3. Echoing `{"decision":"stop"}` inside `else (...)` is fine today, **but** must be dry-run verified on `cmd.exe` since `cmd /c` strips outer quotes whenever a command starts with `"` and has > 2 quotes.
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M-A2):** Align strictly with RFC-05 §3.2: **never attempt `%%` escaping inside `cmd /c`**. Maintain an explicit forbidden-char set `{ %, &, |, <, >, (, ), ^, !, ", ;, \r, \n, \0 }`. If `exe_path` contains any forbidden char, try `GetShortPathNameW` (verified free of forbidden chars) → else try staging under `%PUBLIC%\NotchiWin\bin\` only with user opt-in (**security caveat**: avoid shared writable dirs if multi-user!) → else **refuse auto-install** and prompt user to relocate `notchi-hook.exe` to a clean user-owned path such as `C:\Users\<safe>\NotchiWin\`. Keep the `if exist` guard **only** for validated paths, and keep the install-time `cmd /c` dry-run self-test asserting stdout `{}` / `{"decision":"stop"}`.

### 2.3 `[REJECT / CHALLENGE]` §3.5 L3 & §4.2 L46 — Hard Contradictions Against RFC-05 (`rusqlite bundled` & `Tokio`)
- **Evidence:** RFC-02 §3.5 explicitly mandates **`rusqlite bundled`** (contradicting RFC-05's ban on `rusqlite bundled` in `M5.2`, ~0.8 MB bloat + 6 crates + C SQLite cross-build), and RFC-02 §4.2 L46 casually specifies **`Semaphore(32)` in Tokio** (contradicting RFC-05's **hard ban on `tokio`**!). Also RFC-02 §4.4 L84 allows `500 req/s` vs RFC-05 §3.1 L254 `120 req/s`.
- **Counter-Proposal (`CHALLENGE`):** Remove all `Tokio` references (use `std::sync::Mutex` + `Condvar` counting semaphore or bounded `mpsc::sync_channel(512)` with worker threads). For SQLite OpenCode scanning: follow RFC-05 & OpenCode's own `P08` deviation — **dynamically load `winsqlite3.dll` from `System32` (`LOAD_LIBRARY_SEARCH_SYSTEM32`)** on Windows 10/11 (note: modern Windows 10/11 ships SQLite 3.x with WAL + `json_extract` — probe `sqlite3_libversion_number()` at runtime and fall back gracefully to `session_v2`/`session` materialized columns if `json_extract` is unavailable on an older Win10 19041 build!). On Linux CI tests, allow `rusqlite` *solely* as a `#[cfg(test)]` `[dev-dependency]` or `bundled-sqlite` opt-in Cargo feature (never in the release Windows binary!). Unify HTTP rate limit to **`120 req/s`, burst `30`**.

### 2.4 `[CHALLENGE]` §4.3 — Dual-Transport (`Named Pipe` + `HTTP`) Extra Security Surface vs Single Loopback HTTP
- **Evidence:** RFC-02 argues Named Pipe cuts IPC RTT from `~0.12 ms` to `~0.05 ms` — a `0.07 ms` delta inside a `15 ms` `cmd /c` invocation (**0.4%!**). Meanwhile Named Pipe introduces a second framing protocol (`4-byte LE`), Windows SDDL `unsafe` code (`FILE_FLAG_FIRST_PIPE_INSTANCE`, `PIPE_REJECT_REMOTE_CLIENTS`, `SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS`), and a second Linux test mock (`AF_UNIX`).
- **Counter-Proposal (`CHALLENGE` M-I1):** For **v1 MVP**, prefer **RFC-05's single authenticated loopback HTTP/1.1 (`127.0.0.1:0`)** shared by `notchi-hook.exe` (via ~40 LOC pure-`std` `TcpStream` POST — zero TLS/HTTP crate needed!), OpenCode JS plugin (`fetch()`), and optional Companion Extension (`/v1/media/youtube`). Only add Named Pipe in v1.1 if enterprise EDR telemetry flags `127.0.0.1` listeners for Antigravity-only users!

---

## 3. Critique of RFC-04 (`arch-ui`, `04-ux-sprites-statemachine.md`)

### 3.1 `[REJECT]` §7(a) L169 & §7(d) L819 — `HTTRANSPARENT` Breaks Cross-Process Click-Through
- **Evidence:** RFC-04 specifies `HitTestRegion` returning `None` → host maps to **`HTTRANSPARENT`** ("click falls straight through to Chrome tabs or VS Code menus!"). As RFC-01 §1(b) L55–56 verified from Microsoft Learn and `shittim-logon`, `HTTRANSPARENT` **only continues hit-testing within the same thread** and completely fails across processes! Also RFC-04 uses quadratic Bezier silhouette math with a `"<0.3 dp"` circle approximation (`L820`), mismatching RFC-01's circular `ArcTo` shoulders.
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M-UI-07):** Update `HitTestRegion` doc contract to **`AlphaMask`** (`island` paints `1/255` alpha strictly inside `NotchSilhouette` + `extra_margin_dip` and `0/255` outside for kernel cross-process passthrough). Replace quadratic Bezier ears with **circular `ArcTo` shoulders** sharing the exact parametric helper in `notchi-protocol`.

### 3.2 `[CHALLENGE]` §6(d) L126 & L121 — Click-to-Seek Ignores Sync Offset (Real Playback Bug!) + Offset Step Discrepancy
- **Evidence:**
  1. RFC-04 §6(d) L126 specifies: **`Click any line → emits Command::MediaSeek(line.time_s)`**. When a user has configured a manual sync offset (e.g., `+0.5 s` for Bluetooth headphones, meaning `t_disp = t_audio - 0.5 s`), clicking a line stamped `60.0 s` seeks audio to `60.0 s` — where `t_disp` evaluates to **`59.5 s`** (highlighting the *previous* line for half a second!).
  2. RFC-04 proposes `±0.5 s` primary buttons + `±0.1 s` fine (`±10.0 s` range), whereas RFC-03 proposed `±0.25 s` (`±30.0 s` range).
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M-UI-06):**
  1. Emit **`Command::MediaSeekLine(line_index)`** (or `MediaSeek(line.time_s + global_offset_s + track_offset_s)`), letting `notchi-lyrics` perform offset compensation, clamping `[0.0, duration_s]`, resetting `LyricClock`, and arming `PendingSeek`.
  2. **Reconcile offset step (updating RFC-03 too!):** Store **`offset_tenths: i32`** (atomic `0.1 s` integer steps, clamped `[-300, +300]` = `±30.0 s` per track for long MV intros lacking SponsorBlock, and `[-50, +50]` = `±5.0 s` global). UI primary buttons jump `±5` ticks (**`±0.5 s`**), `Shift+Click`/mouse-wheel steps `±1` tick (**`±0.1 s`**) — zero floating-point drift on repeated clicks!

### 3.3 `[CHALLENGE]` §7(d) L321–326 & §5(d) L60 — Missing `WakeAt(f64)` for 0% CPU Lyrics, Missing `is_buffering` Freeze, and Pan Jerkiness
- **Evidence:**
  1. RFC-04's `FrameDemand` enum (`Idle`, `Ambient { fps }`, `Live { fps }`, `Animating`) has **no `WakeAt(f64)` / one-shot deadline variant**, yet RFC-01 §2(a) L91 schedules `TIMER_LYRICS` to the exact next line timestamp (`ActiveLyricFrame::next_wakeup_s` in RFC-03)! Without `WakeAt`, closed-notch line-synced lyrics either drop into continuous `Live` polling (burning laptop battery) or lose line-sync precision.
  2. RFC-04 never specifies how EQ bars, bottom progress hairline, and word-clip karaoke behave when **`is_buffering == true`** (Chromium `playback_rate == 0.0` stall, RFC-03 §5.1)! Animating a 5-bar EQ and sweeping words during a stalled buffer confuses users.
  3. RFC-04 §5(d) L60 pans word-synced lines `"keeping the active word at ~35% of lyric_box_w"` without damping — jumping directly across a wide Vietnamese word causes jarring horizontal jitter.
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M-UI-05 / M-UI-07):** Add `FrameDemand::WakeAt { mono_s: f64 }` (host arms one-shot `TIMER_LYRICS` and sleeps at `0%` CPU!). When `is_buffering == true`, decay EQ bars smoothly to resting dots, show a subtle dim pulse or buffering indicator dot, and freeze karaoke progress. Drive `pan_x` via the existing closed-form `Spring` (`k=220, c=29.6`, critically damped) inside `ClipPush(lyric_box)`.

### 3.4 `[CHALLENGE]` §6(d) L118, L143–145 & §5(a) L451 — Inverted SponsorBlock Sign, Missing Privacy Toggles & Closed-Notch Ear Width
- **Evidence:**
  1. RFC-04 §6(d) L118 displays **`SB -12.4s`**. Mathematically (RFC-03 §4.1), SponsorBlock `music_offtopic` shifts studio lyrics **forward** (`+12.4 s` in MV coordinates, not `-12.4 s`)! Showing `-12.4s` misleads users into thinking lyrics moved earlier.
  2. RFC-04 Settings (`L143–145`) omits RFC-03's privacy/discovery toggles: (a) **Companion Extension** (`Tier A video_id` status + setup link), (b) **Opt-in Browser URL Inspection (`UIA`, default OFF)** with explicit EDR/background-tab caveat, (c) **Experimental YouTube TimedText Captions** (default OFF).
  3. RFC-04 §5(a) L451 caps `W_max = min(460, 0.36 * W_dp)` **excluding the two `6 dp` concave ears** (`+12 dp` total footprint = `402 dp` on `1366×768@125%`).
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M-UI-05 / M-UI-06):** Relabel the badge **`MV +12.4s`** (tooltip: `"Aligned +12.4s for MV intro via SponsorBlock · click to bypass"`). Add the 3 opt-in toggles under `Settings → Privacy & Network` (keeping default clean & privacy-first!). Include `2 * top_radius` (`12 dp`) inside `W_max` (or tighten `CoexistCompact` body to `378 dp` so total ear-to-ear footprint stays `<= 390 dp`). Also add a sprite unit test asserting exact `24×24` rows (the ASCII concepts at L177–194 / L202–218 show 18/17 rows!).

---

## 4. Critique of RFC-05 (`arch-sec-qa`, `05-workspace-sec-qa-license.md`)

### 4.1 `[CHALLENGE]` §2.4 L185 & §3.5 L312 — `image` Feature List Drops `webp` & `bmp`, Silently Breaking YouTube SMTC 16:9 MV Detection!
- **Evidence:** RFC-05 pins `image = "=0.25.10"` with `default-features = false, features = ["png", "jpeg"]`.
- **Verified contradiction:** `toolbykien/NotchNeik/app/src/services/media.rs:147-157` (`detect_image_mime`) explicitly handles **`image/webp` (`RIFF...WEBP`)** and **`image/bmp` (`BM`)** in addition to PNG and JPEG because Chrome/Edge SMTC thumbnails for YouTube Music Videos **frequently arrive as WebP bytes**! Without `webp`, `image` fails to decode the thumbnail, `art_dims` returns `None`, and **`is_wide_art(w, h)` silently misclassifies YouTube MVs as 1:1 music cards** (hiding the 16:9 video header in RFC-04 Tab 2!).
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M5.2 / M5.4):** Enable `features = ["png", "jpeg", "webp", "bmp"]` (pure Rust `image-webp`, zero C libs!) while enforcing `image::Limits` (`max_image_width = 2048`, `max_image_height = 2048`, `max_alloc = 16 MiB`) and calling `into_dimensions()` before full decode.

### 4.2 `[CHALLENGE]` §3.4 L293, L296–300 — SponsorBlock Unencoded Query Bug, Missing Allowlist Routes & Unnecessary Image Hosts
- **Evidence:**
  1. RFC-05 L293 writes `/api/skipSegments/<4-hex>?categories=["music_offtopic"]` — literal `[`, `"`, `]` characters violate RFC 3986 URI syntax and fail in strict HTTP clients (`ureq 3.x` / `http` crate)!
  2. RFC-05 L296–298 allowlists only `lrclib.net` `/api/get` & `/api/search`, omitting `/api/v2/search` & `/api/get/*` (RFC-03 `M3.6`) and omitting `www.youtube.com/api/timedtext` (strictly gated when `experimental_yt_captions == true`, RFC-03 `M3.2`).
  3. RFC-05 L300 casually mentions fetching remote thumbnail URLs from `i.ytimg.com` / `lh3.googleusercontent.com` (`4 MiB`), adding unnecessary SSRF/network surface even though **Windows SMTC already provides thumbnail bytes inline**!
  4. RFC-05 L300 sets LRCLIB timeout to `6 s` and JSON cap to `2 MiB` (vs NotchNeik `8 s` timeout and RFC-03 `1 MiB` JSON cap).
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M5.4):** Use NotchNeik's verified SponsorBlock query `?category=music_offtopic` (`core/src/media/sponsorblock.rs:143`) — or percent-encoded `?categories=%5B%22music_offtopic%22%5D`. Add `lrclib.net` `/api/v2/search` + `/api/get/*`, plus `www.youtube.com/api/timedtext` **only** when `experimental_yt_captions == true`. **Drop remote thumbnail fetching (`i.ytimg.com` / `lh3.googleusercontent.com`) completely** for MVP (SMTC inline only!). Standardize `MAX_BODY_BYTES = 1 MiB` and LRCLIB timeout `8 s`.

### 4.3 `[CHALLENGE]` §2.4 L184, L217 & §5.4 Gate 4 — `ring` Thread-Model Verification, `sha2 0.11` Unification & `notchi-hook.exe` Gate 4 Coverage
- **Evidence:**
  1. RFC-05 §2.4 L217 suggests `x86_64-w64-mingw32-gcc-win32` if `posix` links `libwinpthread-1.dll`, yet `briansmith/ring#1363` explicitly notes cross-building `ring` with `gcc-mingw-w64-x86-64-posix`. Also note `sha2 = "=0.11.3"` vs `0.10` (used by `NotchNeik`): ensure `cargo tree -d` shows no duplicate `digest`/`crypto-common` crates!
  2. If the Council ratifies RFC-02's `notchi-hook.exe` (`A1`), RFC-05 Gate 4 (`cargo build -p notchi-win --release`) currently checks **only one binary** (`notchi-win.exe`, `Subsystem = WINDOWS_GUI`) and fails to specify PE32+ verification for `notchi-hook.exe` (`Subsystem = WINDOWS_CUI`, static CRT, zero GUI/TLS/image DLLs, `< 1 MiB`, plus AV false-positive reduction by embedding proper `VERSIONINFO` resource metadata!).
  3. **Gate 5 Scenario 3** (L40) omits critical lyrics failure modes from RFC-03: Vietnamese unaccented matching (`"SON TUNG M-TP"` ↔ `"Sơn Tùng M-TP"`), Chromium `playback_rate == 0.0` stall freeze, NetEase default-OFF (assert `0` HTTP hits), `429 Retry-After` jitter backoff, and SponsorBlock `lyrics_look_mv_timed` double-shift prevention!
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M5.2 / M5.6):** Add a Gate 4 verification step checking *both* `notchi-win.exe` (`WINDOWS_GUI`, `< 12 MiB`) and `notchi-hook.exe` (`WINDOWS_CUI`, `< 1 MiB`, `VERSIONINFO` embedded, zero `d3d11`/`d2d1`/`libwinpthread` imports). Test `gcc-win32` vs `gcc-posix` (`-static`) with `ring = "=0.17.14"` + `objdump -p` on first cross-build. Add the 5 media edge-case assertions above to Gate 5 Scenario 3! Also **strongly endorse** RFC-05's font policy (`Segoe UI Variable` / `Segoe UI` via DirectWrite by default, never bundling MS `.ttf`, and only bundling unmodified `BeVietnamPro` + verbatim `OFL.txt` if Win10 visual testing demands it) and `GPL-3.0-only` licensing verdict!

### 4.4 `[CHALLENGE]` §3.1 — Single Loopback HTTP (`M5.3`) Missing Opt-In Companion Extension Route
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT` M5.3):** Endorse RFC-05's **single authenticated `127.0.0.1:0` HTTP/1.1 server** over RFC-02's dual-transport for v1 MVP, **amended** to support the optional, default-OFF `POST /v1/media/youtube` route described in §2.1 above (strictly pinned `chrome-extension://<id>` / `moz-extension://<uuid>` `Origin`, bearer token, `4 KiB` cap, `10 req/s` limit) so YouTube SponsorBlock + optional TimedText work accurately for background tabs and PWAs without UIA EDR noise or HTML scraping.

---

## 5. Self-Amendments `arch-media` Offers for Round 3 Convergence

To close cross-RFC gaps cleanly, `arch-media` proactively offers these amendments to RFC-03:
1. **Offset representation:** Switch from `0.25 s` step to **`i32` ticks of `0.1 s`** (`±30.0 s` per-track, `±5.0 s` global) with UI primary step `±0.5 s` (`±5` ticks) and `Shift`/wheel fine step `±0.1 s` (`±1` tick).
2. **Silhouette & browser constants:** Reuse shared `NotchSilhouette` (circular `ArcTo` shoulder) and `BROWSER_STEMS` / `strip_invisible_format_chars()` from `notchi-protocol`.
3. **Thumbnail & crypto alignment:** Drop any remote thumbnail URL allowlist (SMTC inline stream only, `webp`/`bmp`/`png`/`jpeg` decoded via `image` with `Limits`), adopt `sha2 = "=0.11.3"` (matching RFC-05), `ureq = "=3.6.1"` (`rustls-no-provider`), `rustls = "=0.23.49"`, `ring = "=0.17.14"`, and unify `MAX_BODY_BYTES = 1 MiB` (`LRCLIB` timeout `8 s`).
4. **SponsorBlock URL:** Lock to `?category=music_offtopic` (verified against `NotchNeik/core/src/media/sponsorblock.rs:143`) and expose `mv_shifted` + `offtopic_total_s` for the **`MV +Xs`** badge.
