# notchi-win

![License: GPL-3.0-only](https://img.shields.io/badge/license-GPL--3.0--only-blue.svg)
![Platform: Windows 10/11](https://img.shields.io/badge/platform-Windows%2010%2F11-0078d4.svg)
![Rust: 1.88+](https://img.shields.io/badge/rust-1.88%2B-orange.svg)
![Targets: x64 · ARM64](https://img.shields.io/badge/targets-x64%20%7C%20ARM64-informational.svg)

**EN** — A lightweight, pure-Rust Windows 10/11 living notch that fuses **[`sk-ruban/notchi`](https://github.com/sk-ruban/notchi)** (`GPL-3.0-only`) coding-agent companions for **Antigravity** and **OpenCode** with live **YouTube / SMTC synchronized lyrics** inspired by **[`toolbykien/NotchNeik`](https://github.com/toolbykien/NotchNeik)** (`MIT`). Zero WebView2, zero bundled C SQLite, zero `tokio`, crisp nearest-neighbor pixel mascots, Vietnamese stacked-diacritic typography, and guaranteed cross-process click-through.

**VI** — `notchi-win` là thanh notch sống động viết bằng Rust thuần cho Windows 10/11, kết hợp trợ lý pixel theo dõi coding agent lấy cảm hứng từ **[`sk-ruban/notchi`](https://github.com/sk-ruban/notchi)** (`GPL-3.0-only`) — tối ưu riêng cho **Antigravity** và **OpenCode** — cùng tính năng **lời bài hát YouTube/SMTC đồng bộ trực tiếp** lấy cảm hứng từ **[`toolbykien/NotchNeik`](https://github.com/toolbykien/NotchNeik)** (`MIT`). Không WebView2, không `tokio`, hiển thị dấu tiếng Việt sắc nét, click xuyên qua vùng ngoài chính xác.

> [!IMPORTANT]
> **Honest v1 Notes / Lưu ý minh bạch ở bản v1:**
> - **Antigravity `"Tokens N/A"`:** Antigravity hook payloads do **not** report token counts or USD cost, and Antigravity has no `PermissionRequest` hook. The **Usage** tab honestly displays `"Session / Tool Activity · Tokens N/A"` (never `$0.00`); `ask_question` maps to `AskingQuestion` (amber `?`), while exact `WaitingPermission` (red `!` + `AlertPreempt`) is scoped strictly to **OpenCode**.
> - **SponsorBlock dormant by default:** Windows SMTC does **not** expose a YouTube `video_id`. Without enabling the opt-in UIA browser URL reader (or a post-v1 Chrome/Edge Native Messaging Host extension), **SponsorBlock** and experimental **YouTube TimedText** stay dormant, while LRCLIB duration matching (`±2 s`) still handles popular MVs automatically.
> - **No Windows screenshot claim yet:** Real DirectComposition / Acrylic / SMTC / DPI visual verification requires running on Windows 10/11 hardware (Wine 9.0 is advisory only).

---

## Visual Fusion Overview (Closed Notch + 4 Expanded Tabs)

```text
CLOSED NOTCH (34 dp tall, circular 6 dp concave ears; W_max = min(460, 0.36 * W_dp))
  CoexistFull (>=1280 dp): <=460 dp ear-to-ear   |   CoexistCompact (<1280 dp): <=390 dp (EQ hidden)
╭─╮──────────────────────────────────────────────────────────────────────────╭─╮
│ ╰─ [OrbitBot] [TermMech] !  ·  "Em ơi đừng khóc — ệ, ữ, ồ, ắ"  ılılı  ◔  ─╯ │
╰──────────────────────────────────────────────────────────────────────────────╯
       Antigravity  OpenCode      Vietnamese word-sync karaoke   5-bar   Usage
       (clean-room  (OpenCode     (pan/sweep via DirectWrite     EQ      ring
        4-bpp)       red ! alert)  Utf16Span)                   (hidden
                                                                 compact)

EXPANDED PANEL (anchored inside fixed-max 624×432 dp DirectComposition surface)
┌──────────────────────────────────────────────────────────────────────────────┐
│  [Pin]  [Mute]     [Notchi ●]  [Lyrics]  [Usage]  [Settings]            [×]  │  <- 36 dp header
├──────────────────────────────────────────────────────────────────────────────┤
│ TAB 1 — Notchi (480×420 dp)          │ TAB 2 — Lyrics (560×340 dp split)     │
│ ╔══════════════════════════════════╗ │ ┌───────────────┬───────────────────┐ │
│ ║  Grass Island (112 dp, SolarSky) ║ │ │ [16:9 MV /    │   dòng trước...   │ │
│ ║    [OrbitBot]       [TermMech]   ║ │ │  1:1 Art]     │ > Em ơi đừng khóc │ │
│ ╚══════════════════════════════════╝ │ │ LRCLIB [MV+X] │   dòng tiếp...    │ │
│ [AG #1] [OC #2]  •Color  [Jump Win]  │ │ ━━━━●──────── │                   │ │
│ • OC permission.asked -> Jump/Dismiss│ │ ⏮  ▶/⏸  ⏭ [↗]│  (click line ->   │ │
│ • AG ask_question -> AskingQuestion  │ │ [-0.5s] 0.0s  │   SeekLine w/     │ │
│ • Subagents: +2 mini cards           │ │ [+0.5s] (Sft) │   offset comp.)   │ │
│ Footer: OpenCode $X.XX · AG N/A      │ └───────────────┴───────────────────┘ │
├──────────────────────────────────────┼───────────────────────────────────────┤
│ TAB 3 — Usage (480×400 dp)           │ TAB 4 — Settings (480×420 dp)         │
│ [All] [Antigravity] [OpenCode]       │ ● Antigravity Hooks  [Install][Test]  │
│ Range: [24h] [7d] [30d]              │   (warns on stale antigravity-cli)    │
│ ▆▆█▄▇  Stacked Token / USD Chart     │ ● OpenCode Plugin [Auto/V1/V2][Inst.] │
│ OpenCode: USD + 5-bucket tokens      │ Closed Notch Mode & Lyrics toggle     │
│ Antigravity: "Session / Tool         │ Privacy: [x] SponsorBlock  [ ] NetEase│
│   Activity · Tokens N/A"             │          [ ] YT TimedText  [ ] UIA URL│
│ Top-5 models breakdown               │ Emotion: Local / Opt-in DPAPI LLM     │
│                                      │ Sky/Terrain · Reduced Motion · Monitor│
└──────────────────────────────────────┴───────────────────────────────────────┘
```

---

## Architecture & Council-Ratified ADRs

Design decisions were debated and ratified across 3 rounds by a 5-member Architecture Council (**8/8 ADRs ratified** — see [`docs/COUNCIL_DEBATE_LOG.md`](docs/COUNCIL_DEBATE_LOG.md)):

| ADR | Topic | Key Ratified Decision |
|---|---|---|
| [`ADR-001`](docs/adr/ADR-001.md) | Win32 Overlay & Rendering | Dual-window (`island` `1/255` alpha hit-mask + shrink-immediate snap + `HTNOWHERE`, NO `HTTRANSPARENT` + owned `visual` DComp swap chain); fixed-max `624×432 dp` D3D11/D2D 1.1/DirectWrite + 3-strike Soft DIB fallback; `PerMonitorV2` DPI; `AllowSetForegroundWindow(target_pid)`. |
| [`ADR-002`](docs/adr/ADR-002.md) | IPC Transport & Hook Binary | Single authenticated `127.0.0.1:0` HTTP/1.1 loopback (`getrandom` 256-bit bearer token, strict `Host`, reject `Origin`/`Referer`/`Sec-Fetch-Site`/`chunked`, `128 KiB` cap, `240 req/s` burst `64`) + dedicated pure-`std` `WINDOWS_CUI` shim `notchi-hook.exe` (`< 1 MiB`). |
| [`ADR-003`](docs/adr/ADR-003.md) | Antigravity Integration | Surgical `"notchi-win"` merge in `%USERPROFILE%\.gemini\config\hooks.json`, strict `FORBIDDEN_HOOK_PATH_CHARS` rejection (no `%%`, no 8.3 names), `if exist` orphan guard, `PreToolUse` `{}` (never `"decision":"allow"`), `Stop` `{"decision":"stop"}`, `.gemini/`-only `transcript.jsonl` tailer. |
| [`ADR-004`](docs/adr/ADR-004.md) | OpenCode V1/V2 & SQLite | Mutually exclusive zero-dep ESM plugins (`notchi-win.v1.js` vs `notchi-win.v2.js`, per `anomalyco/opencode#41234`), XDG/`USERPROFILE` config path (never `%APPDATA%`), byte-equal skip, WAL-safe runtime `System32\winsqlite3.dll` scanner (zero bundled `rusqlite`, zero SQL `json_extract`). |
| [`ADR-005`](docs/adr/ADR-005.md) | YouTube / SMTC Lyrics | Pure-Rust `ureq 3.6.1` + `rustls 0.23.49` + `ring 0.17.14` (no `aws-lc-sys`/OpenSSL/`curl.exe`); inline SMTC thumbs only (`image` `png`/`jpeg`/`webp`/`bmp`, `4 MiB`/`2048²`); `O(n)` title stripper + VI folding; LRCLIB ON, NetEase/TimedText/UIA OFF; SponsorBlock `?category=music_offtopic`; integer `offset_ds: i32` (`+Xs = delay`). |
| [`ADR-006`](docs/adr/ADR-006.md) | FSM, Sprites & Emotion | 8-state priority-derived FSM in `notchi-ui`, clean-room 4-bpp `OrbitBot` & `TermMech` sprites (`Matrix3x2::identity()` nearest-neighbor, zero `rotation_deg`), EN+VI local `EmotionEngine` + opt-in DPAPI LLM, closed-form analytic `Spring` (`<= 2.84e-14 dp` drift). |
| [`ADR-007`](docs/adr/ADR-007.md) | Unified UI & Scene Graph | `34 dp` closed notch (6 adaptive modes), 4-tab expanded panel, shared `NotchSilhouette`, `RenderScene`, `HitTestFrame`/`HitOutcome`, `FrameDemand::WakeAt`, `TextMeasurer` + `Utf16Span`, system-first DirectWrite fonts. |
| [`ADR-008`](docs/adr/ADR-008.md) | Workspace, Pins & QA | 6-member acyclic workspace, `GPL-3.0-only`, banned-crate policy, `x86_64-pc-windows-gnu` cross-compile pins (`windows = "=0.62.2"`, `-win32` MinGW, `+crt-static`), 7-Gate QA (`check_pe.sh`, Node v22 ESM, headless E2E). |

### Workspace Crates

| Crate | Type | `unsafe` Policy | Responsibility |
|---|---|---|---|
| `crates/notchi-protocol` | lib | `#![forbid(unsafe_code)]` | Shared DTOs, `NotchSilhouette`, `HitTestFrame`, `RenderScene`, `Utf16Span`, `fold_vietnamese_ascii`, `BROWSER_STEMS` |
| `crates/notchi-agents` | lib | `#![forbid(unsafe_code)]` | Antigravity hook merger & `transcript.jsonl` tailer, OpenCode V1/V2 ESM plugins & installer, `OpenCodeDbSource`, IPC validators |
| `crates/notchi-lyrics` | lib | `#![forbid(unsafe_code)]` | SMTC classification, `O(n)` title parser, LRC/YRC parser, disk cache + `user_offsets.json`, LRCLIB/NetEase/TimedText/SponsorBlock, `PlaybackTimeline` |
| `crates/notchi-ui` | lib | `#![forbid(unsafe_code)]` | `NotchiStateMachine`, EN+VI `EmotionEngine`, 4-bpp `OrbitBot`/`TermMech` sprites, analytic `Spring`, Grass Island, scene builder |
| `crates/notchi-hook` | bin (`CUI`) | `#![forbid(unsafe_code)]` | Pure-`std` stdin → loopback HTTP shim (`notchi-hook.exe`, `< 1 MiB`, zero runtime crates) |
| `crates/notchi-win` | bin (`GUI`) | `#![deny(unsafe_op_in_unsafe_fn)]` | IPC server, `image` decoder, CLI (`install-hooks`/`uninstall-hooks`/`doctor`/`test-hook`/`--headless`), Win32/DComp/SMTC/DPAPI/`winsqlite3.dll` host |

---

## Setup / Cài đặt

### 1. Install on Windows 10/11 (PowerShell)

Download or extract a release bundle containing `notchi-win.exe`, `notchi-hook.exe`, `SHA256SUMS.txt`, `LICENSE`, `THIRD_PARTY_NOTICES.md`, and `scripts/install-windows.ps1`:

```powershell
# Safe per-user install to %LOCALAPPDATA%\Programs\NotchiWin (verifies SHA-256 + installs hooks)
.\install-windows.ps1 -CreateStartMenuShortcut -EnableAutostart

# Optional: force OpenCode plugin version (default: auto)
.\install-windows.ps1 -OpenCodeVersion v2

# Local dev build without SHA256SUMS.txt
.\install-windows.ps1 -SourceDir .\target\x86_64-pc-windows-gnu\release -SkipChecksumVerification

# Clean uninstall (removes only "notchi-win" hooks/plugin, keeps all user hooks!)
.\install-windows.ps1 -Uninstall
# Also delete %LOCALAPPDATA%\NotchiWin caches/config:
.\install-windows.ps1 -Uninstall -PurgeData
```

> **Path safety / An toàn đường dẫn:** `install-windows.ps1` and `notchi-win.exe install-hooks` reject paths containing `cmd /c` metacharacters (`% & < > | ^ ! ( ) " ; \r \n \0`) — including `C:\Program Files (x86)\...`. Use `%LOCALAPPDATA%\Programs\NotchiWin` (default).

### 2. Antigravity Setup

`notchi-win.exe install-hooks` merges **only** the top-level `"notchi-win"` key into:
- `%USERPROFILE%\.gemini\config\hooks.json` (preserving all existing user hooks such as `lint-checker` or `safety-gate`).
- Commands use an `if exist` orphan guard (so removing the binary never hangs Antigravity on `"Working"`):
  - Non-`Stop`: `if exist "<path>" ("<path>" antigravity) else (echo {})`
  - `Stop`: `if exist "<path>" ("<path>" antigravity --stop) else (echo {"decision":"stop"})`
- `PreToolUse` always prints `{}` (never `"decision":"allow"`) and exits `0` fail-open.
- `notchi-win.exe doctor` warns if a stale `antigravity-cli/hooks.json` shadows config.

**VI:** Trình cài đặt chỉ thêm/cập nhật khóa `"notchi-win"` trong `%USERPROFILE%\.gemini\config\hooks.json`, giữ nguyên toàn bộ hook cá nhân khác, và luôn trả `{}` / `exit 0` fail-open để không bao giờ làm kẹt Antigravity.

### 3. OpenCode Setup (V1 & V2)

- Plugin path on Windows: **`%USERPROFILE%\.config\opencode\plugins\notchi-win.js`** (resolved via `OPENCODE_CONFIG_DIR` → `XDG_CONFIG_HOME\opencode` → `%USERPROFILE%\.config\opencode`; **never** `%APPDATA%\opencode\plugins\`).
- **Two mutually exclusive zero-dependency ESM plugins** (fixing `anomalyco/opencode#41234`):
  - **V1 (`notchi-win.v1.js`):** exports **only** `export const NotchiWinPlugin = async (ctx) => ...` (no `default` export).
  - **V2 (`notchi-win.v2.js`):** exports **only** `export default { id, setup }` (no named factory exports).
- Byte-equal writes are skipped to avoid triggering unnecessary OpenCode hot-reloads.
- Token & USD history is read in read-only WAL mode (`file:<path>?mode=ro`, `busy_timeout`) via runtime `System32\winsqlite3.dll` (zero SQL `json_extract`, zero bundled `rusqlite`).

**VI:** Plugin OpenCode được cài vào `%USERPROFILE%\.config\opencode\plugins\notchi-win.js` (không dùng `%APPDATA%`), tách riêng bản V1 và V2 để tránh lỗi `#41234`, và đọc chi phí/token từ `opencode.db` qua `winsqlite3.dll` sẵn có của Windows.

---

## YouTube Lyrics, SponsorBlock & Privacy

| Feature / Service | Default | Privacy & Technical Details |
|---|---|---|
| **LRCLIB** | **ON** | HTTPS `lrclib.net`, identified `User-Agent`, `1.0 s` min gap, `8 s` timeout, `1 MiB` cap, disk LRU cache (`5 MiB`, `14 d` pos / `3 d` neg). |
| **SponsorBlock** | **ON** | Read-only k-anonymity lookup using **4-hex SHA-256 prefix** and `?category=music_offtopic` (no skip-stat POSTs). **Dormant in v1 default** without a `video_id` source. |
| **NetEase Cloud Music** | **OFF** | Opt-in only; never queried unless toggled ON in Settings. |
| **YouTube TimedText** | **OFF** | Experimental opt-in only; requires known 11-char `video_id`, zero redirects off `www.youtube.com`, zero cookies, zero PO-token/CAPTCHA bypasses. |
| **UIA Browser URL Reader** | **OFF** | Opt-in only; reads active browser tab URL to supply `video_id` for SponsorBlock/TimedText. |
| **Remote Emotion LLM** | **OFF** | Opt-in only with explicit consent; API key encrypted via Windows **DPAPI** (`CRYPTPROTECT_UI_FORBIDDEN`) and zeroized in memory; SSRF-guarded custom URLs. |
| **Album Art / MV Thumbnails** | **Inline only** | Decodes inline SMTC thumbnail bytes (`PNG`/`JPEG`/`WebP`/`BMP`, `4 MiB` / `2048²` / `16 MiB` alloc cap). **Zero remote `i.ytimg.com` fetching.** |

- **`youtube.com/results` HTML scraping is prohibited.**
- **Zero `Origin: chrome-extension://` loopback exception.** A future MV3 browser companion extension is deferred to a post-v1 Chrome/Edge Native Messaging Host over stdio.
- **Offset convention:** stored as integer deciseconds `offset_ds: i32` in `user_offsets.json` (immune to cache eviction); UI stepper `±0.5 s` (`Shift`/wheel `±0.1 s`); **`+Xs` delays lyrics** (`MV +Xs` badge hidden when `0.0`). Click-to-seek compensates `global + track` offset.

---

## Build, Cross-Compile & Verification

### Cross-Compile from Linux → Windows (`x86_64-pc-windows-gnu`)

Requires `gcc-mingw-w64-x86-64-win32` (prefer `-win32` thread model over `-posix` so zero `libwinpthread-1.dll` leaks into PE imports) and `binutils-mingw-w64-x86-64`:

```bash
rustup target add x86_64-pc-windows-gnu
cargo build --workspace --release --target x86_64-pc-windows-gnu --locked

# Gate 4 PE32+ & System32 DLL audit (checks sizes, Magic 020b, GUI/CUI, 0x0160, .rsrc, imports)
./scripts/check_pe.sh \
  target/x86_64-pc-windows-gnu/release/notchi-win.exe \
  target/x86_64-pc-windows-gnu/release/notchi-hook.exe
```

`.cargo/config.toml` configures `+crt-static`, `-static-libgcc`, `--dynamicbase`, `--nxcompat`, and `--high-entropy-va` (`DllCharacteristics = 0x0160`).

### Native Windows MSVC (`x64` & `ARM64`)

```powershell
# Native x64 build & tests
cargo build --workspace --release --target x86_64-pc-windows-msvc --locked
cargo test --workspace --target x86_64-pc-windows-msvc --locked

# ARM64 build
rustup target add aarch64-pc-windows-msvc
cargo build --workspace --release --target aarch64-pc-windows-msvc --locked
```

### Full Local QA Gates

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo clippy --workspace --target x86_64-pc-windows-gnu --locked -- -D warnings
cargo test --workspace --locked
node --check crates/notchi-agents/plugins/notchi-win.v1.js
node --check crates/notchi-agents/plugins/notchi-win.v2.js
bash -n scripts/check_pe.sh
```

---

## Verification Summary

| Scope | Status | Evidence / Notes |
|---|---|---|
| `notchi-protocol` | Verified (Wave 5) | `42 passed, 0 failed`, `#![forbid(unsafe_code)]`, dual-target Clippy `-D warnings` clean |
| `notchi-ui` | Verified (Wave 5) | `39 passed, 0 failed`, `#![forbid(unsafe_code)]`, dual-target Clippy `-D warnings` clean |
| `notchi-agents` | Verified (Wave 5) | `42 passed, 0 failed`, `#![forbid(unsafe_code)]`, Node `v22.23.5` `node --check` + ESM `import()` clean for both V1 & V2 |
| `notchi-lyrics` | Verified (Wave 5) | `50 passed, 0 failed`, `#![forbid(unsafe_code)]`, `--no-default-features` clean, dual-target Clippy `-D warnings` clean |
| `notchi-hook` & `notchi-win` | Verified (Wave 5) | `notchi-hook`: `23 passed`; `notchi-win`: `8 unit + 2 live E2E` (**total: `206 passed, 0 failed`**); PE32+ `scripts/check_pe.sh` PASS: `notchi-win.exe` **`4,110,848 B` (`3.92 MiB`)**, `notchi-hook.exe` **`497,055 B` (`485.4 KiB`)**, combined **`4.39 MiB`** (`0x0160`, `.rsrc`, System32-only DLLs) |
| Windows 10/11 visual DComp / Acrylic / SMTC / DPI | Manual hardware step | Pending real Windows 10/11 runtime check (Wine 9.0 is advisory only) |

---

## Releases & Auto-Release (CI/CD)

Prebuilt Windows bundles are published automatically on **GitHub Releases** (`https://github.com/Hieu-NM17/notchi-win/releases`):

| File | Target | Edition |
|---|---|---|
| `notchi-win-v<version>-windows-x64.zip` | `x86_64-pc-windows-msvc` | Standard installer bundle (**recommended**) |
| `notchi-win-v<version>-windows-x64-portable.zip` | `x86_64-pc-windows-msvc` | Portable folder (`.\data\`, zero `%LOCALAPPDATA%`) |
| `notchi-win-v<version>-windows-x64-portable.exe` | `x86_64-pc-windows-msvc` | Single-file portable exe (embedded `notchi-hook.exe`) |
| `notchi-win-v<version>-windows-arm64.zip` | `aarch64-pc-windows-msvc` | Standard installer bundle (ARM64) |
| `notchi-win-v<version>-windows-arm64-portable.zip` | `aarch64-pc-windows-msvc` | Portable folder (ARM64) |
| `notchi-win-v<version>-windows-arm64-portable.exe` | `aarch64-pc-windows-msvc` | Single-file portable exe (ARM64) |
| `notchi-win-v<version>-windows-x64-gnu.zip` | `x86_64-pc-windows-gnu` | Standard MinGW-w64 cross-compiled x64 |
| `notchi-win-v<version>-windows-x64-gnu-portable.zip` | `x86_64-pc-windows-gnu` | Portable folder MinGW-w64 x64 |
| `SHA256SUMS.txt` | Checksums | SHA-256 checksums for all release assets |

- **Standard install:** Extract `*-windows-x64.zip` and run `.\install-windows.ps1` in PowerShell.
- **Portable folder:** Extract `*-portable.zip` anywhere and launch `notchi-win.exe` — settings, lyrics cache, and `ipc.json` stay in `.\data\`, and `portable.mode` disables Windows Registry autostart writes. Run `.\portable-hooks.ps1` (or `.\portable-hooks.ps1 -Disable`) to attach/detach Antigravity & OpenCode hooks directly to that portable folder.
- **Single-file portable:** Drop `*-portable.exe` anywhere and run it directly — state lives in `.\notchi-win-data\`, and the embedded `notchi-hook.exe` is extracted into `.\notchi-win-data\bin\` on demand.

### Automatic release on new versions

[`.github/workflows/release.yml`](.github/workflows/release.yml) runs automatically on every push to `main` (and on `v*.*.*` tag pushes or manual `workflow_dispatch`). Whenever `[workspace.package].version` in `Cargo.toml` does not yet have a matching GitHub Release `v<version>`, Actions validates `.rc` versions, builds & tests all 3 targets (both Standard and Portable editions), runs PE32+ checks, and publishes the release automatically.

To cut a new release:

```bash
./scripts/bump-version.sh 0.3.0
git commit -am "chore(release): bump version to 0.3.0"
git push origin main
```

---

## License & Attribution

- Licensed under **`GPL-3.0-only`** — see [`LICENSE`](LICENSE).
- Third-party attributions, verbatim MIT notices (`toolbykien/NotchNeik`, `AptatoX/notchi-for-windows` reference note), `ring`, `webpki-roots` (`CDLA-Permissive-2.0`), locked crate inventory, and font/SQLite notes — see [`THIRD_PARTY_NOTICES.md`](THIRD_PARTY_NOTICES.md).
