# RFC-01: Windows Systems, Win32 Overlay & Rendering Architecture

- **Author:** `arch-win32` (Windows Systems, Win32 Overlay & Rendering Architect)
- **Council Round:** Round 1 — Evidence-Backed Architectural Proposal
- **Status:** Amended (Round 3A — ready for Round 3B Council Vote)
- **Date:** 2026-12-30
- **Target Project:** `/home/antigravity/notchi-win` (Rust Windows 10/11 — Antigravity + OpenCode + YouTube Synchronized Lyrics)
- **Verified Reference Commits:**
  - `toolbykien/NotchNeik` (MIT): `3a256b6804c68b80158672b139ea84d2dd0d8fb0` (`master`, 2026-12-30)
  - `sk-ruban/notchi` (GPL-3.0): `main` (2026-12-30)
  - `AptatoX/notchi-for-windows` (MIT): `f62ca1ab3eb7c50ea6c5dba125a6fbc3564f95d8` (`main`, 2026-03-22)
  - `Emi-Dz/pixel-companion` (`NOASSERTION` — **reference only, zero code/asset reuse**): `b60dfe55bdb65fe5448702868293125623343f8c` (`main`, 2026-10-29)
  - `microsoft/windows-rs`: tag `71` (`windows = "0.62.2"`, `2025-10-06`) vs tag `101` (`0.101.0`, `2026-11-30`)
  - Local build host: `rustc 1.100.0 (0ef1bc386 2026-11-09)`, Ubuntu 24.04 (`x86_64-unknown-linux-gnu`)

---

## Executive Summary

`notchi-win` MUST behave like a native macOS-grade living notch on Windows 10 (build ≥ 19041) and Windows 11: anti-aliased concave curved shoulders anchored to the top monitor bezel, crisp nearest-neighbor pixel-art mascots, Vietnamese-complete typography, 0% CPU when idle, zero focus theft on hover/click, **guaranteed cross-process click-through** outside the silhouette to browser tabs and IDE titlebars, automatic hiding behind fullscreen games/video, and clean Linux → `x86_64-pc-windows-gnu` cross-compilation (`notchi-win.exe` with zero external DLLs and no WebView2 runtime; optional side-by-side pure-`std` `notchi-hook.exe` subject to Round 3B vote).

This RFC recommends a **Dual-Window Native Win32 + Direct2D/DirectComposition Architecture** (with automatic in-process Direct2D software fallback via `UpdateLayeredWindowIndirect`), targeting **`windows = "=0.62.2"` gated by an M0 Ubuntu 24.04 `objdump -p` spike (with `=0.58.0` fallback)**, rejecting `WS_EX_NOREDIRECTIONBITMAP` + `WM_NCHITTEST -> HTTRANSPARENT` (proven broken across processes), rejecting WebView2/`tao`/`wry` (MSVC static lib + 150 MB Chromium memory + `tauri#15947` DWM bug), and rejecting Tkinter color-keying (jagged edges, no alpha).

---

## §1. Top-Center Borderless Notch Windowing & Composition Topology

### (a) Theoretical Proof

On Windows 10/11 Desktop Window Manager (DWM), a top-center overlay must simultaneously satisfy five invariants:

1. **No chrome / taskbar / Alt+Tab presence:** `WS_POPUP` removes caption/borders/frame; `WS_EX_TOOLWINDOW` excludes the window from both the taskbar and Alt+Tab switcher.
2. **Always-above normal windows:** `WS_EX_TOPMOST` places the window in the topmost Z-order band. When newly activated topmost apps (e.g., browser exiting F11 or notification popups) push above it, an explicit non-activating `SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE)` restores top position without altering geometry or focus.
3. **Zero focus theft:** `WS_EX_NOACTIVATE` prevents mouse clicks on the notch from stealing keyboard focus or foreground status from the user's IDE or terminal. Only an explicit opt-in edit control (e.g., Settings API key input) temporarily clears `WS_EX_NOACTIVATE`, restoring it on `WM_ACTIVATE(WA_INACTIVE)` or `Escape`/`Enter`.
4. **Cross-process per-pixel alpha hit-testing & tear-free GPU presentation:**
   - Under Win32's layered-window contract, DWM routes pointer input across **different processes** through a `WS_EX_LAYERED` window updated via `UpdateLayeredWindowIndirect` (`ULW_ALPHA`, premultiplied 32-bit BGRA): pixels with `alpha == 0` pass input directly to whatever process lies underneath (zero IPC, zero message sent to our thread), while pixels with `alpha >= 1` (`1/255 ≈ 0.0039`, visually indistinguishable from transparent) route input to our `WndProc`.
   - Conversely, a `WS_EX_NOREDIRECTIONBITMAP` window allocates no GDI redirection surface and hosts DirectComposition swap chains directly at zero CPU-copy cost, **but** DWM does *not* perform alpha-based hit-testing on its swap chain, and `WM_NCHITTEST` returning `HTTRANSPARENT` only skips to windows **in the same thread** (Microsoft Win32 contract).
   - **Dual-Window Solution:** Split responsibilities between two windows on the same UI thread:
     - **`island` (Owner, Input + Software Fallback):** `WS_POPUP` with `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`. In GPU mode, it holds *only* an invisible `1/255` alpha hit-mask DIB updated only when silhouette geometry changes (not every spring tick once settled, and clipped to the dirty union rect). In Software mode, it holds the full premultiplied ARGB rendered frame.
     - **`visual` (Owned by `island`, GPU Presentation Only):** `WS_POPUP` with `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, owned via `hwndParent = island`. Because Win32 guarantees an owned popup is always ordered immediately above its owner in the same Z-order band, raising `island` atomically raises `visual`. Because `visual` has both `WS_EX_LAYERED | WS_EX_TRANSPARENT` and a cleared `alpha == 0` bitmap (set once on move/resize, **never toggled per frame**), DWM guarantees 100% click-through directly to `island` (and through `island`'s `alpha == 0` holes straight to Chrome/VS Code underneath).
     - **`helper` (Hidden Message Window):** `0×0` `WS_POPUP` with `WS_EX_TOOLWINDOW` owning the tray icon (`Shell_NotifyIconW`), AppBar registration (`SHAppBarMessage`), `WM_WTSSESSION_CHANGE`, and single-instance `WM_APP_REMOTE` target.
5. **Memory & Capture-Exclusion Bounds:**
   - Fixed maximum surface allocation (union of RFC-04 tabs: `Lyrics` `560×340` ∪ `Notchi` `480×420` = `560×420 DIP`, plus `2 × (top_radius 20 + HIT_MARGIN 12) = 64 DIP` wide and `+12 DIP` tall): **`624 × 432 DIP`**! Because `20 + 12 = 32 DIP`, body edges land on **exact integer physical pixels** at `100%` (`32 px`), `125%` (`40 px`), `150%` (`48 px`), and `200%` (`64 px`) DPI. At 150% DPI (`936×648 px`), a single 32-bit BGRA surface is `2.43 MB`; triple-buffered DXGI flip-sequential swap chain = `~7.28 MB` GPU VRAM (freed completely on idle GPU park after 30 s closed & static!). No swap-chain `ResizeBuffers` occurs during tab morphing.
   - On Windows 11, calling `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)` on a `WS_EX_LAYERED` window using `UpdateLayeredWindow` can return `ERROR_NOT_ENOUGH_MEMORY (8)`. The proven recovery sequence temporarily hides the window (preventing a black rectangle flash), clears `WS_EX_LAYERED`, applies `SetWindowDisplayAffinity`, verifies via `GetWindowDisplayAffinity`, restores `WS_EX_LAYERED`, re-shows with `SW_SHOWNOACTIVATE`, and marks `soft_full = true` so the next frame re-pushes the full layered bitmap.

### (b) Practical Proof

- **`toolbykien/NotchNeik` (`3a256b68`, MIT):**
  - `app/src/platform/window.rs:165-183` (`create_island_window`), `:211-234` (`create_visual_window` owned by `island`), `:268-296` (`set_window_affinity` explicitly documenting Windows 11 `ERROR_NOT_ENOUGH_MEMORY (8)` and temporary `WS_EX_LAYERED` strip/restore), `:384-402` (`create_helper_window`), `:954-985` (unit test `exclude_from_capture_works_on_layered_window`).
  - `app/src/gfx/mod.rs:1052-1085` (`place_visual`, `set_shown`), `:1091-1134` (`push_hit_mask` using `mask_brush` alpha `1.0 / 255.0` at `:360`).
  - `app/src/gfx/targets.rs:309-329` (`DXGI_SWAP_CHAIN_DESC1` with `BufferCount: 3`, `DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL`, `DXGI_ALPHA_MODE_PREMULTIPLIED`, `CreateSwapChainForComposition`, `DCompositionCreateDevice` dynamically resolved via `LoadLibraryExW(w!("dcomp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)` at `:273-286`).
- **`AptatoX/notchi-for-windows` (`f62ca1ab`, MIT, negative precedent):**
  - `windows/app.py:31` uses Tkinter `TRANSPARENT_KEY = "#00ff00"` chroma-key transparency: produces aliased green-halo fringes, forbids translucent shadows/glass, carries Python/Tk runtime overhead, and lacks `PerMonitorV2` DPI awareness.
- **Microsoft Learn & Ecosystem Evidence:**
  - `WM_NCHITTEST` docs (`https://learn.microsoft.com/en-us/windows/win32/inputdev/wm-nchittest`): `HTTRANSPARENT` only continues hit-testing across windows *in the same thread*.
  - `helloyork/shittim-logon` (`https://github.com/helloyork/shittim-logon`): verified empirically that `WS_EX_NOREDIRECTIONBITMAP` + `WS_EX_TRANSPARENT` + `WM_NCHITTEST -> HTTRANSPARENT` does **not** produce click-through.
  - `tauri-apps/tauri#15947` (2026-08-29, `https://github.com/tauri-apps/tauri/issues/15947`): toggling `WS_EX_TRANSPARENT | WS_EX_LAYERED` via `SetWindowLongPtr` on cursor entry/exit triggers DWM composition-tree rebuilds on Windows 10, causing sporadic black wallpaper and black transparent areas.
  - Microsoft Q&A `700122` (`https://learn.microsoft.com/en-us/answers/questions/700122/setwindowdisplayaffinity-on-windows-11`): confirms Windows 11 `ERROR_NOT_ENOUGH_MEMORY` regression in `SetWindowDisplayAffinity`.

### (c) Competing Alternatives Evaluated

| Criterion | **A. Dual-Window (`island` `WS_EX_LAYERED` mask + `visual` DirectComposition)** *(Proposed)* | **B. Single-Window `WS_EX_NOREDIRECTIONBITMAP` + `SetWindowRgn`** | **C. Single-Window `WS_EX_NOREDIRECTIONBITMAP` + `HTTRANSPARENT`** | **D. Single-Window `WS_EX_LAYERED` + Soft DIB Only** | **E. Chroma-key (`LWA_COLORKEY`)** (Tkinter precedent) |
| :--- | :--- | :--- | :--- | :--- | :--- |
| Cross-process click-through | **Exact (per-pixel `alpha==0`)** | Exact (integer region only) | **BROKEN** (same-thread only) | Exact (per-pixel `alpha==0`) | Exact (1-bit key only) |
| Anti-aliased curved shoulders & soft shadow | **Yes (full 8-bit premul alpha)** | **No** (hard-clipped HRGN aliases curves & kills shadow) | Yes | Yes | **No** (jagged `#00ff00` halo) |
| 60/120fps spring animation cost | **< 0.5 ms GPU flip** (no CPU copy; mask clipped) | High GDI `HRGN` churn every frame | Fast | 1.5–4 ms CPU raster + `ULW` copy @ 150% DPI | Low, but ugly |
| DWM `tauri#15947` flicker risk | **None** (`WS_EX_TRANSPARENT` never toggled) | Low | Low | None | None |
| Idle memory footprint | **~3 MB** (GPU parked after 30 s) | ~9 MB VRAM | ~9 MB VRAM | **~3 MB** | ~45 MB (Python/Tk) |
| Complexity | Medium (2 HWNDs + 1 helper) | Medium | Low (but broken) | **Low** (1 HWND + 1 helper) | Low |
| Windows 10/11 capture exclusion | **Yes** (with `layered` strip guard) | Yes | Yes | Yes (with guard) | Yes |

### (d) Concrete Proposed Specification

- **Window Classes (`notchi-win`):** `NotchiWin.Island`, `NotchiWin.Visual`, `NotchiWin.Helper` (all carrying `CS_DBLCLKS` on `Island` for optional double-click actions; zero `hbrBackground`).
- **Extended Styles (fixed at creation, never toggled during hover):**
  - `Island`: `WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, style `WS_POPUP`.
  - `Visual`: `WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`, style `WS_POPUP`, `hwndParent = island`.
  - `Helper`: `WS_EX_TOOLWINDOW`, style `WS_POPUP`, `0×0` at `(0, 0)`.
- **Security Hardening:** Do *not* rely on MSVC `/DEPENDENTLOADFLAG:0x800` (ignored by MinGW). Call `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` at process entry before creating any COM/DXGI object, and resolve `dcomp.dll` / `user32.dll` (`SetWindowCompositionAttribute`) strictly with `LoadLibraryExW(..., LOAD_LIBRARY_SEARCH_SYSTEM32)`.
- **Initial State:** Start in `Software` mode on frame 0 for instant `< 20 ms` cold paint, spawn D3D11 creation asynchronously on worker thread `notchi-gpu` (preventing 150–400 ms GPU driver init from blocking startup), and hand off `MadeDevice` to the UI thread via `WM_APP_GPU_READY`.
- **Note on `WS_EX_NOREDIRECTIONBITMAP` for `Visual`:** Intentionally *avoided* because NotchNeik verified `WS_EX_LAYERED | WS_EX_TRANSPARENT` + `push_clear` + `CreateTargetForHwnd` works cleanly across Win10/11 drivers, whereas `shittim-logon` documented input-passthrough anomalies with `WS_EX_NOREDIRECTIONBITMAP | WS_EX_TRANSPARENT`. (Round 2 may benchmark on target Win11 hardware if desired.)

---

## §2. Rendering Stack, Device-Lost Recovery, Pixel-Art & Glass Effects

### (a) Theoretical Proof

1. **Performance & Footprint Budget:**
   - Frame time budget: `16.67 ms` at 60 Hz, `8.33 ms` at 120 Hz. Native Direct2D 1.1 drawing ~120 primitives + 10 cached `IDWriteTextLayout` runs + 2 pixel-art sprites consumes `< 0.8 ms` CPU + `< 0.4 ms` GPU on integrated graphics (Intel UHD / AMD Vega / Qualcomm Adreno).
   - Idle CPU guarantee: `FrameClock` stops when no spring, grass sway, equalizer, or marquee animation is active. Between lyric lines, a single one-shot `SetTimer(TIMER_LYRICS, next_line_delta_ms)` wakes the UI thread at the exact millisecond — **0.0% CPU** between frames.
   - Binary size & RAM: Native Win32/D2D links exclusively to pre-installed Windows System32 DLLs (`d3d11`, `d2d1`, `dcomp`, `dwrite`, `dxgi`), adding `0 KB` of runtime engine bytes and yielding a `~12–18 MB` working set when idle (vs `120–220 MB` for Chromium/WebView2).
2. **Device-Lost Recovery Guarantee:**
   - GPU driver updates, TDR resets, docking/undocking eGPUs, or Remote Desktop reconnects return `D2DERR_RECREATE_TARGET` (`0x8899000C`), `DXGI_ERROR_DEVICE_REMOVED` (`0x887A0005`), or `DXGI_ERROR_DEVICE_RESET` (`0x887A0007`) from `BeginDraw` / `EndDraw` / `Present`.
   - Recovery state machine: `drop_gpu()` immediately releases `GpuTarget` (declaration order guarantees `IDCompositionTarget` drops *before* `ID3D11Device`!), hides `visual`, binds `main` back to `SoftTarget` (`ID2D1DCRenderTarget` + top-down 32-bit premul DIB), sets `soft_full = true`, and increments `gpu_failures`. After `600` healthy GPU frames, `gpu_failures` resets to `0`. After `3` consecutive failures (or `E_NOTIMPL` on Wine/legacy systems), `gpu_allowed = false` locks safely to Software mode for the remainder of the session.
   - **Two-phase idle GPU release:** After `30_000 ms` closed and static, Phase 1 switches `main` to `SoftTarget` while keeping `visual` visible in `retiring_gpu`. Only after the software DIB is successfully pushed to `island` does Phase 2 hide `visual`, drop `retiring_gpu`, and clear text layout caches — eliminating any 1–2 frame blink.
   - **WARP detection:** Identify Microsoft Basic Render Driver (`VendorId == 0x1414 && DeviceId == 0x8C`) alongside `D3D_DRIVER_TYPE_WARP` so expensive shaders automatically stay disabled on VMs/CI runners.
3. **Crisp Nearest-Neighbor Pixel-Art Blitting:**
   - Pixel-art mascots (e.g., `24×24` or `32×32` logical sprite frames scaled `1×`, `2×`, or `3×`) blur irreparably under `D2D1_BITMAP_INTERPOLATION_MODE_LINEAR`.
   - In Direct2D, passing `D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR` to `DrawBitmap` preserves razor-sharp texel edges, **provided** the destination rect aligns to **physical integer pixel boundaries** (`dest_px = (dip * scale).round()`, converted back to `dip = dest_px / scale`) and `sprite_scale_px` is an integer multiple of `1 px` (e.g. `max(1, (logical_scale * dpi_scale).round())`) with **source texels** sampled at exact `[0, w] × [0, h]` bounds and `SetAntialiasMode` irrelevant for axis-aligned bitmaps.
   - Wait — note a subtle Direct2D rule: `DrawBitmap` only guarantees zero half-texel shimmer when `D2D1_UNIT_MODE` / transforms contain no fractional translation! Therefore, `notchi-win` MUST draw `SpriteBlit` primitives with `Matrix3x2::identity()` (or integer-snapped translation) and pixel-aligned destination rects.
4. **Concave Top-Shoulder Bezier/Arc Notch Silhouette:**
   - Following `sk-ruban/notchi`'s `NotchShape.swift` (inward quadratic Bezier ears + rounded bottom corners) and `NotchNeik`'s `notch_segments` (circular concave top shoulders `ArcTo` of radius `shoulder = (r * 0.7).round().clamp(2.0, 22.0)` + bottom rounded corners `r`), the silhouette path starts at `(x0 - shoulder, 0)`, sweeps inward to `(x0, min(shoulder, h))`, runs down to `(x0, y1 - r)`, curves to `(x0 + r, y1)`, across to `(x1 - r, y1)`, curves up to `(x1, y1 - r)`, up to `(x1, min(shoulder, h))`, and sweeps outward to `(x1 + shoulder, 0)`.
   - Crucially, the **exact same parametric formula** feeds both (1) `ID2D1PathGeometry` for visual fill/stroke/`PushLayer` clipping and (2) `HitTestRegion::NotchSilhouette::contains(pt)` for hit-testing (`u*u + v*v >= 1.0` outside concave shoulder arc, or quadratic Bezier signed distance if Bezier control points are chosen by `arch-ui`). Zero visual-vs-input drift!
5. **Glass & Backdrop Effects:**
   - **Smoke (default, zero capture):** Translucent obsidian dark fill (`rgba(11, 13, 18, 0.88–0.94)` with subtle top-to-bottom gradient + 1 DIP specular rim stroke `rgba(255,255,255,0.10)`). Works identically on GPU, Software, RDP, HDR, rotated displays, and never requires `WDA_EXCLUDEFROMCAPTURE`.
   - **Native DWM Acrylic (opt-in Tier 2):** Dynamically loaded `SetWindowCompositionAttribute(WCA_ACCENT_POLICY = 19, ACCENT_ENABLE_ACRYLICBLURBEHIND = 4)` from System32 `user32.dll` (works on RDP and rotated monitors without Desktop Duplication, though Windows applies DWM blur to the **bounding rectangle** unless paired with region/silhouette caveats — therefore restrict opt-in Acrylic to the expanded rounded-rect panel mode if visually clean, or test masking on Win11).
   - **DXGI Desktop Duplication Liquid Glass (deferred / rejected for v1):** Captures underlying desktop pixels via `IDXGIOutputDuplication` (requiring `WDA_EXCLUDEFROMCAPTURE`, dedicated capture thread, HDR half-float-to-sRGB tonemapping, HLSL pixel shader compilation via `d3dcompiler` or offline `fxc`). Huge complexity, breaks on RDP/rotated screens, and drains laptop battery for marginal benefit behind a tiny coding-agent notch.
6. **Vietnamese UTF-8 Typography (DirectWrite):**
   - `IDWriteFactory::CreateTextFormat` natively shapes Vietnamese stacked diacritics (e.g., `ệ`, `ữ`, `ồ`, `ắ`, `đ`, `Đ`) via Uniscribe/OpenType GSUB/GPOS mark-to-mark positioning — far superior to bitmap fonts or `ab_glyph` without HarfBuzz!
   - Font selection chain: `Segoe UI Variable Text` (Win11) → `Segoe UI` (Win10, full Vietnamese coverage) for UI/lyrics; `Cascadia Mono` / `Consolas` for tokens/cost/tabular numbers (`DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES`). Note: DirectWrite locale tag set to `"vi-VN"` or `"en-US"` matching user setting.

### (b) Practical Proof

- **`toolbykien/NotchNeik` (`3a256b68`, MIT):**
  - `app/src/gfx/mod.rs:302-320` (`pick_font_family`: `Segoe UI Variable Text` → `Segoe UI Variable` → `Segoe UI`), `:327-332` (`D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE`, `D2D1_ANTIALIAS_MODE_PER_PRIMITIVE`), `:652-673` (`gpu_failed`, `gpu_lost`, 3-strike fallback), `:696-741` (2-phase idle release via `retiring_gpu`), `:1364-1410` (`make_path` with `AddBezier` / `AddArc`).
  - `app/src/gfx/canvas.rs:393,417` (`D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR` for crisp pixel art), `:764,803,965` (`LINEAR` for album art/layers), `:975-1019` (`notch_segments`).
  - `app/src/gfx/targets.rs:205-225` (struct field drop order: `_target`, `_visual`, `_dcomp` before `d3d`), `:229-230` (`MICROSOFT_VENDOR = 0x1414`, `BASIC_RENDER_DEVICE = 0x8C`), `:244-267` (feature level fallback removing `11_1` for older runtimes), `:357-382` (cached `ID2D1Bitmap1` for swap chain buffer 0).
  - `app/src/gfx/backdrop_native.rs:12-88` (`SetWindowCompositionAttribute` `WCA_ACCENT_POLICY = 19` + `ACCENT_ENABLE_ACRYLICBLURBEHIND = 4` + `DWMWA_WINDOW_CORNER_PREFERENCE`).
  - `app/src/services/backdrop.rs:1-25` documents why DXGI Desktop Duplication requires `WDA_EXCLUDEFROMCAPTURE`, HDR tonemapping, and fails on RDP & rotated displays.
- **`sk-ruban/notchi` (`main`, GPL-3.0):**
  - `notchi/notchi/NotchShape.swift:3-92` (default `topCornerRadius: 6`, `bottomCornerRadius: 14`, inward `addQuadCurve` shoulders).
- **Ecosystem Evidence:**
  - `webview2-com-sys` (`https://lib.rs/crates/webview2-com-sys`): bundles 11 MB MSVC-only `WebView2LoaderStatic.lib`; `tauri-apps/tauri#12257` confirms GNU target cannot link it statically and forces shipping an external `WebView2Loader.dll`.
  - `wry` (`https://docs.rs/wry/latest/wry/struct.WebViewBuilder.html`): child WebView2 window creates cross-process input/transparency friction; `rust-windowing/winit#2502` shows longstanding Windows transparency regressions.
  - `rustroke-render` / `egui` / `iced`: none expose native Direct2D `IDWriteTextLayout` Vietnamese shaping + `WS_EX_LAYERED` `1/255` Dual-Window hit-mask out of the box without dropping down to raw Win32 `winit` subclasses anyway — plus `wgpu` pulls ~40 MB of shader compiler/SPIR-V/Vulkan/DX12 deps and longer MinGW compile times.

### (c) Competing Alternatives Evaluated

| Criterion | **A. D3D11 + D2D 1.1 + DirectComposition + DirectWrite (+ Soft D2D fallback)** *(Proposed)* | **B. `egui` / `eframe` (`wgpu` / `glow`)** | **C. `iced` (`wgpu` + `tiny-skia`)** | **D. `tao` + `wry` / WebView2** |
| :--- | :--- | :--- | :--- | :--- |
| `x86_64-pc-windows-gnu` single-exe build | **Clean** (`raw-dylib` System32 DLLs) | Clean, slower compile (`wgpu`/`naga`) | Clean, slower compile | **BROKEN for static link** (`WebView2LoaderStatic.lib` MSVC-only; forces loose `.dll`) |
| Idle RAM footprint | **12–18 MB** (GPU parked) | 40–75 MB | 35–65 MB | **120–220 MB** (Edge Chromium subprocesses) |
| Cold-start first paint | **< 20 ms** (Soft D2D frame 0) | 120–300 ms | 100–250 ms | 400–900 ms |
| Per-pixel alpha click-through | **Native (Dual-Window `1/255` mask)** | Poor (no per-pixel hit-mask; toggles `WS_EX_TRANSPARENT` → flicker) | Poor (same `winit` limitation) | Poor (`tauri#15947` DWM black flicker) |
| Nearest-neighbor pixel art | **Exact** (`NEAREST_NEIGHBOR` + pixel snap) | Good (`TextureOptions::NEAREST`) | Good | Good (`image-rendering: pixelated`) |
| Vietnamese diacritics shaping | **Native DirectWrite** (zero bundled fonts required) | Requires bundling TTF + `epaint` (`ab_glyph` weak GPOS!) | Good (`cosmic-text` + bundled TTF) | Native Chromium |
| Device-lost recovery | **Built-in seamless Software D2D fallback** | Panics/recreates `wgpu` surface | Recreates surface | Chromium GPU process crash recovery |
| Curved notch cutout & hit-test parity | **Single parametric path** | Manual mesh + custom Win32 subclass | Manual canvas + custom Win32 subclass | CSS `clip-path` (doesn't clip OS input!) |

### (d) Concrete Proposed Specification

- **Renderer Enum:** `enum ActiveRenderer { Gpu { warp: bool }, Software }` with `NOTCHI_RENDERER=software` override env var for debugging.
- **Target Ordering Rule (Mandatory for `Drop` soundness):** In `GpuTarget`, COM fields MUST be declared in order `_target: IDCompositionTarget`, `_visual: IDCompositionVisual`, `_dcomp: IDCompositionDevice`, `target_bmp`, `dc: ID2D1DeviceContext`, `swap: IDXGISwapChain1`, `ctx: ID3D11DeviceContext`, `d3d: ID3D11Device`.
- **Bitmap Caching & Eviction:** Key cached `ID2D1Bitmap`s by stable `u64` image ID (sprites pre-uploaded with `nearest = true`, album art with `nearest = false`); evict unused album-art bitmaps when `cache.len() > 32` or unused for `> 240` frames. Keep static mascot sprite sheets pinned.
- **Sprite Snap Rule:** Every `RenderPrimitive::SpriteBlit` snaps `(x * scale).round()` and `(y * scale).round()`, has **no `rotation_deg`** (discrete pixel-art frames + 1-px integer tremble instead — continuous rotation stays strictly on `ImageBlit` vinyl discs!), draws with `Matrix3x2::identity()` and `D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR`. On `125%`/`150%` DPI, snap closed `24×24` sprites to exact integer multiples (`24 px` / `48 px` / `72 px`) to avoid non-integer mixels.
- **Glass Mode:** Default `GlassMode::Smoke`. Optional `GlassMode::Acrylic` (Windows 10/11 `SetWindowCompositionAttribute`, expanded panel only). DXGI Desktop Duplication liquid glass explicitly deferred to post-v1 plugin/RFC.
- **Color & Text Antialias Contract:** `ColorRgba` in `RenderScene` is **straight** sRGB `[0.0..=1.0]`; `D2D1_COLOR_F` takes straight RGBA directly, while raw BGRA bitmap/DIB uploads premultiply once at bake time. Use `D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE` (never ClearType on transparent/layered surfaces!). Disable vertical text snapping (`snap_text = false`) *only* during marquee/scroll animation frames.

---

## §3. Dynamic `WM_NCHITTEST` Click-Through, Hover FSM & Click-to-Pin

### (a) Theoretical Proof

1. **Two-Stage Hit-Test Pipeline:**
   - **Stage 1 (OS Cross-Process Mask):** The `island` window's layered alpha bitmap contains `alpha = 1/255` strictly inside `HitTestRegion` (the curved notch silhouette + optional `HIT_MARGIN = 12 DIP` expansion *only* while expanded to make closing/resizing forgiving; `0 DIP` margin when closed so clicks right beside the concave shoulder hit browser tabs immediately!). Everywhere else, `alpha == 0`, so Windows routes clicks straight to Chrome/VS Code/Windows Terminal **without even invoking our `WndProc`**.
   - **Stage 2 (`WM_NCHITTEST` Refinement):** When a pointer event *does* hit an `alpha >= 1` pixel on `island`, `WM_NCHITTEST` converts screen `(x_px, y_px)` (`GET_X_LPARAM`/`GET_Y_LPARAM` — signed `i16` cast to `i32` for negative secondary monitor coordinates!) via `ScreenToClient` → divide by `dpi_scale` → query `HitTestRegion::contains(dip_pt)`:
     - Returns `HTCLIENT` if inside active silhouette/interactive region.
     - Returns `HTNOWHERE` (never `HTTRANSPARENT` and never `HTERROR` which beeps!) **strictly as a degenerate sub-frame race guard** — note `HTNOWHERE` does *not* pass clicks through to underlying apps; cross-process click-through comes **exclusively from `alpha == 0` in the layered mask**.
   - **Hit-Mask Update Rate Limiting (Shrink-Immediate Rule):** Updating `SoftTarget` DIB via `UpdateLayeredWindowIndirect` takes `~0.15 ms` for the closed pill dirty rect (`~360×44 DIP`) and `~0.6 ms` for the expanded panel. **On any transition toward a smaller silhouette (`Expanded -> Closed`, `Lyrics -> Notchi`, or popover dismiss), snap and push the shrinking `alpha = 1/255` hit-mask immediately on frame 0** so clicks beside the notch are never swallowed by a lagging mask! While *growing* (`Closed -> Expanded`), throttle mask pushes up to `30 Hz` (or `60 Hz` when dirty rect `< 250k px`), always unioning `prev ∪ cur`.
2. **Hover Expand/Collapse Reliability (`TME_LEAVE` Loss Bug):**
   - Win32's `TrackMouseEvent(TME_LEAVE)` fires `WM_MOUSELEAVE` **once** per arming, and is silently cancelled by `ReleaseCapture()`, modal popup menus (`TrackPopupMenu`), or rapid hit-mask shrinkage moving the window edge out from under a stationary cursor.
   - Therefore, our Hover FSM pairs **three** guarantees:
     1. Re-arm `TrackMouseEvent(TME_LEAVE)` on every `WM_MOUSEMOVE` when `!tracking_armed` and on `WM_LBUTTONUP` after `ReleaseCapture()`.
     2. Arm a lightweight `TIMER_LEAVE_CHECK` (`200 ms`) *only while `hovering == true`* (`0%` CPU when cursor is away!). It polls `GetCursorPos()` → `ScreenToClient` → `hit_mask.contains(pt)`. If outside, it synthesizes `pointer_left()`.
     3. Hysteresis thresholds: `hover_open_delay_ms = 140 ms` (prevents accidental pop-open while scrubbing browser tabs!), `hover_close_delay_ms = 280 ms` (forgiving brief diagonal cursor overshoot).
3. **Click-to-Pin & Non-Activating Interaction:**
   - Clicking the pin button (or middle-clicking the closed notch / pressing global hotkey) toggles `pinned = true`, suspending `hover_close_delay_ms` until unpinned, `Escape` (when focused), tray click, or hotkey toggle.
   - Because `island` carries `WS_EX_NOACTIVATE`, clicking lyric lines to seek, jumping to a terminal, or toggling tabs **never** steals focus from the user's editor.
   - **Keyboard Focus Opt-In (Settings API Key / Search Input):** When the user explicitly clicks a text input inside Settings, call `enable_temp_focus(hwnd)` (strips `WS_EX_NOACTIVATE`, calls `SetForegroundWindow(hwnd)` + `SetFocus(hwnd)` — allowed because we just handled `WM_LBUTTONDOWN`!). On `WM_ACTIVATE(WA_INACTIVE)`, `Escape`, `Enter`, or leaving the Settings tab, restore `WS_EX_NOACTIVATE` immediately.

### (b) Practical Proof

- **`toolbykien/NotchNeik` (`3a256b68`, MIT):**
  - `app/src/app/mod.rs:49-50` notes `WM_MOUSELEAVE = 0x02A3` wasn't found in `WindowsAndMessaging` — **verified in `windows 0.62.2`**: `WM_MOUSELEAVE` (`675u32`) IS exported in `Win32_UI_Controls`!
  - `app/src/app/mod.rs:115-117` (`TIMER_LEAVE_CHECK = 27`, `LEAVE_CHECK_MS = 200`), `:523-526` (`hovering`, `leave_check_armed`).
  - `app/src/app/messages.rs:251-252` explicitly documents "`ReleaseCapture()` can cancel `TME_LEAVE` on Windows", calling `self.track_leave()`.
  - `app/src/app/messages.rs:773-774`: documents not calling `TrackMouseEvent` when cursor was never inside (Windows emits immediate bogus `WM_MOUSELEAVE`).
  - `app/src/island.rs:13-20` (`MAX_SHOULDER = 22.0`, `HIT_MARGIN = 12.0`, sum `34` kept even so body edge lands on integer physical pixels at 150% DPI!).
- **`sk-ruban/notchi` (`main`, GPL-3.0):**
  - `notchi/notchi/Core/NotchHitTestView.swift` uses explicit tracking areas for expanded vs collapsed hover enter/exit separation.

### (c) Competing Alternatives Evaluated

| Criterion | **A. `alpha=1/255` Hit-Mask + `WM_NCHITTEST` + `TME_LEAVE` + 200 ms Leave Watchdog** *(Proposed)* | **B. Global `WH_MOUSE_LL` Cursor Hook** | **C. Continuous 60 Hz `GetCursorPos()` Polling** |
| :--- | :--- | :--- | :--- |
| Idle CPU overhead | **0.0%** (watchdog only armed while `hovering`) | Low, but wakes on *every* mouse move system-wide | Non-zero (~1–2% wakeups, hurts laptop C-states) |
| Risk of OS killing hook / game anti-cheat | **None** | **High** (`LowLevelHooksTimeout` drops hook; Vanguard/EAC flags `WH_MOUSE_LL`) | None |
| Browser tab click-through | **Exact pixel silhouette** | Needs style toggling (`tauri#15947`!) | Needs style toggling (`tauri#15947`!) |
| Handles `ReleaseCapture` / menu leave bugs | **Yes** (`200 ms` fallback timer) | Yes | Yes |

### (d) Concrete Proposed Specification

- Use `Win32_UI_Controls::WM_MOUSELEAVE` (no magic `0x02A3` constant).
- Always unpack `WM_NCHITTEST` / mouse coords via signed 16-bit extraction: `x = (lp.0 & 0xFFFF) as i16 as i32`, `y = ((lp.0 >> 16) & 0xFFFF) as i16 as i32` (handles monitors placed left/above primary with negative coordinates!).
- Closed notch: `hit_margin = 0.0 DIP` (exact curved silhouette — zero dead pixels eating Chrome tabs!).
- Expanded panel: `hit_margin = 12.0 DIP` around silhouette edge (matches NotchNeik's `MAX_SHOULDER + HIT_MARGIN = 34` even-integer rule at 150% DPI).
- Pin state + Hover hysteresis constants live in OS-agnostic `notchi-ui` (`OPEN_DELAY_MS = 140`, `CLOSE_DELAY_MS = 280`, `LEAVE_CHECK_MS = 200`).
- Zero `WH_MOUSE_LL` hooks anywhere in `notchi-win`.

---

## §4. `PerMonitorV2` DPI Scaling, Multi-Monitor Selection & Bezel Anchoring

### (a) Theoretical Proof

1. **DPI Contract:** Without `PerMonitorV2` in the PE manifest (resource ID `1`, type `24` = `RT_MANIFEST`), Windows applies DWM bitmap virtualization on mixed-DPI setups (e.g. 150% laptop + 100% external monitor), blurring pixel-art mascots and text and misreporting `GetWindowRect` in logical coordinates. With `PerMonitorV2`, all Win32 coordinates (`MONITORINFO.rcMonitor`, `rcWork`, `GetWindowRect`, `WM_NCHITTEST`, `UpdateLayeredWindowIndirect`) are strictly in **physical pixels**, while all `notchi-ui` layout and Direct2D draw calls use **DIPs** (`1 DIP = dpi / 96.0 px`).
2. **Surface Sizing & Zero-Jitter Anchoring:**
   - Pre-size both `island` and `visual` to the fixed maximum bounding box covering the largest expanded panel plus spring overshoot (`surf_w = ceil(MAX_PANEL_W_DIP * scale)`, `surf_h = ceil(MAX_PANEL_H_DIP * scale)`).
   - Center the notch horizontally inside the surface at `cx = surf_w / 2`, positioned on screen at:
     - `win_x = monitor.center_x() - surf_w / 2` (clamped inside `rcMonitor` horizontally only if `surf_w > monitor_width` on narrow portrait displays, with `cx` shifted accordingly so the notch stays centered on the monitor!),
     - `win_y = if work.top > rect.top && work.left <= rect.left && work.right >= rect.right { work.top } else { rect.top }` (automatically anchors *beneath* a top-docked taskbar instead of overlapping it!).
   - Because the `HWND` never moves or resizes during hover expand/collapse spring animation, DWM never flashes borders or re-allocates swap chains; the center stays locked on a single physical pixel while edges slide smoothly at sub-pixel precision.
3. **Display Hot-Plug & Reconnect Persistence:**
   - `HMONITOR` handles and `\\.\DISPLAYn` indices shuffle across driver resets and dock/undock cycles. Persist `MonitorChoice::Device { id: DeviceID, name: szDevice }` where `id` comes from `EnumDisplayDevicesW(..., EDD_GET_DEVICE_INTERFACE_NAME)`. If disconnected, temporarily fall back to `Primary` *without overwriting* the user's saved choice so it automatically snaps back on reconnect.
4. **Vblank-Locked Frame Pacing:**
   - Dedicated `notchi-frame-clock` thread sleeps at `0%` CPU on a `Condvar` when idle. When animating, it paces via `IDXGIOutput::WaitForVBlank` for the notch's current `HMONITOR` (60/120/144/240 Hz), falling back to `DwmFlush()` (RDP/virtual adapters), and finally a monotonic `std::thread::sleep` timer if 3 consecutive waits return in `< 0.15 * period` (non-blocking driver guard!). Supports an integer `divisor` (e.g., `2` or `4` for ambient grass sway/30fps mascot frames) so it sleeps `period * (skip - 0.5)` instead of waking on every vblank.

### (b) Practical Proof

- **`toolbykien/NotchNeik` (`3a256b68`, MIT):**
  - `app/res/notchneik.manifest`: declares `<dpiAware>true/pm</dpiAware>`, `<dpiAwareness>PerMonitorV2</dpiAwareness>`, `<activeCodePage>UTF-8</activeCodePage>`, `<heapType>SegmentHeap</heapType>`, `<supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>` (Win10/11), and `level="asInvoker"`.
  - `app/src/platform/window.rs:404-429` (`MonitorInfo::top()` top-taskbar logic, `scale()` = `dpi / 96.0`), `:465-499` (`EDD_GET_DEVICE_INTERFACE_NAME` `monitor_id`), `:501-535` (`pick_monitor` preserving disconnected choice), `:560-912` (`FrameClock` with `IDXGIOutput::WaitForVBlank` → `DwmFlush` → Timer fallback + `divisor` nap + `pending` coalescing flag!).
  - `app/src/app/messages.rs:438-441` (`WM_DISPLAYCHANGE | WM_DPICHANGED | WM_SETTINGCHANGE` calling `refresh_monitor()`).

### (c) Competing Alternatives Evaluated

| Criterion | **A. `PerMonitorV2` + Fixed-Max Surface + `DeviceID` + `FrameClock` (VBlank→DWM→Timer)** *(Proposed)* | **B. Dynamic `SetWindowPos` Resize Every Spring Frame** | **C. `System` DPI Aware + `WM_TIMER(16ms)`** |
| :--- | :--- | :--- | :--- |
| Mixed-DPI sharpness (100% + 150%) | **Razor-sharp native pixels** | Sharp | **Blurry bitmap upscaling** |
| Spring animation smoothness | **Zero jitter / zero swap-chain resize** | Heavy DWM re-allocation, right-edge shimmer | Coarse `15.6 ms` timer jitter (bad on 120/144 Hz) |
| Top-edge taskbar compatibility | **Yes** (`work.top > rect.top`) | Needs custom clamp | No |
| Laptop monitor dock/undock | **Auto-restores saved display** | Loses monitor on `\\.\DISPLAYn` rename | Falls back blindly |

### (d) Concrete Proposed Specification

- Manifest MUST declare `PerMonitorV2` + `UTF-8` activeCodePage + `SegmentHeap` + `Win10/11 supportedOS` + `asInvoker` (`uiAccess="false"`).
- Call `SetProcessDpiAwarenessContext` defensively at startup only as fallback guard if manifest is absent in test harnesses.
- On `WM_DPICHANGED`: re-read `GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI)` (note: handle `WM_DPICHANGED` returning `LRESULT(0)` — do *not* accept Windows' `lParam` suggested rect directly, because our window must re-anchor symmetrically to `monitor.center_x()` and `monitor.top()`!). Also rebuild `GpuTarget` swap chain buffers + `target_bmp` and clear `IDWriteTextLayout` caches when DPI changes.
- On `WM_DISPLAYCHANGE` / `WM_SETTINGCHANGE` (e.g., taskbar moved/auto-hide toggled): re-run `pick_monitor` and notify `FrameClock::set_monitor(hmon)`.
- On `Visual` window `WM_DPICHANGED`: return `LRESULT(0)` immediately (`island` dictates `visual`'s bounds).
- `FrameClock` coalesces queued frames via `pending: AtomicBool` so a slow frame never floods the Win32 message queue.
- **Monitor Selection Scope (v1):** Ship `Primary` + stable `DeviceID`-pinned monitors only; defer `Follow Cursor` to post-v1 to avoid DPI/DXGI/`FullscreenWatcher` thrashing while crossing monitors.

---

## §5. Fullscreen Game & Video Auto-Hide

### (a) Theoretical Proof

When a game, video player, or presentation covers the **notch's monitor**, the notch MUST hide (`SW_HIDE` on both `island` and `visual`, parking animations to `0%` CPU). **Critically**, on multi-monitor setups, a fullscreen video on Monitor 2 MUST *not* hide the notch on Monitor 1 where the user is coding!

Combining 4 signals gives complete, event-driven coverage with zero busy polling:
1. **Shell AppBar Notification (`SHAppBarMessage(ABM_NEW)` on `helper`):** Receives `ABN_FULLSCREENAPP` immediately on browser F11, YouTube fullscreen, VLC, MPC-HC, and borderless games — **without** ever calling `ABM_SETPOS` (so it reserves zero desktop work area!). Because `ABN_FULLSCREENAPP` covers F11, we do *not* install high-frequency `EVENT_OBJECT_LOCATIONCHANGE` hooks when AppBar registration succeeds (those wake the UI thread `200–334×/s` on mouse/caret moves in Chromium!).
2. **`EVENT_SYSTEM_FOREGROUND` Out-of-Context WinEvent Hook:** Detects alt-tabbing into/out of fullscreen apps and triggers Z-order refresh (`HWND_TOPMOST`) when returning to non-fullscreen windows.
3. **Foreground Bounds & `SHQueryUserNotificationState` (`QUNS`) Rule:**
   - Ignore shell/desktop classes (`#32769`, `Progman`, `WorkerW`, `Shell_TrayWnd`, `Shell_SecondaryTrayWnd`, `ForegroundStaging`, `MultitaskingViewFrame`, `XamlExplorerHostIslandWindow`) and our own PID.
   - `QUNS_PRESENTATION_MODE`: always hide.
   - `fg.covers` (`IsWindowVisible && !IsIconic && GetWindowRect ⊇ rcMonitor && !is_ordinary_window` where ordinary = has `WS_CAPTION | WS_THICKFRAME` or `IsZoomed`): hide and record `culprit = fg`.
   - `fg.spans && fg.on_island_monitor && quns ∈ {QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_BUSY}`: hide (handles fullscreen apps keeping window styles/borders without hiding the other monitor!).
   - **Multi-monitor `culprit` tracking:** If focus moves to Monitor 2 while `culprit` remains covering Monitor 1, keep Monitor 1's notch hidden until `culprit` receives `EVENT_OBJECT_HIDE`/`EVENT_OBJECT_DESTROY` (per-thread hook on *culprit only*, max 1–2 threads) or moves off Monitor 1.
4. **Recovery Hooks:** Re-register AppBar on `RegisterWindowMessageW("TaskbarCreated")` (Explorer crash/restart); run a low-frequency fallback recheck (`2000 ms` *only while `fullscreen == true`*) because `QUNS_BUSY` can stick briefly after exiting a game over a maximized browser; pause animations on `WM_WTSSESSION_CHANGE(WTS_SESSION_LOCK)`.

### (b) Practical Proof

- **`toolbykien/NotchNeik` (`3a256b68`, MIT):**
  - `app/src/services/fullscreen.rs:1-24` (documents `200–334/s` `EVENT_OBJECT_LOCATIONCHANGE` wakeup measurement when AppBar is absent vs AppBar eliminating it), `:50-61` (`SHELL_CLASSES`), `:212-223` (`on_taskbar_created` AppBar re-registration), `:265-288` (`ABM_NEW`/`ABM_REMOVE` without `ABM_SETPOS`), `:423-449` (`wanted_hooks` monitoring culprit `DESTROY..=HIDE`), `:552-583` (`evaluate` exact `QUNS` + `spans` + `covers` + `culprit` multi-monitor rule).
- **`sk-ruban/notchi` (`main`, GPL-3.0):**
  - `notchi/notchi/Core/FullScreenDetector.swift:12-43` establishes the same per-display semantic (a fullscreen app on another screen must not hide the active notch).

### (c) Competing Alternatives Evaluated

| Criterion | **A. AppBar + `EVENT_SYSTEM_FOREGROUND` + `SHQueryUserNotificationState` + `culprit` bounds** *(Proposed)* | **B. 250 ms Timer Polling `GetForegroundWindow` + `QUNS`** | **C. `QUNS` Alone** |
| :--- | :--- | :--- | :--- |
| Multi-monitor correctness | **Yes** (`culprit` + `spans` per monitor) | Yes (if bounds checked) | **Broken** (system-wide flag hides all monitors!) |
| Idle CPU / battery | **0.0%** (event-driven; recheck only while hidden) | Constant 4 Hz wakeups | 0.0% |
| Reaction latency (F11 / Alt+Tab) | **< 16 ms** | Up to 250 ms flash | Variable / stale |
| Handles Explorer restart | **Yes** (`TaskbarCreated`) | Yes | Yes |
| Handles borderless games closing without fg change | **Yes** (`DESTROY`/`HIDE` hook on culprit) | Yes | No |

### (d) Concrete Proposed Specification

- Register `helper` as AppBar (`ABM_NEW`, `uCallbackMessage = WM_APP_APPBAR`; never `ABM_SETPOS`; clean up with `ABM_REMOVE` on `Drop`).
- Install global `SetWinEventHook(EVENT_SYSTEM_FOREGROUND, ..., WINEVENT_OUTOFCONTEXT)`.
- Only attach `EVENT_OBJECT_LOCATIONCHANGE` (scoped to foreground `pid/tid`) if `SHAppBarMessage(ABM_NEW)` fails. Always attach `EVENT_OBJECT_DESTROY..=EVENT_OBJECT_HIDE` to `culprit` only.
- Honor user setting `fullscreen_hide: bool` (default `true`); expose manual tray toggle "Temporarily Show / Pause Auto-Hide".

---

## §6. Terminal & IDE Window Jump-to-Focus

### (a) Theoretical Proof

Agent hook events (Antigravity / OpenCode) carry session `cwd`, optional `agent_pid` (ancestor PID captured at hook dispatch), and provider name — *not* an `HWND`. Clicking a session card's **Jump to Window** button must reliably focus the owning terminal, VS Code, Antigravity IDE, or browser window without hanging our UI thread or triggering AV heuristics.

1. **Snapshot & Ancestor Walk (O(N), `< 1 ms`):**
   - Execute on a short-lived worker thread `notchi-focus` (never UI thread, so COM/UIA never stalls animations!).
   - Call `CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)` + `Process32FirstW`/`Process32NextW` (typically 180–350 processes; `< 0.5 ms`, zero handles leaked via RAII guard).
   - Build `pid -> ppid` map; if `agent_pid` is known and alive, walk ancestors (max depth `16` with cycle guard!) collecting `(pid, depth)`. Note ConPTY/Windows Terminal caveat: CLI agents frequently descend from `OpenConsole.exe` or `wslhost.exe`, whose GUI window belongs to `WindowsTerminal.exe` rather than the direct ancestor PID.
2. **Window Enumeration & Scoring (`EnumWindows`):**
   - Filter: `IsWindowVisible && GetWindow(GW_OWNER).is_null() && (exstyle & WS_EX_TOOLWINDOW == 0) && pid != current_pid && DWMWA_CLOAKED == 0` (skips UWP suspended/other-virtual-desktop windows; note we allow cloaked only as low-score fallback so switching virtual desktops isn't silently broken if user specifically wants it).
   - Never call `SendMessageW` during enumeration (hangs if any app is frozen!); use `GetWindowTextW` (reads shared kernel/caption buffer directly without cross-thread wait unless hung — guard `AttachThreadInput` with `IsHungAppWindow`!).
   - Deterministic scoring table:
     - Known GUI host process (`antigravity`, `code`, `cursor`, `windowsterminal`, `opencode`, `wezterm-gui`, `alacritty`, `kitty`, `pwsh`, `powershell`, `cmd`, plus shared `BROWSER_STEMS = ["chrome", "msedge", "microsoftedge", "brave", "opera", "firefox", "vivaldi", "zen", "arc", "librewolf", "waterfox", "floorp"]` imported from `notchi-protocol`!).
     - Strip invisible Unicode format chars (`\u{200b}`, `\u{200c}`, `\u{200d}`, `\u{feff}` — e.g. `"Microsoft\u{200b} Edge"`) via shared `strip_invisible_format_chars()` before title matching!
     - **`+1000 - depth*10`:** exact PID match in ancestor chain (**Antigravity only** — captured on `SessionStart` or first event after daemon `started_ms` rotation! For **OpenCode V2 shared daemon**, `agent_pid` is `None` because daemon `process.pid` does not descend from the user's terminal/IDE, so scoring uses `cwd` leaf + `workspace_paths` + title + host stem instead!).
     - `+400`: executable stem matches provider expected host (e.g., `antigravity` for Antigravity, `windowsterminal`/`code`/`opencode` for OpenCode).
     - `+300`: case-insensitive window title contains `cwd` folder leaf name (word-boundary preferred).
     - `+150`: title contains full repo/workspace name or provider token.
     - Optional UIA tab selection (`CUIAutomation` `UIA_TabItemControlTypeId` on worker thread with COM MTA) for `WindowsTerminal.exe` multi-tab sessions and browser YouTube tab jumping (`"Playing audio"` / `"đang phát âm thanh"` + title match), **strictly on explicit user click**, enforcing `ConnectionTimeout <= 400 ms`, `TransactionTimeout <= 400 ms`, and `UIA_CacheRequest` (batching `Name` + patterns to avoid `O(tabs)` IPC stalls!).
3. **Windows Foreground Lock Mitigation Ladder:**
   - Windows restricts `SetForegroundWindow` unless the calling process received the last user input event, is foreground, or was granted permission. Because Jump-to-Focus runs directly from a user click (`WM_LBUTTONDOWN` on `island`), resolve the winning `(target_hwnd, target_pid)` **first** (`< 1 ms` `Toolhelp32` + `EnumWindows`), avoiding over-broad `ASFW_ANY`:
   - Execute strictly in order:
     1. On UI thread (inside click handler, before spawning UIA/restore worker): call **`AllowSetForegroundWindow(target_pid)`** strictly scoped to the winning process (`NotchNeik/app/src/platform/instance.rs:28` precedent — never `ASFW_ANY`!).
     2. On worker thread: if `IsIconic(hwnd)`, call `ShowWindowAsync(hwnd, SW_RESTORE)`.
     3. Call `SetForegroundWindow(hwnd)`. If `GetForegroundWindow() == hwnd`, **done**.
     4. If still not foreground and `!IsHungAppWindow(fg_hwnd)` and `!IsHungAppWindow(hwnd)`: acquire `cur_tid = GetCurrentThreadId()`, `fg_tid = GetWindowThreadProcessId(fg_hwnd)`, call `AttachThreadInput(cur_tid, fg_tid, true)`, `BringWindowToTop(hwnd)`, `SetForegroundWindow(hwnd)`, and **unconditionally** `AttachThreadInput(cur_tid, fg_tid, false)`.
     5. If still refused (e.g., UIPI Admin window): call `FlashWindowEx(FLASHW_ALL | FLASHW_TIMERNOFG, count = 3)` and emit `FocusOutcome::FlashedFallback` so the UI shows a brief subtle tooltip (`"Elevated window — highlighted in taskbar"`). **Never** synthesize fake `Alt` (`VK_MENU`) keystrokes via `keybd_event`/`SendInput` (pops app menu bars and triggers EDR heuristics!).

### (b) Practical Proof

- **`toolbykien/NotchNeik` (`3a256b68`, MIT):**
  - `app/src/platform/shell.rs:404-475` (`desktop_windows`, `describe` checking `GW_OWNER`, `WS_EX_TOOLWINDOW`, `DWMWA_CLOAKED`, `process_identity` using `QueryFullProcessImageNameW(PROCESS_QUERY_LIMITED_INFORMATION)`), `:241-297` (`select_browser_tab` using `CUIAutomation`, `ShowWindowAsync(SW_RESTORE)`, `SetForegroundWindow` on background thread `notchneik-tab`).
  - `app/src/platform/instance.rs:28-31` (`AllowSetForegroundWindow(pid)` scoped to target PID rather than `ASFW_ANY`).
  - `core/src/media/nowplaying.rs:384` (Edge `\u{200b}` zero-width space in window title) and `core/src/media/timeline.rs:68` (Zen browser).
- **Ecosystem Evidence:**
  - `deepseek-ai/deepseek-harness/discussions/11166` (2026) & `e-dream-ai/client/issues/663` (2026-06-14): empirically document `SetForegroundWindow` silent failures under Windows 11 foreground lock, confirming UIPI/background calls only flash the taskbar without proper user-input-context `AllowSetForegroundWindow` + fallback ladder.

### (c) Competing Alternatives Evaluated

| Criterion | **A. `Toolhelp32` + `EnumWindows` + Scored Match + Bounded Foreground Ladder** *(Proposed)* | **B. Title-Only `FindWindowW` / `EnumWindows`** | **C. `keybd_event(VK_MENU)` Alt-Trick + `SetForegroundWindow`** |
| :--- | :--- | :--- | :--- |
| Multi-window same-project accuracy | **High** (PID ancestor chain breaks ties on Antigravity; `cwd`+title on OpenCode V2) | Ambiguous (fails on duplicate titles) | Same ambiguity |
| ConPTY / Windows Terminal tabs | **Handles via `WindowsTerminal` + bounded UIA tab match** | Misses hidden tab titles | Misses hidden tab titles |
| Hung-window deadlock risk | **None** (worker thread + `IsHungAppWindow` guard + 400 ms UIA timeout + no `SendMessageW`) | Low | Medium |
| EDR / AV / UX safety | **Clean** (no synthetic keystrokes; scoped `target_pid`; no background UIA) | Clean | **Poor** (activates menu bars, flagged by EDRs) |

### (d) Concrete Proposed Specification

- Expose trait method `PlatformHost::focus_session_window(&self, req: FocusRequest) -> FocusOutcome` where `FocusRequest { provider, cwd: Option<PathBuf>, agent_pid: Option<u32>, title_hints: Vec<String> }`.
- `MAX_FOCUS_IN_FLIGHT = 4` (matches NotchNeik's thread cap pattern so repeated clicks can't pile up threads).
- Browser media click-to-focus reuses the same `EnumWindows` + `pick_tab_index` (supporting English `"playing audio"`, `"audio playing"`, `"sound playing"`, Vietnamese `"đang phát âm thanh"`, Spanish `"reproduciendo audio"`). Keep `UiaVideoIdResolver` strictly **opt-in OFF** (Akamai Dec 2024 EDR heuristic warning).
- `Win32_System_Diagnostics_ToolHelp` is verified present in `windows 0.62.2` (`CreateToolhelp32Snapshot`, `Process32FirstW`, `Process32NextW`, `PROCESSENTRY32W`).

---

## §7. Supporting Win32 Services

### (a) Theoretical Proof & (b) Practical Proof & (d) Proposed Specification

| Service | Win32 API Contract (Theoretical) | Practical Proof (`NotchNeik` `3a256b68` / Microsoft Docs) | Proposed Spec |
| :--- | :--- | :--- | :--- |
| **DPAPI Secret Storage** | `CryptProtectData` / `CryptUnprotectData` encrypts blobs bound to the current Windows user's DPAPI master key (NOT `CRYPTPROTECT_LOCAL_MACHINE`, which lets *any* local user decrypt!). `CRYPTPROTECT_UI_FORBIDDEN` guarantees zero blocking modal prompts. Free output via `LocalFree`, zeroize plaintext buffer with `ptr::write_volatile` before drop. | `app/src/musichub_window/sp_auth.rs:146-165` & `yt_auth.rs:69-88` (`CRYPTPROTECT_UI_FORBIDDEN`, `CRYPT_INTEGER_BLOB`, `LocalFree`); Microsoft Learn `nf-dpapi-cryptprotectdata` (2026-05-15). | Store optional LLM emotion API key encrypted as `%LOCALAPPDATA%\NotchiWin\secrets.dpapi` (base64 or raw blob) with domain-separated entropy `b"NotchiWin.Secrets.v1"`. Plaintext never written to logs, JSON config, or git. |
| **Tray Icon** | `Shell_NotifyIconW(NIM_ADD)` with `NIF_ICON | NIF_MESSAGE | NIF_TIP`, `uCallbackMessage = WM_APP_TRAY`. `LoadImageW(..., IMAGE_ICON, SM_CXSMICON, SM_CYSMICON, ...)` picks exact 16–24 px ICO frame (sharper than `LoadIconW`'s 32 px downscale). `TrackPopupMenu(TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY)` requires `SetForegroundWindow(helper)` before and `PostMessageW(helper, WM_NULL, 0, 0)` after so clicking outside dismisses it; restore `prev` foreground HWND after. Re-add on `RegisterWindowMessageW("TaskbarCreated")`! | `app/src/platform/tray.rs:16-55` (`Tray::add`/`remove` with `SM_CXSMICON`), `:145-164` (`show_menu` foreground save/restore + `WM_NULL`); `app/src/app/mod.rs:60` (`TIMER_TRAY` retry if Explorer busy at boot). | Menu items: Open/Pin Notch, Lyrics Toggle, Jump to Last Session, Settings…, Pause Fullscreen Hide, Start with Windows (checked), Quit. Retry `NIM_ADD` every `2 s` (up to 30×) if shell not ready at logon. |
| **Global Hotkey** | `RegisterHotKey(helper_hwnd, id, MOD_NOREPEAT | mods, vk)` delivers `WM_HOTKEY` cleanly from kernel with **zero** `WH_KEYBOARD_LL` overhead or anti-cheat flags. Dedicated lightweight `notchi-hotkeys` thread (or `helper` window directly since `helper` never blocks!) handles registration & `250 ms` debounce. | `app/src/services/hotkey.rs:10-17, 108-145, 210-225` (`MOD_NOREPEAT`, conflict probing, `250 ms` debounce). NotchNeik only adds `WH_KEYBOARD_LL` for `PrtSc` screenshots — **we do NOT take screenshots**, so NO `WH_KEYBOARD_LL`! | Default hotkey: `Ctrl+Alt+N` (toggle expand/pin), optional `Ctrl+Alt+L` (toggle lyrics tab), user-configurable with live conflict status dot (`Available` / `Occupied`). |
| **Autostart Registry** | Write quoted absolute exe path (`"C:\...\notchi-win.exe" --autostart`) to `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value `"NotchiWin"`. **Windows 10/11 Caveat:** Task Manager's Startup tab writes disabled state to `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run` (odd byte 0, e.g. `0x03`), leaving `Run` intact! Must read/set/heal 12-byte `[0x02, 0, ...]` enabled marker. | `app/src/platform/autostart.rs:7-11, 32-155` (`RUN_KEY`, `APPROVED_KEY`, `APPROVED_ENABLED = [0x02, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]`, `heal()` rewriting moved exe path). | Run registry reads/writes on a background thread (`notchi-autostart`) so UI never stalls; auto-heal exe path on startup *only* if autostart is currently enabled. Offer clean removal on `--uninstall`. |
| **Notification Chimes** | `PlaySoundW(alias, None, SND_ALIAS | SND_ASYNC | SND_NODEFAULT)` respects Windows volume mixer & Quiet Hours/DND natively without initializing WASAPI streams or bundling audio decoders (`symphonia` avoided!). Optional embedded tiny PCM WAV played via `SND_MEMORY | SND_ASYNC | SND_NODEFAULT` (`'static` slice). | `app/src/services/sound.rs:9-15` (`Notification.Reminder` → fallback `SystemNotification`). | Map Notchi events: `WaitingPermission` → `Notification.Reminder` (fallback `SystemNotification`), `SessionError` → `SystemHand`, `TaskComplete` → subtle embedded chime or `Notification.Default`, gated by `sound_enabled` + per-event cooldown (`≥ 1500 ms`). |
| **Single-Instance** | Named mutex `Local\NotchiWinSingleton` (per-session namespace, avoids colliding across Fast User Switching). Second launch sends `WM_APP_REMOTE` via `FindWindowW(HELPER_CLASS)` + `SendMessageTimeoutW(SMTO_ABORTIFHUNG, 2000)` to reveal notch / pass `--quit` / `--uninstall`. | `app/src/platform/instance.rs:23-69`, `AptatoX/notchi-for-windows/windows/app.py:21` (`Local\NotchiWindowsSingleton`). | Single-instance lock enforced before starting IPC server or window creation; `--uninstall` cleans autostart, hooks, OpenCode plugin, and exits running instance within `3 s`. |

### (c) Competing Alternatives Evaluated (Secrets & Audio)

| Area | **Proposed** | **Alternative 1** | **Alternative 2** |
| :--- | :--- | :--- | :--- |
| Secrets | **DPAPI (`CryptProtectData`)** — zero extra crates, OS-native user key, instant | Windows Credential Manager (`CredWriteW`) — 2560-byte blob limit, exposes entry name in UI | Plaintext TOML/JSON — **REJECTED (security flaw)** |
| Hotkey | **`RegisterHotKey` only (`MOD_NOREPEAT`)** — zero hook overhead | `WH_KEYBOARD_LL` — anti-cheat risk, `LowLevelHooksTimeout` stalls | None — worse UX |
| Chimes | **`PlaySoundW` (`SND_ALIAS` / `SND_MEMORY`)** — 0 KB decoder overhead | `rodio` / `cpal` / `symphonia` — adds MBs + WASAPI init overhead | Silent only — misses permission alerts |

---

## §8. Linux → `x86_64-pc-windows-gnu` Cross-Compilation Compatibility

### (a) Theoretical Proof

On Ubuntu 24.04 with `rustc 1.100.0`, `x86_64-pc-windows-gnu` traditionally failed when crates required static MSVC `.lib` archives (`WebView2LoaderStatic.lib`) or missing MinGW import libraries (`libdcomp.a`).

In `microsoft/windows-rs` (`windows = "0.62.2"`, tag `71`, edition 2021, MSRV `1.82`), the `windows-link = "0.2.1"` crate emits:
```rust
#[link(name = $library, kind = "raw-dylib", modifiers = "+verbatim")]
```
on all non-x86 Windows targets (`x86_64` and `aarch64`). Rust's built-in `raw-dylib` generates PE import table entries **without needing prebuilt MinGW `.a` import libraries**, though **`rustc` still shells out to `x86_64-w64-mingw32-dlltool` + `as`** from `binutils-mingw-w64-x86-64` (`rust-lang/rust#103939`, `#140704`). Combined with `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` + explicit `LoadLibraryExW` for `dcomp.dll` and `user32.dll`, every Win32/WinRT API in this RFC loads strictly from System32 on Windows 10/11.

### (b) Practical Proof

- Local VM verified: `rustc 1.100.0 (0ef1bc386 2026-11-09)`; currently only `x86_64-unknown-linux-gnu` target installed (`rustup target add x86_64-pc-windows-gnu` + Ubuntu 24.04 `gcc-mingw-w64-x86-64` + `binutils-mingw-w64-x86-64 2.41.90.20240122` required at Milestone 0).
- Verified `microsoft/windows-rs` tag `71` (`Cargo.toml` & `crates/libs/link/src/lib.rs`): `windows = "0.62.2"` uses `windows-link = "0.2.1"` with `raw-dylib` `+verbatim`; `anomalyco/rune#1128` (Nov 2026) verified Ubuntu 24.04 `binutils 2.41.90` produces valid PE32+ import descriptors.
- **M0 Empirical Spike Rule:** Before locking `=0.62.2` vs `=0.58.0`, Milestone 0 compiles a skeleton exercising `Media_Control`, `Storage_Streams`, `DirectComposition`, `Direct2D`, `DirectWrite`, `Win32_Security_Cryptography`, `Win32_Security_Authorization`, `Win32_UI_Controls::WM_MOUSELEAVE`, `Win32_Foundation::LocalFree`, and `ring = "=0.17.14"`, verifying via `x86_64-w64-mingw32-objdump -p`: zero empty DLL descriptors, zero `libwinpthread-1.dll`/`libgcc_s_seh-1.dll`/`libstdc++-6.dll` imports. Pass → lock **`=0.62.2`**; any `dlltool`/WinRT churn → fall back immediately to **`=0.58.0`** (`windows-targets 0.52.6`, `const WM_MOUSELEAVE: u32 = 0x02A3;`).
- **MinGW Thread Model Alignment:** Prefer `gcc-mingw-w64-x86-64-win32` if `ring = "=0.17.14"` compiles cleanly without pthread symbols; otherwise use `-posix` with `-Wl,-Bstatic -lwinpthread -Wl,-Bdynamic` so **zero `libwinpthread-1.dll`** leaks into the PE import table.
- Verified `embed-resource = "=3.0.12"` cross-compiles `.rc` + `.manifest` + `.ico` on Linux using `x86_64-w64-mingw32-windres` (Fedora Magazine 2026-12-09 & `sasselin/tcanvas` 2026-11-14).
- Verified `webview2-com-sys` (`lib.rs/crates/webview2-com-sys`): **BANNED** — ships MSVC-only 11 MB `WebView2LoaderStatic.lib`.

### (c) Competing Alternatives Evaluated (`windows` crate version)

| Criterion | **`windows = "=0.62.2"` (tag `71`)** *(M0 Primary)* | **`windows = "=0.58.0"`** *(M0 Fallback / NotchNeik)* | **`windows = "0.101.0"` (tag `101`, 2026-11-30)** |
| :--- | :--- | :--- | :--- |
| Edition / MSRV | Edition 2021 / MSRV `1.82` | Edition 2021 / MSRV `1.70` | Edition 2024 / MSRV `1.85–1.95` |
| GNU Linking | `raw-dylib` via `dlltool` + `as` (`rune#1128`) | Prebuilt `windows-targets 0.52.6` `.a` libs | `raw-dylib` |
| Ecosystem stability / docs | **High** (14+ months battle-tested) | High, older | **Low** (brand-new 1-month-old crate split churn) |
| Exports `WM_MOUSELEAVE` | **Yes** (`Win32_UI_Controls`) | In `Win32_UI_Controls` / or `const 0x02A3` | Changed namespaces |

### (d) Concrete Proposed Feature Table (`notchi-win` `Cargo.toml`)

```toml
[target.'cfg(windows)'.dependencies]
windows = { version = "=0.62.2", features = [ # or "=0.58.0" if M0 spike falls back
    "Foundation",
    "Foundation_Numerics",
    "Media_Control",                      # SMTC (coordinated with arch-media)
    "Storage_Streams",                    # SMTC thumbnail streams (coordinated with arch-media)
    "Win32_Foundation",                   # HWND, RECT, LocalFree (verified line 38 in windows 0.62.2)
    "Win32_Graphics_Direct2D",
    "Win32_Graphics_Direct2D_Common",
    "Win32_Graphics_Direct3D",
    "Win32_Graphics_Direct3D11",
    "Win32_Graphics_DirectComposition",
    "Win32_Graphics_DirectWrite",
    "Win32_Graphics_Dwm",
    "Win32_Graphics_Dxgi",
    "Win32_Graphics_Dxgi_Common",
    "Win32_Graphics_Gdi",
    "Win32_Media_Audio",                  # PlaySoundW
    "Win32_Security",
    "Win32_Security_Authorization",       # ConvertStringSecurityDescriptorToSecurityDescriptorW (ipc.json / secrets DACL)
    "Win32_Security_Cryptography",        # DPAPI CryptProtectData / CryptUnprotectData
    "Win32_Storage_FileSystem",           # CreateFileW FILE_SHARE_READ|WRITE|DELETE (transcript tailing)
    "Win32_Storage_Packaging_Appx",       # GetApplicationUserModelId (optional PWA/IDE id)
    "Win32_System_Com",                   # CoInitializeEx / UIA
    "Win32_System_Com_StructuredStorage", # PROPVARIANT / IPropertyStore
    "Win32_System_Diagnostics_ToolHelp",  # CreateToolhelp32Snapshot / Process32FirstW
    "Win32_System_LibraryLoader",         # GetModuleHandleW / LoadLibraryExW
    "Win32_System_Registry",              # HKCU Run / StartupApproved
    "Win32_System_RemoteDesktop",         # WTSRegisterSessionNotification
    "Win32_System_Threading",             # OpenProcess / QueryFullProcessImageNameW / Mutex
    "Win32_UI_Accessibility",             # SetWinEventHook / CUIAutomation
    "Win32_UI_Controls",                  # WM_MOUSELEAVE (verified line 11518!)
    "Win32_UI_HiDpi",                     # GetDpiForMonitor / MDT_EFFECTIVE_DPI
    "Win32_UI_Input_KeyboardAndMouse",    # TrackMouseEvent / RegisterHotKey / GetKeyState
    "Win32_UI_Shell",                     # Shell_NotifyIconW / SHAppBarMessage / SHQueryUserNotificationState
    "Win32_UI_Shell_Common",
    "Win32_UI_Shell_PropertiesSystem",    # SHGetPropertyStoreForWindow
    "Win32_UI_WindowsAndMessaging",       # CreateWindowExW / UpdateLayeredWindowIndirect / EnumWindows
] }
windows-core = "=0.62.2" # matches windows version

[target.'cfg(windows)'.build-dependencies]
embed-resource = "=3.0.12"
```
*(Add `Win32_System_Pipes` only if the Council rejects single loopback HTTP `M5.3` in Round 3B.)*

- **Explicitly Banned:** `webview2-com`, `webview2-com-sys`, `wry`, `tao`, `winapi` (legacy), `openssl-sys`, `aws-lc-sys`, `tokio`.
- **Linker/PE & Subsystem Note (Amended Round 3A):** `notchi-win.exe` uses `#[windows_subsystem = "windows"]` (release builds). Following peer review (`arch-agents` C1.1, `arch-media` 1.5, `arch-ui`), **`arch-win32` withdraws reusing GUI-subsystem `notchi-win.exe` for hot Antigravity hooks** (static D2D/D3D11/COM imports add ~10–35 ms loader tax per step AND interactive `cmd.exe` piping detaches stdout!). Support shipping pure-`std` console-subsystem **`notchi-hook.exe`** (`WINDOWS_CUI`, `< 1 MiB`, `VERSIONINFO` embedded, zero GUI/COM/TLS imports) explicitly side-by-side in the release archive (never dropped from an embedded blob!) — with Gate 4 `objdump -p` validating **both** binaries.
- **Panic-Free Callback Rule (under `panic = "abort"`):** Because `[profile.release]` sets `panic = "abort"`, `std::panic::catch_unwind` compiles to a **no-op** in release builds! Every `extern "system"` callback (`WndProc`, `EnumWindows`, `WinEventProc`, WinRT async handlers) MUST be **panic-free by construction** (`#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)]`), returning safe Win32 defaults (`DefWindowProcW`, `TRUE`, `E_FAIL`).
- **Action Item for M0 (`arch-sec-qa`):** Run the `=0.62.2` vs `=0.58.0` + `gcc-win32` vs `gcc-posix` `objdump -p` verification script on Ubuntu 24.04 (note: `LocalFree` confirmed in `Win32_Foundation:38` and `WM_MOUSELEAVE` in `Win32_UI_Controls:11518` of `0.62.2`).

---

## §9. Unified Interface Contract (`notchi-ui` ↔ `notchi-win`)

To guarantee `notchi-ui` stays **100% OS-agnostic and Linux-testable** while `notchi-win` stays a thin `#[cfg(windows)]` shell:

### (a) Geometry & Coordinate Space Contract
- **All `RenderScene` and `HitTestRegion` coordinates are in DIPs** relative to the fixed-max surface origin `(0.0, 0.0)`:
  - Horizontal center of the notch silhouette is `surface.center_x_dip = surface.width_dip * 0.5`.
  - Top bezel anchor is `y = 0.0` (flush with `monitor.top()`).
- **`SurfaceGeometry`** (computed by `notchi-win` on DPI/monitor change, passed into `notchi-ui`):
  ```rust
  #[derive(Clone, Copy, Debug, PartialEq)]
  pub struct SurfaceGeometry {
      pub width_dip: f32,      // e.g., max_expanded_w_dip + 2 * (MAX_SHOULDER + HIT_MARGIN)
      pub height_dip: f32,     // e.g., max_expanded_h_dip + HIT_MARGIN
      pub dpi_scale: f32,      // dpi / 96.0 (1.0, 1.25, 1.5, 2.0, ...)
      pub monitor_w_dip: f32,  // active monitor width in DIPs (for 1366x768 adaptive collapse!)
      pub monitor_h_dip: f32,
  }
  ```

### (b) Canonical `notchi-protocol` Contract (`RenderScene`, `HitTestFrame`, `TextMeasurer`)
All shared geometry and scene DTOs live in **`notchi-protocol`** (zero Win32 `HT*` constants escaping `notchi-win`):
```rust
/// Canonical silhouette using EXACT circular concave top arcs (0.00 px drift between D2D ArcTo & hit-mask!).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NotchSilhouette {
    pub rect: Rect,        // main body bounding box (top-center anchored; excludes ears)
    pub top_radius: f32,   // concave ear flare: 6.0 closed, 20.0 open (20+12=32 even!), 0.0 floating
    pub bottom_radius: f32,// convex bottom corners: 14.0 closed, 24.0 open
    pub floating: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitOutcome { Outside, Body, Control(ControlId), DragBarrier }

#[derive(Clone, Debug, PartialEq)]
pub struct HitTestFrame {
    pub silhouette: NotchSilhouette,
    pub extra_margin_dip: f32,    // 0.0 closed, 12.0 expanded
    pub mask_shapes: Vec<ClipShape>, // union of silhouette + active floating popovers (painted alpha=1/255!)
    pub zones: Vec<HitZone>,      // back-to-front Interactive/DragBarrier/Tooltip
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Utf16Span { pub start: u32, pub len: u32 } // matches DWRITE_TEXT_RANGE (never start..end!)

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FrameDemand {
    Idle,
    WakeAt { deadline_mono_ns: u64 }, // arms one-shot TIMER_LYRICS (0% CPU between lines!)
    Ambient { fps: f32 },
    Live { fps: f32 },
    Animating,
}

/// Implemented by DirectWrite in `notchi-win` (cached by `text_id`) and deterministic stub on Linux CI.
pub trait TextMeasurer {
    fn measure_box(&self, text_id: u64, text: &str, font: FontRole, size_dp: f32, weight: FontWeight, max_w: f32, wrap: bool, line_height_mult: f32) -> (f32, f32);
    fn measure_word_ranges(&self, text_id: u64, text: &str, font: FontRole, size_dp: f32, weight: FontWeight, max_w: f32, ranges: &[Utf16Span]) -> Vec<Vec<Rect>>;
}

pub trait PlatformHost {
    fn focus_session_window(&self, req: FocusRequest) -> FocusOutcome;
    fn focus_media_window(&self, app_id: &str, media_title: &str) -> FocusOutcome;
    fn play_chime(&self, sound: ChimeKind);
    fn set_autostart(&self, enabled: bool);
    fn store_secret(&self, key_name: &str, plaintext: &[u8]) -> Result<(), PlatformError>;
    fn load_secret(&self, key_name: &str) -> Result<Option<Vec<u8>>, PlatformError>;
    fn delete_secret(&self, key_name: &str) -> Result<(), PlatformError>;
    fn set_hotkey(&self, slot: HotkeySlot, combo: Option<&str>) -> HotkeyStatus;
    fn available_monitors(&self) -> Vec<MonitorDescriptor>;
    fn select_monitor(&self, choice: &MonitorChoice);
    fn set_fullscreen_hide(&self, enabled: bool);
    fn set_glass_mode(&self, mode: GlassMode);
}
```
- **Render Primitives (`RenderScene`):** `NotchSilhouette`, `RoundedRect`, `LinearGradient`, `CircleArc`, `SpriteBlit` (**NO `rotation_deg`**, `NEAREST_NEIGHBOR`, integer pixel snap!), `ImageBlit` (`LINEAR`, **`src_crop: Option<Rect>`** + `FitMode::{Cover, Contain}`, `rotation_deg` allowed for spinning vinyl), `TextRun` (UTF-8 Vietnamese, `text_id: u64` layout cache key, `line_height_mult >= 1.2`, tabular flag, ellipsis), `ClipPush`/`ClipPop` (balanced depth 0).
- **Declarative Keyboard Focus:** `RenderScene` carries `wants_keyboard_focus: bool` (true *only* while an editable Settings field is active); `notchi-win` strips/restores `WS_EX_NOACTIVATE` automatically whenever this flips or on `WM_ACTIVATE(WA_INACTIVE)`.
- **Single-Source Parity Guarantee:** `notchi-win` paints the `1/255` hit-mask on `island` *solely* from `hit_test.mask_shapes` (`silhouette` + `extra_margin_dip` + popovers), snapping immediately on shrink (frame 0). `HitOutcome::Outside` maps to `alpha == 0` in the mask (and `HTNOWHERE` defensively if a sub-frame race arrives in `WM_NCHITTEST` — **never** `HTTRANSPARENT`!).

### (c) Message Loop Architecture
- UI thread owns `AppController` (`!Send`), `Gfx`, `Island` + `Visual` + `Helper` HWNDs, `FullscreenWatcher`, `Tray`, and `mpsc::Receiver<AppEvent>`.
- Custom messages (`WM_APP + n`):
  - `WM_APP_FRAME` (`+1`): coalesced vblank tick from `FrameClock`.
  - `WM_APP_EVENT` (`+2`): wake UI thread to drain `mpsc::Receiver<AppEvent>` (agent hooks, SMTC updates, lyrics fetched, focus outcome, autostart status).
  - `WM_APP_TRAY` (`+3`): `Shell_NotifyIconW` callback.
  - `WM_APP_APPBAR` (`+4`): `ABN_FULLSCREENAPP`.
  - `WM_APP_GPU_READY` (`+5`): async D3D11 `MadeDevice` handoff.
  - `WM_APP_REMOTE` (`+6`): single-instance IPC command (`Show`, `Quit`, `Uninstall`).
- Timers: `TIMER_LEAVE_CHECK` (200 ms, only while hovering), `TIMER_HOVER` (140/280 ms one-shot), `TIMER_LYRICS` (one-shot armed from `FrameDemand::WakeAt`), `TIMER_GPU_IDLE` (30 s idle GPU release), `TIMER_FULLSCREEN_RECHECK` (2 s *only* while hidden), `TIMER_TRAY` (2 s boot retry).
- **Headless Linux Mode (`notchi-win --headless`):** Replaces Win32 loop with deterministic step driver + `NullPlatformHost` recording `RenderScene` snapshots, `HitTestFrame` assertions, and `FocusRequest`/`ChimeKind` calls for CI E2E testing.

---

## §10. Design Motions (Amended for Round 3B Vote)

- **M-W1 (Dual-Window Topology):** Adopt Dual-Window (`island` `WS_EX_LAYERED` `1/255` hit-mask + owned `visual` `WS_EX_LAYERED | WS_EX_TRANSPARENT` DirectComposition swap chain) + `helper` hidden window. Fixed-max surface **`624×432 dp`** (`top_radius = 20.0`, `HIT_MARGIN = 12.0`). Reject `WS_EX_NOREDIRECTIONBITMAP` + `HTTRANSPARENT` and per-frame `WS_EX_TRANSPARENT` toggling.
- **M-W2 (Native D2D/DComp + Software Fallback):** Adopt D3D11 + D2D 1.1 + DirectComposition + DirectWrite (`measure_word_ranges` cached by `text_id`) with automatic 3-strike Software DIB fallback (`UpdateLayeredWindowIndirect`) and 2-phase 30 s idle GPU park. Reject `egui`, `iced`, `tao`/`wry`/WebView2, and `SpriteBlit::rotation_deg`.
- **M-W3 (Zero-Margin Closed Hit-Mask + Shrink-Immediate Rule + `TIMER_LEAVE_CHECK`):** `extra_margin_dip = 0.0` closed / `12.0` expanded; **immediate frame-0 hit-mask snap on shrink**; `Win32_UI_Controls::WM_MOUSELEAVE` + 200 ms `TIMER_LEAVE_CHECK` watchdog (no `WH_MOUSE_LL`).
- **M-W4 (Glass Scope for v1):** Ship `Smoke` default + optional DWM Acrylic (`SetWindowCompositionAttribute`, expanded panel only). Defer DXGI Desktop Duplication liquid glass to post-v1.
- **M-W5 (M0 `windows` Spike & MinGW Hardening):** Run M0 Ubuntu 24.04 `objdump -p` spike comparing `windows = "=0.62.2"` vs `=0.58.0` (incl. `Media_Control`, `ring = "=0.17.14"`, `-win32` vs `-posix` static `winpthread`); pin `embed-resource = "=3.0.12"`; add `Win32_Security_Authorization` + `Win32_Storage_FileSystem`; call `SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32)` at entry. Panic-free callbacks by construction (no `catch_unwind` reliance under `panic = "abort"`).
- **M-W6 (Foreground Jump Ladder):** Use `Toolhelp32` + `EnumWindows` (`DWMWA_CLOAKED == 0`, shared `BROWSER_STEMS` + `strip_invisible_format_chars()`, OpenCode V2 `pid = None`) + **`AllowSetForegroundWindow(target_pid)`** (never `ASFW_ANY`) → `SetForegroundWindow` → `IsHungAppWindow`-guarded `AttachThreadInput` → `FlashWindowEx` fallback. Bounded UIA (`<= 400 ms` + `CacheRequest`) click-only.
- **M-W7 (Event-Driven Fullscreen Auto-Hide):** Use AppBar (`ABM_NEW`, no `ABM_SETPOS`) + `EVENT_SYSTEM_FOREGROUND` + `SHQueryUserNotificationState` + per-monitor `culprit` retention; defer `"Follow Cursor"` monitor mode post-v1.
- **M-W8 (Supporting Services, Single Loopback HTTP Support & `notchi-hook.exe`):** DPAPI (`CRYPTPROTECT_UI_FORBIDDEN`), `RegisterHotKey` (`MOD_NOREPEAT`), `StartupApproved\Run` heal, `PlaySoundW`. Endorse **single hardened `127.0.0.1:0` HTTP/1.1 (`M5.3`)** (dropping Named Pipe SDDL `unsafe` surface) + **side-by-side console `notchi-hook.exe` (`A1`, `< 1 MiB` `WINDOWS_CUI`, Gate 4 audited)** rather than GUI-subsystem `notchi-win.exe hook`.

---

## §11. Amendment Log (Round 3A)

| Critique Source | Decision | Summary of Change Applied to RFC-01 |
| :--- | :--- | :--- |
| `arch-media` 1.1 | **CONCEDE & AMEND** | Added **Shrink-Immediate Rule** on frame 0 of collapse/shrink; clarified `HTNOWHERE` is NOT click-through (cross-process passthrough comes strictly from `alpha == 0` mask). |
| `arch-media` 1.2, `arch-ui` 1.1/1.3, `arch-sec-qa` 1.4, `arch-agents` C1.4 | **CONCEDE & AMEND** | Unified `NotchSilhouette` (exact circular concave arcs), `HitTestFrame` (`mask_shapes` for popovers + `zones`), `HitOutcome`, `Utf16Span { start, len }`, `TextMeasurer` (`measure_word_ranges` cached by `text_id`), and `FrameDemand::WakeAt` in `notchi-protocol`. |
| `arch-ui` 1.2, `arch-sec-qa` 4.2 | **CONCEDE & AMEND** | Removed `rotation_deg` from `SpriteBlit` (integer-snapped frames only; rotation kept on `ImageBlit` vinyl); added `src_crop` / `FitMode`, straight `ColorRgba` note, and `125%`/`150%` integer snap rule. |
| `arch-ui` 1.4 | **CONCEDE & AMEND** | Added declarative `wants_keyboard_focus: bool` on `RenderScene` to auto-restore `WS_EX_NOACTIVATE` on tab switch/collapse. |
| `arch-media` 1.3 | **CONCEDE & AMEND** | Adopted shared `BROWSER_STEMS` (`opera`, `zen`, `arc`, `librewolf`, `waterfox`, `floorp`), `strip_invisible_format_chars()` (Edge `\u{200b}`), and bounded UIA (`<= 400 ms`, `UIA_CacheRequest`, click-only). |
| `arch-media` 1.4, `arch-sec-qa` 1.1, `arch-agents` C1.3 | **CONCEDE & AMEND** | Replaced hard `=0.62.2` pin with **M0 empirical `objdump -p` spike (`=0.62.2` vs `=0.58.0`)**; documented `raw-dylib` `dlltool` requirement; pinned `embed-resource = "=3.0.12"` & `windows-core`; added `Win32_Security_Authorization`, `Win32_Storage_FileSystem`, and `-win32` vs `-posix` (`-Bstatic -lwinpthread`) rule. |
| `arch-media` 1.5, `arch-sec-qa` 1.3, `arch-agents` C1.1 | **CONCEDE & AMEND** | Withdrew GUI-subsystem `notchi-win.exe hook` reuse; endorsed side-by-side pure-`std` console `notchi-hook.exe` (`WINDOWS_CUI`, `< 1 MiB`, `VERSIONINFO`, dual Gate 4 audit) to avoid D2D/COM loader tax & detached interactive stdout. |
| `arch-sec-qa` 1.2 | **CONCEDE & AMEND** | Replaced `AllowSetForegroundWindow(ASFW_ANY)` with scoped `AllowSetForegroundWindow(target_pid)`. |
| `arch-agents` C1.2 | **CONCEDE & AMEND** | Scoped `agent_pid` ancestor matching strictly to Antigravity (`SessionStart` / daemon `started_ms` rotation); OpenCode V2 shared daemon uses `pid = None` (`cwd` + title + host stem). |
| `arch-sec-qa` 1.3 (and `arch-win32` C-SQ-2) | **CONCEDE & AMEND** | Removed `catch_unwind` reliance under `panic = "abort"`; mandated panic-free-by-construction `extern "system"` callbacks. |
| `arch-ui` (self-audit) | **CONCEDE & AMEND** | Fixed max surface math to **`624×432 dp`** (`top_radius = 20.0`, `HIT_MARGIN = 12.0` → exact integer pixels at `100/125/150/200%` DPI) and deferred `Follow Cursor` monitor mode post-v1. |
