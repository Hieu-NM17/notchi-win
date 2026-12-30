# Round 2 Adversarial Critique — `arch-sec-qa`

- **Reviewer:** `arch-sec-qa` (Rust Workspace, Cross-Compilation, Security, Licensing & QA Architect; Council Scribe)
- **Date:** 2026-12-30
- **Reviewed RFCs:**
  - `01-win32-rendering.md` (`arch-win32`)
  - `02-agent-integrations-ipc.md` (`arch-agents`)
  - `03-youtube-lyrics-engine.md` (`arch-media`)
  - `04-ux-sprites-statemachine.md` (`arch-ui`)
- **Cross-Verified Evidence:** Live `crates.io` API (`windows 0.58.0/0.62.2`, `windows-link 0.2.1`, `sha2 0.11.3`), Ubuntu 24.04 apt cache (`gcc-mingw-w64-x86-64-win32` / `-posix` `13.2.0-6ubuntu1+26.1`), `/opt/antigravity/builtin/skills/agy-customizations/docs/hooks.md` (lines 420–490), `anomalyco/opencode` (`P08-zed-system-sqlite.md`), `rust-lang/rust#103939` / `#140704`, `anomalyco/rune#1128`.

---

## Summary Verdict Matrix

| Peer RFC | Verdict Summary | Hardest Blocker Found |
| :--- | :--- | :--- |
| **RFC-01 (`arch-win32`)** | 3 `ACCEPT-WITH-AMENDMENT`, 1 `CHALLENGE` | `windows =0.62.2` `raw-dylib` + `-posix` `libwinpthread-1.dll` unverified on real `cargo build`; `ASFW_ANY` over-broad; `catch_unwind` ineffective under `panic = "abort"`. |
| **RFC-02 (`arch-agents`)** | 2 `REJECT`, 2 `CHALLENGE` | Contradictory `tokio` reference & `rusqlite` `bundled`; **`%%` escaping bug in `cmd /c`**; pipe server lacks same-SID check; `transcriptPath` allows arbitrary `workspacePaths` reads; 2nd `.exe` AV/QA impact. |
| **RFC-03 (`arch-media`)** | 2 `CHALLENGE`, 2 `ACCEPT-WITH-AMENDMENT` | `Origin: chrome-extension://...` wildcard breaks CSRF & cannot read `ipc.json`; `sha2 = "0.10"` duplicates `0.11.3`; `16 MiB` art cap too large; `gcc-...-posix` DLL import risk; SponsorBlock inert by default in v1. |
| **RFC-04 (`arch-ui`)** | 2 `REJECT`, 2 `ACCEPT-WITH-AMENDMENT` | **`HTTRANSPARENT` breaks cross-process click-through**; `SpriteBlit::rotation_deg` contradicts nearest-neighbor pixel-snap; divergent `NotchSilhouetteSpec`; `AlertPreempt` VI squeezing; `OpenAI / Compatible` SSRF gap. |

---

## 1. Critique of RFC-01 (`arch-win32` — `01-win32-rendering.md`)

### 1.1 `CHALLENGE` — `windows = "=0.62.2"` `raw-dylib` Claim, MinGW Thread Model & Missing Pins (§8, `M-W5`)
- **Objection:** RFC-01 §8(a) asserts `windows = "=0.62.2"` (`windows-link = "0.2.1"`, MSRV `1.82`, verified on `crates.io`: `created=2025-10-06`) eliminates MinGW `.a` import-lib issues via `raw-dylib` `+verbatim`, while noting `x86_64-pc-windows-gnu` is **not yet installed** in this VM. Two real traps remain:
  1. Per `rust-lang/rust#103939` and `#140704`, `raw-dylib` on `x86_64-pc-windows-gnu` **still shells out to `dlltool` + `as`** (only working on Ubuntu 24.04 when `binutils-mingw-w64-x86-64`'s `x86_64-w64-mingw32-dlltool` is present, as verified in `anomalyco/rune#1128`). By contrast, `windows = "=0.58.0"` (MSRV `1.70`, `created=2024-07-03`) uses prebuilt `windows_x86_64_gnu` libs (`windows-targets 0.52.6`) with zero `dlltool` invocation.
  2. RFC-01 does not pin `gcc-mingw-w64-x86-64-win32` vs `-posix`. Note RFC-03 §6.2 asks for **`-posix`** for `ring`, which on Debian/Ubuntu **links `libwinpthread-1.dll` dynamically** unless statically linked! That violates RFC-01's own "single standalone `.exe`, zero external DLLs" promise.
  3. RFC-01 pins `embed-resource = "3"` loosely (RFC-05 verified `=3.0.12`), omits explicit `windows-core = "=0.62.2"`, and omits `Win32_Security_Authorization` if SDDL ACLs (`ConvertStringSecurityDescriptorToSecurityDescriptorW`) are implemented for `ipc.json` / Named Pipe.
- **Counter-Proposal:** In **Milestone 0**, run an empirical Ubuntu 24.04 cross-compile spike comparing `windows = "=0.62.2"` (with `binutils-mingw-w64-x86-64` installed and `RUSTFLAGS` pinned if `dlltool` lookup fails) against `windows = "=0.58.0"`. Gate selection strictly on Gate 4 `x86_64-w64-mingw32-objdump -p`: **zero empty DLL descriptors AND zero non-System32 DLLs** (specifically verifying `libwinpthread-1.dll`, `libgcc_s_seh-1.dll`, `libstdc++-6.dll` are absent; add `-Wl,-Bstatic -lwinpthread -Wl,-Bdynamic` if using `-posix`). Pin `embed-resource = "=3.0.12"`. Prefer `=0.62.2` *only* if Gate 4 passes cleanly (its `Win32_UI_Controls::WM_MOUSELEAVE` export is genuinely cleaner than `0.58.0`).

### 1.2 `ACCEPT-WITH-AMENDMENT` — Over-Broad `AllowSetForegroundWindow(ASFW_ANY)` (§6, `M-W6`)
- **Objection:** Calling `AllowSetForegroundWindow(ASFW_ANY)` (`0xFFFF_FFFF`) grants **every process on the desktop** foreground-stealing capability until the next foreground change, unnecessarily widening the UI surface when jumping to a session window.
- **Counter-Proposal:** Perform the fast `< 1 ms` `Toolhelp32` + `EnumWindows` target resolution synchronously or return the winning `target_pid` first, and pass **`AllowSetForegroundWindow(target_pid)`** (matching `NotchNeik`'s `app/src/platform/instance.rs:28`). Only fall back to `FlashWindowEx` if UIPI blocks activation.

### 1.3 `ACCEPT-WITH-AMENDMENT` — GUI-Subsystem `windows_subsystem = "windows"` & `panic = "abort"` (§8, `M-W8`)
- **Objection:**
  1. While Windows `CreateProcessW` *does* pass explicit pipe handles to a `windows_subsystem = "windows"` executable, running `notchi-win.exe --help` or `notchi-win.exe hook antigravity` from an interactive `cmd.exe`/PowerShell prompt detaches without stdout/stderr unless `AttachConsole` is called — hurting field debugging.
  2. Combined with `panic = "abort"` (RFC-05 & `NotchNeik`), `std::panic::catch_unwind` inside `WndProc` / `EnumWindows` / WinRT handlers is a **complete no-op** in release builds!
- **Counter-Proposal:** (a) Document explicitly that `notchi-win` OS callbacks MUST be **panic-free by construction** (`clippy::unwrap_used`, `expect_used`, `panic` denied — treating `catch_unwind` strictly as debug-build defense-in-depth, correcting RFC-05 §5.6 item 3 as well). (b) Either keep `arch-agents`'s tiny console-subsystem `notchi-hook.exe` (which inherits stdio cleanly for both `cmd /c` and manual testing) OR add an explicit Gate 6 Wine/Windows test proving `cmd /c` stdin/stdout piping to GUI-subsystem `notchi-win.exe`.

### 1.4 `ACCEPT-WITH-AMENDMENT` — Cross-RFC `NotchSilhouette` & `SpriteBlit` Contract (§9)
- **Objection:** RFC-01 §1/§3 correctly mandates `alpha = 1/255` hit-mask + `HTNOWHERE`, **directly contradicting RFC-04's `HTTRANSPARENT`**. Also RFC-01 forbids fractional transforms on nearest-neighbor sprites, contradicting RFC-04's `SpriteBlit::rotation_deg`.
- **Counter-Proposal:** Define one canonical `NotchSilhouette` struct (circular concave shoulders) and `HitOutcome::{Outside, Body, Control(ControlId)}` enum in `notchi-protocol`, with zero Win32 `HT*` constants escaping `notchi-win`.

---

## 2. Critique of RFC-02 (`arch-agents` — `02-agent-integrations-ipc.md`)

### 2.1 `REJECT` — Bundled `rusqlite` & Stray `tokio` Reference (§3.5, §4.2)
- **Objection:**
  1. RFC-02 §3.5 mandates `rusqlite` `bundled` — directly contradicting RFC-05 M5.2 **and** `anomalyco/opencode`'s own Rust CLI (`packages/cli-rs/parity/deviations/P08-zed-system-sqlite.md`), which dropped `rusqlite` `bundled` because it adds **6 crates, ~0.8 MB binary bloat, and the largest third-party C build**.
  2. RFC-02 §4.2 (line 46 of tail) casually mentions *"bounded by a `Semaphore(32)` in Tokio"* — `tokio` is banned across the workspace!
- **Counter-Proposal:** Remove `tokio` completely (use a bounded `std::sync::Arc<(Mutex<usize>, Condvar)>` permit guard + `std::thread`). Replace `rusqlite` `bundled` with **`LoadLibraryExW(w!("winsqlite3.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)`** runtime loading on Windows (plus `libsqlite3.so.0` on Linux CI tests) matching OpenCode's `P08`! Add a graceful degradation path (fall back to plugin-pushed `usage_hint` deltas if `winsqlite3.dll` fails to load or lacks `json_extract` on an old Win10 build), keeping `rusqlite` `bundled` strictly behind an off-by-default Cargo feature only if Windows field testing proves `winsqlite3.dll` insufficient. *(Also double-check live OpenCode V1 vs V2 schema precedence: `session`/`message` vs `session_v2`/`session_message`, as third-party scanners like `termory` observed schema drift across versions.)*

### 2.2 `CHALLENGE` — `cmd /c` `%%` Escaping Bug & Staged Copy Integrity (§2.4, `A2`)
- **Objection:**
  1. **Real shell bug at RFC-02 line 194:** *"Escape cmd metacharacters (`%` → `%%`...)"*. In Windows batch files (`.bat`/`.cmd`), `%%` escapes a literal `%`, **but inside `cmd /c <command>`, `%%` does NOT escape `%`!** `cmd /c` leaves `%%` as literal `%%` (corrupting a path like `C:\Users\100%dev\...`) and still expands `%VAR%`!
  2. Staging a copy of `notchi-hook.exe` to `%LOCALAPPDATA%\NotchiWin\bin\notchi-hook.exe` when the install path has `(` or `)` creates a second un-tracked executable copy that drifts on upgrades and risks leaving a stale hook binary behind after uninstall.
  3. On `hooks.md` verification: `PreToolUse` returning strictly `{}` (NEVER `"decision": "allow"`) is **verified correct** per `hooks.md:221-225` and is a major security win. `Stop` returning `{"decision":"stop"}` is valid per `hooks.md:467-468` (any value other than `"continue"` allows stopping).
- **Counter-Proposal:** Do **NOT** use `%%` escaping in `cmd /c`. Reject `%` alongside `& | < > ( ) ^ ! "` (and `\r \n \0`) when deciding whether the install path is `cmd`-safe; if unsafe, prefer `GetShortPathNameW` 8.3 path first, and only if 8.3 is disabled, stage to `%LOCALAPPDATA%\NotchiWin\bin\notchi-hook.exe` **while recording its SHA-256 + source path in `installed_hooks.json`** so upgrades re-sync it and `--uninstall` removes it (after stripping `hooks.json`!). Confirm in Windows/Wine test that `echo {"decision":"stop"}` inside `else (...)` emits valid JSON without stray quotes/spaces.

### 2.3 `CHALLENGE` — Pipe Squatting Check & Two-Binary Packaging / AV Impact (`A1`, `I1`)
- **Objection:**
  1. RFC-02 §4.4 argues for Dual-Transport (Named Pipe + Loopback HTTP) for kernel SID isolation, yet `notchi-hook.exe` connects via `CreateFileW` **without verifying the pipe server's SID** (`GetNamedPipeServerProcessId` → `OpenProcessToken`). Because `pipe_name` is derived deterministically from `SHA256(user_sid)`, if `notchi-win` is stopped, another local user who knows/guesses the victim's SID can create the pipe first and silently blackhole/observe hook traffic (`SECURITY_SQOS_PRESENT | SECURITY_ANONYMOUS` stops token impersonation, NOT squatting!).
  2. Shipping a second unsigned executable (`notchi-hook.exe`) doubles Authenticode signing scope, raises **Windows Defender SmartScreen/AV false-positive rates** (tiny Rust console `.exe` spawned repeatedly via `cmd /c` from an IDE looks behavioral-heuristic-adjacent!), and adds a second binary to Gate 4 `objdump -p`, `THIRD_PARTY_NOTICES.md`, and installer/uninstaller lifecycle.
- **Counter-Proposal:** Dual-Transport (`I1`) is **architecturally defensible** (zero open TCP port for Antigravity-only users, `<1 ms` pure-`std` console shim `notchi-hook.exe` with zero GUI/D3D11 init!), **provided** all 4 conditions are adopted:
  1. Client verifies server SID == client SID via `GetNamedPipeServerProcessId` before writing a single byte (or include a random per-install secret in `ipc.json`).
  2. Gate 4 PE32+ verification covers **both** `notchi-win.exe` (`Subsystem = 2 WINDOWS_GUI`, `<12 MiB`) AND `notchi-hook.exe` (`Subsystem = 3 WINDOWS_CUI`, `<1 MiB`, imports **only** `kernel32.dll` + CRT/advapi32).
  3. Adopt RFC-02's tighter **`64 KiB` max IPC envelope** across the workspace (tightening RFC-05's `256 KiB` cap).
  4. Bundle both binaries inside one GPL-3.0-only release archive with `LICENSE`, `THIRD_PARTY_NOTICES.md`, and `SHA256SUMS.txt`. *(Note: RFC-02 §3.2 cites `notchi-proto` — standardize crate name to **`notchi-protocol`** per M5.1!)*

### 2.4 `REJECT` — Arbitrary `workspacePaths` Allowed for `transcriptPath` Reads (§2.6, line 325)
- **Objection:** Allowing `transcriptPath` sent over IPC to resolve inside *any* entry in `workspacePaths` (which is itself attacker-controlled in a spoofed IPC message!) defeats the allowlist and allows reading arbitrary `.jsonl` files (or symlinks pointing to `secrets.dpapi`!) anywhere on disk.
- **Counter-Proposal:** Strictly restrict `transcriptPath` reads to canonicalized paths under `%USERPROFILE%\.gemini\{antigravity,antigravity-cli,antigravity-ide,jetski}\` (no `workspacePaths` wildcard), check `FILE_ATTRIBUTE_REPARSE_POINT` (reject symlinks/junctions), enforce `<= 1 MiB` line cap, and enforce `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE`.

---

## 3. Critique of RFC-03 (`arch-media` — `03-youtube-lyrics-engine.md`)

### 3.1 `CHALLENGE` — MV3 Companion Extension `Origin: chrome-extension://...` Breaks CSRF Invariant & Discovery (§3.3B, Cross-RFC line 261, `M3.2`)
- **Objection:** RFC-03 suggests posting `{ videoId, currentTime }` from an MV3 Chrome/Edge extension to `notchi-win`'s loopback HTTP endpoint with **`Origin: chrome-extension://...` allowlisted**. Two fatal flaws:
  1. **Security:** Wildcard-allowing `chrome-extension://` permits *any* rogue browser extension to send cross-origin requests to `/v1/media/youtube`, weakening RFC-05 Threat 1's strict "reject all `Origin` headers" invariant.
  2. **Feasibility:** Sandbox browser extensions **cannot read `%LOCALAPPDATA%\NotchiWin\ipc.json`**! They cannot discover the ephemeral port `127.0.0.1:<port>` or the rotating 256-bit `http_token` — forcing either a hardcoded static port/token (insecure!) or manual copy-pasting of tokens on every reboot (unusable!).
- **Counter-Proposal:** Defer the MV3 Companion Extension to post-v1. If implemented later, use **Chrome/Edge Native Messaging** (manifest with exact pinned `allowed_origins: ["chrome-extension://<exact-id>/"]`, OS-spawned stdio JSON framing, **zero TCP port**, zero token exposure, zero weakening of `/v1/event`!).

### 3.2 `ACCEPT-WITH-AMENDMENT` — Dependency Pin Drift, `-posix` DLL Risk, `16 MiB` Art Cap & `rand` Avoidance (§1.4, §3.4, §6.4, `M3.4`)
- **Objection:**
  1. RFC-03 §6.4 writes unpinned `ureq = "3"`, `rustls = "0.23"`, and **`sha2 = "0.10"`** — while RFC-05 pins `ureq = "=3.6.1"`, `rustls = "=0.23.49"`, `ring = "=0.17.14"`, and **`sha2 = "=0.11.3"`** (`sha2 0.10` vs `0.11` causes duplicate crates in `Cargo.lock`).
  2. RFC-03 §6.2 specifies `gcc-mingw-w64-x86-64-posix` for `ring` — **unverified whether it links `libwinpthread-1.dll` dynamically** (must pass Gate 4 `objdump -p`!).
  3. RFC-03 §1.4 keeps `ART_MAX_BYTES = 16 MiB` for raw SMTC thumbnail bytes (and `4096×4096` decode guard). A `16 MiB` raw image buffer per track switch is 4× RFC-05's `4 MiB` cap and invites needless RAM spikes / decompression risk.
  4. RFC-03 §3.4 uses `rand(0.0..=0.30)` for `Retry-After` jitter — do **not** pull in the `rand` crate solely for jitter; derive `[0.0..=0.30]` from `getrandom` (already transitive via `ring`) or `Instant`/PID SplitMix64.
- **Counter-Proposal:** Unify pins to `ureq = "=3.6.1"` (`default-features = false`, `rustls-no-provider`, `rustls-webpki-roots`, `gzip`), `rustls = "=0.23.49"` (`ring`, `std`, `tls12`, `logging`), `ring = "=0.17.14"`, `sha2 = "=0.11.3"`. Tighten **both** API JSON cap to **`1 MiB`** (tightening RFC-05's `2 MiB`!) and SMTC thumbnail cap to **`4 MiB`** raw / `2048×2048` / `16 MiB` decoded `image::Limits`. For experimental `timedtext` (`www.youtube.com`), reject all redirects off `www.youtube.com` (blocks login/consent/SSRF redirects!) and disable cookies.

### 3.3 `ACCEPT-WITH-AMENDMENT` — Out-of-the-Box SponsorBlock Expectation Gap & Sync Offset / `next_wakeup_s` Alignment (`M3.3`, `M3.7`)
- **Objection:** With `MV3` deferred and `IUIAutomation` opt-in OFF by default (correct for EDR hygiene!), **v1 default users on Chrome/Edge YouTube have no `video_id`**, so SponsorBlock `music_offtopic` and TimedText are **dormant by default**! Also RFC-03's `0.25 s` offset step clashes with RFC-04's `±0.5 s` / `±0.1 s` buttons, and `next_wakeup_s` duplicates RFC-04's `FrameDemand`.
- **Counter-Proposal:**
  1. Require Settings UI to label SponsorBlock accurately: *"K-anonymous MV offset (active when Video ID is available via opt-in Browser URL read or pasted link)"* — never promise automatic MV trimming out of the box without a `video_id` source.
  2. Standardize offset storage as **`i32` deciseconds (`0.1 s` units, clamped `[-300, +300]` = `±30.0 s`)**: primary buttons `±0.5 s` (`±5`), `Shift+Click`/wheel `±0.1 s` (`±1`), persisted per track outside LRU eviction.
  3. Unify `next_wakeup_s` into `FrameDemand` (see §4.3).
  4. **Explicit endorsement:** `M3.1` (NetEase default OFF), `M3.2` (zero `youtube.com/results` scraping / zero PO-token bypass), and `M3.5` (strict `O(n)` stack bracket scanner, `MAX_TITLE_BYTES = 512`, ASCII-CI slicing) pass security review with flying colors.

---

## 4. Critique of RFC-04 (`arch-ui` — `04-ux-sprites-statemachine.md`)

### 4.1 `REJECT` — `HTTRANSPARENT` Click-Through Bug & Divergent `NotchSilhouetteSpec` (§7(a), §7(d), lines 769, 819, 824, 844, `M-UI-07`)
- **Objection:**
  1. RFC-04 states four times that points outside `NotchSilhouette` map to **`HTTRANSPARENT`** for pass-through to Chrome tabs / VS Code menus. **This is factually wrong on Win32:** Microsoft's `WM_NCHITTEST` contract specifies `HTTRANSPARENT` only continues hit-testing within the **same thread** — it does **not** pass clicks to other processes!
  2. RFC-04 defines `NotchSilhouetteSpec { rect, top_radius, bottom_radius, floating }` with a `<0.3 dp` circular approximation of quadratic Beziers, whereas RFC-01 defines `NotchSilhouette { x, y, w, h, bottom_r, shoulder }` with circular concave arcs. Two mismatched definitions guarantee visual-vs-hit-mask drift at the curved ears!
- **Counter-Proposal:** Move **one canonical `NotchSilhouette` struct** (using exact circular concave arcs so analytic `contains()` and D2D `ArcTo` match **bit-for-bit**!) into `notchi-protocol`. Have `notchi-ui` return pure OS-agnostic `HitOutcome::{Outside, Body, Control(ControlId), DragBarrier}`; `notchi-win` maps `Outside` to `alpha = 0` in the `island` layered hit-mask DIB and `HTNOWHERE` in `WM_NCHITTEST` — **zero Win32 `HT*` constants inside `notchi-ui`**.

### 4.2 `REJECT` — `SpriteBlit::rotation_deg` Contradicts Crisp Nearest-Neighbor Pixel Art (§4(b), §7(d), line 404, `M-UI-02`)
- **Objection:** RFC-04 proposes `0.5°–1.25°` mascot sway via `DrawCmd::SpriteBlit { rotation_deg: f32, pivot }`. Rotating a `24×24` texel sprite by `1°` under `D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR` violates RFC-01 §2(a).3's axis-aligned identity-transform requirement, producing jagged stair-step pixel tearing and shimmer during animation.
- **Counter-Proposal:** Remove `rotation_deg` from `SpriteBlit` (keep it only on `ImageBlit` for spinning vinyl album art!). Express sway/tilt/tremble using **integer-pixel `(dx_px, dy_px)` bob/tremble offsets** and dedicated `1 px` tilted head frames inside the `4-bpp` sprite sheet.

### 4.3 `ACCEPT-WITH-AMENDMENT` — Closed-Notch Vietnamese Width Budget, `AlertPreempt` & Font Policy (§5(a), §8.4, `M-UI-05`)
- **Objection:**
  1. RFC-04 estimates `~6.8 dp` avg glyph width at `12.5 dp` (`308 dp` ≈ 45 chars). Bold Vietnamese karaoke phrases with stacked diacritics (`ế`, `ữ`, `ậ`, `Đ`, `Ơ`) in `Segoe UI` often average `7.4–8.2 dp` (`~37–41 chars`). More critically, on `1366×768 @ 125%` (`CoexistCompact`, `390 dp`), the `AlertPreempt` wireframe tries to show `[Orbit!][!] │ ⚠ Allow bash: git push? · Click │ ılılı ◔` simultaneously — leaving too little room for readable text + warning glyph.
  2. RFC-04 §8.4 leaves `BeVietnamPro` (OFL) vs `Segoe UI` open.
- **Counter-Proposal:**
  1. During the 4.0 s `AlertPreempt` banner in `CoexistCompact`, **temporarily hide the 5-bar EQ (`+27 dp`)** and truncate the alert text cleanly via grapheme/char-boundary ellipsis (`⚠ Allow bash…`), preserving `!` and critical ring.
  2. **Font decision (RFC-05 M5.5):** Default to Windows system fonts via DirectWrite (`Segoe UI Variable Text` → `Segoe UI`, `Cascadia Mono` → `Consolas`) — **0 KB binary overhead, full Vietnamese GPOS shaping, zero MS `.ttf` redistribution**. Do **not** embed `BeVietnamPro` in v1 (and never reuse `NotchNeik`'s copy, which omitted `OFL.txt`!). Revisit unmodified `BeVietnamPro` + verbatim `OFL-BeVietnamPro.txt` only if Win10 screenshots show rendering flaws.
  3. **Extend `FrameDemand`:** Add `SleepUntil { deadline_mono_ns: u64 }` (or carry `next_wakeup_s: Option<f64>`) so `notchi-win` unifies ambient, idle sleep, and `arch-media`'s next-lyric-line wakeup onto one single timer!

### 4.4 `ACCEPT-WITH-AMENDMENT` — Provider Scope for `WaitingPermission` & `EmotionProvider` SSRF Guard (§1, §3, §6 Tab 1 & 4)
- **Objection:**
  1. Per RFC-02, **Antigravity hooks do NOT expose `PermissionRequested` or `QuestionAsked` events** — only OpenCode emits `permission.asked` / `permission.replied`. Leaving Tab 1's docs ambiguous misleads users into expecting Antigravity permission banners.
  2. RFC-04 §3 `EmotionProvider` supports **`OpenAI / Compatible`** (custom base URL) sending raw user prompts off-machine. Without strict URL validation, a misconfigured or malicious endpoint enables **SSRF (`169.254.169.254` / LAN)** or plaintext HTTP credential leakage of the DPAPI API key!
- **Counter-Proposal:** Clearly scope `WaitingPermission` (`!`) to OpenCode (and subagents/future Antigravity hooks) in UI copy. Enforce in `EmotionProvider`: (a) **off by default**, explicit user opt-in consent notice ("sends truncated prompt text to selected provider"), (b) `https://` required (allow `http://127.0.0.1` / `localhost` **only** via explicit local-LLM toggle like Ollama), (c) reject link-local/cloud-metadata IP literals (`169.254.0.0/16`) and redirects carrying `Authorization`, and (d) never log prompt text or API keys.

---

## 5. Self-Corrections Accepted for RFC-05 (`arch-sec-qa`)

To maintain Council integrity before the Round 3 vote, `arch-sec-qa` proactively commits these 4 amendments to RFC-05 upon ratification:
1. Tighten IPC max payload cap from `256 KiB` → **`64 KiB`** (aligning with RFC-02).
2. Tighten external lyrics/API JSON max body from `2 MiB` → **`1 MiB`** (aligning with RFC-03; keep thumbnail cap at `4 MiB` raw / `2048×2048` / `16 MiB` decoded).
3. Correct §5.6 item 3: note `std::panic::catch_unwind` is a **no-op under `panic = "abort"`**, so `#[cfg(windows)]` callbacks MUST be panic-free by construction.
4. Update M5.2: replace hard refusal of `windows = "=0.62.2"` with a **Milestone 0 empirical Gate 4 spike** comparing `=0.62.2` vs `=0.58.0` on Ubuntu 24.04 `x86_64-pc-windows-gnu`, accepting `=0.62.2` if `objdump -p` passes cleanly with zero empty descriptors and zero non-System32 DLL imports.
