# Round 2 Adversarial Peer Critique — `arch-ui`

- **Reviewer:** `arch-ui` (Notchi Experience, Mascot Sprites, State Machine & Layout Architect)
- **Date:** 2026-12-30
- **Scope:** Adversarial technical review of RFC-01 (`arch-win32`), RFC-02 (`arch-agents`), RFC-03 (`arch-media`), and RFC-05 (`arch-sec-qa`) against RFC-04 (`arch-ui`), UX ergonomics, Vietnamese typography fidelity, state-machine invariants, and cross-crate contracts.
- **No `0X-*.md` RFCs were modified in Round 2.**

---

## Summary Verdict Matrix

| Peer RFC | Verdict Overview | Sharpest Fault Lines Found |
| :--- | :--- | :--- |
| **RFC-01 (`arch-win32`)** | `ACCEPT-WITH-AMENDMENT` (2 Challenges) | `HitTestRegion` shape/popover mismatch + `HTNOWHERE` vs `HTTRANSPARENT`; `Matrix3x2::identity()` kills continuous sprite sway; missing `TextMeasurer` (`measure_word_ranges`) on host boundary |
| **RFC-02 (`arch-agents`)** | `CHALLENGE` (3 substantive) | Antigravity lacks `PermissionRequest`/`AskQuestion` hooks (leaving `WaitingPermission`/`AskingQuestion` dead); byte-truncating `prompt` at `4,096 B` chops off Vietnamese tail sentiment; `rusqlite bundled` directly violates RFC-05 |
| **RFC-03 (`arch-media`)** | `ACCEPT-WITH-AMENDMENT` (3 substantive) | `±0.25s` offset decimal awkwardness + inverted `SB -12.4s` vs `MV +26.4s` sign mismatch; `ActiveLyricFrame` missing line text & break flag; Day-1 dead `SB` badge wastes space without MV3 extension; `Origin: chrome-extension://` collides with RFC-05/02 |
| **RFC-05 (`arch-sec-qa`)** | `CHALLENGE` (4 substantive) | Misplaced emotion/FSM inside `notchi-agents` (breaks `notchi-ui` ownership); Gate 4 single Subsystem-2 exe conflicts with `notchi-hook.exe`; `image` lacks `"webp"` & `4096²` vs `2048²` bomb mismatch; `windows =0.58.0` vs `=0.62.2` `WM_MOUSELEAVE` gap |

---

## 1. Critique of RFC-01 (`01-win32-rendering.md` — `arch-win32`)

### 1.1 `CHALLENGE` — `HitTestRegion` Schema, Shoulder Curve & Popover Click-Through Mismatch
- **Evidence:** RFC-01 §1(a) (lines 38–40) and §3(a) (lines 157–161) establish the **Dual-Window** topology (`island` `WS_EX_LAYERED` `1/255` alpha hit-mask + `visual` `WS_EX_LAYERED | WS_EX_TRANSPARENT` DComp swap chain), explicitly noting `HTTRANSPARENT` is same-thread-only and returning `HTNOWHERE` for stale pixels. However:
  1. RFC-01 §9(b) defines `HitTestRegion` as a **single** flat `NotchSilhouette { x, y, w, h, bottom_r, shoulder }` (circular `ArcTo` concave shoulders), whereas RFC-04 §7(d) defines `Vec<HitTestRegion>` with `ClipShape::NotchSilhouette` (quadratic Bezier shoulders from `NotchShape.swift`). Mixing circular `ArcTo` in Direct2D with quadratic Bezier hit-testing causes **`~2–4 dp` visual-vs-click drift** along the concave top ears!
  2. A single `NotchSilhouette` cannot represent **popovers extending slightly beyond the notch body** (e.g., RFC-04's Session Color Dot 6-swatch floating bubble or hover tooltips) or `DragBarrier` slider regions (needed so scrubbing the progress bar doesn't trigger collapse).
- **Concession (RFC-04 amendment I accept):** RFC-01 is **100% right** about cross-process click-through! In Round 3 I will amend RFC-04 §7(a)/(d) to drop all references to `WM_NCHITTEST -> HTTRANSPARENT` and target `island`'s `alpha = 1/255` hit-mask + `HTNOWHERE` fallback directly.
- **Concrete Counter-Proposal:**
  1. Standardize **one** exact shoulder curve formula in `notchi-protocol`: **circular concave arc** (`shoulder = (r * 0.7).round().clamp(2.0, 22.0)`, verified in `NotchNeik` `app/src/gfx/canvas.rs:975-1019` — strictly simpler analytic `u² + v² >= 1.0` hit-test than quad Bezier signed distance!).
  2. Extend RFC-01's `HitTestRegion` contract to carry **both** `mask_shapes: Vec<ClipShape>` (union of `NotchSilhouette` + any active popover `RoundedRect`, painted at `alpha = 1/255` onto `island`, `extra_margin_dip = 0.0` closed / `12.0` expanded) **and** `zones: Vec<HitZone>` (`Interactive(ControlId)`, `DragBarrier`, `Tooltip(String)` with `z_order`).

### 1.2 `CHALLENGE` — `Matrix3x2::identity()` Rule Breaks Mascot Sway & Vinyl Rotation
- **Evidence:** RFC-01 §2(a) (line 101) and §2(d) (line 146) mandate drawing `SpriteBlit` with `Matrix3x2::identity()` and pixel-aligned integer destinations to avoid half-texel shimmer. Meanwhile, RFC-04 §4(b) specifies continuous `0.5°–1.25°` emotion sway (from `sk-ruban/notchi`'s `GrassIslandView.swift:465-470`), and `NotchNeik`'s closed vinyl disc (`activities.rs:444-470`) rotates continuously.
- **Real flaw:** Rotating a `24×24` pixel-art sprite by `0.75°` with `NEAREST_NEIGHBOR` actually **causes ugly jagged stair-stepping** — so RFC-01's sharpness rule is *technically superior* for pixel art! Leaving `rotation_deg: f32` active on `SpriteBlit` would either violate RFC-01 or force ugly raster distortion.
- **Concrete Counter-Proposal:**
  1. Remove `rotation_deg` and `pivot` from `DrawCmd::SpriteBlit` completely; enforce **`Matrix3x2::identity()` + physical-pixel integer snap** on all pixel-art sprites and grass tiles. Express mascot sway/personality via **discrete pixel-art animation frames** (1-px lean/bob/thruster offset) and `sob` horizontal 1-px integer tremble.
  2. Keep `rotation_deg: f32` **strictly on `DrawCmd::ImageBlit`** (which uses `LINEAR` sampling for spinning album-art vinyl discs).

### 1.3 `ACCEPT-WITH-AMENDMENT` — Missing `TextMeasurer` Host Contract & Font-Metric Drift
- **Evidence:** RFC-01 §9(b) lists `PlatformHost` methods (`focus_session_window`, `store_secret`, etc.) and render primitives, but omits **`TextMeasurer`** (specifically `measure_box` and **`measure_word_ranges`** backed by DirectWrite `IDWriteTextLayout::HitTestTextRange`). Without this, RFC-04's wrapped Vietnamese karaoke layout (`lyrics_layout::rows`) and closed-notch marquee width calculation **cannot compile or align**. Additionally, §2(a) line 111 picks `Segoe UI Variable Text` (Win11) vs `Segoe UI` (Win10), which differ in ascender/descender metrics for stacked Vietnamese marks (`ệ`, `ữ`, `ồ`, `ắ`).
- **Concrete Counter-Proposal:**
  1. Add `fn text_measurer(&self) -> &dyn TextMeasurer;` (or inject separately into `notchi-ui::layout`) backed by DirectWrite on Windows and deterministic metric stub on Linux CI.
  2. Ensure RFC-01's `DrawCmd` set explicitly includes `LinearGradient { stops }`, `RoundedRect { fill, stroke }`, `ClipPush(ClipShape)` / `ClipPop`, and `TextRun { line_height_mult >= 1.2 }` — and verify `line_height` dynamically from DirectWrite metrics rather than assuming identical glyph heights across Win10 and Win11.

### 1.4 `ACCEPT-WITH-AMENDMENT` — `NotchiWin.Island` Keyboard Focus Transition Timing
- **Evidence:** RFC-01 §3(a) line 171 strips `WS_EX_NOACTIVATE` for the Settings Emotion API key input on `WM_LBUTTONDOWN` and restores it on `WA_INACTIVE` / `Escape` / `Enter`.
- **Edge case:** What if the user clicks `Copy` / switches tab to `Lyrics` / auto-collapses while the API key field has focus? Unless `notchi-ui` explicitly emits `Command::SetTempFocus(false)` on *tab switch* and *panel collapse*, the window stays activatable and could steal focus on future clicks.
- **Concrete Counter-Proposal:** Make `notchi-ui` drive `SetTempFocus(bool)` declaratively via scene output (`wants_keyboard_focus: bool`), automatically reverting to `false` whenever tab != `Settings` or panel closes.

---

## 2. Critique of RFC-02 (`02-agent-integrations-ipc.md` — `arch-agents`)

### 2.1 `CHALLENGE` — `WaitingPermission` & `AskingQuestion` Never Fire for Antigravity!
- **Evidence:** RFC-02 §2.5 (lines 290–303) correctly documents that Antigravity's hook spec (`hooks.md`) emits only 6 events (`SessionStart`, `PreInvocation`, `PostInvocation`, `PreToolUse`, `PostToolUse`, `Stop`) — **no `PermissionRequest` or `AskQuestion` event**. In §2.5, **every** `PreToolUse` maps solely to `pre_tool_use` / `running_tool`.
- **User-visible defect:** Antigravity is a **primary** target of `notchi-win`, yet RFC-04's flagship `WaitingPermission` (`!` alert / `AlertPreempt`) and `AskingQuestion` (`?` badge) states would **literally never trigger** for Antigravity users! Worse, when Antigravity pauses on a shell approval prompt or an `ask_question` modal, the mascot spins happily in `Working` forever, misleading the developer.
- **Concrete Counter-Proposal:**
  1. Map `PreToolUse` with `toolCall.name == "ask_question"` deterministically to **`event: "question_asked"`** (clearing on paired `PostToolUse` via `toolCall.id` or `Stop`). That costs zero heuristics and works 100% accurately!
  2. Add a **low-false-positive heuristic** for Antigravity permission waits: carry `pending_tool_since` in the FSM; if a confirmation-prone tool (`run_command`, file deletion, external write) stays unmatched in `PreToolUse` for `> 10 s` with zero transcript activity, emit a soft amber **`WaitingPermission { confidence: Heuristic }`** badge (`"Needs approval or running long?"`, **without** loud chime or `AlertPreempt` takeover, avoiding false alarms during `cargo build`!), while OpenCode's exact `permission.asked` drives **`WaitingPermission { confidence: Exact }`** with chime + `AlertPreempt`.
  3. Extend `HookEnvelope.event` (RFC-02 §1.1 line 79) to add `"question_asked"` and `"question_answered"` explicitly.

### 2.2 `CHALLENGE` — Byte-Truncating `prompt` at `4,096 B` Destroys Vietnamese Tail Sentiment
- **Evidence:** RFC-02 §1.1 line 84 caps `prompt` at **`4,096 UTF-8 bytes`** (implicitly prefix truncation). Vietnamese characters with diacritics occupy `2–3 bytes` per code point (`"cảm ơn"` = 8 B, `"ệ"` = 3 B). In real coding prompts, users often paste a 3 KB error log *followed by* `"fix mãi không được, bực mình quá!"` or `"cảm ơn nhé, quá đỉnh!"` at the very end!
- **Concrete Counter-Proposal:** Mirror `sk-ruban/notchi`'s `EmotionAnalyzer.swift:580-582` **inside `notchi-hook.exe` and the OpenCode plugin**: truncate strictly at UTF-8 char boundaries as **`head 1,500 chars + "\n…\n" + tail 500 chars`** (`≤ 6 KiB` worst-case UTF-8, still 10× under `64 KiB` envelope limit!). This preserves both opening intent and closing emotional reaction for EN and VI prompts.

### 2.3 `CHALLENGE` — `rusqlite bundled` Directly Violates RFC-05 & Creates Dual-Schema Fragility
- **Evidence:** RFC-02 §3.5 line 3 (tail) explicitly chooses **`using rusqlite bundled so zero sqlite3.dll install requirement`**, while RFC-05 §2.4 line 193 **bans `rusqlite (bundled)` in MVP** (citing OpenCode's own `P08-zed-system-sqlite.md`, 6 extra crates, ~0.8 MB bloat, and C build cost).
- **Concrete Counter-Proposal:** Align with RFC-05: define a pure-Rust `OpenCodeUsageReader` trait in `notchi-agents` backed by:
  - Production Windows: dynamic **`LoadLibraryExW("winsqlite3.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)`** (`PRAGMA query_only = ON`, `busy_timeout = 1000`, WAL-safe `mode=ro` URI, zero C compile!). Verify `winsqlite3.dll` exports `sqlite3_open_v2`, `sqlite3_prepare_v2`, `sqlite3_step`, `sqlite3_column_*` on Win10 19041+ / Win11.
  - Fallback if `winsqlite3.dll` fails to load: degrade gracefully to **live OpenCode IPC `usage_hint` aggregation** + legacy JSON `<data_dir>\storage\` scanner (never crash or block!).
  - Linux CI: `#[cfg(test)]` tests run against system `libsqlite3` (or `dev-dependencies` `rusqlite` only, never in production release builds!).

### 2.4 `ACCEPT-WITH-AMENDMENT` — Antigravity Usage Tab Semantics & `cmd /c` `%` Escaping + IPC Simplification
- **Evidence:**
  1. RFC-02 §2.6 line 331 rightly notes Antigravity hooks expose **no token/USD cost** today. I accept this constraint and will amend RFC-04 Tab 3 (`Usage`) to show **Antigravity Session / Tool-Call / Active-Duration** charts (explicitly displaying `"Cost: N/A (not exposed by Antigravity)"` rather than a misleading `$0.00`!).
  2. RFC-02 §2.4 `if exist "..." ("..." antigravity) else (echo {})` works nicely to avoid `orca#48254` IDE hangs and `cmd /c` outer-quote stripping — **however**, note `%` environment-variable expansion in `cmd /c` (`C:\Users\100%dev\...` breaks unless `%` is escaped `%%` or staged to `%LOCALAPPDATA%\NotchiWin\bin\notchi-hook.exe`). Recommend **rejecting/staging ANY path containing `& | ^ % ! ( ) < > " ;`** and running the §2.4 step-10 `cmd /c` dry-run self-test on install.
  3. **IPC Transport Position (reconciling RFC-02 `M-I1` vs RFC-05 `M5.3`):** Keep **`notchi-hook.exe`** (`M-A1`, dedicated ~300 KB console shim for `<2 ms` self-time and zero GUI DLL init, **plus** clean `if exist` orphan safety) — **but simplify transport to ONE authenticated `127.0.0.1:0` loopback HTTP/1.1 server** (using raw `TcpStream` inside `notchi-hook.exe`, ~30 LOC, zero `ureq` dep!), eliminating the second Named Pipe + SDDL `unsafe` attack surface and unifying cleanly with RFC-03's optional `/v1/media/youtube` endpoint!

---

## 3. Critique of RFC-03 (`03-youtube-lyrics-engine.md` — `arch-media`)

### 3.1 `CHALLENGE` — Manual Offset Step (`±0.25s` vs `±0.5s`/`±0.1s`) & Contradictory Sign Convention
- **Evidence:**
  - RFC-03 `M3.3` / §5.4 sets `OFFSET_STEP_FINE_S = 0.25`, `OFFSET_STEP_COARSE_S = 0.50`, `GLOBAL_OFFSET_CLAMP_S = 5.0`, `TRACK_OFFSET_CLAMP_S = 30.0`, and uses `t_disp = c_k - offset_s` (`+0.25s = delay lyrics`).
  - Meanwhile, RFC-03 §4.4 line 312 renders the SponsorBlock badge as **`MV +26.4s`**, whereas RFC-04 Tab 2 wrote **`SB -12.4s`**! And `0.25s` yields wide 6-char decimal labels (`-1.25s`, `+0.75s`) inside our tight `252 dp` Lyrics left column (whereas `NotchNeik` uses `LYRICS_SYNC_STEP_S = 0.1`!).
- **Real UX failure:** Opposite signs (`+` vs `-`) between the SponsorBlock badge and the offset stepper — plus binary `f64` drift (`0.1 + 0.2 = 0.30000000000000004`) if stored as `f64` instead of integer ticks!
- **Concrete Counter-Proposal:**
  1. Store both `global_offset_tenths: i32` (`[-50, +50]` = `±5.0 s`) and `track_offset_tenths: i32` (`[-300, +300]` = `±30.0 s`) as **exact integer `0.1 s` units** (`sync_step_s = 0.1`).
  2. Primary Lyrics UI buttons step **`±5` tenths (`±0.5 s`)**; `Shift+Click` / wheel over the offset pill steps **`±1` tenth (`±0.1 s`)** (clean 1-decimal labels: `-0.5s`, `0.0s`, `+0.5s`, `+1.0s`).
  3. Unify sign display strictly: **`+Xs` = lyrics appear X seconds later** (`t_disp = c_k - offset_s`). Thus SponsorBlock MV intro shift renders **`SB +26.4s`** (not `-12.4s`!) with tooltip `"Shifted +26.4s for MV intro — click to bypass"`.

### 3.2 `ACCEPT-WITH-AMENDMENT` — `ActiveLyricFrame` & `FrameDemand` Integration Gaps
- **Evidence:** RFC-03 §5.4 exposes `next_wakeup_s: Option<f64>` and `is_buffering: bool` on `ActiveLyricFrame`, which is great for 0%-CPU closed-notch pill mode — **but omits**:
  1. `current_line_text` / `next_line_text` + `is_instrumental_break: bool` (RFC-03 §3.4 line 248 inserts empty break lines for `> 5.0 s` solos, yet `ActiveLyricFrame` doesn't tell `notchi-ui` to gracefully show `"♪"` or the track title instead of an empty blank pill!).
  2. `source: LyricSource` (`Cache | LrclibWord | LrclibLine | NetEase | YouTubeTimedText | Plain`) and `mv_shifted_total_s: f64` directly on the UI snapshot.
  3. On `notchi-ui`'s side, `FrameDemand` (RFC-04 §7(d)) currently lacks a **`WakeAt { mono_s: f64 }`** variant to consume `next_wakeup_s` cleanly when EQ is paused/off!
- **Concrete Counter-Proposal:** Extend `ActiveLyricFrame` with `is_instrumental_break: bool`, `line_text: Option<String>`, `next_line_text: Option<String>`, `source: LyricSource`, and `mv_shifted_total_s: f64`; add `FrameDemand::WakeAt { mono_s: f64 }` in RFC-04 so `notchi-win` arms `SetTimer(TIMER_LYRICS, delta_ms)` deterministically at 0.0% CPU.

### 3.3 `CHALLENGE` — Day-1 Dead SponsorBlock Badge & `Origin: chrome-extension://` IPC Clash
- **Evidence:** RFC-03 §3.3B rejects `youtube.com/results` scraping and defaults UIA OFF (`M3.2`), relying on an optional future MV3 Companion Extension for `video_id`. Two consequences:
  1. **UI waste on Day 1:** Without the extension installed, **SponsorBlock and TimedText never activate**, so reserving badge width for `SB` on RFC-04's `252 dp` Lyrics left column wastes horizontal space and confuses users with a permanently missing feature.
  2. **Security policy clash:** RFC-03 §7 (line 261) asks loopback IPC to accept `Origin: chrome-extension://...` on `/v1/media/youtube`, which **directly violates** RFC-05 §3.1 line 252 and RFC-02 §4.4 line 77 (`"reject ANY request with Origin header -> 403"`).
- **Concrete Counter-Proposal:**
  1. In RFC-04 `Lyrics` tab, **hide the `SB` badge entirely when `mv_shifted_total_s == 0.0`** (give those pixels back to track title/artist!). Show optional Companion Extension setup instructions strictly inside `Settings → Lyrics & Privacy`.
  2. If the Council approves `/v1/media/youtube` for a future MV3 extension, isolate it as a **separate route** requiring: (a) explicit user opt-in toggle (`companion_extension_enabled = false` default), (b) constant-time 256-bit bearer token, and (c) exact pinned `Origin: chrome-extension://<installed-id>` allowlist — **never** relaxing the `no Origin` rule on `/v1/event`!

### 3.4 `ACCEPT-WITH-AMENDMENT` — Wide-Art Decode Cap & Vietnamese Folding Reuse
- **Evidence:** RFC-03 §1.4 line 109 decodes wide thumbnails up to `320 px` short edge (`4096×4096` bomb limit). At RFC-04's `160×90 dp` MV header (`240×135 px` @ 150% DPI, `320×180 px` @ 200% DPI), decoding to `180 px` short edge (`320×180 px`) cuts RGBA texture memory by `~68%` (`230 KB` vs `727 KB`) with zero visible softness! And RFC-03 §2.4 line 173 wants a Vietnamese ASCII diacritic-folding helper (`đ/Đ -> d` + NFD strip) — RFC-04 §3(a) needs the **exact same helper**!
- **Concrete Counter-Proposal:** Move `fold_vietnamese_ascii(&str) -> String` (static table, zero extra crate!) into `notchi-protocol` so `notchi-lyrics` and `notchi-ui` share one audited implementation. Cap `image` decode limits to `2048×2048` / `16 MiB` alloc (matching RFC-05), scaling decoded wide art to `min(target_short_edge, 180) px` (or `240 px` at ≥200% DPI).

---

## 4. Critique of RFC-05 (`05-workspace-sec-qa-license.md` — `arch-sec-qa`)

### 4.1 `CHALLENGE` — Mascot Emotion & FSM Misplaced in `notchi-agents`
- **Evidence:** RFC-05 §1.4 table (line 85) assigns *"mascot emotion/state FSM, subagent tracker"* to `notchi-agents`, while `notchi-ui` (line 87) only gets *"State->RenderScene builder, spring animations, Bezier notch geom, sprite selector"*. Meanwhile, RFC-05 puts `RenderScene` and `HitTestRegion` DTOs inside `notchi-protocol` (line 84).
- **Architectural flaw:** If `NotchiStateMachine` and `EmotionState` live inside `notchi-agents`, then:
  - `notchi-agents` must understand UI visual concepts (`Thinking` vs `Reading` `5..60 s` dwell, `250 ms` animation flicker suppression, Vietnamese emotion categories mapped to visor expressions, `SleepRetirement` UI chips!).
  - `notchi-ui` cannot test state-driven sprite transitions, emotion decay, or `AlertPreempt` banners without importing the entire OpenCode/Antigravity installer & SQLite scanner crate!
- **Concrete Counter-Proposal:** Cleanly separate **domain ingestion** from **companion presentation state**:
  - `notchi-protocol`: Wire DTOs & pure value enums (`HookEnvelope`, `AgentTask`, `EmotionCategory`, `ProviderId`, `MediaSnapshot`, `ActiveLyricFrame`, `UsageSnapshot`, `RenderScene`, `HitTestRegion`, `FrameDemand`, `TextMeasurer`, `fold_vietnamese_ascii`).
  - `notchi-agents`: Antigravity `hooks.json` merger/uninstaller, `transcript.jsonl` tailer, OpenCode V1/V2 JS template & installer, OpenCode WAL-safe SQLite/JSON usage scanner. **Outputs `HookEnvelope` + `UsageSnapshot` only — zero mascot/emotion logic!**
  - `notchi-ui`: `NotchiStateMachine` (pure event→state + burst debounce + sleep/retirement), bilingual EN+VI `EmotionEngine` + `EmotionProvider` trait, `OrbitBot`/`TermMech` 4-bpp sprite catalog, Grass Island & analytic `Spring` physics, closed-notch co-existence solver, 4-tab layout, `RenderScene` + `HitTestRegion` emission.

### 4.2 `CHALLENGE` — Gate 4 Single-Binary PE32+ Check Collides with `notchi-hook.exe`
- **Evidence:** RFC-05 Gate 4 (§5.4 line 20) enforces `Subsystem = 2 (WINDOWS_GUI)` and `< 12 MiB` on a single `notchi-win.exe`. That rejects RFC-02's `M-A1` (`notchi-hook.exe`, `Subsystem = 3 WINDOWS_CUI`, `~300 KB`).
- **Concrete Counter-Proposal:** Amend Gate 4 to explicitly validate the two-binary release bundle **if** Round 3 ratifies `M-A1`:
  - `notchi-win.exe`: `PE32+`, `Subsystem = 2 (WINDOWS_GUI)`, `< 12 MiB`, System32-only DLL imports.
  - `notchi-hook.exe`: `PE32+`, `Subsystem = 3 (WINDOWS_CUI)`, `< 1.5 MiB`, System32-only DLL imports (`kernel32`/`ws2_32`/`ntdll` only; zero GUI/TLS/image DLLs!).
  *(Also document the AV/SmartScreen consideration: keep `notchi-hook.exe` deterministic, stripped, zero self-modifying code, and shipped explicitly beside `notchi-win.exe` — never silently dropped from an embedded byte blob at runtime, which triggers dropper heuristics!)*

### 4.3 `CHALLENGE` — `image` Missing `"webp"`, Thumb Size Mismatch & `windows =0.58.0` vs `=0.62.2`
- **Evidence:**
  1. RFC-05 §2.4 line 185 enables `image = { version = "=0.25.10", features = ["png", "jpeg"] }` — **omitting `"webp"`!** YouTube / Chromium / Edge SMTC thumbnails frequently arrive encoded as WebP (or BMP on legacy desktop players); omitting `"webp"` causes silent **blank album art** in `Lyrics` tab and closed-notch disc!
  2. RFC-05 §3.5 line 311–312 caps thumbnails at `4 MiB` / `2048×2048` / `16 MiB` alloc, contradicting RFC-03's `16 MiB` / `4096×4096` (`64 MiB` RGBA!).
  3. RFC-05 `M5.2` pins `windows = "=0.58.0"` citing `dlltool` caution, even though RFC-05's own §2.2 line 138 cites `anomalyco/rune#1128` confirming Ubuntu 24.04's `gcc-mingw-w64-x86-64 13.2` + `binutils 2.41.90` builds `raw-dylib` cleanly — and `0.58.0` lacks `Win32_UI_Controls::WM_MOUSELEAVE` (verified by RFC-01 §3(b) line 176!).
- **Concrete Counter-Proposal:**
  1. Add pure-Rust **`"webp"`** (and `"bmp"` if needed; both `MIT OR Apache-2.0`) to `image` features, and lock ALL RFCs to `4 MiB` thumbnail input cap (or `6 MiB` for 1080p MV PNGs), `2048×2048` max decoded dims, `16 MiB` `max_alloc`.
  2. Adopt **`windows = "=0.62.2"`** as primary candidate (eliminating missing-constant hacks and `.a` import mismatches), keeping `=0.58.0` strictly as documented fallback if Phase-0 `cargo build --target x86_64-pc-windows-gnu` hits any `dlltool` regression.

### 4.4 `ACCEPT-WITH-AMENDMENT` — Fonts, `p95 < 5 ms` Gate 5 Wording & IPC Cap Reconciliation
- **Evidence:**
  1. **Fonts (`BeVietnamPro` missing `OFL.txt`):** Great catch by RFC-05 §4.2! From a Vietnamese UX perspective, I **accept system-first fonts (`Segoe UI Variable Text` / `Segoe UI` + `Cascadia Mono` / `Consolas`)** for v1 (`0 KB` bloat, zero OFL risk, native DirectWrite Vietnamese shaping) — keeping `BeVietnamPro` (unmodified + verbatim `OFL-BeVietnamPro.txt` asserted by Gate 3) as an **optional post-v1 feature flag** if Win10 visual tests show weak bold/regular weight separation in karaoke lyrics.
  2. **Gate 5 `p95 < 5 ms` (§5.5 line 38):** Unrealistic on Windows `cmd /c` (RFC-02 §2.1 proves OS `cmd.exe /c` cold start alone is `~8–18 ms`!). Reword Gate 5 to assert **`< 5 ms` p95 on direct Linux exec / hook self-time** (`stdin → IPC → stdout`), and `< 30 ms` warm total under Windows `cmd /c` (manual Windows check).
  3. **IPC Envelope Cap & Rate Limit:** Reconcile RFC-05 (`256 KiB`, `120 req/s`, `no Origin`) vs RFC-02 (`64 KiB`, `500 req/s`, `no Origin`) → **`64 KiB` max body** (plenty for `head 1500 + tail 500` prompt + `2 KB` tool preview!), **`200 req/s` burst `50`** (accommodates 16+ parallel swarm/OpenCode tool hooks without rejecting legitimate bursts while still stopping runaway loops!).
  4. **Gate 5 Vietnamese E2E Fixture Upgrade:** Test `"Em ơi đừng khóc — ệ, ữ, ồ, ắ"` (stacked diacritics + em-dash) instead of only `"Em ơi Hà Nội phố"` so Gate 5 catches clipped ascenders/descenders and UTF-16 word-range boundary bugs immediately!

---

## 5. Cross-RFC Synthesis Table (Proposed Resolution for Round 3 Vote)

| Contested Axis | Competing Positions | `arch-ui` Recommended Resolution |
| :--- | :--- | :--- |
| **Click-Through & Silhouette** | RFC-01 circular `ArcTo` + `1/255` mask + `HTNOWHERE` vs RFC-04 quad Bezier + `HTTRANSPARENT` | **RFC-01 Dual-Window `1/255` mask + `HTNOWHERE` + circular `ArcTo`**, extended w/ popover `mask_shapes` & `DragBarrier` |
| **Sprite Rotation** | RFC-01 `identity()` snap vs RFC-04 `0.5°–1.25°` rotation | **Remove rotation from `SpriteBlit`** (use discrete pixel frames + 1-px tremble); keep `rotation_deg` on `ImageBlit` vinyl only |
| **Hook Binary & IPC** | RFC-02 `notchi-hook.exe` + dual Pipe/HTTP vs RFC-05 `notchi-win.exe` + HTTP only | **Hybrid: `notchi-hook.exe` console shim (`<2 ms` self-time) + single authenticated `127.0.0.1:0` HTTP/1.1 server** (`64 KiB`, `200 req/s`, no `Origin` on `/v1/event`) |
| **`windows` Crate Pin** | RFC-01 `=0.62.2` (`raw-dylib`) vs RFC-05 `=0.58.0` (`windows-targets`) | **Try `=0.62.2` first** in Phase 0 CI smoke; documented fallback to `=0.58.0` if `dlltool` fails |
| **OpenCode SQLite** | RFC-02 `rusqlite bundled` vs RFC-05 ban (`winsqlite3.dll`) | **Dynamic `System32\winsqlite3.dll`** + graceful IPC/JSON fallback; `rusqlite` dev-dep only for tests if needed |
| **Lyric Sync Offset** | RFC-03 `±0.25s` `f64` vs RFC-04 `±0.5s`/`±0.1s` vs `NotchNeik` `0.1s` `i32` | **Integer `0.1 s` ticks (`i32`)**, UI primary `±0.5 s` (`±5` ticks), `Shift`/wheel `±0.1 s`, unified sign `+Xs = delay lyrics` (`SB +26.4s`) |
| **Fonts** | RFC-05 system-first vs `BeVietnamPro` OFL | **System-first (`Segoe UI Variable`/`Segoe UI` + `Cascadia Mono`)** for MVP; `BeVietnamPro` + verbatim `OFL.txt` optional feature |
| **Crate Placement (FSM/Emotion)** | RFC-05 puts FSM/Emotion in `notchi-agents` vs RFC-04 in `notchi-ui` | **Shared DTOs/enums + `fold_vietnamese_ascii` in `notchi-protocol`; FSM + EN/VI Emotion + Sprites in `notchi-ui`** |
| **Thumbnail Decoder** | RFC-03 `16 MiB`/`4096²` vs RFC-05 `4 MiB`/`2048²` (no WebP) | **`image =0.25.10` w/ `["png", "jpeg", "webp"]`, `6 MiB` bytes, `2048²`, `16 MiB` alloc** |
