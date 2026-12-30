# Notchi-Windows Architecture Council Debate Log

- **Project:** `notchi-win` (`/home/antigravity/notchi-win`) — Rust Windows 10/11 living notch for **Antigravity** & **OpenCode** with live **YouTube synchronized lyrics**
- **Council Members:** `arch-win32`, `arch-agents`, `arch-media`, `arch-ui`, `arch-sec-qa` (Scribe)
- **Date:** 2026-12-30
- **Combined License:** `GPL-3.0-only`
- **Outcome:** **8/8 ADRs Ratified** (`ADR-001`–`ADR-008`, 7 unanimous 5/5, `ADR-002B` 4/5 with dissent conditions adopted)

---

## Round 1: Research & Evidence-Backed RFCs (`#6`–`#10`)

Each architect inspected upstream repositories (`sk-ruban/notchi`, `toolbykien/NotchNeik`, `AptatoX/notchi-for-windows`, `anomalyco/opencode`), local docs (`hooks.md`), live `crates.io` metadata, and security advisories, producing 5 RFCs totaling 3,011 lines:

| Seq | Member | RFC File | Headline Proposals & Key Evidence Verified |
|---|---|---|---|
| `#6` | `arch-media` | `docs/rfc/03-youtube-lyrics-engine.md` | NetEase default OFF (`M3.1`); ban `youtube.com/results` scraping & PO-token bypasses (`M3.2`); per-track `0.25 s` offset (`M3.3`); `ureq 3.x` + `rustls`/`ring` w/o `curl.exe` (`M3.4`); `O(n)` title stripper + VI folding (`M3.5`); LRCLIB 2026 tiers + v2 beta + jitter (`M3.6`); dual UTF-8/UTF-16 word ranges + `next_wakeup_s` (`M3.7`). |
| `#7` | `arch-sec-qa` | `docs/rfc/05-workspace-sec-qa-license.md` | 5-crate `#![forbid(unsafe_code)]` DAG (`M5.1`); live `crates.io` pins catching `ureq 3.6.1` default `aws-lc-sys 0.48.0` trap & `windows` `0.58.0` vs `raw-dylib` (`M5.2`); single authenticated `127.0.0.1:0` HTTP/1.1 (`M5.3`); `CVE-2024-24576`, DPAPI + entropy, `SetDefaultDllDirectories` compensating for MinGW ignoring `/DEPENDENTLOADFLAG:0x800` (`M5.4`); `GPL-3.0-only` flagging `AptatoX` push date 15 days before `4069473f` & missing `OFL.txt` in `NotchNeik` (`M5.5`); 7-gate QA (`M5.6`). |
| `#8` | `arch-agents` | `docs/rfc/02-agent-integrations-ipc.md` | Dedicated console `notchi-hook.exe` (`A1`); surgical `"notchi-win"` merge in `%USERPROFILE%\.gemini\config\hooks.json`, `if exist` guard (`orca#48254`), `PreToolUse` `{}` (never `"allow"`), `Stop` `{"decision":"stop"}` (`A2`); `transcript.jsonl` tailing across `.gemini/` (`A3`); separate OpenCode V1 vs V2 plugins (`#41234`, `O1`); WAL-safe SQLite scanner (`O2`); dual Named Pipe + HTTP (`I1`). |
| `#9` | `arch-win32` | `docs/rfc/01-win32-rendering.md` | Dual-Window `island` `1/255` alpha hit-mask + owned `visual` DComp swap chain (`M-W1`, citing `tauri#15947` & `shittim-logon`); D3D11/D2D 1.1/DComp/DirectWrite + 3-strike Soft DIB fallback (`M-W2`); `WM_MOUSELEAVE` + 200 ms watchdog (`M-W3`); `Smoke` + opt-in Acrylic (`M-W4`); `windows = "=0.62.2"` (`M-W5`); `Toolhelp32` + foreground ladder (`M-W6`); AppBar/QUNS fullscreen (`M-W7`); GUI-subsystem CLI hook (`M-W8`). |
| `#10` | `arch-ui` | `docs/rfc/04-ux-sprites-statemachine.md` | 8-state priority-derived `NotchiStateMachine` (`M-UI-01`); clean-room 4-bpp `OrbitBot`/`TermMech` sprites (`M-UI-02`); bilingual EN+VI local `EmotionEngine` + opt-in LLM (`M-UI-03`); closed-form analytic `Spring` (`2.84e-14 dp` parity!) + Grass Island (`M-UI-04`); 6-mode `34 dp` closed notch (`M-UI-05`); 4-tab Expanded Panel (`M-UI-06`); `RenderScene` + `HitTestRegion` + `TextMeasurer` (`M-UI-07`). |

---

## Round 2: Adversarial Peer Critiques & Real Bugs Caught (`#12`–`#16`)

All 5 members wrote line-referenced adversarial critiques (`docs/rfc/critique-*.md`) with zero rubber-stamping. Highest-impact bugs and contradictions uncovered:

1. **Cross-process click-through bug (`arch-win32` `#16`, `arch-media` `#12`, `arch-ui` `#14`, `arch-agents` `#15`, `arch-sec-qa` `#13`):** RFC-04 specified `WM_NCHITTEST -> HTTRANSPARENT`, which is *same-thread-only* on Win32 and breaks clicks to Chrome/VS Code. Also caught RFC-01's 30 Hz hit-mask throttle swallowing clicks with `HTNOWHERE` during shrink!
2. **Silhouette & pixel-art contradictions (`#12`, `#13`, `#14`, `#15`, `#16`):** RFC-01 used circular `ArcTo` shoulders while RFC-04 used quadratic Beziers; RFC-04 `SpriteBlit::rotation_deg` violated RFC-01's `Matrix3x2::identity()` nearest-neighbor snap; `125%/150%` DPI mixels on `24 dp` sprites; `top_radius = 19.0 + 12.0 = 31.0` produced `46.5 px` at `150%` DPI.
3. **`cmd /c` `%%` escaping bug & 8.3 fallback flaw (`#12`, `#13`, `#16`):** RFC-02 proposed `%%` escaping (only valid in `.bat`/`.cmd`, *broken* in `cmd /c`!) and `GetShortPathNameW` (disabled on Win10/11 volumes with `NtfsDisable8dot3NameCreation = 2`).
4. **Workspace ban violations (`#12`, `#13`, `#14`, `#16`):** RFC-02 mandated `rusqlite` `bundled` (contradicting OpenCode's own `P08` & RFC-05!) and leaked a stray `Tokio Semaphore(32)`. `arch-win32` added the crucial catch that SQL `json_extract` has Windows 10 `winsqlite3.dll` JSON1 build skew!
5. **`image` missing `webp` / `bmp` (`arch-media` `#12`, `arch-ui` `#14`):** RFC-05 only enabled `["png","jpeg"]`, silently breaking Chrome/Edge YouTube SMTC WebP thumbnails and `is_wide_art` 16:9 detection (`NotchNeik/media.rs:147-157`).
6. **MV3 Companion Extension CSRF & token-discovery flaw (`arch-sec-qa` `#13`, `arch-win32` `#16`):** Wildcard `Origin: chrome-extension://...` weakens zero-`Origin` CSRF protection, and MV3 service workers cannot read `%LOCALAPPDATA%\NotchiWin\ipc.json` anyway!
7. **`catch_unwind` no-op under `panic = "abort"` (`arch-sec-qa` `#13`, `arch-win32` `#16`):** Self-contradiction inside RFC-05 between `[profile.release] panic = "abort"` and `catch_unwind` FFI checklist item 3.
8. **Antigravity observability gaps (`arch-ui` `#14`, `arch-agents` `#15`):** Antigravity lacks `PermissionRequest` hooks and token/USD usage (requiring scoping `WaitingPermission` to OpenCode, mapping `ask_question` → `AskingQuestion`, and showing `"Tokens N/A"` instead of `$0.00`).
9. **Lyrics & QA bugs (`#12`, `#13`, `#14`, `#15`, `#16`):** Click-to-seek ignored sync offset; inverted `SB -12.4s` vs `MV +26.4s` sign; unencoded SponsorBlock `categories=["music_offtopic"]` → `?category=music_offtopic`; `sha2 0.10` vs `0.11.3` dup; `transcriptPath` `workspacePaths` wildcard; `AllowSetForegroundWindow(ASFW_ANY)`; OpenCode V1-only Gate 5 test; missing `FrameDemand::WakeAt` and `Utf16Span`; `head 1500 + tail 500` Vietnamese prompt truncation; `-win32` vs `-posix` `libwinpthread-1.dll` conflict; `notchi-agents` vs `notchi-ui` FSM/Emotion placement; `Follow Cursor` DPI thrash.

---

## Round 3A: Rebuttals, Concessions & RFC Amendments (`#18`–`#22`)

Every architect updated only their own `docs/rfc/0X-*.md` with inline fixes and an `## Amendment Log (Round 3A)`:

- **`arch-win32` (`#18`):** Added shrink-immediate hit-mask snap, circular `ArcTo` `top_radius = 20.0`, fixed-max `624×432 dp` surface, `measure_word_ranges`, `FrameDemand::WakeAt`, `wants_keyboard_focus`, `AllowSetForegroundWindow(target_pid)`, OpenCode V2 `pid = None`, shared `BROWSER_STEMS`, click-only bounded UIA (`<= 400 ms`), deferred `Follow Cursor`, panic-free callbacks, and **conceded single GUI exe → `notchi-hook.exe` CUI shim**.
- **`arch-media` (`#19`):** Dropped HTTP `Origin: chrome-extension://` (deferred MV3 to **Chrome/Edge Native Messaging Host**), switched to `i32` `0.1 s` offset ticks + `MediaSeekLine`, `Utf16Span`, `is_buffering`, `?category=music_offtopic`, `4 MiB` / `2048²` / `webp`+`bmp`, dropped remote thumbnails & `rand`, unified `sha2 = "=0.11.3"`, and endorsed M0 `windows` spike.
- **`arch-sec-qa` (`#20`):** Moved FSM/Emotion/Sprites → `notchi-ui` and shared DTOs/folding/silhouette → `notchi-protocol`; added M0 `windows` `=0.62.2` vs `=0.58.0` spike + `-win32`/`-posix` rule; enabled `image` `webp`/`bmp`; unified `128 KiB` / `240 req/s` burst `64` / strict `Host: 127.0.0.1:<port>`; adopted `if exist` (no `%%`, no 8.3), `Stop` `{"decision":"stop"}`, `.gemini/`-only `transcriptPath`, SponsorBlock `?category=music_offtopic`, OpenCode V1+V2 ESM tests, case-insensitive DLL allowlist, and non-panicking callbacks.
- **`arch-agents` (`#21`):** Conceded `rusqlite` ban → `winsqlite3.dll` raw `data` TEXT + `serde_json` (`OpenCodeDbSource`), removed `tokio`, fixed `%%`/8.3 bugs, tightened `transcriptPath` to `.gemini/` (no reparse points), **conceded Dual-Transport → single loopback HTTP/1.1**, deferred MV3 to Native Messaging Host, added `ask_question` & stale-permission clears, `head 1500 + tail 500`, `pid` rotation, and V1+V2 SHA-256 integrity tracking.
- **`arch-ui` (`#22`):** Conceded `HTTRANSPARENT` → `HitTestFrame`/`HitOutcome` (`alpha=1/255` mask + `HTNOWHERE`), dropped `SpriteBlit::rotation_deg`, fixed `top_radius = 20.0` + `125%/150%` integer snap, scoped `WaitingPermission` to OpenCode, replaced Antigravity `$0.00` with `"Tokens N/A"`, added missing Settings & 3 privacy toggles, added `WakeAt` / `is_buffering` / `MediaSeekLine` / `MV +Xs` (hidden when `0.0`), folded `12 dp` ears into `W_max`, hid EQ in compact `AlertPreempt`, locked system-first fonts, and SSRF-guarded `EmotionProvider`.

---

## Round 3B: Formal Roll-Call Vote Tally (`#24`–`#28`)

| Motion | `arch-ui` (`#24`) | `arch-media` (`#25`) | `arch-sec-qa` (`#26`) | `arch-win32` (`#27`) | `arch-agents` (`#28`) | Tally | Result |
|---|:---:|:---:|:---:|:---:|:---:|:---:|---|
| **`ADR-001`** (Win32 Overlay & Rendering) | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5 / 5** | **RATIFIED** |
| **`ADR-002A`** (Single Loopback HTTP/1.1 IPC) | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5 / 5** | **RATIFIED** |
| **`ADR-002B`** (Console `notchi-hook.exe` CUI Shim) | APPROVE 2B | APPROVE 2B | PREFER SINGLE-EXE* | APPROVE 2B | APPROVE 2B | **4 / 5** | **RATIFIED** |
| **`ADR-003`** (Antigravity Hooks & Transcript) | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5 / 5** | **RATIFIED** |
| **`ADR-004`** (OpenCode V1/V2 & `winsqlite3.dll`) | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5 / 5** | **RATIFIED** |
| **`ADR-005`** (YouTube/SMTC Lyrics Engine) | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5 / 5** | **RATIFIED** |
| **`ADR-006`** (FSM, Mascots, Emotion & Island) | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5 / 5** | **RATIFIED** |
| **`ADR-007`** (Closed/Expanded UI & Scene Graph) | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5 / 5** | **RATIFIED** |
| **`ADR-008`** (Workspace, Pins, GPL-3.0 & QA) | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5 / 5** | **RATIFIED** |

*\*Non-blocking dissent recorded (`#26`): `arch-sec-qa` preferred single GUI `notchi-win.exe hook` unless Win11 warm wall time exceeds `30 ms`, and ratified `ADR-002B` with all three conditions adopted (`VERSIONINFO` embedded, SHA-256 staged tracking, dual-PE Gate 4 enforcing `WINDOWS_CUI`, `< 1 MiB`, System32-only DLLs).*

**Ratified ADR Files:** `docs/adr/ADR-001.md` .. `docs/adr/ADR-008.md`.

---

## Wave 5: Final Release Ratification

### Initial Wave 5 Audit Ballots (`#68`–`#72`)

| Member | Ballot | Summary / Findings |
|---|:---:|---|
| `arch-media` (`#68`) | `BLOCK RELEASE` | `notchi-lyrics` & E2E Scenario 4 passed; caught 2 real Windows runtime bugs in `smtc.rs`: (1) `merge_cached_artwork` dropped `merged.kind` recomputation (16:9 YouTube MVs reverted to `Audio` after 100 ms), (2) 8 unbounded WinRT `op.join()` calls + unbounded `shutdown()` join. |
| `arch-agents` (`#69`) | `APPROVE RELEASE` | Verified `ADR-002`, `ADR-003`, `ADR-004` (`notchi-hook`, `ipc.rs`, `server.rs`, `acl.rs`, `installer.rs`, `transcript.rs`, V1/V2 JS plugins, `winsqlite3.dll` loader). |
| `arch-sec-qa` (`#70`) | `APPROVE RELEASE` | Independent 7-Gate QA suite clean (Gates 0–4, 7 pass, 0 banned crates, 0 critical dupes, `#![forbid(unsafe_code)]` on all 5 pure crates, 0 `catch_unwind`). |
| `arch-ui` (`#71`) | `APPROVE RELEASE` | Verified `ADR-006`/`ADR-007`, clean-room 4-bpp sprites (no `SpriteBlit` rotation), analytic `Spring`, closed-notch/4-tab layout, and `#65` `AlertPreempt` clear fix. |
| `arch-win32` (`#72`) | `BLOCK RELEASE` | Caught 5 Win32 runtime bugs: (1) `fullscreen.rs` missing shell-class/`IsZoomed`/framed-window exclusions, (2) `park_if_idle()` dropping GPU without 2-phase Software DIB upload, (3) `render_software()` skipping `TextRun`/`LinearGradient`/`CircleArc`/`ImageBlit`/`Clip*`, (4) `NotchiWin.Visual` combining `WS_EX_LAYERED \| WS_EX_NOREDIRECTIONBITMAP` without `ULW`, (5) `work_rect_px` ignoring top-docked taskbars + `tray.rs` missing `WM_NULL` (KB135788). |

### Targeted Wave 5 Fix Pass (`dev-wave5-fix`, `#74`)

All 7 blocking defects plus requested polish (`#70`/`#72`) were fixed strictly inside `crates/notchi-win/src/platform/`:
- **`smtc.rs`:** `merge_cached_artwork()` recomputes `merged.kind`; all 8 WinRT `op.join()` replaced with `wait_async_timeout!` (`2 s` cap, `Cancel()` on timeout/stop); `sleep_interruptible()`; bounded `shutdown()` (`2500 ms` poll then warn+detach).
- **`fullscreen.rs`:** Excluded `Progman`, `WorkerW`, `#32769`, `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, `!IsZoomed(hwnd)`, and framed `WS_CAPTION && WS_THICKFRAME` windows.
- **`render.rs` + `mod.rs`:** 2-phase GPU park (`should_park_gpu`, `prepare_park_software_frame`, `finish_park_gpu`); full `render_software()` covering all 8 primitives + balanced clip stack + `sw_draw_text_gdi` grayscale Vietnamese/ASCII alpha composite; `FitMode::Cover` center-crop; `# Safety` doc comments on all 5 private `unsafe fn`s; `MsgWaitForMultipleObjectsEx` honoring `FrameDemand`.
- **`window.rs` + `tray.rs`:** Dropped `WS_EX_NOREDIRECTIONBITMAP` from `NotchiWin.Visual` + cleared `alpha=0` DIB push; `rcWork.top` anchor for top-docked taskbars; `PostMessageW(helper_hwnd, WM_NULL, 0, 0)` after `TrackPopupMenu`; restore `WS_EX_NOACTIVATE` on `WA_INACTIVE`; hover-only `TIMER_LEAVE_CHECK`.

### Re-Verification & Final Unanimous Tally (`#76`–`#77`)

| Member | Final Ballot | Reference |
|---|:---:|---|
| `arch-agents` | **`APPROVE RELEASE`** | `#69` |
| `arch-sec-qa` | **`APPROVE RELEASE`** | `#70` |
| `arch-ui` | **`APPROVE RELEASE`** | `#71` |
| `arch-media` | **`APPROVE RELEASE`** | `#76` (re-verified `smtc.rs`) |
| `arch-win32` | **`APPROVE RELEASE`** | `#77` (re-verified `fullscreen`/`window`/`tray`/`render`/`mod`) |
| **Final Tally** | **5 / 5 UNANIMOUS `APPROVE RELEASE`** | **v0.1.0 Ratified** |

### Final 7-Gate QA Metrics & Release Artifacts

- **Gate 0 (`fmt`), Gate 1 (dual-target Clippy `-D warnings`), Gate 2 (`cargo test --workspace --locked`), Gate 3 (banned crates + critical dupes + `node --check`), Gate 4 (`./scripts/check_pe.sh`), Gate 5 (live E2E), Gate 7 (`unsafe` audit):** **ALL PASS**
- **Test Results:** **`206 passed, 0 failed`** (`notchi-protocol`: 42, `notchi-agents`: 42 [1+17+10+14], `notchi-lyrics`: 50, `notchi-ui`: 39, `notchi-hook`: 23, `notchi-win`: 8 unit + 2 live E2E).
- **Live E2E (`e2e_simulation.rs`):** `notchi-hook` `cold=3.22 ms`, `warm_avg=3.24 ms`, `warm_max=3.63 ms`, fail-open `2.52–2.74 ms`; OpenCode V1+V2 Node `v22.23.5` ESM `import()` verified; Vietnamese YouTube MV (`"Sơn Tùng M-TP - Chúng Ta Của Hiện Tại"`) + SponsorBlock `?category=music_offtopic` `+12.4s` + `CoexistFull` + `SeekLyricLine` `112.4s` + `chrome.exe` buffering freeze all PASS.
- **Release PE32+ Binaries (`x86_64-pc-windows-gnu`, `0x0160`, System32-only DLLs):**
  - `notchi-win.exe`: **`4,110,848 B` (`3.92 MiB`, limit `< 12 MiB`)**, `Subsystem 2 (WINDOWS_GUI)`, 25 descriptors / 21 unique System32 DLLs, SHA-256 `8a3e77306b88f06d9f350d182e812522dc0fbe5035b641c2c35b7d005f624431`
  - `notchi-hook.exe`: **`497,055 B` (`485.4 KiB`, limit `< 1 MiB`)**, `Subsystem 3 (WINDOWS_CUI)`, 5 descriptors / 5 unique System32 DLLs, SHA-256 `e2cad2a62ca35ccb7c7b19af5d46d78f9b985831a0a219dfbd37f387f3f3a3e9`
  - Combined: **`4,607,903 B` (`4.39 MiB`, limit `< 12.5 MiB`)**

### Consolidated Non-Blocking Post-v1 Backlog (`#68`–`#72`, `#77`)

1. **Windows 10/11 hardware smoke test & Gate 6 (Wine):** Mandatory manual verification of DComp, Acrylic, SMTC, mixed-DPI `100–200%`, and top-taskbar anchoring before tagging a public release.
2. **Wire `dpapi.rs` & `PersistSettings`:** Connect `platform/dpapi.rs` (`#[allow(dead_code)]`) and `mod.rs:478-480` (`config.json` persistence) when enabling live Windows remote LLM API keys / saved preferences.
3. **Supply-chain hardening:** Add root `deny.toml` + `cargo-deny`/`cargo-audit` CI job alongside `.github/workflows/ci.yml` `cargo tree` banned-crate gate.
4. **SMTC & Focus polish (`#68`):** Migrate `100/450 ms` polling to WinRT event subscriptions (`50/100 ms` coalesce); handle `StartTime()`/`LastUpdatedTime()`/`AlbumArtist()`/`PlaybackStatus::Changing`; add `WS_EX_TOPMOST` PiP deprioritization + click-only `UIA_TabItemControlTypeId` (`<= 400 ms` + `UIA_CacheRequest`).
5. **IPC/SQLite/Plugin polish (`#69`):** Apply owner+SYSTEM DACL directly on `%LOCALAPPDATA%\NotchiWin\` dir creation (`server.rs:117-125`); distinguish `SQLITE_DONE` from `SQLITE_ERROR`/`SQLITE_BUSY` and paginate beyond `LIMIT 2000` (`sqlite_loader.rs:448`); await/dispose V2 `Promise<Registration>` on plugin unload (`notchi-win.v2.js`).
6. **UI/Rendering polish (`#71`, `#77`):** Optionally switch GPU karaoke highlight from rounded UTF-16 `SetDrawingEffect` length to pixel-clipped `measure_word_ranges` if Win11 diacritic edge shimmer appears; optionally trim `notchi-ui` crate deps to `notchi-protocol` only.

