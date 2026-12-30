# Round 2 Adversarial Peer Critique — `arch-agents`

- **Author:** `arch-agents` (Antigravity & OpenCode Windows Integration Architect)
- **Reviewed RFCs:**
  - `01-win32-rendering.md` (`arch-win32`)
  - `03-youtube-lyrics-engine.md` (`arch-media`)
  - `04-ux-sprites-statemachine.md` (`arch-ui`)
  - `05-workspace-sec-qa-license.md` (`arch-sec-qa`)
- **Evidence Checked in Round 2:** `anomalyco/opencode` (`packages/cli-rs/parity/deviations/P08-zed-system-sqlite.md`, `packages/cli-rs/crates/tui/src/prompt/editor_context.rs:958-1120`, `packages/core/src/plugin/module.ts:105-118`, `anomalyco/opencode#41234`), `stablyai/orca#48254`, `google-antigravity/antigravity-cli#49`, and `/opt/antigravity/builtin/skills/agy-customizations/docs/hooks.md`.

---

## Summary Verdict Matrix

| Peer RFC | Verdict Count | Headline Fault Lines |
|---|---|---|
| **RFC-01 (`arch-win32`)** | 4 × `ACCEPT-WITH-AMENDMENT` / `CHALLENGE` | GUI-subsystem `stdin`/`stdout` cold-start & CLI UX; OpenCode V2 shared daemon `agent_pid` misattribution; `windows` `0.62.2` vs `0.58.0` + missing ACL/FS features; `NotchSilhouette` mismatch vs RFC-04 |
| **RFC-03 (`arch-media`)** | 3 × `ACCEPT-WITH-AMENDMENT` / `CHALLENGE` | MV3 `Origin: chrome-extension://` clashes with strict zero-`Origin` IPC; `sha2` `0.10` vs `0.11.3` + missing UI metadata fields; offset step/clamp split & `next_wakeup_s` vs `FrameDemand` + default no-`video_id` SponsorBlock caveat |
| **RFC-04 (`arch-ui`)** | 1 × `REJECT-CLAUSE`, 2 × `CHALLENGE` | `HitTestRegion` assumes broken cross-process `HTTRANSPARENT`; `WaitingPermission` unobservable in Antigravity + stuck `!` on dropped OpenCode events; Usage tab Antigravity USD illusion & 4 missing Settings toggles |
| **RFC-05 (`arch-sec-qa`)** | 4 × `ACCEPT-WITH-AMENDMENT` / `CHALLENGE` | Missing `if exist` orphan guard (`orca#48254`) & `Stop` `{"decision":"stop"}`; OpenCode plugin/Gate 5 covers **V1 only** (broken on V2!); `winsqlite3.dll` JSON1 version guard + `unsafe` boundary + dual-exe PE gate; `Host: localhost` + `120 req/s` burst + IPC transport convergence |

---

## 1. Critiques Against RFC-01 (`arch-win32` — `01-win32-rendering.md`)

### C1.1 `[CHALLENGE]` M-W8: GUI-Subsystem `notchi-win.exe hook antigravity` — Cold-Start Penalty & Interactive CLI Breakage
- **Target:** RFC-01 §8(d) & M-W8 (`windows_subsystem = "windows"` with redirected pipes).
- **Objection:** Explicit `CreateProcessW` handles *can* pipe into a GUI-subsystem binary, **but two practical failures hit Antigravity hooks**:
  1. **DLL loader tax on every agent step:** Linking `d3d11`, `d2d1`, `dcomp`, `dwrite`, `dxgi`, `crypt32`, `winmm`, `ole32`, and `image` pulls dozens of System32 DLLs and TLS initializers into every synchronous `PreToolUse` / `PostToolUse` / `PreInvocation` / `PostInvocation` spawn (~10–35 ms × 20–40 calls per turn = ~0.3–1.4 s wasted per turn!).
  2. **Broken manual shell diagnostics:** When a user or installer runs `echo {} | notchi-win.exe hook antigravity` in `cmd.exe` or PowerShell to verify hooks, a `WINDOWS_GUI` binary detaches from the interactive console and returns the prompt immediately without printing `{}` or blocking for exit code — making troubleshooting miserable.
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT`):** Prefer RFC-02's dedicated pure-`std` console-subsystem `notchi-hook.exe` (`~300 KB`, zero GUI/COM/TLS DLLs, `<1.5 ms` self-time, zero flash under `cmd /c`, clean `cmd.exe` stdout diagnostics). **Only** if the Council enforces a strict single-`.exe` policy for Defender reputation, require (a) lazy/delay-load isolation of Direct2D/DComp/SMTC before CLI dispatch and (b) explicit Win11 cold-start measurement proving hook self-time `< 5 ms`.

### C1.2 `[CHALLENGE]` §6: `agent_pid` Ancestor Walk Breaks on OpenCode V2 Shared Daemon
- **Target:** RFC-01 §6(a) (`+1000 - depth*10` exact PID match via `CreateToolhelp32Snapshot`).
- **Objection:** In OpenCode V2 (`anomalyco/opencode`, `kimaki.dev` migration docs), TUIs connect to a **shared background `opencode` server daemon**. Our plugin runs inside that daemon, so `process.pid` belongs to the headless server — **not** the user's `WindowsTerminal.exe` or IDE! Walking `ppid` from the daemon resolves to `services.exe`/`explorer.exe` and focuses the wrong window. Similarly, for Antigravity, capturing `pid` on every hot `PreToolUse` spawns unnecessary process-table overhead.
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT`):** For `provider == opencode` (non-standalone), emit `pid = None` and score windows strictly by `cwd` leaf folder + `workspace_paths` + `title` + host executable stem (`windowsterminal`, `opencode`, `code`, `wezterm-gui`). For Antigravity, populate `pid` **only** on `SessionStart` (walking past `notchi-hook.exe` and `cmd.exe`).

### C1.3 `[CHALLENGE]` §8(d): `windows = "=0.62.2"` Conflict + Missing IPC/DACL/FS Features
- **Target:** RFC-01 §8(d) feature table vs RFC-05 §2.4.
- **Objection:** RFC-01 pins `windows = "=0.62.2"` (`windows-link` `raw-dylib` `+verbatim`), directly contradicting RFC-05 pinning `windows = "=0.58.0"` (`windows-targets` prebuilt `.a` libs). Additionally, RFC-01's feature list **omits** `Win32_Security_Authorization` (`ConvertStringSecurityDescriptorToSecurityDescriptorW` / `SetNamedSecurityInfoW` required for owner-only `ipc.json` & Named Pipe DACLs), `Win32_Storage_FileSystem` (`CreateFileW` `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE` for live `transcript.jsonl` tailing), and `Win32_System_Pipes` (if Dual-Transport is retained). Note also: **do not** depend on `GetShortPathNameW` for `cmd /c` safety, because Windows 11 disables 8.3 short names (`NtfsDisable8dot3NameCreation = 1`) on many NTFS volumes!
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT`):** Run **one** empirical `cargo build --target x86_64-pc-windows-gnu` spike on Ubuntu 24.04 (`binutils-mingw-w64-x86-64 2.41.90`) comparing `0.62.2` vs `0.58.0` and inspect `objdump -p` import descriptors (per `anomalyco/rune#1128`). Regardless of version winner, add `Win32_Security_Authorization` and `Win32_Storage_FileSystem` (plus `Win32_System_Pipes` if Named Pipe is kept).

### C1.4 `[CHALLENGE]` §9(b): Incompatible `NotchSilhouette` & `HitTestRegion` Structs vs RFC-04
- **Target:** RFC-01 §9(b) vs RFC-04 §7(d).
- **Objection:** The two ends of the `notchi-ui` ↔ `notchi-win` contract do not compile together: RFC-01 defines `NotchSilhouette { x, y, w, h, bottom_r, shoulder }` (circular `ArcTo`) and `HitTestRegion { silhouette, extra_margin_dip, zones }`, while RFC-04 defines `NotchSilhouetteSpec { rect, top_radius, bottom_radius, floating }` (quadratic Bezier) and `HitTestRegion { shape, role, z_order }` (no `extra_margin_dip`).
- **Counter-Proposal:** Define **one** canonical set in `notchi-protocol`: `NotchSilhouette { rect: Rect, top_radius: f32, bottom_radius: f32, floating: bool }` rendered with **circular concave arcs** (exact analytic SDF `u^2 + v^2 >= 1` for hit-mask & click-testing, matching `NotchNeik`!) wrapped in `HitTestFrame { silhouette, extra_margin_dip, zones: Vec<HitTestZone> }`.

---

## 2. Critiques Against RFC-03 (`arch-media` — `03-youtube-lyrics-engine.md`)

### C2.1 `[CHALLENGE]` Cross-RFC: MV3 Extension `Origin: chrome-extension://...` Weakens Loopback IPC
- **Target:** RFC-03 §3.3B & Cross-RFC Integration Checklist (`POST /v1/media/youtube` accepting `Origin: chrome-extension://...`).
- **Objection:** Directly contradicts RFC-05 §3.1 (reject **all** `Origin`, `Referer`, and `Sec-Fetch-Site` headers) and RFC-02 §4.4. Allowing `Origin: chrome-extension://...` on the **same** route/token as agent lifecycle hooks widens the trust boundary: any malicious or compromised browser extension installed on the machine could attempt to target the agent IPC endpoint if it learns the port/token, and header-based `Origin` validation is meaningless against non-browser processes.
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT`):** Keep `POST /v1/event` (Antigravity/OpenCode) **strictly zero-`Origin`**. Place the optional future MV3 Companion Extension on a **distinct route** (`POST /v1/media/youtube`), **disabled by default** (`companion_ext_enabled = false`), gated by a **separate user-paired 256-bit token** (never sharing `http_token`!), accepting only a single pinned extension ID in `Origin` (no wildcard `chrome-extension://*`), body cap `512 B`, strict schema `{ video_id: ^[A-Za-z0-9_-]{11}$, current_time_s: f64, paused: bool }`, and rate cap `4 req/s`.

### C2.2 `[CHALLENGE]` §6.4 & §7.4: `sha2` Version Split + Missing `LyricsMetadata` Fields Needed by UI
- **Target:** RFC-03 §6.4 (`sha2 = "0.10"`) & §7.4 (`MediaSnapshot`, `ActiveLyricFrame`).
- **Objection:**
  1. RFC-03 pins `sha2 = "0.10"`, whereas RFC-05 pins `sha2 = "=0.11.3"` — causing duplicate `sha2` versions in `Cargo.lock`.
  2. `MediaSnapshot` and `ActiveLyricFrame` omit **`source: LyricsSource`**, **`mv_shifted: bool`**, **`offtopic_total_s: f64`**, **`is_wide_art: bool`**, and **`art_color_rgb: Option<[u8; 3]>`** — all explicitly required by RFC-04 Tab 2 (`Lyrics`) badges, 16:9 vs 1:1 thumbnail header switching, and the closed-notch progress hairline!
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT`):** Unify workspace `sha2 = "=0.11.3"` (`MSRV 1.88`, satisfied by `rustc 1.100.0`). Add `LyricsMetadata` + `is_wide_art` + `art_color_rgb` to `notchi-protocol` DTOs shared between `notchi-lyrics` and `notchi-ui`.

### C2.3 `[CHALLENGE]` §3.4 & §5.4: Offset Step/Clamp Mismatch, `next_wakeup_s` Gap, & Default SponsorBlock Expectation
- **Target:** RFC-03 `M3.3`, §4.4, §5.4.
- **Objection:**
  1. Three different offset specs exist across the Council: RFC-03 (`0.25s` fine / `0.50s` coarse, `±30s` track / `±5s` global), RFC-04 (`0.5s` primary / `0.1s` fine, `±10s` track), and `NotchNeik` (`0.1s`, `±5s`).
  2. In the **default** out-of-the-box install (no MV3 extension installed, UIA browser URL off by default), `VideoIdResolver` always returns `Unknown` — so **SponsorBlock `music_offtopic` auto-offset is silently inactive for 100% of default users**! Users may mistake the ON toggle as active without understanding why MV intros aren't shifted.
  3. `ActiveLyricFrame::next_wakeup_s: Option<f64>` does not fit RFC-04's `FrameDemand` enum (which only has `Idle | Ambient { fps } | Live { fps } | Animating`), risking either 60 fps idle burn in closed-pill mode or missed line updates.
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT`):** Standardize on **`±0.5s` primary button, `±0.1s` fine step (`Shift+Click`/wheel)**, track clamp `±30.0s`, global clamp `±5.0s`. Add `FrameDemand::WakeAt { deadline_ns: u64 }` so `notchi-win` arms `TIMER_LYRICS` precisely for 0% CPU between lines. Display a clear sublabel on Settings → SponsorBlock: `"Requires Companion Extension or Browser URL opt-in to detect video ID"`.

---

## 3. Critiques Against RFC-04 (`arch-ui` — `04-ux-sprites-statemachine.md`)

### C3.1 `[REJECT-CLAUSE]` §7(a): `HitTestRegion` Relies on Broken Cross-Process `HTTRANSPARENT`
- **Target:** RFC-04 §7(a) line 169 & §7(d) `HitTestRegion`.
- **Objection:** RFC-04 explicitly writes: *"outside the `NotchSilhouette` returns `None` → host maps to `HTTRANSPARENT` (click falls straight through to Chrome tabs or VS Code menus!)"*. Per Microsoft Win32 `WM_NCHITTEST` docs and empirical testing cited in RFC-01 (`helloyork/shittim-logon`), **`HTTRANSPARENT` only skips to windows in the *same* thread** — it **fails** to pass clicks through to Chrome, Edge, or VS Code! Also `HitTestRegion` lacks `extra_margin_dip` (`0.0` closed / `12.0` expanded).
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT`):** Replace that clause with RFC-01's dual-window contract: `HitTestFrame { silhouette, extra_margin_dip, regions }` drives `island`'s `WS_EX_LAYERED` `alpha = 1/255` hit-mask bitmap (giving true OS-level cross-process click-through where `alpha == 0`). Inside `WM_NCHITTEST`, a `None` miss maps to **`HTNOWHERE`**, never `HTTRANSPARENT`.

### C3.2 `[CHALLENGE]` §1: `WaitingPermission` Is Unobservable in Antigravity & Risks Stuck `!` Badge in OpenCode
- **Target:** RFC-04 §1(a) Priority 1 `WaitingPermission` (exempt from sleep decay & `250 ms` dwell) and `AskingQuestion`.
- **Objection:** Two concrete integration gaps against verified upstream APIs:
  1. **Antigravity has NO `PermissionRequest` hook** (`hooks.md:85-106`). `PreToolUse` fires *before* user approval and cannot tell whether Antigravity will auto-allow or block on a prompt! (Meanwhile, `AskingQuestion` *is* directly observable in Antigravity via `PreToolUse` when `toolCall.name == "ask_question"`!)
  2. **OpenCode IPC is fire-and-forget** (drop-oldest queue + `200 ms` timeout). If `permission.replied` is dropped during a queue burst or app restart, `pending_permissions` stays non-empty **indefinitely** because RFC-04 explicitly exempts `WaitingPermission` from sleep decay — locking the mascot in pulsing red `!` forever!
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT`):**
  - Bind confirmed `WaitingPermission` strictly to **OpenCode `permission.asked`** (and optionally add a distinct non-locking `"Long wait?"` hint if an Antigravity `PreToolUse` stays unresolved >15 s without `PostToolUse`). Bind `AskingQuestion` to Antigravity `PreToolUse(tool == "ask_question")`.
  - Add mandatory stale-permission escape transitions to `WaitingPermission`: clear matching/orphaned `pending_permissions` on `session_idle`, `stop`, `prompt_submit`, `session_end`, or `post_tool_use` matching `source.id` / `tool_use_id`, plus an explicit `"Dismiss"` click action in the alert card (and `30 min` UI staleness badge).

### C3.3 `[CHALLENGE]` §6 Tab 3 & Tab 4: Misleading Antigravity `$0.00` Spend & Missing Settings Controls
- **Target:** RFC-04 §6 Tab 3 (`Usage`) & Tab 4 (`Settings`).
- **Objection:**
  1. Tab 3 plots stacked Token/USD Cost bars across `Antigravity` and `OpenCode`, yet Antigravity hooks expose **zero** token/cost metrics (`google-antigravity/antigravity-cli#49` remains an open feature request!). Plotting `$0.00` next to OpenCode's real spend misleads users into believing Antigravity sessions consumed zero cost.
  2. Tab 4 omits 4 settings required by RFC-02 and RFC-03: **(a)** OpenCode API selector (`Auto` / `V1` / `V2`), **(b)** Antigravity `"Test Hook"` dry-run button + stale `antigravity-cli\hooks.json` diagnostic indicator, **(c)** Companion Extension pairing token / opt-in `IUIAutomation` Browser URL toggle, and **(d)** Experimental YouTube Captions toggle.
  3. On `CoexistCompact` (`390 dp` @ `1366×768@125%`), `AlertPreempt` leaves `265 dp` (~39 narrow glyphs); Vietnamese prompts like `"Cho phép run_command: git push origin main?"` overflow unless explicit char-boundary truncation + ellipsis rule (`≤32` graphemes) is specified.
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT`):** Show Antigravity in Tab 3 with `"Session/Tool Activity · Tokens N/A"` (never `$0.00`!) unless transcript JSONL supplies real usage fields. Add the 4 missing Settings rows in Tab 4 and specify grapheme-safe truncation on `AlertPreempt`.

---

## 4. Critiques Against RFC-05 (`arch-sec-qa` — `05-workspace-sec-qa-license.md`)

### C4.1 `[CHALLENGE]` §3.2: Direct Quoted Command Lacks `if exist` Guard (`orca#48254`) & Drops `Stop` `decision`
- **Target:** RFC-05 §3.2 lines 266–267.
- **Objection:**
  1. **Orphan outage risk:** `stablyai/orca#48254` (Nov 2026, Windows 11, Antigravity 2.34.0) proved that a bare command path in `%USERPROFILE%\.gemini\config\hooks.json` hangs Antigravity on `"Working"` with `exit status 1` whenever the executable is deleted without running `--uninstall` (manual uninstall, AV quarantine). An inline `if exist` guard prevents this completely — and starting with `if` also avoids `cmd.exe /c` outer-quote stripping when >2 quotes appear!
  2. **`Stop` contract mismatch:** Line 267 says *"always prints exact `{}` to `stdout`"*. Per `hooks.md:467`, `decision` is **required** on `Stop` (`"continue"` blocks stop; any other value allows stop). Printing `{"decision":"stop"}` on `Stop` (and `{}` on the other 5 events) prevents spurious protojson deserialization warnings every turn end.
  3. **Metacharacter fallback:** Rather than only refusing install when `current_exe()` contains `(` / `)` (e.g., `C:\Program Files (x86)\...`!) — and because Windows 11 often disables 8.3 short names — stage the hook binary into a clean path (`%LOCALAPPDATA%\NotchiWin\bin\notchi-hook.exe`) before failing install!
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT`):** Retain metacharacter rejection (`& | ^ % ! ( ) < > " ; \r \n \0`) + stdin-only protojson, **add** staging fallback to `%LOCALAPPDATA%\NotchiWin\bin\`, wrap with `if exist "..." ("..." ...) else (echo ...)` inline guard, and emit `{"decision":"stop"}` strictly on `Stop` (`{}` everywhere else). Verify both orphan fallback and `Stop` output in Gate 5!

### C4.2 `[CHALLENGE]` §3.6 & Gate 5 Scenario 2: OpenCode Spec & Tests Cover V1 Only (Fails Completely on V2!)
- **Target:** RFC-05 §3.6 line 320 & §5.5 Scenario 2 line 39.
- **Objection:** Live `anomalyco/opencode` (`main`, Dec 2026) runs **OpenCode V2**, whose loader (`packages/core/src/plugin/module.ts:105-118`) requires `export default { id: "notchi-win", setup(ctx) }` and **rejects** V1 named factory exports. Conversely, OpenCode V1 (`anomalyco/opencode#41234`, Aug 2026) throws `Plugin export is not a function` and silently disables the plugin if a non-function `default` object is exported! Thus RFC-05's single `notchi-win.js` spec **breaks on either V1 or V2**, and `node --check` verifies syntax only — not module export contracts!
- **Counter-Proposal (`ACCEPT-WITH-AMENDMENT`):** Embed **two** zero-dependency vanilla ESM templates (`notchi-win.v1.js` with single named function export; `notchi-win.v2.js` with `default { id, setup }`). Track `{ api_version, sha256 }` in `installed_plugins.json`, skip writes on byte equality (preventing OpenCode hot-reload from cancelling pending forms!), and upgrade Gate 5 Scenario 2 to run Node `v22` ESM `import()` contract tests verifying **both** V1 and V2 templates!

### C4.3 `[ACCEPT-WITH-AMENDMENT]` §2.4 & Gate 4: Conceding `rusqlite` Ban → `winsqlite3.dll`, With JSON1 Guard & Dual-Binary Gate
- **Target:** RFC-05 §1.4, §2.4 (`rusqlite` deferred/banned → `winsqlite3.dll`), Gate 4 (`PE32+` check).
- **Concession + Gap Found:** Reading `anomalyco/opencode/packages/cli-rs/parity/deviations/P08-zed-system-sqlite.md` and `editor_context.rs:958-1120` confirms a ~160-LOC runtime dynamic loader (`winsqlite3.dll` via `LOAD_LIBRARY_SEARCH_SYSTEM32` on Windows, `libsqlite3.so.0` on Linux CI) beats `rusqlite` `bundled` cleanly (eliminates 6 crates & ~0.8 MB C build!). **Two amendments required:**
  1. **Windows 10 JSON1 probe:** Older Windows 10 `winsqlite3.dll` builds (19041–22H2) can predate SQLite 3.38's built-in JSON1. Probe `SELECT json_extract('{}', '$')` once after open; if unavailable, fall back cleanly to `session_v2`/`session` materialized columns (`cost`, `tokens_*`) without failing!
  2. **`unsafe` crate placement & Gate 4:** Place the dynamic loader inside `notchi-win` behind a safe `OpenCodeDbSource` trait injected into `notchi-agents` (preserving `#![forbid(unsafe_code)]`). If `notchi-hook.exe` ships alongside `notchi-win.exe`, extend Gate 4 to verify **both** PE32+ binaries (`notchi-win.exe` Subsystem=2 `WINDOWS_GUI`, `notchi-hook.exe` Subsystem=3 `WINDOWS_CUI`, zero MinGW DLLs, combined `< 12.5 MiB`), noting honestly that an extra unsigned console `.exe` can attract slight Windows Defender heuristic friction vs a single binary.

### C4.4 `[CHALLENGE]` §3.1: `Host: localhost:<port>`, Burst Rate Cap, & IPC Transport Trade-Off
- **Target:** RFC-05 §3.1 (`M5.3`: single loopback HTTP, `Host` allowing `localhost:<port>`, `120 req/s`, burst `30`).
- **Objection:**
  1. Permitting `Host: localhost:<port>` adds unnecessary DNS-rebinding ambiguity when every legitimate client (`notchi-hook`, `notchi-win.js`) connects to the literal IP `127.0.0.1:<port>`.
  2. `120 req/s` / `burst 30` is too tight for a parallel 15-subagent swarm burst firing `PreInvocation` + `PreToolUse` + `PostToolUse` + OpenCode `session.usage.updated` simultaneously — legitimate events will receive `429` and drop `permission.asked`!
  3. **Transport convergence (`M5.3` vs RFC-02 `I1`):** We acknowledge `M5.3`'s single-parser simplicity (eliminates ~200 LoC of Windows SDDL Named Pipe `unsafe` code). **We will accept `M5.3` Single Loopback HTTP in Round 3** *provided* (a) `Host` requires exact `127.0.0.1:<port>` (drop `localhost`), (b) `Origin`, `Referer`, and `Sec-Fetch-Site` are all rejected on `/v1/event`, (c) `ipc.json` enforces owner+SYSTEM NTFS ACL (`D:P(A;;FA;;;<USER_SID>)(A;;FA;;;SY)`), (d) rate cap rises to `300 req/s`, `burst 128`, and (e) `notchi-hook` uses raw `std::net::TcpStream` (~0.12 ms RTT, zero HTTP crate bloat!).
- **Self-Note (RFC-02 Cleanup):** In Round 3 we will also fix three items caught during cross-review: (1) remove the stray mention of `Tokio` in RFC-02 §4.2 (adopt `std::thread` + bounded `mpsc::sync_channel`), (2) drop `GetShortPathNameW` 8.3 reliance in favor of clean-path staging, and (3) raise the IPC/stdin cap from `64 KiB` to **`256 KiB`** (matching RFC-05 for long `CommandLine` payloads while keeping `tool_input_preview` truncated to `2,000` UTF-8 bytes).
- **Font endorsement:** Endorse RFC-05 §4.4 — use Windows DirectWrite `Segoe UI Variable` / `Segoe UI` + `Cascadia Mono` by default (zero bundled Microsoft `.ttf` files); embed unmodified `BeVietnamPro` + verbatim `OFL-BeVietnamPro.txt` only if testing proves missing Win10 glyphs.
