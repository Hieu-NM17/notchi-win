# Round 2 Adversarial Peer Critique — `arch-win32`

- **Reviewer:** `arch-win32` (Windows Systems, Win32 Overlay & Rendering Architect)
- **Council Round:** Round 2 (`Phản biện lẫn nhau` — Adversarial Cross-RFC Stress Test)
- **RFCs Reviewed:** `02-agent-integrations-ipc.md`, `03-youtube-lyrics-engine.md`, `04-ux-sprites-statemachine.md`, `05-workspace-sec-qa-license.md`
- **Status:** Submitted for Round 3 Rebuttal & Final Vote
- **Date:** 2026-12-30

> No rubber-stamping. Every verdict below (`REJECT` / `CHALLENGE` / `ACCEPT-WITH-AMENDMENT`) is backed by Win32/DWM OS contracts, verified upstream code, `crates.io`/GitHub evidence, or concrete numeric bounds, paired with an actionable counter-proposal.

---

## 1. Critique of RFC-02 (`02-agent-integrations-ipc.md` — `arch-agents`)

### C-AG-1 — **`CHALLENGE`** · Motion A1: Dedicated `notchi-hook.exe` vs Single GUI Binary (AV, Packaging & QA Cost)
- **Target:** RFC-02 §2.1, §2.3 (Motion A1)
- **Defect:** Shipping a second unsigned console binary (`notchi-hook.exe`, ~300 KB) solely to shave `~5–20 ms` of DLL loader time introduces three real Windows operational penalties:
  1. **SmartScreen / Defender false positives:** Small (~300 KB) unsigned executables that read `stdin` and connect to Named Pipes/localhost sockets match generic infostealer/C2-shim heuristics far more aggressively than a single GUI desktop app.
  2. **Orphan / drag-copy breakage:** Portable users moving `notchi-win.exe` without `notchi-hook.exe` silently break hooks (falling back to the `if exist` no-op).
  3. **Double PE32+ release burden:** Requires two `.rc` manifests, two VERSIONINFO blocks, two `embed-resource` targets, and modifying RFC-05 Gate 4 (which asserts a single `WINDOWS_GUI` PE32+ binary!).
- **Win32 Fact Check:** On Windows, a `WINDOWS_GUI` (`windows_subsystem = "windows"`) binary spawned with redirected pipe handles (`CreateProcessW` `hStdInput`/`hStdOutput`, as Antigravity does) **inherits valid `STD_INPUT_HANDLE` / `STD_OUTPUT_HANDLE` and writes `{}` cleanly with zero console flash** — and `main()` can short-circuit `hook antigravity` before `SetDefaultDllDirectories` / `CoInitializeEx` / window or GPU creation. (Only *static* PE imports like `d2d1.dll` / `d3d11.dll` load, ~4–10 ms warm.)
- **Counter-Proposal:** Prefer **single-binary `notchi-win.exe hook antigravity`** in MVP if warm wall time under `cmd /c` stays `<= 25 ms` (verify on real Windows 10/11). Only split out `notchi-hook.exe` if benchmarked `notchi-win.exe` DLL init exceeds `40 ms` — and if split, update RFC-05 Gate 4 to audit *both* binaries (`WINDOWS_GUI` + `WINDOWS_CUI`) and include SHA-256 verification of the staged helper.

### C-AG-2 — **`CHALLENGE`** · §2.4: `GetShortPathNameW` 8.3 Fallback Is Broken on Modern Windows 10/11 Volumes
- **Target:** RFC-02 §2.4 (lines 206, 260)
- **Defect:** RFC-02 relies on `GetShortPathNameW` to sanitize install paths containing `(` or `)` (e.g., `C:\Program Files (x86)\...`) inside `if exist "<path>" ("<path>" antigravity) else (echo {})`. **Since Windows Vista/10/11, NTFS 8.3 short-name generation is disabled by default on secondary/data/NVMe volumes** (`NtfsDisable8dot3NameCreation = 2` = per-volume, verified in `industrialmonitordirect.com` 2026-09-27 guide). On such volumes, `GetShortPathNameW` returns the **long path unchanged**, so `)` inside `(...)` breaks `cmd.exe`'s parser and hangs or errors the hook! Furthermore, `%` inside a path triggers `cmd.exe` environment variable expansion, and `!` breaks under delayed expansion.
- **Counter-Proposal:** Drop `GetShortPathNameW` as a primary fix. Validate the **final executable path** against the strict forbidden set `{&, |, <, >, (, ), ^, !, %, ", ;, \r, \n, \0}` (spaces remain fine inside quotes). If the primary path violates the set, stage to `%LOCALAPPDATA%\NotchiWin\bin\` *and re-validate that staged path too* (because `%USERPROFILE%` itself can contain `&` or `(`!). If still unsafe, abort auto-install cleanly with an explicit UI path error — never write an unverified `if exist` block.

### C-AG-3 — **`CHALLENGE`** · Motion I1: Dual-Transport (Named Pipe + Loopback HTTP) Doubles `unsafe` Surface for `~0.07 ms`
- **Target:** RFC-02 §4.1–§4.4 (Motion I1)
- **Defect:** RFC-02 concedes Windows Loopback Fast Path HTTP/1.1 takes `~0.08–0.20 ms` vs Named Pipe `~0.02–0.08 ms` — a **`0.07 ms` difference buried inside `15 ms` of `cmd /c` overhead (0.4% of hook latency)**! Yet Dual-Transport requires implementing and security-auditing:
  - Raw `unsafe` Win32 SDDL DACL formatting (`ConvertStringSecurityDescriptorToSecurityDescriptorW`),
  - `PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED` async overlapped I/O + `FILE_FLAG_FIRST_PIPE_INSTANCE` + `PIPE_REJECT_REMOTE_CLIENTS`,
  - Client `SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS` flags,
  - A parallel `#[cfg(unix)]` UDS server for Linux CI,
  - *Plus* the full loopback HTTP/1.1 server anyway for OpenCode!
  Also note two numeric conflicts with RFC-05: RFC-02 specifies `64 KiB` body cap and `500 req/s` rate limit, vs RFC-05's `256 KiB` and `120 req/s` (`burst 30`).
- **Counter-Proposal:** Adopt **Single Hardened Loopback HTTP/1.1 (`127.0.0.1:0`)** for v1 (bound *only* when Antigravity or OpenCode integration is enabled — zero open port if both disabled!). Zero Named Pipe SDDL `unsafe` code, 100% identical codepath across Windows & Linux CI, and `std::net::TcpStream` gives deterministic connect/write timeouts. Unify limits across RFC-02 and RFC-05 to **`128 KiB` max body** and **`240 req/s` sustained / `burst = 64`** (absorbs parallel 20-worker `swarm` bursts without dropping events!).

### C-AG-4 — **`CHALLENGE`** · §3.5: `rusqlite` `bundled` Conflicts with RFC-05 & `winsqlite3.dll` Has Win10 JSON1 Version Skew
- **Target:** RFC-02 §3.5 (line 454)
- **Defect:** RFC-02 mandates `rusqlite` `bundled`, directly colliding with RFC-05's hard ban (6 crates, ~0.8 MB bloat, heavy C compile — even OpenCode's own CLI rejected it in `P08-zed-system-sqlite.md`). Conversely, switching blindly to System32 `winsqlite3.dll` exposes a **hidden SQL hazard**: RFC-02's V1/V2 fallback queries call `json_extract(data, '$.model.id')`, which depends on SQLite JSON1 availability/behavior varying across Windows 10 builds (`winsqlite3.dll` was updated out-of-band as recently as Windows 10 `19045.7943`).
- **Counter-Proposal:** Do **not** bundle `rusqlite`. Treat OpenCode's live `usage_updated` HTTP push as the primary live metric path, and load `winsqlite3.dll` optionally via `LoadLibraryExW(..., LOAD_LIBRARY_SEARCH_SYSTEM32)` with **zero SQL `json_extract()` calls** — select raw `data` TEXT columns (`SELECT id, data FROM session_message WHERE type = 'assistant' AND time_updated > ?1`) and parse JSON in pure Rust `serde_json` (`notchi-agents`, 100% Linux-testable and immune to SQLite JSON1 build skew!).

### C-AG-5 — **`ACCEPT-WITH-AMENDMENT`** · §1.1 & §2.6: Missing `pid` When `notchi-win` Starts Mid-Session Breaks Jump-to-Focus
- **Target:** RFC-02 §1.1 (line 87), §2.6 (lines 325–331)
- **Defect:** Sending `pid` *"only on `session_start`, never hot tool events!"* fails whenever `notchi-win` launches *after* an Antigravity/OpenCode session is already open — `pid` stays `None` permanently, degrading RFC-01's `Toolhelp32` ancestor matching to title-only guessing (which breaks when two VS Code or Terminal windows open similarly named folders!).
- **Counter-Proposal:** Include `pid` on `session_start` **AND** whenever the hook detects a fresh daemon `started_ms` in `ipc.json` (or when `session_id` has not yet been seen by this daemon lifetime). Also explicitly specify that `transcript.jsonl` handles MUST be **opened → read → closed immediately** per poll/event (never held open across idle periods, even with `FILE_SHARE_DELETE`).

---

## 2. Critique of RFC-03 (`03-youtube-lyrics-engine.md` — `arch-media`)

### C-MD-1 — **`REJECT` (HTTP Endpoint Clause)** · §3.2 & §6 / Cross-RFC Note: `Origin: chrome-extension://...` Must NOT Punch Through Loopback HTTP
- **Target:** RFC-03 line 261 (Cross-RFC note to `arch-agents`)
- **Defect:** RFC-03 asks the loopback IPC HTTP server to accept `/v1/media/youtube` with **`Origin: chrome-extension://...` allowlisted** and a bearer token. This breaks two security invariants simultaneously:
  1. **Breaks RFC-05's strict no-`Origin` CSRF firewall:** Once the HTTP server accepts *any* `Origin` header, a compromised/malicious browser extension (or `DeclarativeNetRequest`-rewritten header, per `deepseek-harness-handbook` 2026-08-27) gets a direct path into localhost IPC.
  2. **MV3 extensions cannot read `ipc.json`:** Chrome/Edge MV3 service workers have **no filesystem access** (`node:fs` does not exist!), so an extension cannot discover the ephemeral port or 256-bit bearer token from `%LOCALAPPDATA%\NotchiWin\ipc.json` anyway!
- **Counter-Proposal:** Keep `/v1/media/youtube` **out of the v1 loopback HTTP server**. When the optional MV3 Companion Extension is built post-v1, integrate it via **Chrome/Edge Native Messaging Host** (`stdio` 4-byte LE JSON launched by the browser using `HKCU\Software\Google\Chrome\NativeMessagingHosts\...` locked to our exact `allowed_origins` extension ID — zero HTTP port, zero token bootstrap problem, zero CORS exception!).

### C-MD-2 — **`CHALLENGE`** · §1.4 & §3.2: `IUIAutomation` `FindAll(TreeScope_Subtree)` Latency & Permanent Browser AX-Tree Tax
- **Target:** RFC-03 §1.4 (line 114), §3.2 (line 211), `WindowLocator::focus_media_window`
- **Defect:** Calling `IUIAutomation::FindAll(TreeScope_Subtree, ...)` on Chromium/Edge windows carries two nasty Windows costs that RFC-03 does not bound:
  1. Querying `TreeScope_Subtree` on a browser with 60–100 tabs forces Chromium to **materialize its full accessibility tree** (permanently increasing browser RAM/CPU until restart!).
  2. A hung/busy renderer tab can stall `FindAll` for `> 1,000 ms` inside COM cross-process marshaling.
- **Counter-Proposal:** Keep `UiaVideoIdResolver` **default OFF** (strong agree on `M3.2`), and tighten `WindowLocator::focus_media_window` to: (a) enforce `IUIAutomation::ConnectionTimeout` (`<= 400 ms`) & `TransactionTimeout` (`<= 400 ms`) on the worker thread, (b) use `TreeScope_Descendants` bounded with `FindFirst`/cached property requests (`UIA_CacheRequest` for `Name` + patterns) rather than uncached per-element cross-process IPC calls (`el.CurrentName()` in a loop is `O(tabs)` IPC round-trips!), and (c) **never** invoke UIA during background track changes — only on explicit user click!

### C-MD-3 — **`CHALLENGE`** · §5.4 & §7.4: Contract Mismatches on Sync Offset Steps, `next_wakeup_s`, and DirectWrite Layout Caching
- **Target:** RFC-03 §5.2, §5.4 (`ActiveLyricFrame`), `M3.3`
- **Defect:** Three concrete cross-RFC mismatches:
  1. **Offset step conflict:** RFC-03 uses `0.25 s` fine / `0.50 s` coarse (`±30 s` track, `±5 s` global); RFC-04 uses `0.5 s` primary / `0.1 s` fine (`±10 s` track). Having three different step sizes creates confusing UX and divergent cache schemas.
  2. **`next_wakeup_s` dropped at UI boundary:** `ActiveLyricFrame::next_wakeup_s: Option<f64>` has **no field** in RFC-04's `FrameDemand` (`Idle | Ambient{fps} | Live{fps} | Animating`). Without a `WakeAt(f64)` variant, `notchi-win` cannot arm the 0% CPU `TIMER_LYRICS` one-shot timer between lines!
  3. **DirectWrite UTF-16 word-range coordinate ambiguity:** `ActiveWordState::utf16_range: (u32, u32)` omits whether it is `(start, len)` or `(start, end)`! DirectWrite `DWRITE_TEXT_RANGE` uses **`(startPosition, length)`** — mixing up `end` vs `length` silently corrupts every Vietnamese karaoke sweep!
- **Counter-Proposal:**
  1. Standardize persisted `track_offset_ds: i32` in **0.1 s deciseconds** (`±300` = `±30.0 s` track, `±50` = `±5.0 s` global); UI primary buttons jump **`±5` (`±0.5 s`)**, `Shift+Click`/wheel steps **`±1` (`±0.1 s`)** (exact match with `NotchNeik`'s `LYRICS_SYNC_STEP_S = 0.1`).
  2. Explicitly type `utf16_range` as a named struct `Utf16Span { pub start: u32, pub len: u32 }` (never an ambiguous `(u32, u32)` tuple!).
  3. Add `FrameDemand::WakeAt { deadline_mono_s: f64 }` (agreed across RFC-01, RFC-03, RFC-04).

### C-MD-4 — **`CHALLENGE`** · §1.2 & §1.4: `ART_MAX_BYTES = 16 MiB` / `4096×4096` Exceeds RFC-05 Decompression-Bomb Cap
- **Target:** RFC-03 §1.4 (line 109) vs RFC-05 §3.5 (line 312)
- **Defect:** RFC-03 allows `16 MiB` raw thumbnail bytes and `4096×4096` pixels (uncompressed RGBA = **`64 MiB`!**), whereas RFC-05 hard-caps thumbnails at **`4 MiB` encoded** and **`2048×2048` (`16 MiB` alloc)**. Allowing `64 MiB` decode spikes for a `160×90 dp` notch thumbnail violates our low-memory target (would quadruple `notchi-win`'s idle RAM on a malicious/oversized cover!).
- **Counter-Proposal:** Unify to **`ART_MAX_BYTES = 4 MiB`**, `max_image_width = 2048`, `max_image_height = 2048`, `max_alloc = 16 MiB`, and downsample immediately after decode to `<= 320 px` long edge before caching in GPU/Direct2D memory (`320×180×4 = 230 KiB` vs `64 MiB`!).

### C-MD-5 — **`ACCEPT-WITH-AMENDMENT`** · §6.4: Align `sha2`, `ureq`, and `rustls` Exact Pins & Windows Schannel Fallback
- **Target:** RFC-03 §6.4 (lines 380–400)
- **Amendment:** `sha2 = "0.10"` conflicts with RFC-05's verified `sha2 = "=0.11.3"`. Also pin `ureq = "=3.6.1"` (`default-features = false`, `["rustls-no-provider", "rustls-webpki-roots", "gzip"]`), `rustls = "=0.23.49"` (`["ring", "std", "tls12", "logging"]`), and `ring = "=0.17.14"` verbatim. Strongly agree with `M3.1` (NetEase OFF by default), `M3.2` (zero HTML scraping), and `M3.5` (strict `O(n)` bracket scanner + VI diacritic folding!).

---

## 3. Critique of RFC-04 (`04-ux-sprites-statemachine.md` — `arch-ui`)

### C-UI-1 — **`REJECT` (§7 Click-Through Clause)** · `WM_NCHITTEST` → `HTTRANSPARENT` Fails Cross-Process on Windows!
- **Target:** RFC-04 §7(a) (line 725) and §7(d) (line 819, line 844)
- **Defect:** RFC-04 specifies: *"A point strictly outside the `NotchSilhouette` Bezier shape returns `None` → host maps to `HTTRANSPARENT` (click falls straight through to Chrome tabs or VS Code menus!)."* **This is false under Win32!** Per Microsoft Learn's `WM_NCHITTEST` contract (`https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-nchittest`), `HTTRANSPARENT` **only delegates hit-testing to underlying windows in the *same thread***. Chrome, Edge, VS Code, and Windows Terminal run in separate processes — returning `HTTRANSPARENT` on a non-layered/DirectComposition window **swallows clicks right on top of browser tabs** (confirmed empirically by `helloyork/shittim-logon`).
- **Counter-Proposal:** Update RFC-04 §7 contract to state that **`notchi-win` achieves cross-process click-through strictly via `island`'s `WS_EX_LAYERED` per-pixel alpha hit-mask (`alpha == 0` outside silhouette, `alpha == 1/255` inside)** updated from `hit_regions` (`NotchSilhouette` + `extra_margin_dip`: `0.0` closed, `12.0` expanded). For any stale mask edge pixel where `WM_NCHITTEST` still arrives during rapid spring collapse, `notchi-win` returns **`HTNOWHERE`** (silent no-op), *never* `HTTRANSPARENT` or `HTERROR`.

### C-UI-2 — **`CHALLENGE`** · §7(d): `RenderScene.canvas_size` Swap-Chain Resizing & Quadratic Bezier vs Circular Arc Silhouette Drift
- **Target:** RFC-04 §7(d) (lines 802, 817–824)
- **Defect:** Two subtle rendering bugs hide in §7(d):
  1. **Dynamic swap-chain resize:** Line 824 says *"`notchi-win` allocates the swap chain at `canvas_size` scaled by `dpi / 96.0`"*. Because `Lyrics` is `560×340 dp` and `Notchi` is `480×420 dp` (and closed is `150..460×34 dp`), resizing the DXGI swap chain whenever `canvas_size` changes during spring morphing triggers **`ResizeBuffers` churn, DWM black-frame flicker, and right-edge jitter**.
  2. **Bezier-vs-circle mismatch:** Line 820 uses a circular approximation (`<0.3 dp` error vs `NotchShape.swift`'s quad Bezier) for hit-testing while drawing quad Beziers visually. Better: use the **exact same circular concave-arc shoulder (`ArcTo`)** for *both* visual geometry (`ID2D1PathGeometry`) and `contains(pt)` (`u*u + v*v >= 1.0`), achieving **0.00 dp** drift (matching `NotchNeik/app/src/gfx/canvas.rs:975-1019`!).
- **Counter-Proposal:** Specify a **single fixed-max surface** computed by `notchi-win` from `SurfaceGeometry::MAX`: `w_dip = 560 + 2 * (20 + 12) = 624 dp`, `h_dip = 420 + 12 = 432 dp` (even sum `20 + 12 = 32` lands on **exact integer physical pixels at `100%`, `125%`, `150%`, and `200%` DPI!** — `32 × 1.25 = 40 px`, `32 × 1.5 = 48 px`!). `RenderScene` takes `SurfaceGeometry` as input and draws centered at `x = width_dip / 2`. Note also `top_radius = 19.0` (RFC-04) + `12.0` margin = `31.0` → **`46.5 px` at `150%` DPI** (half-pixel blur on notch side walls!); bumping open `top_radius` to **`20.0 dp`** fixes all four Windows DPI presets cleanly!

### C-UI-3 — **`CHALLENGE`** · §2(a) & §7(d): `125%` DPI Non-Integer Sprite "Mixels" + Missing `ImageBlit` Crop + `TextMeasurer` Cache Key
- **Target:** RFC-04 §2(a) (lines 139–141), §7(d) (`SpriteBlit`, `ImageBlit`, `TextMeasurer`)
- **Defect:**
  1. **Mixels at `125%` DPI:** On `1366×768 @ 125%` and `1920×1080 @ 125%` Windows laptops: `24×24 dp × 1.25 = 30×30 px` (`1.25 px/texel`!) and `48×48 dp × 1.25 = 60×60 px` (`2.5 px/texel`!) — nearest-neighbor sampling turns crisp sprites into visibly uneven fat/thin pixel columns! (At `150%`, `24×24 dp` = `36 px = 1.5×` mixel too, while `48×48 dp` = `72 px = 3.0×` clean!)
  2. **Missing `ImageBlit::src_uv` / cover-crop & `TextMeasurer` cache key:** `ImageBlit` has `dst` + `corner_radius` but no `src` / `FitMode::Cover`, so displaying a `16:9` MV thumbnail in a circular/square widget stretches it. And `TextMeasurer::measure_word_ranges` takes raw `&str` with no `cache_key: u64`, forcing `notchi-win` to hash entire Vietnamese strings or recreate `IDWriteTextLayout` at 60 fps!
  3. **Missing `FrameDemand::WakeAt { deadline_mono_s }` and `NotchSilhouette` `alpha`/color premul note:** Clarify `ColorRgba` is straight sRGB `[0..1]`; `notchi-win` converts once per brush (note: Direct2D `D2D1_COLOR_F` takes **straight** RGBA, *only* raw BGRA DIB/bitmap uploads must be premultiplied!).
- **Counter-Proposal:**
  - Add a **physical-pixel integer snap rule** for `SpriteBlit`: when `scale_px` is non-integer (`1.25`, `1.5`), closed `24×24` sprites draw at **exact integer `24×24 px`** (`19.2 dp` at `125%`, `16.0 dp` at `150%` — crisp!) *or* bump closed mascot native grid to **`16×16` → `2× = 32 px`** (`25.6 dp` at `125%`, `21.3 dp` at `150%`), and Grass Island `24×24` draws at **`2× = 48 px` (`125%`) / `3× = 72 px` (`150%`)** centered inside its `48 dp` slot!
  - Add `src_crop: Option<Rect>` + `FitMode::{Cover, Contain}` to `ImageBlit`, and optional `text_id: u64` to `TextMeasurer::measure_word_ranges` + `DrawCmd::TextRun` so DirectWrite reuses cached layouts cleanly.

### C-UI-4 — **`ACCEPT-WITH-AMENDMENT`** · §6 Tab 4: Cut/Defer `"Follow Cursor"` Monitor Mode in v1
- **Target:** RFC-04 §6 Tab 4 (`System` row, line 709)
- **Defect:** Moving the notch every time the cursor crosses monitors on a dual-DPI setup (`100%` external + `150%` laptop) constantly triggers `WM_DPICHANGED`, DXGI swap-chain buffer recreation, `FrameClock` `IDXGIOutput` rebinding, and `FullscreenWatcher` `culprit` resets — causing distracting flashes and GPU spikes while dragging windows or reading docs!
- **Counter-Proposal:** Ship `Primary` + stable `DeviceID`-pinned monitors (`Monitor 1..N`) in v1; defer `Follow Cursor` (with `≥ 1.5 s` dwell hysteresis if ever added) to post-v1.

---

## 4. Critique of RFC-05 (`05-workspace-sec-qa-license.md` — `arch-sec-qa`)

### C-SQ-1 — **`CHALLENGE`** · Motion M5.2: Pinning `windows = "=0.58.0"` vs `=0.62.2` (`raw-dylib` Evidence Check)
- **Target:** RFC-05 §2.2 item 2, §2.4, Motion M5.2
- **Defect:** RFC-05 advocates `windows = "=0.58.0"` claiming `windows-link` (`raw-dylib`) adds `dlltool` fragility, **even while citing `anomalyco/rune#1128` proving Ubuntu 24.04 (`gcc-mingw-w64-x86-64 13.2` + `binutils-mingw-w64-x86-64 2.41.90.20240122` + `mingw-w64 11.0.1`) DOES emit valid PE32+ import descriptors!** Our session also confirmed `anomalyco/rune` (2026-12-30) builds cleanly on `windows-gnu` whenever MinGW's `binutils` (providing `as` + `dlltool`, required *anyway* for `windres`) is on `PATH`. Conversely, `windows 0.58.0` is from 2024 (2+ years old), lacks `windows-link` `raw-dylib` ergonomics, and forces carrying older `windows-targets 0.52.6` `.a` stubs (and note NotchNeik hit missing constants like `WM_MOUSELEAVE` because it omitted `Win32_UI_Controls`).
- **Counter-Proposal:** Pin **`windows = "=0.62.2"`** (edition 2021, MSRV `1.82`, 14 months stable — **not** Nov 2026 `0.101.0`!) gated on an **early Step-0 cross-compile spike** (`cargo build --target x86_64-pc-windows-gnu` + `objdump -p` verifying `DCompositionCreateDevice`, `D2D1CreateFactory`, `CryptProtectData`, and `GlobalSystemMediaTransportControlsSessionManager` import descriptors). Keep `=0.58.0` strictly as the documented fallback if Ubuntu 24.04 `binutils 2.41.90` hits a `dlltool` bug in practice.

### C-SQ-2 — **`CHALLENGE`** · §5.6 item 3: `std::panic::catch_unwind` Is a No-Op Under `panic = "abort"`!
- **Target:** RFC-05 §1.4 (line 98) vs §5.6 item 3 (line 446)
- **Defect:** Direct internal contradiction! §1.4 mandates `[profile.release] panic = "abort"`, while §5.6 item 3 mandates wrapping every `extern "system" fn` (`WndProc`, `EnumWindows`, WinRT async callbacks) in `std::panic::catch_unwind`. Under `panic = "abort"`, **`catch_unwind` catches literally nothing — the process aborts immediately inside `WndProc`**, giving reviewers a false illusion of FFI unwinding safety!
- **Counter-Proposal:** Keep `panic = "abort"` (smaller PE binary + avoids MinGW SEH/DWARF unwind edge cases), **delete the misleading `catch_unwind` requirement from §5.6 item 3**, and replace it with **"Strict non-panicking callback contract: every `extern "system"` callback uses fallible `?`/match + `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]` returning safe Win32 defaults (`DefWindowProcW`, `TRUE`, or `E_FAIL`)."**

### C-SQ-3 — **`CHALLENGE`** · §2.2 & §2.4: MinGW Thread Model Contradiction (`-posix` vs `-win32`) + `objdump -p` DLL Allowlist Missing WinRT/DirectX DLLs
- **Target:** RFC-05 §2.2 (line 121), §2.4 (line 217), §5.4 Gate 4 (line 419)
- **Defect:**
  1. **Direct RFC-03 vs RFC-05 contradiction:** RFC-03 §6.2 states `ring 0.17` needs `gcc-mingw-w64-x86-64-posix`, while RFC-05 §2.4 advises switching to `x86_64-w64-mingw32-gcc-win32` to avoid `libwinpthread-1.dll`! Leaving this unresolved guarantees a broken first build or surprise `libwinpthread-1.dll` dependency.
  2. **Underspecified Gate 4 DLL allowlist:** Gate 4 says *"ONLY Windows system DLLs imported"* without listing the exact allowlist (and case sensitivity — `raw-dylib` emits lowercase `kernel32.dll`!). Real Windows 10/11 imports for our app include `api-ms-win-core-winrt-*.dll` / `combase.dll` (SMTC WinRT), `d3d11.dll`, `d2d1.dll`, `dwrite.dll`, `dxgi.dll`, `dwmapi.dll`, `winmm.dll`, `crypt32.dll`, `bcrypt.dll`/`bcryptprimitives.dll`, `shcore.dll`, `propsys.dll`, `ole32.dll`, `oleaut32.dll`, `advapi32.dll`, `shell32.dll`, `user32.dll`, `gdi32.dll`, `ws2_32.dll`, `kernel32.dll`, `ntdll.dll`, `msvcrt.dll`/`ucrtbase.dll` (note: `dcomp.dll` loaded dynamically via `LoadLibraryExW` won't appear in static IAT!).
- **Counter-Proposal:** Pin the MinGW alternative explicitly (`gcc-mingw-w64-x86-64-win32` if `ring 0.17.14` passes compilation without pthread symbols, else `-posix` with `-Wl,-Bstatic -lwinpthread -Wl,-Bdynamic` so **zero `libwinpthread-1.dll`** leaks into the PE import table — verified in Step-0!). Put the **exact case-insensitive System32 DLL allowlist** directly inside `scripts/check_pe.sh` for Gate 4.

### C-SQ-4 — **`CHALLENGE`** · §3.1: `Host: localhost:<port>` Acceptance + Token Bucket (`120 req/s`, `burst 30`) Too Tight
- **Target:** RFC-05 §3.1 items 4 & 6 (lines 252–254)
- **Defect:**
  1. Accepting `Host: localhost:<port>` widens DNS/hosts-file ambiguity unnecessarily when `ipc.json` publishes `http://127.0.0.1:<port>/v1/event` exclusively.
  2. `burst = 30` drops valid observability events when a 20-worker `swarm` turn fires parallel `PreToolUse` + `PostToolUse` + OpenCode `tool.execute.before` events inside 100 ms!
  3. Also note `256 KiB` body cap vs RFC-02's `64 KiB`: keeping `256 KiB` is needlessly generous for a normalized event envelope (`~4 KiB` typical).
- **Counter-Proposal:** Require exact **`Host: 127.0.0.1:<port>`** (reject `localhost`), set body cap to **`128 KiB`**, rate limit to **`240 req/s` sustained / `burst = 64`**. (And explicitly reject `Sec-Fetch-Site` when present + reject `Origin` + `Referer` — zero `chrome-extension://` exception, matching C-MD-1!)

### C-SQ-5 — **`ACCEPT-WITH-AMENDMENT`** · §4.2 & §4.4: Strongly Endorse `GPL-3.0-only` & System-First Fonts (Do NOT Bundle `BeVietnamPro`)
- **Target:** RFC-05 §4.2, §4.4 (Motion M5.5)
- **Notes:** Catching `AptatoX`'s pre-`4069473f` MIT timestamp AND `NotchNeik`'s missing `OFL.txt` for `BeVietnamPro` are standout findings. **Amendment:** Lock v1 to **system-only DirectWrite fonts** (`Segoe UI Variable Text` → `Segoe UI`, `Cascadia Mono` → `Consolas`) — **zero bundled TTFs**, saving `~273 KB` and eliminating OFL Reserved Font Name compliance risk altogether while preserving native Windows Vietnamese stacked-diacritic OpenType shaping! Also remember `deny.toml` should list `BSD-3-Clause`, `MIT-0`, and `BSL-1.0` if needed by transitive crates.

---

## 5. Self-Audit Amendments to RFC-01 (Triggered by Peer Cross-Read)

1. **`windows 0.62.2` `raw-dylib` nuance (from RFC-05 §2.2 & `anomalyco/rune`):** RFC-01 §8 stated `raw-dylib` avoids MinGW `.a` import libs; add the exact caveat that `rustc` still invokes `x86_64-w64-mingw32-dlltool` + `as` from `binutils-mingw-w64-x86-64` (already installed for `windres`).
2. **`FrameDemand::WakeAt` & `TextMeasurer` cache key & `ImageBlit` crop (from RFC-03/04):** Expand RFC-01 §9 `RenderScene` host contract to accept `WakeAt { deadline_mono_s: f64 }` (for 0% CPU `TIMER_LYRICS`), `Utf16Span { start, len }`, and fixed-max `624×432 dp` surface (`top_radius = 20.0`, `HIT_MARGIN = 12.0` → exact integer physical pixels at `100%`/`125%`/`150%`/`200%` DPI!).
3. **`windows_subsystem = "windows"` CLI pipe check (from RFC-02):** Confirm in Step-0 whether single-binary `notchi-win.exe hook antigravity` meets `<= 25 ms` warm latency with zero console flash before committing to a second `notchi-hook.exe` executable.
