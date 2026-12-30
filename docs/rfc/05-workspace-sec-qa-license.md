# RFC-05: Multi-Crate Rust Workspace, Cross-Compilation, Security, Licensing & QA Gates

- **Author:** `arch-sec-qa` (Rust Workspace, Cross-Compilation, Security, Licensing & QA Architect; Council Scribe)
- **Status:** Round 3A Amended (Pending Round 3B Council Roll-Call Vote)
- **Target Project:** `/home/antigravity/notchi-win`
- **Combined Project License:** `GPL-3.0-only`
- **Primary Target:** `x86_64-pc-windows-gnu` (cross-compiled from Ubuntu 24.04 with `rustc 1.100.0`)
- **Upstream References:**
  - `sk-ruban/notchi` (`GPL-3.0-only`, commit `4069473f`, 2026-04-06)
  - `toolbykien/NotchNeik` (`MIT`, v3.1.1, inspected 2026-12-30)
  - `AptatoX/notchi-for-windows` (`MIT`, last pushed 2026-03-22)

---

## Executive Summary

This RFC defines the structural, build, security, legal, and verification backbone of `notchi-win`. It specifies:

1. An acyclic **5-crate Rust workspace** (`notchi-protocol`, `notchi-agents`, `notchi-lyrics`, `notchi-ui`, `notchi-win`) keeping **>= 80% of LOC pure-Rust and Linux-testable**, isolating all `unsafe` and Win32/WinRT calls inside `notchi-win` (with FSM, EN/VI emotion, and sprites cleanly placed in `notchi-ui`!).
2. A **verified `x86_64-pc-windows-gnu` dependency pin set** tested against live `crates.io` metadata and `rustc 1.100.0`, catching three real cross-compile landmines:
   - `ureq = "3.6.1"` **silently enables `aws-lc-rs`/`aws-lc-sys 0.48.0` by default** (breaking Linux-to-MinGW builds without NASM/CMake hacks).
   - `windows >= 0.60.0` replaces prebuilt `windows-targets` import libraries with `windows-link` (`raw-dylib`), invoking `x86_64-w64-mingw32-dlltool` + `as` on GNU targets (resolved via Milestone 0 empirical `objdump -p` spike comparing `=0.62.2` vs `=0.58.0`!).
   - `NotchNeik`'s `app/build.rs` relies on MSVC's `/DEPENDENTLOADFLAG:0x800`, which MinGW ignores — requiring runtime `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`.
3. A **7-threat security model** covering localhost IPC CSRF/DNS-rebinding (`128 KiB`, `240 req/s` burst `64`, strict `Host: 127.0.0.1:<port>`), Antigravity `cmd /c` hook command injection (`CVE-2024-24576` class, `if exist` orphan guard, no `%%` escaping), DPAPI secret storage, external lyrics API privacy & SSRF (incl. custom `EmotionProvider` URLs), untrusted input fuzz safety (`image` w/ `webp`/`bmp` + `Limits`), OpenCode V1/V2 JS plugin supply-chain integrity, and Windows DLL search-order hijacking.
4. A **GPL-3.0-only license compatibility proof** reconciling `sk-ruban/notchi` (`GPL-3.0-only`), `NotchNeik` (`MIT`), the **pre-relicense date discrepancy** of `AptatoX/notchi-for-windows` (`MIT`, pushed 15 days before `4069473f`), Rust crate licenses (`MIT`, `Apache-2.0`, `ISC`, `CDLA-Permissive-2.0`), and Vietnamese fonts (system-first DirectWrite; flagging missing `OFL.txt` in `NotchNeik`).
5. A **7-gate automated QA pipeline** covering formatting, dual-target Clippy, per-crate test floors, `cargo-deny`/`cargo-audit`, PE32+ import-table checks with explicit case-insensitive DLL allowlist (supporting single- or dual-binary outcome of Vote 3B), Linux `--headless` E2E simulation (including Node ESM `import()` tests for both OpenCode V1 and V2!), optional Wine smoke test, and a panic-free `#[cfg(windows)]` `unsafe` soundness checklist.

---

## 1. Multi-Crate Rust Workspace Architecture

### 1.1 Theoretical Proof

A Directed Acyclic Graph (DAG) of cohesive crates enforces **compile-time architectural boundaries** that discipline alone cannot maintain:

- **Fault & `unsafe` Containment:** Applying `#![forbid(unsafe_code)]` at the crate root of `notchi-protocol`, `notchi-agents`, `notchi-lyrics`, and `notchi-ui` guarantees by compiler proof that memory corruption, COM lifetime bugs, and Win32 ABI defects can only arise in the thin `notchi-win` shell.
- **Testability Ratio:** On Linux CI (with no Win32 D2D/SMTC kernel), every pure-Rust crate compiles and runs unit, property, and integration tests natively in seconds. Let $L_{\text{pure}}$ be lines in the four OS-agnostic crates plus platform-independent modules (CLI/headless driver, IPC HTTP server, config) in `notchi-win`, and $L_{\text{win}}$ be `#[cfg(windows)]` adapter code. Isolating Win32 windowing, D2D/DComp rendering, SMTC, DPAPI, tray, hotkey, `winsqlite3.dll` loader, and focus jumping keeps $L_{\text{win}} \le 18\%$, proving:
  $$\frac{L_{\text{testable}}}{L_{\text{total}}} = \frac{L_{\text{pure}}}{L_{\text{pure}} + L_{\text{win}}} \ge 0.82 > 0.80$$
- **Incremental Build Latency:** Cargo parallelizes compilation across independent siblings (`notchi-agents`, `notchi-lyrics`, and `notchi-ui` share only `notchi-protocol` as a leaf dependency). Editing lyrics parsing never recompiles Win32 bindings or UI layout.
- **Zero Circular Dependencies:** Extracting shared wire types, event enums, IDs, `NotchSilhouette`, `fold_vietnamese_ascii`, `BROWSER_STEMS`, and trait ports into `notchi-protocol` eliminates cycles between agent ingestion, lyrics state, and UI state/scene generation.

### 1.2 Practical Proof

- **Upstream precedent (`toolbykien/NotchNeik`):** Inspecting `Cargo.toml` and `core/src/lib.rs` shows NotchNeik uses a **2-crate split** (`notchneik-core` pure Rust + `notchneik` Windows app). However, `core/Cargo.toml` already mixes `media`, `ui`, `productivity`, `devices`, `capture`, and `system` into one crate, pulling `ab_glyph` and `image` into every test compile and omitting `#![forbid(unsafe_code)]`.
- **Workspace resolver 2:** Both Rust 2021 and `rustc 1.100.0` support `resolver = "2"`, preventing dev-dependency or build-dependency features (e.g., `embed-resource`) from leaking into target crates.
- **VM Capacity:** The build host provides 4 CPU cores, 15 GiB RAM, and `rustc 1.100.0` / `cargo 1.100.0` (`2026-11-05`), easily compiling a 5-crate workspace in parallel without memory pressure.

### 1.3 Competing Alternatives Evaluated

| Criterion | A: Single Crate (`notchi-win`) | B: 2-Crate Split (`core` + `app`, NotchNeik style) | C: 5-Crate DAG (**Proposed**) | D: 10+ Micro-Crates |
|---|---|---|---|---|
| Enforced `#![forbid(unsafe_code)]` boundary | No (mixed in one crate) | Yes (`core`) | **Yes (4 of 5 crates)** | Yes |
| Parallel rebuild isolation (`agents` vs `lyrics` vs `ui`) | None | None inside `core` | **High (3 parallel siblings)** | Highest |
| Dependency feature isolation (`image` only where needed) | Poor | Poor (`core` pulls all) | **Exact per-domain** | Exact |
| Maintenance / `Cargo.toml` boilerplate | Lowest | Low | **Low (5 manifests)** | High |
| Clear Council ownership mapping (1 RFC ≈ 1 crate) | Poor | Partial | **Exact 1:1** | Fragmented |
| Linux-testable LOC target (`>= 80%`) | Harder to audit | Easy | **Easy & enforced by crate** | Easy |

**Verdict:** Option C hits the Pareto optimum: zero extra abstraction cost over NotchNeik while cleanly isolating domain dependencies, enforcing `#![forbid(unsafe_code)]` on ~85% of the codebase, and matching the Council's architecture boundaries.

### 1.4 Concrete Proposed Specification

```mermaid
flowchart TD
    P["notchi-protocol<br/>(pure Rust, #![forbid(unsafe_code)])<br/>HookEnvelope, Media/Lyrics/Usage DTOs, NotchSilhouette,<br/>HitTestFrame, RenderScene, FrameDemand, TextMeasurer,<br/>fold_vietnamese_ascii, BROWSER_STEMS, Port traits"]
    A["notchi-agents<br/>(pure Rust, #![forbid(unsafe_code)])<br/>Antigravity hooks.json merger + transcript tailer,<br/>OpenCode V1/V2 JS plugins + installer + JSON usage parser"]
    L["notchi-lyrics<br/>(pure Rust, #![forbid(unsafe_code)])<br/>LRC/YRC parser, O(n) title normalizer, LRCLIB/NetEase/SB,<br/>disk cache + i32 0.1s offsets, 60fps PlaybackTimeline"]
    U["notchi-ui<br/>(pure Rust, #![forbid(unsafe_code)])<br/>NotchiStateMachine, EN/VI EmotionEngine, 4-bpp sprites,<br/>Grass Island, analytic Spring, 4-tab layout & RenderScene"]
    W["notchi-win<br/>(bin + lib; thin #[cfg(windows)] + --headless Linux)<br/>CLI hook / IPC HTTP server, DPAPI, SMTC, winsqlite3 loader,<br/>Win32/D2D/DComp/DWrite, tray, hotkey, focus jump"]

    A --> P
    L --> P
    U --> P
    W --> P
    W --> A
    W --> L
    W --> U
```

**Crate Layout & Projected LOC Budget (Round 3A Updated):**

| Crate | Responsibility | External Deps (runtime) | `unsafe` Policy | Est. LOC | Linux Testable |
|---|---|---|---|---:|---:|
| `notchi-protocol` | Wire DTOs (`HookEnvelope`, `AgentTask`, `EmotionCategory`, `ProviderId`, `MediaSnapshot`, `ActiveLyricFrame`, `Utf16Span`, `LyricsMetadata`, `UsageSnapshot`), `NotchSilhouette` (circular concave `ArcTo`), `HitTestFrame` / `HitOutcome` (no Win32 `HT*`!), `RenderScene`, `DrawCmd`, `FrameDemand` (incl. `WakeAt`), `TextMeasurer`, `SecretRedacted`, `BROWSER_STEMS`, `strip_invisible_format_chars`, `fold_vietnamese_ascii`, port traits (`Clock`, `HttpTransport`, `OpenCodeDbSource`, `SecretStore`) | `serde`, `serde_json`, `thiserror` | `#![forbid(unsafe_code)]` | ~900 | 100% |
| `notchi-agents` | Antigravity protojson parser, surgical `hooks.json` merger/uninstaller (`if exist` guard + clean-path staging), incremental `transcript.jsonl` reader (`.gemini/` only, no reparse points), OpenCode **V1 & V2** zero-dep JS templates + installer (byte-equality skip + SHA-256), `OpenCodeDbSource` pure-Rust `serde_json` usage parser (zero SQL `json_extract`!) — **zero FSM/emotion/mascot logic** | `notchi-protocol`, `serde`, `serde_json`, `sha2`, `tracing` | `#![forbid(unsafe_code)]` | ~1,800 | 100% |
| `notchi-lyrics` | LRC/YRC parser, `O(n)` title normalizer, LRCLIB v1/v2, NetEase (default OFF), SponsorBlock (`?category=music_offtopic`, 4-hex SHA-256 prefix), optional TimedText (default OFF, known `video_id`), atomic LRU disk cache + `i32` decisecond (`0.1s`) `user_offsets.json`, `PlaybackTimeline` (`is_buffering` freeze, `next_wakeup_s`) | `notchi-protocol`, `serde`, `serde_json`, `sha2`, `percent-encoding`, `tracing`, `ureq` + `rustls` + `ring` (feature `net`, default on) | `#![forbid(unsafe_code)]` | ~2,400 | 100% |
| `notchi-ui` | 8-state `NotchiStateMachine` (`WaitingPermission` scoped to OpenCode + stale escape; `ask_question` → `AskingQuestion`; `100 ms` debounce + `250 ms` dwell + `SleepRetirement`), EN+VI `EmotionEngine` + opt-in `EmotionProvider` trait (SSRF/HTTPS guard!), `OrbitBot`/`TermMech` 4-bpp sprites (no `rotation_deg` on `SpriteBlit`!), Grass Island + analytic `Spring`, closed-notch co-existence (`W_max` incl. ears), 4-tab layout, `RenderScene` + `HitTestFrame` emission | `notchi-protocol`, `serde` | `#![forbid(unsafe_code)]` | ~2,200 | 100% |
| `notchi-win` (shared) | `main.rs` CLI dispatcher (`hook antigravity`, `--headless`, `--uninstall`), single authenticated loopback HTTP/1.1 IPC server (`127.0.0.1:0`, `128 KiB`, `240 req/s` burst `64`), config/discovery store, `image` thumbnail decoder (`png`/`jpeg`/`webp`/`bmp`), `tracing-subscriber` init | `notchi-protocol`, `notchi-agents`, `notchi-lyrics`, `notchi-ui`, `image`, `getrandom`, `tracing-subscriber` | `#![deny(unsafe_op_in_unsafe_fn)]` | ~1,100 | 100% |
| `notchi-win` (`#[cfg(windows)]`) | Dual-Window Win32 overlay (`island`/`visual`/`helper`), `1/255` alpha hit-mask + `HTNOWHERE`, D3D11/D2D/DComp/DWrite (+ `measure_word_ranges`), SMTC, DPAPI + entropy + `zeroize`, runtime `winsqlite3.dll` loader (`OpenCodeDbSource`), tray, hotkey, autostart, fullscreen detect, focus jump (`AllowSetForegroundWindow(target_pid)`), `PlaySoundW`, `SetDefaultDllDirectories` | `windows`, `windows-core` (build: `embed-resource`) | Audited `unsafe` + `// SAFETY:` | ~1,550 | Compile-checked & Clippy-checked only |
| **Total** | | | | **~9,950** | **~84.4% (8,400 / 9,950)** |

> **Rule:** `notchi-agents`, `notchi-lyrics`, and `notchi-ui` MUST NOT depend on one another; only `notchi-win` composes them. Shared DTOs live in `notchi-protocol`. *(If Round 3B Vote selects a 2nd `notchi-hook.exe` console shim binary, it lives as a tiny pure-`std` `[[bin]]` or thin sub-package sharing only `notchi-protocol` — zero GUI/TLS/image deps.)*

**Workspace `Cargo.toml` lints & profiles:**
- `edition = "2021"`, `resolver = "2"`, `rust-version = "1.88"` (strictly satisfied by `rustc 1.100.0` and all pinned crates).
- `[workspace.lints.rust]`: `unsafe_op_in_unsafe_fn = "deny"`, `rust_2018_idioms = "warn"`.
- `[workspace.lints.clippy]`: `unwrap_used = "deny"`, `expect_used = "deny"`, `panic = "deny"`, `todo = "deny"`, `dbg_macro = "deny"` (tests opt out via `#[cfg_attr(test, allow(...))]` or module-level test allowances).
- `[profile.release]`: `opt-level = 3`, `lto = "fat"`, `codegen-units = 1`, `strip = true`, `panic = "abort"`. (Matches `NotchNeik/Cargo.toml`, noting `WndProc` panic containment caveat in §5.6!)

---

## 2. Cross-Compilation Feasibility Proof (`x86_64-pc-windows-gnu` on Ubuntu 24.04)

### 2.1 Theoretical Proof

Cross-compiling a Rust Win32/WinRT desktop GUI executable from `x86_64-unknown-linux-gnu` to `x86_64-pc-windows-gnu` succeeds deterministically if and only if **every** crate in the resolved Cargo graph satisfies all four invariants:

1. **No host-SDK-only native libraries:** Zero crates requiring Windows SDK `.lib` files, MSVC `cl.exe`, `link.exe`, or `WebView2Loader.dll`.
2. **MinGW-compatible C/asm build scripts (if any):** Any crate running `cc::Build` must compile with `x86_64-w64-mingw32-gcc` using standard GNU assembler syntax — no `nasm.exe` or CMake MSVC toolchain assumptions.
3. **Resolvable Windows import libraries:** Every `#[link]` or `raw-dylib` import resolves cleanly either via prebuilt `windows_x86_64_gnu` import libs (zero `dlltool` call) or via `binutils-mingw-w64-x86-64` (`x86_64-w64-mingw32-dlltool` + `as`).
4. **Zero unexpected runtime MinGW DLLs:** Linking must not require shipping `libgcc_s_seh-1.dll`, `libstdc++-6.dll`, `libwinpthread-1.dll`, or `libssl-*.dll` beside `notchi-win.exe`.

### 2.2 Practical Proof (Verified Live Environment & `crates.io` Metadata, 2026-12-30)

**VM Environment Check (read-only):**
- `rustc 1.100.0 (0ef1bc386 2026-11-09)`, `cargo 1.100.0 (3acc79c0c 2026-11-05)`, `rustup 1.29.3`
- `clippy 0.1.100`, `rustfmt 1.11.0-stable`
- Installed target: `x86_64-unknown-linux-gnu`; available via `rustup target add`: `x86_64-pc-windows-gnu`, `x86_64-pc-windows-gnullvm`
- Installed tools: `clang 18.1.3 (1ubuntu1)`, `node v22.23.5`
- Ubuntu 24.04 (`noble/universe`) apt candidates verified (not yet installed during Round 1):
  - `gcc-mingw-w64-x86-64`: `13.2.0-6ubuntu1+26.1`
  - `binutils-mingw-w64-x86-64`: `2.41.90.20240122-1ubuntu1+11.4`
  - `mingw-w64-tools`: `11.0.1-3build1`
  - `lld`: `1:18.0-59~exp2`
  - `wine`: `9.0~repack-4build3`

**Critical Upstream & `crates.io` Audit Findings:**

1. **`ureq 3.6.1` default TLS trap (verified via `crates.io/api/v1/crates/ureq/3.6.1`):**
   - `default = ["rustls", "gzip"]`
   - `rustls = ["rustls-no-provider", "_aws-lc-rs", "rustls-webpki-roots"]`
   - **`_ring = null`** — there is no built-in `ring` convenience feature!
   - Default `ureq = "3"` silently pulls `aws-lc-rs 1.20.0` → **`aws-lc-sys 0.48.0`**, which fails cross-compilation on `x86_64-pc-windows-gnu` with missing NASM / CMake MinGW errors (`aws/aws-lc-rs#512`, `aws/aws-lc-rs#753`).
   - Verified fix in `algesten/ureq/src/tls/rustls.rs:145-157`: disable default features, enable `["rustls-no-provider", "rustls-webpki-roots", "gzip"]`, add `rustls = { version = "=0.23.49", default-features = false, features = ["ring", "std", "tls12", "logging"] }` + `ring = "=0.17.14"`, and call `rustls::crypto::ring::default_provider().install_default()` at startup.

2. **`windows` crate `windows-targets` vs `windows-link` (`raw-dylib`) split (verified via `crates.io`):**
   - `windows 0.58.0` (MSRV `1.70`, `created=2024-07-03`) → `windows-core: ^0.58.0`, **`windows-targets: ^0.52.6`** → pulls **`windows_x86_64_gnu`** prebuilt import libs (zero `dlltool` invocation, matches `NotchNeik`).
   - `windows 0.62.2` (MSRV `1.82`, `created=2025-10-06`) → uses **`windows-link 0.2.1`** (`raw-dylib` `+verbatim`), which still invokes `x86_64-w64-mingw32-dlltool` + `as` on GNU targets (`rust-lang/rust#103939` / `#140704`), **but** `anomalyco/rune#1128` (2026-11-17) confirmed Ubuntu 24.04 (`gcc-mingw-w64-x86-64 13.2` + `binutils-mingw-w64-x86-64 2.41.90.20240122` + `mingw-w64 11.0.1`) emits valid PE32+ import descriptors — AND `0.62.2` exports `Win32_UI_Controls::WM_MOUSELEAVE` cleanly (missing in `0.58.0`'s `WindowsAndMessaging`).
   - **Round 3A Resolution (Milestone 0 Empirical Gate):** Run an immediate Ubuntu 24.04 cross-compile spike comparing **`windows = "=0.62.2"`** (primary candidate, covering `Media_Control`, `Storage_Streams`, `DirectComposition`, `CryptProtectData`, `Win32_Security_Authorization`, `Win32_Storage_FileSystem`, `Win32_UI_Controls::WM_MOUSELEAVE`, `LocalFree`) against **`=0.58.0`** (documented fallback if `dlltool` produces any empty descriptor or fails Gate 4 `objdump -p`).

3. **`NotchNeik` CI & `webview2-com` gap:**
   - `NotchNeik/.github/workflows/ci.yml` builds **only on `windows-latest` (MSVC)** and uses `webview2-com = "=0.34.0"`, which requires dynamically loading and side-by-side shipping `WebView2Loader.dll` next to the `.exe` on GNU targets (corroborated by `AtotheY/moosik/docs/BUILDING.md`). Banning `webview2-com` keeps `notchi-win.exe` free of side-by-side WebView2 DLLs.

4. **`embed-resource 3.0.12` cross-compile check (verified via `crates.io`):**
   - Runtime build deps: `cc ^1.2`, `rustc_version ^0.4`, `toml ^1`, and `memchr ^2.7` on non-Windows/non-MSVC targets. Both `vswhom` and `winreg` are strictly gated to `cfg(all(target_os = "windows", target_env = "msvc"))`.
   - On Linux targeting `x86_64-pc-windows-gnu`, `embed-resource` invokes `x86_64-w64-mingw32-windres` (provided by `binutils-mingw-w64-x86-64`). Gate `embed_resource::compile_for(&out_rc, ["notchi-win"], embed_resource::NONE)` on `CARGO_CFG_TARGET_OS == "windows"` (matching `NotchNeik/app/build.rs:8,26`).

5. **OpenCode SQLite check (`anomalyco/opencode/packages/cli-rs/parity/deviations/P08-zed-system-sqlite.md`):**
   - Even OpenCode's own Rust CLI rejected `rusqlite` `bundled` because it adds **6 crates, ~0.8 MB binary bloat, and the largest third-party C build**, instead dynamically loading **`winsqlite3.dll`** on Windows (shipped in `System32` on Windows 10/11). To eliminate Windows 10 SQLite JSON1 version skew, query **raw `data` TEXT columns** and parse JSON in pure Rust `serde_json` (`notchi-agents`, 0% SQL `json_extract` dependency!), falling back to `usage_hint` IPC deltas if `winsqlite3.dll` fails to load.

6. **C-toolchain deps & CVEs:**
   - `ring 0.17.14` (latest, MSRV `1.66.0`) build-depends only on `cc ^1.2.8` (compiles cleanly with `x86_64-w64-mingw32-gcc`, no NASM/CMake) and normal-depends on `cfg-if`, `getrandom ^0.2.10`, `untrusted ^0.9` (no `windows-sys` on x86_64!).
   - `rustls 0.23.49` requires `rustls-webpki ^0.103.14`, strictly newer than the fixes for `CVE-2026-93599` (fixed in `0.103.13`), `CVE-2026-93600`/`CVE-2026-93601` (fixed in `0.103.12`), and the CRL authority-matching bug (fixed in `0.103.10`). Latest is `0.103.17` (`2026-11-12`).
   - `openssl-sys` had 6 CVEs in 2026 alone (`CVE-2026-41678`, `41681`, `41898`, `42327`, `44662`, `45784`) plus severe Linux→Windows cross-compile pain — **banned**.

### 2.3 Competing Alternatives Evaluated

| Criterion | A: `x86_64-pc-windows-gnu` on Ubuntu 24.04 (**Proposed**) | B: `x86_64-pc-windows-gnullvm` (llvm-mingw) | C: `cargo-xwin` (`x86_64-pc-windows-msvc` on Linux) | D: GitHub Actions `windows-latest` MSVC only |
|---|---|---|---|---|
| Local build in this Linux VM | **Yes (`apt` packages in noble)** | Requires external llvm-mingw tarball | Downloads proprietary MS CRT/SDK | **No (CI round-trip only)** |
| Toolchain license / redistribution | Fully open-source | Fully open-source | MS SDK EULA acceptance required | Hosted runner |
| `ring 0.17.14` + `windows 0.62.2` / `0.58.0` support | **Proven stable (M0 spike locks winner)** | Good (needs clang asm) | Best | Best |
| Fast edit-compile-inspect loop in sandbox | **Yes** | Extra setup | Extra setup + EULA | Slow (minutes per push) |
| SEH / stack unwinding / PDB debugging | DWARF/SEH minor diffs (`panic = "abort"` mitigates) | Better unwind | Native MSVC | Native MSVC |
| Single-file `.exe` (no CRT DLLs) | **Yes (with import-table QA gate)** | Needs libc++/unwind check | Yes with static CRT | Yes with static CRT |

**Verdict:** Primary target **`x86_64-pc-windows-gnu`** on Ubuntu 24.04 (installing `gcc-mingw-w64-x86-64`, `binutils-mingw-w64-x86-64`, `mingw-w64-tools` during implementation), with an optional secondary GitHub Actions `windows-latest` MSVC matrix job later for native PDBs, Authenticode signing, and `/DEPENDENTLOADFLAG:0x800`.

### 2.4 Concrete Proposed Specification — Dependency Audit & Version Pin Table

All versions verified live against `crates.io/api/v1/crates` on **2026-12-30** (`rustc 1.100.0`):

| Crate | Pinned Version | Status | MSRV | License | Cross-Compile Notes (`x86_64-pc-windows-gnu`) |
|---|---|---|---|---|---|
| `windows` | `=0.62.2` *(M0 spike; fallback `=0.58.0`)* | **ALLOW** (`notchi-win`, `cfg(windows)`) | `1.82` (`1.70` fb) | `MIT OR Apache-2.0` | Primary `=0.62.2` (`windows-link 0.2.1` `raw-dylib` + `Win32_UI_Controls::WM_MOUSELEAVE`); add `Win32_Security_Authorization` + `Win32_Storage_FileSystem`. Fall back to `=0.58.0` if M0 `objdump -p` finds empty descriptors. |
| `windows-core` | `=0.62.2` *(or `=0.58.0` matching `windows`)* | **ALLOW** (`notchi-win`, `cfg(windows)`) | `1.82` (`1.70` fb) | `MIT OR Apache-2.0` | Must match `windows` minor version strictly. |
| `ureq` | `=3.6.1` | **ALLOW** (`notchi-lyrics`, `default-features = false`) | `1.85` | `MIT OR Apache-2.0` | **MUST** set `features = ["rustls-no-provider", "rustls-webpki-roots", "gzip"]`. Default pulls `aws-lc-sys`! |
| `rustls` | `=0.23.49` | **ALLOW** (`notchi-lyrics`, `default-features = false`) | `1.85` | `Apache-2.0 OR ISC OR MIT` | **MUST** set `features = ["ring", "std", "tls12", "logging"]`. Resolves `rustls-webpki >= 0.103.14` (CVE-patched). |
| `ring` | `=0.17.14` | **ALLOW** (`notchi-lyrics`) | `1.66.0` | `Apache-2.0 AND ISC` | `cc ^1.2.8` compiles C/asm via `x86_64-w64-mingw32-gcc`. No NASM/CMake. See thread-model rule below. |
| `webpki-roots` | `=1.0.12` | TRANSITIVE (via `ureq`) | `1.71` | `CDLA-Permissive-2.0` | Embedded Mozilla CA bundle (no runtime cert-store failure in Wine/minimal Windows; see §4). |
| `embed-resource` | `=3.0.12` | **ALLOW** (build-dep, `notchi-win`) | `1.76` | `MIT` | Uses `x86_64-w64-mingw32-windres` on Linux. Gate call on `CARGO_CFG_TARGET_OS == "windows"`. |
| `serde` | `=1.0.230` | **ALLOW** (`derive`) | `1.71` | `MIT OR Apache-2.0` | Pure Rust. |
| `serde_json` | `=1.0.157` | **ALLOW** | `1.71` | `MIT OR Apache-2.0` | Pure Rust. Default recursion limit 128 guards nesting DoS. |
| `sha2` | `=0.11.3` | **ALLOW** (`notchi-lyrics`, `notchi-agents`) | `1.88` | `MIT OR Apache-2.0` | **Unified workspace-wide** (no `0.10` duplicate; verified by `cargo tree -d`). |
| `image` | `=0.25.10` | **ALLOW** (`default-features = false, features = ["png", "jpeg", "webp", "bmp"]`) | `1.88.0` | `MIT OR Apache-2.0` | Pure Rust decoders incl. Chrome/Edge YouTube SMTC `webp` & legacy `bmp`! Enforce `4 MiB` raw / `2048×2048` / `16 MiB` `Limits` (§3.5). |
| `percent-encoding` | `=2.3.2` | **ALLOW** (`notchi-lyrics`) | `1.51` | `MIT OR Apache-2.0` | Pure Rust URL encoding (or NotchNeik's ~40 LOC `urlenc.rs`). |
| `thiserror` | `=2.0.27` | **ALLOW** | `1.77` | `MIT OR Apache-2.0` | Pure Rust derive macro. |
| `getrandom` | `=0.2.15` (transitive via `ring`) / `=0.4.4` (direct if needed) | **ALLOW** (prefer `=0.2` or Win32 `BCryptGenRandom` to avoid extra dep) | `1.85` (`0.4.4`) | `MIT OR Apache-2.0` | CSPRNG for 256-bit IPC token + `Retry-After` jitter (do **not** pull `rand` crate for jitter!). |
| `tracing` | `=0.1.45` | **ALLOW** | `1.71.0` | `MIT` | Pure Rust structured diagnostics. |
| `tracing-subscriber` | `=0.3.24` | **ALLOW** (`default-features = false, features = ["fmt", "env-filter"]`) | `1.71.0` | `MIT` | Minimal local file/stderr sink in `notchi-win`. |
| `tiny_http` | `=0.12.2` | OPTIONAL (prefer custom `TcpListener` ~150 LOC) | `1.60` | `MIT OR Apache-2.0` | Custom `std::net::TcpListener` gives stricter header/body/timeout/rate-limit enforcement with zero extra deps. |
| `ab_glyph` | `=0.2.33` | OPTIONAL (`notchi-ui` headless metrics only) | n/a | `Apache-2.0` | Pure Rust; not needed if DirectWrite handles Windows text shaping and `--headless` uses fixed metrics. |
| `rusqlite` (`bundled`) | `0.44.0` | **BAN in prod** *(dev-dep only on Linux tests if desired)* | `1.89.0` | `MIT` | Adds 6 crates, ~0.8 MB binary bloat & C SQLite build. Use runtime `winsqlite3.dll` loader (`LOAD_LIBRARY_SEARCH_SYSTEM32`) reading raw `data` TEXT → `serde_json` + live `usage_hint` deltas (`P08`). |
| `tokio` | `1.55.1` | **BAN** | `1.85` | `MIT` | Unnecessary async runtime for `<10 req/s` steady IPC + occasional lyrics fetches. Use `std::thread` + bounded `mpsc::sync_channel` / `Mutex`+`Condvar` semaphore. |
| `aws-lc-rs` / `aws-lc-sys` | `1.20.0` / `0.48.0` | **HARD BAN** | `1.71.0` | `ISC AND ...` | Fails `x86_64-pc-windows-gnu` cross-compile without NASM/CMake hacks. Enforced in `deny.toml`. |
| `openssl-sys` | any | **HARD BAN** | — | — | Cross-compile failure + 6 CVEs in 2026 (`CVE-2026-41678..45784`). Enforced in `deny.toml`. |
| `webview2-com` | any | **HARD BAN** | — | — | Requires shipping `WebView2Loader.dll` beside `.exe`; breaks single-binary portability. Enforced in `deny.toml`. |

**Required `.cargo/config.toml`:**
```toml
[target.x86_64-pc-windows-gnu]
linker = "x86_64-w64-mingw32-gcc"
ar = "x86_64-w64-mingw32-ar"
rustflags = [
  "-C", "target-feature=+crt-static",
  "-C", "link-arg=-Wl,--dynamicbase",
  "-C", "link-arg=-Wl,--nxcompat",
  "-C", "link-arg=-Wl,--high-entropy-va",
  "-C", "link-arg=-static-libgcc",
]

[env]
CC_x86_64_pc_windows_gnu = "x86_64-w64-mingw32-gcc"
AR_x86_64_pc_windows_gnu = "x86_64-w64-mingw32-ar"
WINDRES = "x86_64-w64-mingw32-windres"
```
**MinGW Thread-Model Resolution (`-win32` vs `-posix`, reconciling RFC-03 vs RFC-05):** Test `x86_64-w64-mingw32-gcc-win32` first with `ring = "=0.17.14"` in Milestone 0. If `ring` fails on pthread symbols under `-win32`, switch explicitly to `gcc-mingw-w64-x86-64-posix` **and append** `"-C", "link-arg=-Wl,-Bstatic", "-C", "link-arg=-lwinpthread", "-C", "link-arg=-Wl,-Bdynamic"` so **zero `libwinpthread-1.dll`** leaks into the PE32+ import table (enforced by Gate 4 `objdump -p`!). Always pass `--locked` on every release/CI build.

---

## 3. Security Threat Model & Mitigations

```mermaid
flowchart LR
    B["Malicious Browser Tab<br/>(CSRF / DNS Rebinding)"] -.->|"Blocked: Token + Host/Origin"| IPC
    LP["Unprivileged Local User / Proc"] -.->|"Blocked: DACL / 0600 + Token"| IPC
    AG["Antigravity Hook<br/>(cmd /c if-exist + protojson stdin)"] -->|"No shell args; JSON stdin"| SHIM["hook antigravity<br/>(single exe OR notchi-hook.exe*)"]
    SHIM -->|"Bearer Token + 127.0.0.1"| IPC["Loopback IPC Server<br/>(128 KiB cap, 240 req/s burst 64)"]
    OC["OpenCode V1/V2 JS Plugin<br/>(zero npm deps, SHA-256)"] -->|"Bearer Token + 200ms timeout"| IPC
    IPC --> CORE["notchi-agents / notchi-lyrics / notchi-ui<br/>(panic-free parsing, caps)"]
    CORE -->|"DPAPI + Entropy + Zeroize"| SECR["Windows DPAPI<br/>(optional LLM API keys)"]
    CORE -->|"TLS 1.2+, Allowlist,<br/>4-hex SHA-256 only"| EXT["LRCLIB / SponsorBlock /<br/>(Opt-in) NetEase & TT"]
```
*\*Single GUI binary vs dedicated console `notchi-hook.exe` resolved by Round 3B roll-call vote (see §6).*

### 3.1 Threat 1 — Localhost IPC CSRF, DNS Rebinding & Same-Machine Spoofing

- **Theoretical Proof:** Binding a TCP listener on `127.0.0.1:<port>` does **not** authenticate callers. Any webpage in the user's browser can issue cross-origin `POST` requests (classic CSRF) or resolve `attacker.com` → `127.0.0.1` (DNS rebinding) to read or forge agent events. On multi-user hosts, another local account can connect to `127.0.0.1:<port>` unless gated by an unguessable secret stored under user-only filesystem ACLs.
- **Practical Proof:** `sk-ruban/notchi` specifically patched local socket permissions in commit `7c2406a8` (`fix: restrict socket permissions, guard stale poll callbacks, and clean up on quit`, 2026-04-06). Browser Fetch specs forbid setting `Authorization` cross-origin without CORS preflight — so requiring a custom header AND rejecting `Origin` closes browser CSRF/rebinding completely.
- **Competing Alternatives:**

| Option | Browser CSRF Resistance | Multi-User Isolation | Bun JS `fetch()` Ergonomics | Linux Headless Testability |
|---|---|---|---|---|
| A: Unauthenticated `127.0.0.1:fixed` | None | None | Trivial | Trivial |
| B: Windows Named Pipe only (`\\.\pipe\notchi-win`) | Immune | Strong (DACL) | Poor (Bun HTTP doesn't speak raw Named Pipe protocol cleanly) | Requires `AF_UNIX` abstraction |
| C: Authenticated Loopback HTTP (`127.0.0.1:0` + 256-bit token + `Host`/`Origin` reject + user-DACL discovery file) (**Proposed — Council Converged**) | **Immune** | **Strong (DACL + 256-bit token)** | **Native `fetch()`** | **Identical on Linux & Windows** |
| D: Dual (Named Pipe + Loopback HTTP) | Immune | Strong | Native | 2× parser/security surface |

- **Concrete Specification (Round 3A Unified):**
  1. Bind strictly to `127.0.0.1:0` (ephemeral OS-assigned port; never `0.0.0.0` or `[::]`). Bind **only** when Antigravity or OpenCode integration is enabled (zero TCP listener if both are disabled).
  2. Generate a **256-bit CSPRNG bearer token** (`BCryptGenRandom` on Windows / `getrandom` on Linux) encoded as 64 lowercase hex chars on every daemon launch; compare with **constant-time byte equality** (`subtle::ConstantTimeEq` or manual XOR accumulator).
  3. Write discovery file atomically (`%LOCALAPPDATA%\NotchiWin\ipc.json` / `$XDG_RUNTIME_DIR/notchi-win/ipc.json`): `{ "v": 1, "pid": u32, "started_ms": u64, "port": u16, "token": "<64-hex>" }`. Permissions: **`0600`** inside `0700` dir on Unix; **owner + SYSTEM NTFS DACL** (`D:P(A;;FA;;;<current-user-SID>)(A;;FA;;;SY)` via `ConvertStringSecurityDescriptorToSecurityDescriptorW` + `CreateFileW`, disabling inheritance) on Windows. Delete on clean shutdown.
  4. Reject requests unless: method == `POST`, path == `/v1/event`, **`Host` strictly equals `127.0.0.1:<port>`** (reject `localhost`!), **no `Origin` header** (zero `chrome-extension://` exception on `/v1/event` — future MV3 Companion Extension uses **Chrome/Edge Native Messaging** post-v1!), **no `Referer` header**, **no `Sec-Fetch-Site` header**, `Content-Type: application/json`, `Content-Length <= 131_072` (**`128 KiB`**), no `Transfer-Encoding: chunked`.
  5. **CORS:** Never emit `Access-Control-Allow-Origin`. Return `403`/`405` on `OPTIONS`.
  6. **DoS caps:** Socket read timeout `2 s`, max header block `8 KiB`, max 8 concurrent connection threads, global token bucket (**`240 req/s` sustained, `burst = 64`** — accommodates 20-worker `swarm` bursts without dropping valid events).
  7. **`transcriptPath` validation:** Accept `.jsonl` transcript paths **only** if canonicalized strictly inside `%USERPROFILE%\.gemini\{antigravity,antigravity-cli,antigravity-ide,jetski}\` (no `workspacePaths` wildcard!), rejecting any `FILE_ATTRIBUTE_REPARSE_POINT` (symlinks/junctions), opening with `FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE` and closing immediately after each read.

### 3.2 Threat 2 — Antigravity Hook Command Injection (`cmd /c`)

- **Theoretical Proof:** Per `/opt/antigravity/builtin/skills/agy-customizations/docs/hooks.md:129-130`, Antigravity executes hook commands via **`sh -c` on Unix and `cmd /c` on Windows**. Passing dynamic data (e.g., `lastUserInput`, `cwd`, tool args) on the command line or improperly quoting an install path containing spaces or metacharacters (`% & | ^ ! ( ) < > " ;`) enables command injection or parser breakage.
- **Practical Proof:** `CVE-2024-24576` demonstrated how Windows `cmd.exe` argument escaping diverges from Win32 `CreateProcessW` rules. `stablyai/orca#48254` (Nov 2026) proved that a bare deleted path hangs Antigravity on `"Working"` unless guarded by an inline `if exist` check. Crucially, **`%%` escaping ONLY works in `.bat`/`.cmd` files — NOT inside `cmd /c` one-liners** (where `%%` remains literal `%%`!). Also `GetShortPathNameW` 8.3 fallback fails on Win10/11 volumes with `NtfsDisable8dot3NameCreation = 2`.
- **Competing Alternatives:**
  - A: PowerShell `.ps1` wrapper — high cold-start (~150–300 ms) + ExecutionPolicy blockers.
  - B: `.bat`/`.cmd` shim — **directly vulnerable to `CVE-2024-24576` `cmd.exe` expansion**; rejected.
  - C: `if exist`-guarded absolute exe path with strict metacharacter guard + clean-path staging (**Proposed**) — zero batch interpreter layer, zero user data in argv, orphan-safe (`orca#48254`).
- **Concrete Specification:**
  1. Never interpolate prompts, transcripts, workspace paths, or any runtime field into `hooks.json` `command`.
  2. Forbidden-char set: **`{ %, &, |, <, >, (, ), ^, !, ", ;, \r, \n, \0 }`** (do **NOT** use `%%` escaping or rely on `GetShortPathNameW`!). If `exe_path` contains any forbidden char (e.g. `Program Files (x86)`), try staging to `%LOCALAPPDATA%\NotchiWin\bin\<exe>` **and re-validate the staged path** against the same set (recording its SHA-256 + source path in `installed_hooks.json`); if still unsafe (e.g. username contains `&`), abort auto-install cleanly with a UI prompt to relocate.
  3. Wrap with `if exist` inline guard (starting with `if` also avoids `cmd.exe /c` outer-quote stripping when >2 quotes appear!):
     - Non-`Stop`: `if exist "<safe_exe>" ("<safe_exe>" <args>) else (echo {})`
     - `Stop`: `if exist "<safe_exe>" ("<safe_exe>" <args> --stop) else (echo {"decision":"stop"})`
  4. Hook reads **at most `128 KiB` from `stdin`**, ignores unrecognized JSON fields, truncates `prompt` to **`head 1500 chars + "\n…\n" + tail 500 chars`** (char-boundary safe, preserves Vietnamese tail sentiment!), dispatches via loopback IPC (`50 ms` connect / `100 ms` write), **prints `{}` on non-`Stop` events (`PreToolUse` NEVER emits `"decision": "allow"`!) and `{"decision":"stop"}` on `Stop`** (`hooks.md:467`), and **always exits `0`** (fail-open). Verify live via `cmd /c` dry-run self-test on install.
  5. When `notchi-win.exe` spawns any external executable, pass `CREATE_NO_WINDOW (0x0800_0000)` and raw argv arrays — never `cmd /c`. For Jump-to-Focus, pass **`AllowSetForegroundWindow(target_pid)`** (never `ASFW_ANY`!).

### 3.3 Threat 3 — Secrets Storage (Optional LLM API Keys)

- **Theoretical Proof:** Storing optional LLM sentiment/summary API keys in plaintext JSON, environment variables inherited by child processes, or logs exposes credentials to backups, repo commits, crash dumps, and read-only config leaks. Windows DPAPI (`CryptProtectData`) encrypts blobs with a key derived from the current user's logon credentials (protects against offline disk theft and other local Windows accounts, though **not** against malware executing as the same user — documented honestly in threat model).
- **Practical Proof:** Verified in `NotchNeik` (`app/src/musichub_window/yt_auth.rs:17,73-105` and `sp_auth.rs:22,150-182`): `CryptProtectData`/`CryptUnprotectData` with `CRYPTPROTECT_UI_FORBIDDEN` and `LocalFree` works cleanly on Windows 10/11 (`Win32_Security_Cryptography`). Notably, `NotchNeik` passes `None` for optional entropy — adding app-specific entropy hardens against trivial cross-app DPAPI blob swapping.
- **Competing Alternatives:**
  - A: Plaintext `%APPDATA%\NotchiWin\config.json` — rejected (backup/git leak risk).
  - B: Windows Credential Manager (`CredWriteW`) — good, but 2,560-byte blob cap & extra enumeration API; viable alternative.
  - C: DPAPI encrypted blob in `%LOCALAPPDATA%\NotchiWin\secrets.dpapi` + app entropy + `zeroize` (**Proposed**) — arbitrary size, zero UI prompts (`CRYPTPROTECT_UI_FORBIDDEN`), offline-safe.
- **Concrete Specification:**
  1. Wrap all keys in a `SecretString` newtype whose `Debug` and `Display` always output `"[REDACTED]"`, implementing `Drop` with `zeroize` (already transitive via `rustls`).
  2. Persist encrypted blobs via `CryptProtectData(..., pOptionalEntropy = Some(b"notchi-win/dpapi/v1"), dwFlags = CRYPTPROTECT_UI_FORBIDDEN)` into a user-DACL file; free `output.pbData` immediately via an RAII `LocalFree` guard.
  3. Zero plaintext API keys in `config.json`, `tracing` logs, CLI arguments, panic messages, and `.gitignore` patterns (`*.dpapi`, `secrets.*`, `ipc.json`). Never echo `Authorization` headers in HTTP debug logs.
  4. On Linux `--headless`, implement `SecretStore` using an in-memory ephemeral mock (never writing plaintext secrets to disk).

### 3.4 Threat 4 — External Media / Lyrics API & Custom `EmotionProvider` Privacy & SSRF

- **Theoretical Proof:** Sending raw YouTube video IDs leaks exact listening history to third parties; enabling secondary regional lyric providers silently violates user expectation; fetching arbitrary URLs extracted from SMTC/metadata/JSON or user-entered custom `OpenAI / Compatible` LLM endpoints creates Server-Side Request Forgery (SSRF) against LAN/cloud-metadata services (`169.254.169.254`, `192.168.*`, `127.0.0.1`).
- **Practical Proof:** `NotchNeik` implements SHA-256 4-hex prefix k-anonymity in `core/src/media/sponsorblock.rs` (`?category=music_offtopic`, `16^4 = 65,536` buckets) and notes NetEase opt-in in its `README.md`.
- **Competing Alternatives:**
  - A: Unrestricted `ureq::get(url)` with default redirects — SSRF + TLS-downgrade risk; rejected.
  - B: System `WinHTTP`/`Windows.Web.Http` + `curl` fallback (NotchNeik style) — adds subprocess risk (`curl`) and drops `Retry-After` headers.
  - C: `ureq 3.6.1` (`rustls` + `ring` + `webpki-roots`) with strict endpoint allowlist & redirect verifier (**Proposed**) — pure single-process TLS 1.2+/1.3, deterministic root store, zero subprocesses.
- **Concrete Specification:**
  1. **SponsorBlock privacy:** Hash the 11-char YouTube video ID with `sha2` (SHA-256) and transmit **only the first 4 lowercase hex characters** using the RFC-3986-clean query **`/api/skipSegments/<4-hex>?category=music_offtopic`** (verified in `NotchNeik/core/src/media/sponsorblock.rs:143`; never unencoded `categories=["..."]`!), filtering full video IDs locally. No skip-stat POSTs.
  2. **NetEase & TimedText:** `lyrics.enable_netease = false` and `lyrics.experimental_yt_captions = false` by default; zero DNS/TLS traffic touches `music.163.com` or `www.youtube.com` unless explicitly opted in.
  3. **TLS & Zero SSRF (`EndpointAllowlist`):** Strictly TLS 1.2+/1.3 with certificate verification always enabled (zero `danger_accept_invalid_certs`). Allowlist:
     - `https://lrclib.net` (`/api/get`, `/api/get/*`, `/api/search`, `/api/v2/search`)
     - `https://sponsor.ajay.app` (`/api/skipSegments/*`)
     - `https://music.163.com` (`/api/search/get`, `/api/song/lyric` — only when `enable_netease == true`)
     - `https://www.youtube.com` (`/api/timedtext` — only when `experimental_yt_captions == true`; zero redirects off `www.youtube.com` to block login/consent pivots!)
     Reject `http://`, IP literals, userinfo (`user:pass@`), non-443 ports, and cross-host redirects (max 3 hops, re-checked against allowlist).
  4. **No remote thumbnail fetching:** **Drop `i.ytimg.com` / `lh3.googleusercontent.com` fetching completely** for MVP — decode Windows SMTC inline thumbnail bytes only!
  5. **No cookies / unified bounds:** Disable cookie jar; send fixed `User-Agent: NotchiWin/<ver> (Windows)`. Timeouts: `3 s` SponsorBlock, `4 s` NetEase, **`8 s` LRCLIB**, `3 s` TimedText. Body caps: `512 KiB` LRC, **`1 MiB` API JSON**, **`4 MiB` inline SMTC thumbnail**.
  6. **Custom `EmotionProvider` (`OpenAI / Compatible`):** Off by default behind explicit consent notice ("sends truncated prompt text to selected provider"). Require `https://` (`http://127.0.0.1` allowed *only* via explicit local-LLM toggle), reject `169.254.0.0/16` link-local/metadata literals, strip/refuse `Authorization` headers across redirects, and never log prompts or keys.

### 3.5 Threat 5 — Untrusted JSON, LRC & Thumbnail Input Fuzz Safety

- **Theoretical Proof:** External APIs, corrupted cache files, malicious song titles, or adversarial local hook payloads can trigger OOM allocation bombs (e.g., 10 KB PNG declaring `65535×65535` RGBA ≈ 16 GiB RAM), quadratic regex backtracking, stack overflows from deeply nested JSON, or panics (`unwrap()`, slice-indexing past UTF-8 char boundaries) that crash the tray app (fatal under `panic = "abort"`!).
- **Practical Proof:** `serde_json` enforces a default nesting limit of 128; `image 0.25.10` exposes `image::Limits` (`max_image_width`, `max_image_height`, `max_alloc`); `NotchNeik/app/src/services/media.rs:147-157` confirms Chrome/Edge SMTC thumbnails arrive as PNG, JPEG, **WebP**, or **BMP**!
- **Competing Alternatives:**
  - A: Unbounded `serde_json::from_reader` + `image::load_from_memory` — vulnerable to OOM bombs; rejected.
  - B: Separate sandboxed decoder subprocess — heavy latency/complexity for a tray app.
  - C: Bounded readers + `image::Limits` + `#![deny(clippy::unwrap_used, expect_used, panic)]` + char-boundary-safe slicing + fuzz/proptest (**Proposed**).
- **Concrete Specification:**
  1. Hard byte caps enforced *during streaming read* (`Read::take(cap + 1)`): IPC **`128 KiB`**, transcript line `1 MiB`, LRC/YRC text `512 KiB`, API JSON **`1 MiB`**, inline SMTC thumbnail bytes **`4 MiB`**.
  2. `image::ImageReader` configured with `Limits`: `max_image_width = 2048`, `max_image_height = 2048`, `max_alloc = 16 * 1024 * 1024` (16 MiB); call `into_dimensions()` before decode; decode **`PNG`, `JPEG`, `WebP`, and `BMP`** (pure-Rust decoders), then downsample to `<= 320 px` long edge (`<= 180 px` short edge for 16:9 MV header).
  3. LRC/YRC bounds: max `2,000` lines, max `512` bytes/line, finite timestamp clamp `[0.0, 86_400.0]`, zero backtracking regexes (hand-written linear-time $O(n)$ parsers).
  4. All string truncation uses `.char_indices()` or grapheme iteration — never raw byte slices.
  5. Workspace Clippy denies `unwrap_used`, `expect_used`, and `panic` in all non-test code.

### 3.6 Threat 6 — OpenCode V1 & V2 Plugin Supply-Chain & Integrity

- **Theoretical Proof:** Installing third-party npm packages into `%USERPROFILE%\.config\opencode\plugins\` exposes the developer's coding session to transitive npm supply-chain attacks, slows Bun cold startup, and risks breaking OpenCode on network outages. Moreover, per `anomalyco/opencode` (`module.ts:105-118`, `#41234`), OpenCode V1 (expects named factory function exports; crashes on non-function `default`) and V2 (expects `export default { id, setup }`) are **mutually exclusive**!
- **Practical Proof:** Node.js `v22.23.5` is preinstalled for syntax + ESM `import()` contract validation. Standalone `.js` modules run directly under Bun with zero `node_modules`.
- **Competing Alternatives:**
  - A: Published npm package (`@notchi/opencode-plugin`) — registry/lockfile supply-chain surface + requires internet install.
  - B: Single hybrid dual-export `.js` — **broken on V1 (`#41234`)**; rejected.
  - C: **Two separate embedded vanilla ESM JS modules** (`notchi-win.v1.js`, `notchi-win.v2.js`) via `include_str!` (**Proposed**) — zero external imports, deterministic SHA-256 hash, byte-equality skip prevents hot-reload disruption.
- **Concrete Specification:**
  1. Zero `import` / `require` of external npm packages; use only built-in `node:fs`, `node:path`, `node:os`, and global `fetch()`.
  2. Zero `eval()`, `new Function()`, dynamic `import()`, or remote script fetches.
  3. Record `{ api_version, sha256 }` of the installed `notchi-win.js` inside `%LOCALAPPDATA%\NotchiWin\installed_plugins.json`; skip write when bytes match (prevents OpenCode hot-reload from cancelling active forms); refuse to overwrite/delete a user-modified file unless confirmed.
  4. Every IPC dispatch uses `AbortSignal.timeout(200)` inside a bounded ring buffer (`MAX_QUEUE = 128`) and `try { ... } catch {}` (fire-and-forget; zero exceptions or blocking ever propagate into OpenCode).

### 3.7 Threat 7 (Cross-Cutting Catch) — Windows DLL Search-Order Hijacking

- **Practical Proof:** `NotchNeik/app/build.rs:30-32` mitigates DLL hijacking for non-KnownDLLs (`d2d1.dll`, `dwrite.dll`, `dwmapi.dll`, `winmm.dll`) via MSVC's linker flag **`/DEPENDENTLOADFLAG:0x800`** — **which only runs when `CARGO_CFG_TARGET_ENV == "msvc"`!** MinGW (`gnu`) ignores it completely.
- **Concrete Specification:** Call `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` as the **first statement** in Windows `main()`, and load `dcomp.dll` and optional `winsqlite3.dll` exclusively via `LoadLibraryExW(..., None, LOAD_LIBRARY_SEARCH_SYSTEM32)`.

---

## 4. License Compatibility Analysis

### 4.1 Theoretical Proof (One-Way License Lattice)

Under GNU GPLv3 (§5, §6, §7) and FSF compatibility guidance:

- **Permissive → `GPL-3.0-only` is valid:** `MIT`, `ISC`, `BSD-2-Clause`, `BSD-3-Clause`, `Zlib`, `Unicode-3.0`, and `CC0-1.0` impose only notice retention, which GPLv3 §7(b) explicitly permits.
- **`Apache-2.0` → `GPL-3.0-only` is valid:** Unlike GPLv2, GPLv3 resolved Apache-2.0's patent-termination and indemnification clauses; combined binaries distribute under `GPL-3.0-only` while preserving Apache-2.0 `NOTICE`/license texts.
- **`CDLA-Permissive-2.0` → `GPL-3.0-only` is valid for data:** Mozilla's root certificates in `webpki-roots` are permissive data licensed under `CDLA-Permissive-2.0` (standard across GPL-3.0 Rust apps such as `SimRig`, `scacelith-chess-server`, and `material-painter`).
- **Dual-licensed `OR` expressions (`MIT OR Apache-2.0`):** Choose `MIT` (or `Apache-2.0`) and record the choice; **`AND` expressions (`Apache-2.0 AND ISC` on `ring`)** require satisfying **both** sets of notices.
- **`SIL OFL 1.1` font bundling:** OFL 1.1 permits bundling unmodified font software with GPL-3.0 software (as separate font files or embedded resources under OFL 1.1, Condition 2: copyright notice + full `OFL.txt` included; Condition 1: never sold standalone; Condition 3: no Reserved Font Name used on modified/subsetted versions).
- **Reverse direction fails:** Any work incorporating or derived from `GPL-3.0-only` material (`sk-ruban/notchi`) **cannot** be distributed under `MIT` or `Apache-2.0`.

### 4.2 Practical Proof (Verified Upstream Provenance Audit, 2026-12-30)

| Upstream Repo | Verified License | Key Evidence (`gh api`) | Impact on `notchi-win` |
|---|---|---|---|
| `sk-ruban/notchi` | **`GPL-3.0-only`** | `LICENSE` is GNU GPL v3 (29 June 2007); commit `4069473f` (`2026-04-06T10:07:59Z`: `chore: add GPL-3.0-only license`); `README.md` explicitly states `GPL-3.0-only. See LICENSE.` | **Governs combined project license: MUST be `GPL-3.0-only`.** |
| `toolbykien/NotchNeik` | **`MIT`** | `LICENSE`: `Copyright (c) 2026 NotchNeik contributors`; `Cargo.toml`: `license = "MIT"`. | **Legally compatible** into `GPL-3.0-only` provided full MIT copyright & permission notice are retained in `THIRD_PARTY_NOTICES.md`. |
| `AptatoX/notchi-for-windows` | **`MIT`** *(stale pre-relicense snapshot)* | `LICENSE`: `Copyright (c) 2026 sk-ruban`; `UPSTREAM.md` adapts `sk-ruban/notchi` concept/art/state names; repo `pushedAt = 2026-03-22T15:37:47Z` — **15 days BEFORE `4069473f`!** | **DO NOT rely on AptatoX's MIT header to relicense Notchi assets/code as MIT.** Treat all Notchi-derived concepts/art under `GPL-3.0-only`. |
| `briansmith/ring` (`0.17.14`) | **`Apache-2.0 AND ISC`** | `ring/LICENSE` notes ISC for new code, Apache-2.0/ISC for BoringSSL-derived code, and Apache-2.0/MIT for `once_cell` polyfill. | Retain `ring` license texts (`LICENSE`, `LICENSE-BoringSSL`, `LICENSE-other-bits`) in `THIRD_PARTY_NOTICES.md`. |
| **Fonts** (`BeVietnamPro`) | **`SIL OFL 1.1`** | `google/fonts/ofl/bevietnampro/OFL.txt` (`Copyright 2021 The Be Vietnam Pro Project Authors`). **Audit catch:** `NotchNeik` bundles `core/assets/fonts/BeVietnamPro-{Regular,Bold}.ttf` (132,948 B / 140,300 B) **without an `OFL.txt` file in the repo!** | If `notchi-win` embeds `BeVietnamPro`, it **MUST** include verbatim `OFL.txt` and never rename/subset under the RFN. |
| **Fonts** (`Cascadia Code`) | **`SIL OFL 1.1`** | `microsoft/cascadia-code/LICENSE` (`Copyright 2019-Present Microsoft Corp., RFN: Cascadia Code`). Preinstalled on Win 11 / Windows Terminal. | Safe to reference via DirectWrite or bundle unmodified with `OFL.txt`. |
| **Fonts** (`Segoe UI` / `Variable`) | **Proprietary (MS EULA)** | Microsoft Font Redistribution FAQ: may be used by Windows apps installed on Windows, **cannot be redistributed or embedded**. | **Reference by family name via DirectWrite only; NEVER commit `.ttf` files.** |

### 4.3 Competing Alternatives Evaluated

| Option | Legal Safety | Upstream Respect | Contributor / Fork Friction | Verdict |
|---|---|---|---|---|
| A: **`GPL-3.0-only` + `THIRD_PARTY_NOTICES.md`** (**Proposed**) | **100% sound** | Full credit to `sk-ruban/notchi`, `NotchNeik`, `AptatoX`, crates & fonts | Standard copyleft | **Adopt** |
| B: `MIT` (claiming clean-room) | Risky (disputed if reusing mascot/state names/layouts inspired by `notchi`) | Weak; relies on ambiguous pre-`4069473f` timing | Low | Reject |
| C: `GPL-3.0-or-later` | **Invalid** if incorporating `GPL-3.0-only` code/assets from `sk-ruban/notchi` | Violates `-only` restriction | — | Reject |

### 4.4 Concrete Proposed Specification

1. Root `LICENSE`: verbatim GNU GPL v3 text; every workspace `Cargo.toml` sets `license = "GPL-3.0-only"`.
2. Root `THIRD_PARTY_NOTICES.md` (and bundled next to release `.exe` + linked from About dialog):
   - Full MIT copyright & permission notice for `toolbykien/NotchNeik` (`Copyright (c) 2026 NotchNeik contributors`).
   - Attribution to `sk-ruban/notchi` (`GPL-3.0-only`, corresponding source link) and `AptatoX/notchi-for-windows` (`MIT`, design reference only).
   - Generated Rust crate license bundle (via `cargo-about` or `cargo-deny`), explicitly including `ring`'s BoringSSL/ISC/Apache-2.0 notices and `webpki-roots`'s `CDLA-Permissive-2.0`.
   - Verbatim `OFL.txt` for any bundled font (`BeVietnamPro` or `Cascadia Code`) in `assets/fonts/OFL-<Font>.txt`.
3. **Vietnamese Font Policy (MVP Locked):** Default to Windows system fonts via DirectWrite (`"Segoe UI Variable Text"` → `"Segoe UI"`, `"Cascadia Mono"` → `"Consolas"`, zero bundled Microsoft `.ttf` files, `0 KB` bloat, zero OFL RFN risk). Do **not** embed `BeVietnamPro` in v1 (never copy `NotchNeik`'s copy, which omitted `OFL.txt`!). Only if real Windows 10 screenshots reveal glyph defects, add **unmodified** `BeVietnamPro-Regular.ttf` + `BeVietnamPro-Bold.ttf` with verbatim `assets/fonts/OFL-BeVietnamPro.txt`.
4. **`deny.toml` enforcement** (for `cargo-deny 0.22.3`):
   - `allow = ["MIT", "MIT-0", "Apache-2.0", "Apache-2.0 WITH LLVM-exception", "ISC", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0", "Zlib", "Unicode-3.0", "CDLA-Permissive-2.0", "CC0-1.0", "MPL-2.0", "GPL-3.0-only"]` (explicitly banning `GPL-2.0-only`, `AGPL-3.0-only`, `SSPL-1.0`, `BUSL-1.1`).
   - `[bans].deny`: `openssl-sys`, `aws-lc-sys`, `aws-lc-rs`, `webview2-com`, `tokio`, `rand` (use `getrandom` or clock SplitMix64 for jitter!).
   - `[sources]`: `unknown-registry = "deny"`, `unknown-git = "deny"`.

---

## 5. Verification & QA Gates

### 5.1 Theoretical Proof

Because final development and CI verification occur on **Linux (`x86_64-unknown-linux-gnu`)** while execution targets **Windows 10/11 (`x86_64-pc-windows-gnu`)**, QA must split orthogonal risk classes cleanly:
- **Deterministic logic bugs** (parsers, FSM, cache, IPC auth, geometry, scene graph) → caught **100% deterministically** on Linux via unit tests + `--headless` E2E simulation.
- **Type/ABI/API/link bugs & hidden MSVC assumptions** → caught by `cargo clippy --target x86_64-pc-windows-gnu` + full release build + PE32+ import-table inspection.
- **Memory safety / COM / WndProc lifetime bugs** → bounded to `notchi-win` (`~15%` LOC) and audited via a mandatory `unsafe` checklist.
- **True DComp/SMTC/DPI visual fidelity** → explicitly deferred to real Windows 10/11 manual verification (honestly marked as unverified on Linux/Wine).

### 5.2 Practical Proof

- Toolchain verified in VM: `rustfmt 1.11.0-stable`, `clippy 0.1.100`, `node v22.23.5`, `wine 9.0~repack-4build3` (apt candidate), `binutils-mingw-w64-x86-64` (provides `x86_64-w64-mingw32-objdump` & `windres`).
- Latest QA tools verified on `crates.io`: `cargo-deny 0.22.3`, `cargo-audit 0.23.0`, `cargo-about 0.9.3`.
- Precedent from `anomalyco/rune#1128` (Nov 2026) proves `x86_64-w64-mingw32-objdump -p` catches empty/broken PE32+ import descriptors caused by cross-compile toolchain mismatches before any user runs the `.exe`.

### 5.3 Competing Alternatives Evaluated

| Option | Catches Logic Bugs | Catches Win32 Link/DLL Bugs | Catches IPC/Plugin Regressions | Runs in This VM |
|---|---|---|---|---|
| A: Compile-only (`cargo check`) | No | No | No | Yes |
| B: Unit tests only on Linux | Partial | No | No | Yes |
| C: **7-Gate Pipeline + `--headless` E2E + PE32+ Audit + `unsafe` Checklist (Proposed)** | **Yes (≥125 tests)** | **Yes (`objdump -p`)** | **Yes (Node ESM V1/V2 + mock HTTP)** | **Yes (Gates 0–5, 7)** |
| D: Full Windows VM E2E in CI | Yes | Yes | Yes | No (needs Win11 GPU runner; future add-on) |

### 5.4 Concrete Proposed Specification — The 7 QA Gates

| Gate | Command / Check | Pass Criteria |
|---|---|---|
| **0. Format** | `cargo fmt --all -- --check` | Zero diffs (`max_width = 120` in `rustfmt.toml`). |
| **1. Dual-Target Clippy** | `cargo clippy --workspace --all-targets -- -D warnings` AND `cargo clippy --workspace --target x86_64-pc-windows-gnu -- -D warnings` | Zero warnings/errors; `unwrap_used`, `expect_used`, `panic` denied outside tests. |
| **2. Unit & Property Tests** | `cargo test --workspace --locked` | Per-crate minimums below (`>= 125` total tests), zero flaky sleeps (inject `Clock`). |
| **3. Supply Chain & License** | `cargo deny check` + `cargo tree -d` + `cargo audit` (when DB reachable) | Zero banned crates (`openssl-sys`, `aws-lc-sys`, `webview2-com`, `tokio`, `rand`), no duplicate `sha2`/`digest`/`windows` majors, zero unlicensed deps, zero critical advisories, valid `THIRD_PARTY_NOTICES.md`. |
| **4. Release PE32+ Cross-Build** | `cargo build --workspace --release --locked --target x86_64-pc-windows-gnu` (bin target(s) per Vote 3B) + `scripts/check_pe.sh` | **`notchi-win.exe`**: `PE32+`, `Subsystem = 2 (WINDOWS_GUI)`, stripped **`< 12 MiB`**. *(If Vote 3B adopts **`notchi-hook.exe`**: also `PE32+`, `Subsystem = 3 (WINDOWS_CUI)`, `< 1 MiB`, `VERSIONINFO` embedded, zero GUI/TLS/image DLLs, combined `< 12.5 MiB`.)* Both checked by `x86_64-w64-mingw32-objdump -p`: zero empty DLL names, **case-insensitive DLL allowlist ONLY** (see below). |
| **5. Linux `--headless` E2E** | `scripts/e2e_headless.sh` | See exact 4 scenarios in §5.5. |
| **6. Wine Smoke *(Advisory)*** | `wine target/x86_64-pc-windows-gnu/release/notchi-win.exe --hook-selftest` | Exits `0`, prints `{}` on stdin hook test. DComp/SMTC visual paths NOT claimed verified under Wine. |
| **7. `unsafe` Audit** | Review diff against checklist (§5.6) | Zero `unsafe` outside `notchi-win`; 100% of `unsafe` blocks have `// SAFETY:` comments. |

**Gate 4 Case-Insensitive System32 DLL Allowlist (`scripts/check_pe.sh`):**
- **Permitted (lowercased):** `kernel32.dll`, `ntdll.dll`, `user32.dll`, `gdi32.dll`, `advapi32.dll`, `shell32.dll`, `shcore.dll`, `ole32.dll`, `oleaut32.dll`, `combase.dll`, `propsys.dll`, `ws2_32.dll`, `bcrypt.dll`, `bcryptprimitives.dll`, `crypt32.dll`, `dwmapi.dll`, `d3d11.dll`, `d2d1.dll`, `dwrite.dll`, `dxgi.dll`, `winmm.dll`, `msvcrt.dll`, `ucrtbase.dll`, plus prefixes `api-ms-win-*` and `ext-ms-win-*`.
- **Explicitly Forbidden:** `libgcc_s_seh-1.dll`, `libstdc++-6.dll`, `libwinpthread-1.dll`, `webview2loader.dll`, `libssl-*.dll`, `libcrypto-*.dll`, `sqlite3.dll`. *(Note: `dcomp.dll` and `winsqlite3.dll` are loaded dynamically via `LOAD_LIBRARY_SEARCH_SYSTEM32` so they do not appear in the static IAT.)*

**Per-Crate Unit Test Minimums (Gate 2):**

| Crate | Min Tests | Mandatory Coverage Areas |
|---|---:|---|
| `notchi-protocol` | **≥ 15** | Round-trip serde, `SecretRedacted`, `NotchSilhouette` circular-arc hit math, `fold_vietnamese_ascii`, `strip_invisible_format_chars`, `BROWSER_STEMS`, unknown-field tolerance |
| `notchi-agents` | **≥ 30** | Antigravity protojson events (incl. `ask_question` → `question_asked` & `Stop` `{"decision":"stop"}`), `hooks.json` surgical merge + `if exist` guard + forbidden-char rejection (incl. `%`, `(`, `)`) + staging SHA-256 + idempotent uninstall, `.gemini/`-only `transcript.jsonl` + reparse-point rejection, OpenCode V1/V2 templates + byte-equality skip, pure-Rust `serde_json` usage parsing |
| `notchi-lyrics` | **≥ 40** | LRC/YRC word-synced parsing, English & Vietnamese unaccented title matching, `O(n)` bracket stripper, SponsorBlock 4-hex SHA-256 prefix + `?category=music_offtopic` + `lyrics_look_mv_timed` double-shift guard, cache TTL/negative-cache/LRU + `i32` decisecond (`0.1s`) offset persistence & click-to-seek compensation, `PlaybackTimeline` `is_buffering` (`rate==0.0`) & drift clamping, SSRF allowlist, malformed/oversized fuzz fixtures |
| `notchi-ui` | **≥ 30** | 8-state `NotchiStateMachine` (`WaitingPermission` OpenCode scope + stale escape, `ask_question`, `Reading` `5..60s`, `100ms`/`250ms` debounce, `SleepRetirement`), EN+VI `EmotionEngine` (`head 1500 + tail 500`, decay `8.31 min`), `4-bpp` sprite integrity (no `rotation_deg`!), analytic `Spring`, closed-notch layout budgets (incl. concave ears, `CoexistCompact` `AlertPreempt` hiding EQ), Vietnamese truncation, `HitTestFrame` circular-arc checks |
| `notchi-win` (shared) | **≥ 10** | IPC CSRF (`Origin`/`Referer`/`Sec-Fetch-Site`/`Host` strictly `127.0.0.1:<port>`/bad-token) rejections, `128 KiB` body cap, `240 req/s` burst `64` rate limiter, `image::Limits` (`png`/`jpeg`/`webp`/`bmp`, `4 MiB`, `2048²`, `16 MiB` alloc) decompression-bomb rejection, discovery file `0600` perms |
| **Total** | **≥ 125** | |

### 5.5 Gate 5 — Linux `--headless` Live E2E Simulation Scenarios

1. **Antigravity Hook Lifecycle:** Launch `notchi-win --headless --ipc-dir <tmp>`; pipe protojson stdin fixtures (`SessionStart`, `PreInvocation`, `PreToolUse` with `run_command` & `ask_question`, `PostToolUse`, `Stop`) into hook CLI; assert stdout is literally **`{}`** on non-`Stop` events (`PreToolUse` never emits `"decision":"allow"`!) and **`{"decision":"stop"}`** on `Stop`, exit code is `0`, **`p95 < 5 ms` direct Linux exec / hook self-time** *(note: Windows `cmd /c` wall time is `< 30 ms` warm manual check!)*, and test negative paths: malformed JSON, `256 KiB` oversized input, dead daemon, and missing-binary `if exist` fallback → all exit `0`.
2. **OpenCode V1 & V2 Plugin Contract Check:** Run `node --check` **plus** isolated Node `v22.23.5` ESM `import()` contract tests against **both** `notchi-win.v1.js` (assert single named function export — no non-function `default` per `#41234`!) and `notchi-win.v2.js` (assert `default { id: "notchi-win", setup }`) wired to the live `--headless` IPC server; verify bearer auth, `session.created`, `tool.execute.before`, `session.idle`, `permission.asked`, `permission.replied`, and silent swallow on simulated connection refused.
3. **Mock LRCLIB + SponsorBlock Loopback:** Inject mock HTTP base URLs (behind `--headless` test-only config flag, never bypassing allowlist in normal mode!) verifying: (a) cache write → second-lookup hit (`0` HTTP hits), (b) `404` negative-cache debounce, (c) Vietnamese unaccented match (`"SON TUNG M-TP"` ↔ `"Sơn Tùng M-TP"`), (d) Chromium `playback_rate == 0.0` `is_buffering` freeze, (e) NetEase default-OFF (`0` HTTP hits), (f) `429 Retry-After` jitter backoff, (g) SponsorBlock `?category=music_offtopic` offset applied **and** `lyrics_look_mv_timed` preventing double-shift, and (h) `i32` decisecond (`0.1s`) offset compensation on click-to-seek.
4. **Scene Graph Assertions:** Dump JSON `RenderScene` + `HitTestFrame` for both `Closed` and `Expanded` states (with active Antigravity session, stacked Vietnamese diacritics **`"Em ơi đừng khóc — ệ, ữ, ồ, ắ"`**, and karaoke progress `0.42`); assert balanced `ClipPush`/`ClipPop` (`depth == 0`), circular-arc `Outside` hit-test points, zero `rotation_deg` on `SpriteBlit`, `FrameDemand::WakeAt` present on closed line-synced pill, `CoexistCompact` `AlertPreempt` hiding EQ, zero `NaN`/`Inf`/negative dimensions, and exact lyric text preservation.

### 5.6 Gate 7 — `unsafe` Soundness Audit Checklist (`#[cfg(windows)]` Only)

1. Zero `unsafe` in `notchi-protocol`, `notchi-agents`, `notchi-lyrics`, `notchi-ui`.
2. Every `unsafe` block in `notchi-win` has a `// SAFETY:` comment naming the Win32/COM precondition it upholds.
3. **Strict non-panicking callback contract *(updated from Round 1)*:** Because `[profile.release]` enables `panic = "abort"`, **`std::panic::catch_unwind` is a NO-OP in release builds and does NOT protect FFI boundaries!** Therefore, every `extern "system" fn` (`WndProc`, `EnumWindows` callback, WinRT async handler, `WinEventProc`) MUST be **panic-free by construction** using fallible `Result`/`Option` + `#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)]`, returning safe Win32 defaults (`DefWindowProcW`, `TRUE`, `E_FAIL`).
4. **UTF-16 strings:** All `PCWSTR` pointers come from live `Vec<u16>` / `HSTRING` / `w!()` literals guaranteed NUL-terminated for the full duration of the FFI call.
5. **Handle/memory RAII:** Every `HWND`, `HANDLE`, `HICON`, `HFONT`, `HKEY`, `Toolhelp32` snapshot, and DPAPI `LocalAlloc` buffer (`pbData` → `LocalFree`) is wrapped in a `Drop` guard; zero double-free or leak paths on early `?`.
6. **DLL hijacking:** `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` executes before any dynamic load; `dcomp.dll` and optional `winsqlite3.dll` use `LOAD_LIBRARY_SEARCH_SYSTEM32`.
7. **COM/WinRT apartments:** Explicit `CoInitializeEx(COINIT_APARTMENTTHREADED)` (UI thread) vs `COINIT_MULTITHREADED` (media/SMTC/UIA worker), handling `RPC_E_CHANGED_MODE` gracefully.
8. **SendMessage / pointer lifetime:** No stack pointer passed via `PostMessageW`; `WM_NCCREATE` stores `Box::into_raw` only if paired with `Box::from_raw` on `WM_NCDESTROY` (exactly once).
9. **Struct layout / `mem::zeroed`:** Zero `std::mem::zeroed()` on non-POD Rust types; prefer `Default::default()` on `windows` structs.
10. **Integer/buffer bounds:** Slice lengths checked before `slice::from_raw_parts`, rejecting null pointers or `len > isize::MAX` (e.g., SMTC thumbnail buffer, DPAPI output, `CreateToolhelp32Snapshot` strings, `winsqlite3.dll` column text).
11. **Device-lost safety:** COM interface pointers released cleanly in declaration order (`_target`, `_visual`, `_dcomp` before `d3d`) when handling `D2DERR_RECREATE_TARGET`.

---

## Summary of Key Council Motions (Round 3A Updated — Ready for Round 3B Vote)

- **M5.1 (5-Crate DAG — Updated):** Adopt `notchi-protocol` (DTOs, `NotchSilhouette`, `HitTestFrame`, `RenderScene`, `FrameDemand::WakeAt`, `TextMeasurer`, `fold_vietnamese_ascii`, `BROWSER_STEMS`), `notchi-agents` (Antigravity/OpenCode installers, transcript tailer, JSON usage parser — **no FSM/emotion!**), `notchi-lyrics`, `notchi-ui` (**`NotchiStateMachine`, EN+VI `EmotionEngine`, sprites, `Spring`, layout**), and `notchi-win` (`#![forbid(unsafe_code)]` on the 4 pure crates, `~84.4%` Linux-testable LOC).
- **M5.2 (Cross-Compile Pins & M0 Spike — Updated):** Target `x86_64-pc-windows-gnu` on Ubuntu 24.04; **Milestone 0 empirical Gate 4 spike** choosing `windows = "=0.62.2"` (primary candidate) vs `=0.58.0` (fallback) via `objdump -p`; `-win32` vs `-posix` (`-Bstatic -lwinpthread`) tested with `ring = "=0.17.14"`; `ureq = "=3.6.1"` (`rustls-no-provider`) + `rustls = "=0.23.49"` + `sha2 = "=0.11.3"` + `image = "=0.25.10"` (`["png","jpeg","webp","bmp"]`, `4 MiB` / `2048²` / `16 MiB` alloc) + `embed-resource = "=3.0.12"`. Hard-ban `openssl-sys`, `aws-lc-sys`, `webview2-com`, `tokio`, `rand`, and prod `rusqlite` bundled (use runtime `winsqlite3.dll` raw `data` TEXT loader).
- **M5.3 (Unified Loopback IPC — Converged):** Single authenticated `127.0.0.1:0` HTTP/1.1 server (bound only when an agent integration is enabled), 256-bit CSPRNG token, constant-time compare, **strict `Host: 127.0.0.1:<port>`**, zero `Origin`/`Referer`/`Sec-Fetch-Site` on `/v1/event`, owner+SYSTEM NTFS DACL / `0600` `ipc.json`, **`128 KiB` cap**, **`240 req/s` burst `64`**. Future MV3 extension deferred to Chrome/Edge Native Messaging Host post-v1.
- **M5.4 (Defense-in-Depth Windows Security — Updated):** `if exist`-guarded hook command (NO `%%` in `cmd /c`, NO 8.3 reliance, forbidden-char set `{%,&,|,<,>,(,),^,!,",;,\r,\n,\0}`, clean-path staging w/ SHA-256), `PreToolUse` `{}` / `Stop` `{"decision":"stop"}`, `.gemini/`-only `transcriptPath` (no reparse points), `AllowSetForegroundWindow(target_pid)`, DPAPI + app entropy + `zeroize`, `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)`, SponsorBlock `?category=music_offtopic` + NetEase/TimedText off-by-default + strict allowlist (`1 MiB` JSON, `8 s` LRCLIB, no remote thumbnail fetch), custom `EmotionProvider` SSRF/HTTPS guard, and OpenCode V1+V2 zero-npm vanilla ESM plugins with SHA-256 + byte-equality skip.
- **M5.5 (License & Fonts — Consensus):** Combined license **`GPL-3.0-only`**, `THIRD_PARTY_NOTICES.md`, system-first DirectWrite fonts (`Segoe UI Variable Text`/`Segoe UI` + `Cascadia Mono`/`Consolas`, zero bundled MS `.ttf`), no bundled `BeVietnamPro` in v1 (OFL + verbatim `OFL-BeVietnamPro.txt` only if Win10 screenshots require it).
- **M5.6 (7-Gate QA — Updated):** Gates 0–5 + Gate 7 mandatory (`cargo tree -d`, exact case-insensitive Gate 4 DLL allowlist supporting either single or dual exe outcome of Vote 3B, OpenCode V1+V2 Node ESM `import()` tests, lyrics edge cases, stacked VI diacritics, panic-free callback contract, `p95 < 5 ms` self-time/Linux exec); Wine (Gate 6) advisory only.

---

## Amendment Log (Round 3A)

| Critique Source | Decision | Summary of Change Applied to RFC-05 |
|---|---|---|
| `arch-ui` §4.1 | **CONCEDE & AMEND** | Moved `NotchiStateMachine`, EN+VI `EmotionEngine`, and sprites from `notchi-agents` → `notchi-ui`; moved `NotchSilhouette`, `HitTestFrame`, `FrameDemand::WakeAt`, `TextMeasurer`, `fold_vietnamese_ascii`, `BROWSER_STEMS` → `notchi-protocol` (§1.4, M5.1). |
| `arch-media` §4.1, `arch-ui` §4.3 | **CONCEDE & AMEND** | Enabled `"webp"` and `"bmp"` in `image = "=0.25.10"` features (`NotchNeik/media.rs:147-157`), locked `4 MiB` / `2048×2048` / `16 MiB` alloc (§2.4, §3.5, M5.2). |
| `arch-win32` C-SQ-1, `arch-ui` §4.3, `arch-media` §1.4, `arch-agents` C1.3 | **CONCEDE & AMEND** | Changed `windows` pin from hard `=0.58.0` to **Milestone 0 empirical Gate 4 spike**: `=0.62.2` primary candidate, `=0.58.0` documented fallback, plus `Win32_Security_Authorization` and `Win32_Storage_FileSystem` (§2.2, §2.4, M5.2). |
| `arch-win32` C-SQ-3, `arch-media` §4.3 | **CONCEDE & AMEND** | Resolved `-win32` vs `-posix` MinGW thread-model conflict (test `-win32` first; if `ring` needs pthread, use `-posix` with `-Bstatic -lwinpthread -Bdynamic`). Added exact case-insensitive Gate 4 DLL allowlist (§2.4, §5.4). |
| `arch-win32` C-SQ-2, self-audit | **CONCEDE & AMEND** | Replaced misleading `catch_unwind` FFI requirement (no-op under `panic = "abort"`) with strict non-panicking callback contract (§5.6 item 3). |
| `arch-win32` C-SQ-4, `arch-agents` C4.4, `arch-ui` §4.4 | **CONCEDE & AMEND** | Dropped `Host: localhost`, kept strict `Host: 127.0.0.1:<port>`, unified IPC body cap `128 KiB` and rate limit `240 req/s` (`burst = 64`), owner+SYSTEM NTFS DACL (§3.1, M5.3). |
| `arch-agents` C4.1, self-audit | **CONCEDE & AMEND** | Adopted `if exist` orphan guard (`orca#48254`), forbidden-char set rejecting `%` (NO `%%` in `cmd /c`, NO 8.3 reliance), clean-path staging w/ SHA-256, `PreToolUse` `{}` + `Stop` `{"decision":"stop"}`, `head 1500 + tail 500` prompt cap (§3.2, M5.4). |
| `arch-agents` C4.2 | **CONCEDE & AMEND** | Replaced single OpenCode JS spec with dual embedded `notchi-win.v1.js` + `notchi-win.v2.js` templates, byte-equality skip, and Node ESM `import()` contract tests for both in Gate 5 Scenario 2 (§3.6, §5.5). |
| `arch-media` §4.2 | **CONCEDE & AMEND** | Fixed SponsorBlock query to `?category=music_offtopic`, expanded allowlist for LRCLIB `/api/v2/search` + `/api/get/*` & opt-in `www.youtube.com/api/timedtext` (no cross-host redirects), dropped remote thumbnail hosts (`i.ytimg.com`/`lh3.googleusercontent.com`), unified `1 MiB` JSON / `8 s` LRCLIB timeout (§3.4, §5.5). |
| `arch-media` §4.3, `arch-ui` §4.4 | **CONCEDE & AMEND** | Added `cargo tree -d` (no dup `sha2`/`digest`), `rand` ban (use `getrandom`/SplitMix64), stacked Vietnamese diacritics fixture, 8 lyrics E2E assertions, and `p95 < 5 ms` Linux/self-time wording (§4.4, §5.4, §5.5). |
| `arch-win32` C-MD-1, `arch-agents` C2.1, `arch-ui` §3.3 | **REFUTE HTTP `Origin` Exception** | Kept `POST /v1/event` strictly zero-`Origin` (MV3 cannot read `ipc.json` token safely and wildcard `chrome-extension://` weakens CSRF); deferred Companion Extension to **Chrome/Edge Native Messaging Host** post-v1 (§3.1, M5.3). |
| `arch-agents` C4.3, `arch-win32` C-AG-4 | **CONCEDE & AMEND** | Specified `winsqlite3.dll` runtime loader reads **raw `data` TEXT → `serde_json`** (eliminating SQL JSON1 version skew on Win10 19041–22H2), plus `AllowSetForegroundWindow(target_pid)` and `.gemini/`-only `transcriptPath` with no reparse points (§2.2, §3.1, §3.2). |
| `arch-win32` C-AG-1 vs `arch-agents` A1 | **UNRESOLVED (For Vote 3B)** | Single GUI binary (`notchi-win.exe hook antigravity`) vs dedicated pure-`std` console shim (`notchi-hook.exe`). Gate 4 handles either cleanly; `arch-sec-qa` leans **single binary unless real Win11 cold-start > 30 ms or interactive CLI debugging requires the shim** — deferred to Round 3B roll-call vote. |

