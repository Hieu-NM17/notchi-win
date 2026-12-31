# Notchi-Windows v0.3.0 UI & Windows Safety Council Log

- **Project:** `notchi-win` (`/home/antigravity/notchi-win`) — Dual-theme redesign (**Google Standard / M3 Dark** & **Anthropic Standard / Warm Ink Editorial**), Windows system-safety hardening, and portable-`.exe`-only releases
- **Target Version:** `v0.3.0` (version bump deferred to Wave 4 after Wave 3 code lands)
- **Date:** 2026-12-30
- **Council Size:** 5 voting members (`>= 3/5 APPROVE` majority required to ratify)
- **Outcome:** **21 RATIFIED (5/5 unanimous)**, **3 REJECTED (0/5 unanimous)** (`P5`, `P6a`, `P6b`), plus 1 non-blocking follow-up UX bug logged
- **Source Board Messages:** `#81`–`#102` (final tally in `#102`)

---

## Installed Skills & Reference Sources

The Council grounded its design critiques, accessibility checks, and Win32/Rust security reviews in five installed agent skills (loaded via `lookup_skill` / `lookup_skills` during Round 1):

| Skill Name | Loaded By | Scope & Key References / Source Attribution |
|---|---|---|
| `material-design-3-ui` | `ui-google` (`#81`), `critic-ux` (`#85`) | Official Material 3 guidance (`https://m3.material.io/`); bundled `LICENSE` and `references/{color-system,typography,shape-and-elevation,component-selection,accessibility,anti-patterns}.md`. |
| `brand-guidelines` | `ui-anthropic` (`#82`) | Anthropic Brand Styling palette (`#141413`, `#FAF9F5`, `#B0AEA5`, `#E8E6DC`, `#D97757`, `#6A9BCC`, `#788C5D`) and serif/sans pairing guidance; bundled `LICENSE.txt`. |
| `frontend-design` | `ui-anthropic` (`#82`), `critic-ux` (`#85`) | Distinctive visual identity, typographic hierarchy, anti-cliché/anti-card-soup principles, and user-facing copywriting discipline; bundled `LICENSE.txt`. |
| `rust-review` | `auditor-win` (`#84`) | Rust security review methodology covering safe/unsafe boundaries, memory safety, concurrency deadlocks, panic-DoS, and FFI safety. |
| `sharp-edges` | `auditor-win` (`#84`) | Trail of Bits misuse-resistant API/configuration analysis (`assets/trail-of-bits-mark.svg`, language & config references) — secure defaults, silent failures, and configuration cliffs. |

---

## 5-Member Council Roster

| Member | Role | Brief | Responsibilities |
|---|---|---|---|
| `ui-google` | Google Material 3 & Antigravity Designer | `#81` | Authored `P2` (Google Standard M3 Dark tonal system); WCAG luminance checks; cross-critiqued Anthropic & Win32 proposals. |
| `ui-anthropic` | Anthropic Brand & Warm Editorial Designer | `#82` | Authored `P3` (Anthropic Standard Warm Ink Editorial); terracotta ink polarity, serif pairing, editorial chrome; cross-critiqued Google & `Georgia` `vi-VN` support. |
| `ui-systems` | Win32 Direct2D, Typography & Motion Systems Designer | `#83` | Authored `P1`, `P4`, `P5`, `P6` (`P6a`/`P6b`), `P7`, `P8`; audited D2D/GDI parity, `vi-VN` codepage `1258`, DPI `100–200%`, and `< 12 MiB` budget. |
| `auditor-win` | Windows System Safety & Security Reviewer | `#84` | Audited Win32, IPC, ACL, DPAPI, DLL loading, SQLite, hooks, `notchi-hook`, and `release.yml`; authored `S1`–`S15` (`#89`). |
| `critic-ux` | UX, Accessibility & Anti-Pattern Reviewer / Vote Moderator | `#85` | Independent WCAG 2.1 verification, hit-target & header-width audit, anti-pattern enforcement; authored `[R3-ballot]` (`#97`) and tallied votes (`#102`). |

---

## Round 1: Design Proposals (`P1`–`P8`) & Safety Audit (`S1`–`S15`)

### UI & Architecture Proposals (`#86`–`#88`)

| ID | Author (`#seq`) | Headline Proposal |
|---|---|---|
| **P1** | `ui-systems` (`#87`) | Dual design system architecture: `DesignStyle::{Google, Anthropic}` (`#[serde(default)]`, `snake_case`) in `NotchSettings`, `ThemeTokens` + `theme_google.rs` + `theme_anthropic.rs`, `FontFamily::{UiSans, UiSansDisplay, UiSerif, UiMono}` with cached `IDWriteFontCollection::FindFamilyName` probe, `TextCacheKey` & `HFONT` caching fixes. |
| **P2** | `ui-google` (`#86`) | Google Standard M3 Dark tonal system: `#10131A` / `#181C24` / `#222733` / `#2D3342` (solid `a=255` containers, `a=245` shell), `#A8C7FA`/`#1B3A6B` primary, `#81C995` secondary, `#D0BCFF` tertiary, `#F2B8B5`/`#601410` error, `#FDD663` warning, `outline` `#8E97AB`, `0 dp` resting card borders, `r=16` panels / `r=12` wells / `r=6` tags / stadium nav & switches, `UiSansDisplay` heroes, `Segoe UI` + `Cascadia Mono`. |
| **P3** | `ui-anthropic` (`#88`) | Anthropic Standard Warm Ink Editorial: `#141413` / `#1D1C1A` / `#252421` / `#2B2926`, `#FAF9F5` parchment, `#B0AEA5` mid-gray, `#939188` dim stone, `#D97757` terracotta clay (with `#141413` ink), `#6A9BCC` slate blue, `#788C5D` olive sage + lifted `sageText` `#97AC7B` & `clayText` `#E68F72`, `#B5483A` crimson `Dismiss` (`#FAF9F5` text), `#302E2A` hairlines, flat header w/ `2 dp` terracotta active tab underline, warm dusk `AutoSolar` sky option, `Cambria` editorial titles/lyrics/hero. |
| **P4** | `ui-systems` (`#87`) | Triple instant switcher: compact `G|A` toggle in expanded `36 dp` header, 2-column interactive preview card at top of Settings, and System Tray quick-switch (`MF_CHECKED`). |
| **P5** | `ui-systems` (`#87`) | Candidate for debate/rejection: bundle custom `.ttf` fonts (`Poppins`/`Lora`/`Google Sans`) inside portable `.exe` instead of system-first fonts. |
| **P6** | `ui-systems` (`#87`) | Candidate split into **P6a** (always-on per-frame DWM Acrylic via `SetWindowCompositionAttribute`) and **P6b** (D2D-only outer micro drop shadow `<= 6 dp`, `<= 2` fills outside `1/255` hit-mask). |
| **P7** | `ui-systems` (`#87`) | Keep collapsed `34 dp` notch minimal near-black OLED bezel-stealth, adapting only subtle internal accents (usage ring, active lyric sweep, progress hairline fallback, sleeping dot) to `DesignStyle`. |
| **P8** | `ui-systems` (`#87`) | Vietnamese (`vi-VN`) stacked-diacritics headroom (`>= 1.25` sans, `>= 1.32–1.35` serif), `Cambria` over `Georgia` (`1258 Vietnamese` + lining figures), dynamic Lyrics row heights, and zero new `ScenePrimitive` variants across D2D & GDI SW fallback. |

### Windows System Safety & Security Findings (`auditor-win`, `#89`)

`auditor-win` verified `#![forbid(unsafe_code)]` on all 5 pure crates (`notchi-protocol/src/lib.rs:1`, `notchi-agents/src/lib.rs:1`, `notchi-lyrics/src/lib.rs:1`, `notchi-ui/src/lib.rs:1`, `notchi-hook/src/main.rs:1`), plus clean baselines in `dpapi.rs` (`CRYPTPROTECT_UI_FORBIDDEN`, entropy, volatile zeroize), `dll.rs` (`LOAD_LIBRARY_SEARCH_SYSTEM32`), and `notchi-hook/src/client.rs` (strict `127.0.0.1`). Findings:

| ID | Severity | Location (`file:line`) | Issue & Ratified Safe Fix |
|---|---|---|---|
| **S1** | **Critical** | `platform/focus.rs:90-119, 245-289` | Cross-process `AttachThreadInput` desktop deadlock, sync `ShowWindow(SW_RESTORE)` hang, missing `IsWindow`+PID re-check before `AllowSetForegroundWindow`, missing `IsHungAppWindow` guard in `enum_windows_cb`. Fix: drop `AttachThreadInput`, use `ShowWindowAsync`, re-verify `IsWindow`+PID, guard `IsHungAppWindow`. |
| **S2** | **High** | `platform/tray.rs:304-317` | Mutable `Mutex<Vec<u8>>` backing async `PlaySoundW(SND_MEMORY | SND_ASYNC)` (UAF risk) + blocking `SND_SYNC` stop on UI thread. Fix: immutable `'static` `OnceLock<[Vec<u8>; 3]>` WAV bank (~24 KiB) + `PlaySoundW(None, None, SND_ASYNC)` on Drop. |
| **S3** | **High** | `platform/mod.rs:149-180`, `runtime.rs:441-462` | SMTC track changes never triggered `lyrics_service.lookup()`; `RetryLyrics` blocked UI thread up to 8–24 s. Fix: dedicated bounded `LyricsWorker` thread (generation-ID cancel-stale) + `post_wake()`. |
| **S4** | **High** | `opencode/installer.rs:239-268`, `runtime.rs:808, 1030-1046` | `Command::new("opencode")` & bare `"notchi-hook.exe"` CWD binary-planting, console window flash, stdout pipe deadlock (>4 KiB), unbounded `wait_with_output`. Fix: `PATH`-only lookup (skip CWD), ban bare fallback, `CREATE_NO_WINDOW`, concurrent stdout drain + hard timeout/kill. |
| **S5** | **Critical** | `platform/acl.rs:42-93`, `server.rs:117-125` | `ipc.json` ACL TOCTOU (path-based `SetNamedSecurityInfoW` without `FILE_FLAG_OPEN_REPARSE_POINT`) & FAT32/exFAT USB failure deleting `ipc.json`. Fix: `GetVolumeInformationW(FILE_PERSISTENT_ACLS)`, non-reparse handle DACL (`SetSecurityInfo`), visible theme-warning fallback on FAT32/exFAT. |
| **S6** | **Medium** | `platform/mod.rs:307-326, 516-554`, `app_state.rs:241`, `opencode/installer.rs:429-438`, `tray.rs:32-39`, `scene_builder.rs:2304-2429` | Frozen `Missing` health LEDs; `UninstallAntigravityHooks` silently removed OpenCode too; missing Settings/Tray `Uninstall` UI; `custom_ipc` / portable hash mismatch. Fix: refresh `integrations` at boot & after actions, split `UninstallAntigravityHooks` vs `UninstallOpenCodePlugin`, expose Uninstall UI, align `custom_ipc`. |
| **S7** | **Medium** | `runtime.rs:193, 349-353, 597-599, 717-729`, `app_state.rs:294` | `format_clock_hhmm` & `current_local_hour` returned UTC (7 h drift in `vi-VN` UTC+7 clock & `AutoSolar` sky); unbounded `usage_records` / `seen_usage_ids`. Fix: Windows `GetLocalTime` (UTC fallback on non-Windows tests); prune >30 d and cap at `10_000` with bounded dedup index. |
| **S8** | **Medium** | `platform/window.rs:55-68, 350, 406, 531-606, 588-592`, `platform/mod.rs:61-102` | Missing `WM_MOUSEWHEEL` forwarding, missing `SWP_FRAMECHANGED` after `GWL_EXSTYLE`, unused `post_wake()` (up to 250 ms latency). Fix: handle `WM_MOUSEWHEEL`, clip scrolled-out `HitZone`s against active viewport (`#91`), apply `SWP_FRAMECHANGED`, call `post_wake()` from IPC/SMTC/Lyrics threads. |
| **S9** | **High (NEW)** | `platform/smtc.rs:218-302` | COM `manager` dropped **after** `CoUninitialize()` (shutdown AV/UB), no retry on boot `RequestAsync()` failure, 10 Hz duplicate `SmtcUpdate` spam. Fix: scope/drop `manager` strictly before `CoUninitialize()`, retry with backoff, deduplicate unchanged snapshots. |
| **S10** | **High (NEW)** | `platform/render.rs:160, 208, 308, 951-963, 1180-1188, 1256` | `text_cache` retained `ID2D1SolidColorBrush` tied to dead `d2d_ctx` after `resize()`/`gpu = None`; `TextCacheKey` omitted `line_height_mult` & `ellipsis`; skipped `ClipPush` unbalanced `ClipPop`. Fix: clear `text_cache` on `gpu = None`, extend `TextCacheKey`, push `ClipKind::Skipped`, reuse single `hl_brush`. |
| **S11** | **High (NEW)** | `config.rs:83, 265-293`, `notchi-agents/src/util.rs:162-167` | Predictable temp file w/ `create(true).truncate(true)`, delete-before-rename non-atomic window on Windows, silent `settings.json` wipe on serde mismatch. Fix: `create_new(true)` + unique counter/nanos, `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`, tolerant `design_style` deser + corrupt-file backup. |
| **S12** | **Medium (NEW)** | `runtime.rs:575-602, 834`, `sqlite_loader.rs:359-361, 447-450, 489-508`, `platform/mod.rs:307-326, 516-554` | Blocking SQLite polling/hook actions/full-file reads on UI thread; ignored `busy_timeout`/`query_only` errors; `SQLITE_ERROR`/`BUSY` treated as `SQLITE_DONE`; mangled `\\?\` & UNC URIs. Fix: offload polling/hooks, require `SQLITE_DONE` (101), check `query_only`, normalize `\\?\` & UNC paths. |
| **S13** | **Medium (NEW)** | `platform/render.rs:2161-2307, 2328-2353` | `sw_draw_text_gdi` churned `HDC`/`DIBSection`/`HFONT` per `TextRun`/frame and ignored `line_height_mult`/`UiSerif`/`UiSansDisplay`; `apply_dwm_acrylic` called `LoadLibraryExW`/`FreeLibrary` every toggle w/ hardcoded dark tint. Fix: cache GDI DC/font/scratch DIB, sync font arms with DWrite, cache `SetWindowCompositionAttribute` proc lookup once. |
| **S14** | **Medium (NEW)** | `server.rs:111, 291-299, 646-698`, `ipc.rs:182-188` | Pre-auth global rate-limiter DoS, whitespace-before-`:` / `HTTP/1.*` leniency, header read overshoot (+1024 B), `Transfer-Encoding: identity` w/ `Content-Length`, unzeroized cloned `discovery.token`. Fix: verify `Host`+auth before limiter tokens, reject any `Transfer-Encoding`/bad version/header whitespace, exact bounded read, zeroize token. |
| **S15** | **Low (Compliance)** | `.github/workflows/release.yml:172-246, 319-357, 377-467`, `app_state.rs:171`, `notchi-win.manifest:4` | `release.yml` shipped 6 `.zip`s + non-portable builds, missed `x64-gnu` portable `.exe` and MSVC banned-crate gate; `notchi-win.manifest:4` stuck at `0.1.0.0` (unchecked); `app_state.rs:171` said `"Ctrl+Alt+N"` while `tray.rs` registers `Win+Shift+N`. Fix: strictly portable `.exe`-only releases (3 targets), manifest version check, `Win+Shift+N` label. |

---

## Round 2: Key Cross-Critiques & Amendments (`#90`–`#95`)

1. **`Cambria` vs `Georgia` (`1258 Vietnamese`, `#87`, `#88`, `#91`, `#93`):** Microsoft Typography includes codepage **`1258 Vietnamese`** + lining numerals on `Cambria` (and `Palatino Linotype`), whereas `Georgia` lacks `1258 Vietnamese` (mid-word fallback stroke mismatch on `ắ/ế/ồ/ữ/ệ/đ`) and uses old-style hanging numerals on `$4.50`. Ratified `UiSerif -> Cambria -> Palatino Linotype -> Georgia` with `line_height_mult >= 1.32–1.35` and serif baseline `~1.04`.
2. **Terracotta `#D97757` Ink Polarity (`#88`, `#92`, `#94`):** Verified sRGB luminance: `#141413` on `#D97757` = **`5.90:1` (PASS)**, whereas `#FAF9F5` = `2.96:1` (FAIL) and `#FFFFFF` = `3.12:1` (FAIL). Likewise `#788C5D` ON-toggles require `#141413` (`5.01:1` PASS vs `#FAF9F5` `3.49:1` FAIL), while crimson `Dismiss` `#B5483A` requires `#FAF9F5` (`5.04:1` PASS vs `#141413` `3.47:1` FAIL).
3. **Anthropic `outlineInteractive` WCAG 1.4.11 Lift & Radius Separation (`#92`, `#94`, `#95`):** Original `#6B675E` failed 3:1 non-text contrast on `#252421` (`2.75:1`) and `#2B2926` (`2.57:1`). Lifted to **`#7A756B`** (`3.72 / 3.39 / 3.17:1` across `#1D1C1A/#252421/#2B2926`). Enforced `sageText` `#97AC7B` (`>= 6.28:1`) on all olive-sage text/legends and separated radii (`r=4` switches/tags, `r=6` buttons/chips, `r=8–10` cards/panels) instead of collapsing controls near `r=6`.
4. **Google M3 Refinement (`#93`, `#94`):** Confirmed baseline `scene_builder.rs` AA failures (`TEXT_DIM` on `BG_CARD` `4.06–4.15:1`, `WHITE` on `ACCENT_RED` `3.41:1`, inactive lyrics `0.42/0.28` `3.89/2.35:1`). Caught Google's `alpha=0.50` inactive lyric dipping to `4.42:1` on `surface@245` over `#FFFFFF` — raised `dist >= 2` to **`>= 0.55`** (`5.06:1`). Replaced dense stadium pill buttons (`<= 24 dp`) with `r=8` compact buttons, keeping stadium `r=h/2` for the nav capsule, primary `Play/Pause`, and M3 switches.
5. **Usage `hero.h` Overflow & Lyrics Row Height (`#91`, `#93`, `#94`):** `22 dp` `Cambria` @ `1.35` line height = `29.7 dp`, overflowing the old `60 dp` hero card (`65.7 dp` total). Bumped `hero.h` to **`70–72 dp`** (`chart` `106 -> 94 dp`) and replaced hardcoded Lyrics row heights (`20.0` / `19.2`) with `font_size_dp * line_height_mult`.
6. **Header Width (`480 dp`), Single-Target `G|A` & Hit Targets (`#90`, `#91`, `#93`, `#94`):** `#86`'s `114..354` tab capsule collided `"Settings"` (`47.6 dp` @ `10.5 dp`) with its tab dot. Adopted `#87`'s centered `118..362` capsule (`10.0 dp` text, top-right corner dot `right-4, y+2`) + single whole-button `42×24 dp` `G|A` cycle toggle at `371..413`. Enforced `>= 24 dp` min hit target height (full clickable toggle rows, pure-geometry switch cues instead of blurry Unicode `✓` in 100% DPI GDI, humanized labels replacing `Debug` `{:?}` strings).
7. **Scroll Viewport `HitZone` Clipping (`#91`, `#94`):** `HitTestFrame::hit_test` did not clip `zone.rect` against enclosing scroll viewport `ClipShape::Rect`. Added viewport `HitZone` clipping into `S8` so scrolled-out Settings/Feed/Lyrics buttons cannot steal header clicks.
8. **Unanimous Convergence Against `P5`, `P6a`, `P6b` (`#90`–`#94`):** `P5` rejected for `.exe` size vs `12 MiB`, GPL-3.0 vs proprietary `Google Sans`, and `unsafe` font-loader complexity; `P6a` rejected for unclipped rectangular `624×432` Acrylic halo, theme clash, and morph lag; `P6b` rejected after `#92`/`#93`/`#94` persuaded `ui-systems` and `auditor-win` that `12 dp` canvas clearance clips shadows and D2D-only rendering creates a visible 30 s idle GPU-park pop.
9. **New Safety Catches (`S9–S15`, `#89`):** Uncovered during full Win32/security audit (details in table above).

---

## Round 3: Formal Roll-Call Vote Tally (`#96`–`#102`)

Ballot posted by `critic-ux` in `#97` (`critic-ux` voted in `#96` against identical pre-seq ballot draft; 4 peers voted on `#97`). Majority threshold: `>= 3/5 APPROVE`. **Result: 21 RATIFIED (5/5), 3 REJECTED (0/5).**

| ID | `critic-ux` (`#96`) | `ui-anthropic` (`#98`) | `ui-google` (`#99`) | `ui-systems` (`#100`) | `auditor-win` (`#101`) | Tally | Status | Key `#seq` |
|---|:---:|:---:|:---:|:---:|:---:|:---:|---|---|
| **P1** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#87 #90 #91 #94 #97` |
| **P2** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#86 #91 #93 #94 #97` |
| **P3** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#88 #91 #92 #94 #95 #97` |
| **P4** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#86 #87 #90 #91 #94 #97` |
| **P5** | REJECT | REJECT | REJECT | REJECT | REJECT | **0/5** | **REJECTED** | `#87 #90 #96 #98–#101` |
| **P6a** | REJECT | REJECT | REJECT | REJECT | REJECT | **0/5** | **REJECTED** | `#87 #90–#93 #96 #98–#101` |
| **P6b** | REJECT | REJECT | REJECT | REJECT | REJECT | **0/5** | **REJECTED** | `#92–#94 #96 #98–#101` |
| **P7** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#86–#88 #90 #97` |
| **P8** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#87 #88 #91 #93 #97` |
| **S1** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #97` |
| **S2** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #97` |
| **S3** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #97` |
| **S4** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #97` |
| **S5** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #93 #97` |
| **S6** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #90 #94 #97` |
| **S7** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #97` |
| **S8** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #91 #97` |
| **S9** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #97` |
| **S10** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #90 #97` |
| **S11** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #90 #97` |
| **S12** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #97` |
| **S13** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #91 #97` |
| **S14** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #97` |
| **S15** | APPROVE | APPROVE | APPROVE | APPROVE | APPROVE | **5/5** | **RATIFIED** | `#89 #97` |

### Summary of Rejected Items (`0/5`)

- **P5 (Bundled `.ttf` fonts):** Bloats portable `.exe` (~1–1.8 MiB vs `< 12 MiB` CI ceiling), GPL-3.0 vs proprietary `Google Sans` risk, and heavy `unsafe` COM/GDI private font-loader complexity.
- **P6a (Always-on DWM Acrylic):** Undocumented `SetWindowCompositionAttribute` blurs unclipped rectangular `624×432 dp` HWND past concave ears, clashes with themes (`0xCC12_0C0A`), lags 60 fps morphing, and no-ops in SW fallback.
- **P6b (D2D-only outer micro drop shadow `<= 6 dp`):** Tight `12 dp` canvas clearance (`Lyrics` & bottom edge) clips shadow falloff, and skipping it in SW fallback causes a visible 30 s idle GPU-park pop.

---

## Non-Blocking Follow-Up UX Bug (Not on Ballot)

- **`crates/notchi-ui/src/scene_builder.rs:1727`:** Seek bar click handler hardcodes `SeekSeconds((dur * 0.5).max(0.0))` instead of computing proportional click offset along the seek track. Flagged in `#94` and `#97`/`#102` as a separate non-blocking follow-up UX bug.

---

## Implementation Wave Dispatch

Following the `#102` ratification, Wave 3 work split cleanly across non-overlapping file ownership:
- **Wave 3A.1 (`#103`, `ui-systems`):** `scene.rs`, `app_state.rs`, `theme.rs`, `layout.rs`, `sky.rs`, `scene_builder.rs`, `lib.rs`
- **Wave 3A.2 (`#104`, `ui-google`; `#105`, `ui-anthropic`):** `theme_google.rs`, `theme_anthropic.rs`
- **Wave 3B (`#106`, `author-win32`):** `S1–S15` code fixes, Win32 renderer updates, `notchi-win.manifest` `0.3.0.0`, E2E tests
- **Wave 3C (`#107`, `author-release`):** portable-`.exe`-only `.github/workflows/{release,ci}.yml`, this Council log, and `README.md`
