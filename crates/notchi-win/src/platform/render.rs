//! Fixed-max `624x432 dp` D3D11 + DXGI + DirectComposition + Direct2D 1.1 + DirectWrite renderer
//! with 3-strike `D2DERR_RECREATE_TARGET` recovery, Software DIB fallback, 30 s idle GPU park,
//! and opt-in expanded-only DWM Acrylic (ADR-001, ADR-006, ADR-007).

use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr;
use std::time::{Duration, Instant};

use notchi_protocol::{
    ClipShape, ColorRgba, FitMode, FontFamily, GradientStop, ImageBlit, NotchSilhouette, Point,
    Rect, RenderScene, ScenePrimitive, SpriteBlit, SpriteSheetId, TextAlign, TextMeasurer, TextRun,
    Utf16Span,
};
use notchi_ui::{decode_sprite_rgba, snap_sprite_rect_dip, SpriteSheet, SpriteState};
use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{FreeLibrary, HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1, ID2D1Layer,
    ID2D1PathGeometry1, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT,
    D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
    D2D1_BITMAP_OPTIONS_TARGET, D2D1_BITMAP_PROPERTIES1, D2D1_BUFFER_PRECISION_8BPC_UNORM,
    D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT, D2D1_COLOR_SPACE_SRGB,
    D2D1_DEVICE_CONTEXT_OPTIONS_NONE, D2D1_DRAW_TEXT_OPTIONS_CLIP,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_EXTEND_MODE_CLAMP,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, D2D1_LAYER_PARAMETERS1,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_ROUNDED_RECT, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1,
    D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectComposition::{
    IDCompositionDevice, IDCompositionTarget, IDCompositionVisual,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_LINE_SPACING_METHOD_UNIFORM, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_READING_DIRECTION_LEFT_TO_RIGHT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
    DWRITE_TEXT_RANGE, DWRITE_TRIMMING, DWRITE_TRIMMING_GRANULARITY_CHARACTER,
    DWRITE_WORD_WRAPPING_EMERGENCY_BREAK, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, CreateFontW, DeleteDC, DeleteObject, DrawTextW, GdiFlush,
    SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DIB_RGB_COLORS, DT_CENTER,
    DT_EDITCONTROL, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_TOP,
    DT_WORDBREAK, FF_DONTCARE, HBITMAP, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleW, GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows_core::{s, HRESULT};

use crate::config::GlassMode;
use crate::platform::smtc::DecodedArtwork;

/// `D2DERR_RECREATE_TARGET` HRESULT (`0x8899000C`).
const D2DERR_RECREATE_TARGET: HRESULT = HRESULT(0x8899_000Cu32 as i32);
/// Maximum consecutive GPU recovery attempts before latching Software DIB fallback.
const MAX_GPU_STRIKES: u8 = 3;
/// Idle timeout before releasing GPU swap chain / device to reclaim VRAM (`30 s`, ADR-001).
const GPU_IDLE_PARK_AFTER: Duration = Duration::from_secs(30);
/// Maximum cached DirectWrite text layouts.
const MAX_TEXT_CACHE: usize = 128;
/// Maximum cached GDI `HFONT` handles for Software DIB text rendering.
const MAX_SW_FONT_CACHE: usize = 64;

type DCompCreateDeviceFn = unsafe extern "system" fn(
    dxgi_device: *mut c_void,
    iid: *const windows_core::GUID,
    dcomp_device: *mut *mut c_void,
) -> HRESULT;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SansDisplayFont {
    SegoeUiVariableDisplay,
    SegoeUi,
}

impl SansDisplayFont {
    const fn as_pcwstr(self) -> PCWSTR {
        match self {
            Self::SegoeUiVariableDisplay => w!("Segoe UI Variable Display"),
            Self::SegoeUi => w!("Segoe UI"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum SerifFont {
    Cambria,
    PalatinoLinotype,
    Georgia,
}

impl SerifFont {
    const fn as_pcwstr(self) -> PCWSTR {
        match self {
            Self::Cambria => w!("Cambria"),
            Self::PalatinoLinotype => w!("Palatino Linotype"),
            Self::Georgia => w!("Georgia"),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct ResolvedFonts {
    sans_display: SansDisplayFont,
    serif: SerifFont,
}

impl Default for ResolvedFonts {
    fn default() -> Self {
        Self {
            sans_display: SansDisplayFont::SegoeUi,
            serif: SerifFont::Cambria,
        }
    }
}

impl ResolvedFonts {
    fn probe(dwrite: &IDWriteFactory) -> Self {
        let mut collection = None;
        // SAFETY: Queries the system font collection once at renderer init.
        if unsafe { dwrite.GetSystemFontCollection(&mut collection, false) }.is_err() {
            return Self::default();
        }
        let Some(coll) = collection else {
            return Self::default();
        };
        let has_family = |name: PCWSTR| -> bool {
            let mut idx: u32 = 0;
            let mut exists = windows::core::BOOL(0);
            // SAFETY: Valid system font collection and static NUL-terminated UTF-16 name.
            unsafe { coll.FindFamilyName(name, &mut idx, &mut exists) }.is_ok() && exists.as_bool()
        };
        let sans_display = if has_family(w!("Segoe UI Variable Display")) {
            SansDisplayFont::SegoeUiVariableDisplay
        } else {
            SansDisplayFont::SegoeUi
        };
        let serif = if has_family(w!("Cambria")) {
            SerifFont::Cambria
        } else if has_family(w!("Palatino Linotype")) {
            SerifFont::PalatinoLinotype
        } else {
            SerifFont::Georgia
        };
        Self {
            sans_display,
            serif,
        }
    }

    const fn family_pcwstr(self, family: FontFamily) -> PCWSTR {
        match family {
            FontFamily::UiSans => w!("Segoe UI"),
            FontFamily::UiSansDisplay => self.sans_display.as_pcwstr(),
            FontFamily::UiSerif => self.serif.as_pcwstr(),
            FontFamily::UiMono => w!("Cascadia Mono"),
        }
    }
}

#[derive(Hash, Eq, PartialEq, Clone, Copy)]
struct SwFontKey {
    family: FontFamily,
    font_h_px: i32,
    weight: i32,
}

/// Reusable GDI memory DC, scratch DIBSection, and `HFONT` cache for Software DIB text rendering.
struct SwTextCache {
    mem_dc: HDC,
    hbmp: HBITMAP,
    prev_bmp: HGDIOBJ,
    bits_ptr: *mut c_void,
    dib_w: i32,
    dib_h: i32,
    fonts: HashMap<SwFontKey, HFONT>,
}

impl Default for SwTextCache {
    fn default() -> Self {
        Self {
            mem_dc: HDC::default(),
            hbmp: HBITMAP::default(),
            prev_bmp: HGDIOBJ::default(),
            bits_ptr: ptr::null_mut(),
            dib_w: 0,
            dib_h: 0,
            fonts: HashMap::new(),
        }
    }
}

impl SwTextCache {
    fn ensure_surface(&mut self, req_w: i32, req_h: i32) -> bool {
        if self.mem_dc.is_invalid() || self.mem_dc.0.is_null() {
            // SAFETY: Allocates one reusable memory DC released in `Drop`.
            let dc = unsafe { CreateCompatibleDC(None) };
            if dc.is_invalid() {
                return false;
            }
            self.mem_dc = dc;
        }
        if !self.bits_ptr.is_null() && self.dib_w >= req_w && self.dib_h >= req_h {
            return true;
        }
        self.release_dib();
        let new_w = req_w.max(self.dib_w).max(64);
        let new_h = req_h.max(self.dib_h).max(32);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(std::mem::size_of::<BITMAPINFOHEADER>()).unwrap_or(40),
                biWidth: new_w,
                biHeight: -new_h, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits_ptr: *mut c_void = ptr::null_mut();
        // SAFETY: Creates reusable top-down 32-bit DIB section owned until resize or `Drop`.
        let Ok(hbmp) = (unsafe {
            CreateDIBSection(
                Some(self.mem_dc),
                &bmi,
                DIB_RGB_COLORS,
                &mut bits_ptr,
                None,
                0,
            )
        }) else {
            return false;
        };
        if bits_ptr.is_null() {
            // SAFETY: Releases empty bitmap handle immediately.
            unsafe {
                let _ = DeleteObject(HGDIOBJ(hbmp.0));
            }
            return false;
        }
        // SAFETY: Selects reusable DIB into `self.mem_dc` and saves prior stock object.
        self.prev_bmp = unsafe { SelectObject(self.mem_dc, HGDIOBJ(hbmp.0)) };
        self.hbmp = hbmp;
        self.bits_ptr = bits_ptr;
        self.dib_w = new_w;
        self.dib_h = new_h;
        true
    }

    fn get_or_create_font(
        &mut self,
        family: FontFamily,
        font_h_px: i32,
        weight: i32,
        resolved: ResolvedFonts,
    ) -> Option<HFONT> {
        let key = SwFontKey {
            family,
            font_h_px,
            weight,
        };
        if let Some(&existing) = self.fonts.get(&key) {
            return Some(existing);
        }
        if self.fonts.len() >= MAX_SW_FONT_CACHE {
            self.release_fonts();
        }
        // SAFETY: Creates cached GDI font deleted in `release_fonts` / `Drop`.
        let hfont = unsafe {
            CreateFontW(
                font_h_px,
                0,
                0,
                0,
                weight,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                ANTIALIASED_QUALITY,
                (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
                resolved.family_pcwstr(family),
            )
        };
        if hfont.is_invalid() {
            return None;
        }
        self.fonts.insert(key, hfont);
        Some(hfont)
    }

    fn release_dib(&mut self) {
        if !self.hbmp.is_invalid() && !self.hbmp.0.is_null() {
            // SAFETY: Restores prior stock bitmap before deleting DIB handle.
            unsafe {
                if !self.mem_dc.is_invalid() && !self.prev_bmp.0.is_null() {
                    let _ = SelectObject(self.mem_dc, self.prev_bmp);
                }
                let _ = DeleteObject(HGDIOBJ(self.hbmp.0));
            }
            self.hbmp = HBITMAP::default();
            self.prev_bmp = HGDIOBJ::default();
            self.bits_ptr = ptr::null_mut();
            self.dib_w = 0;
            self.dib_h = 0;
        }
    }

    fn release_fonts(&mut self) {
        for (_, hf) in self.fonts.drain() {
            if !hf.is_invalid() && !hf.0.is_null() {
                // SAFETY: Font handle is not selected into `mem_dc` between `DrawTextW` calls.
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(hf.0));
                }
            }
        }
    }
}

impl Drop for SwTextCache {
    fn drop(&mut self) {
        self.release_fonts();
        self.release_dib();
        if !self.mem_dc.is_invalid() && !self.mem_dc.0.is_null() {
            // SAFETY: Releases reusable memory DC created by `CreateCompatibleDC`.
            unsafe {
                let _ = DeleteDC(self.mem_dc);
            }
            self.mem_dc = HDC::default();
        }
    }
}

/// Active rendering backend state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderOutcome {
    /// Presented through DirectComposition GPU swap chain (`island` holds `1/255` hit-mask).
    GpuPresented,
    /// Rendered into premultiplied software BGRA buffer (`island` uploads full DIB).
    SoftwareFrameReady,
}

#[derive(Hash, Eq, PartialEq)]
struct SpriteCacheKey {
    sheet: SpriteSheetId,
    state: notchi_protocol::NotchiState,
    frame_idx: u32,
    hue_slot: u8,
    mirror_x: bool,
}

#[derive(Hash, Eq, PartialEq)]
struct TextCacheKey {
    text_id: u64,
    text_len: usize,
    font_family: FontFamily,
    size_tenths: u32,
    weight: u16,
    max_w_tenths: u32,
    max_h_tenths: u32,
    line_height_tenths: u32,
    ellipsis: bool,
    align: TextAlign,
}

/// GPU target resources ordered explicitly so DComp target/visual/device drop BEFORE D3D11 (ADR-001).
struct GpuTarget {
    _dcomp_target: IDCompositionTarget,
    _dcomp_visual: IDCompositionVisual,
    dcomp_device: IDCompositionDevice,
    _dcomp_module: DCompModule,
    d2d_target_bitmap: ID2D1Bitmap1,
    d2d_ctx: ID2D1DeviceContext,
    hl_brush: Option<ID2D1SolidColorBrush>,
    swap_chain: IDXGISwapChain1,
    _d3d_device: ID3D11Device,
    sprite_cache: HashMap<SpriteCacheKey, ID2D1Bitmap1>,
    image_cache: HashMap<String, ID2D1Bitmap1>,
    is_warp: bool,
}

struct DCompModule(HMODULE);

impl Drop for DCompModule {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: Loaded by `LoadLibraryExW` and freed once after DComp interfaces drop.
            let _ = unsafe { FreeLibrary(self.0) };
        }
    }
}

struct CachedTextLayout {
    layout: IDWriteTextLayout,
    utf16_len: u32,
    has_highlight: bool,
}

/// Hybrid Direct2D/DirectComposition + Software DIB fallback renderer.
pub struct OverlayRenderer {
    visual_hwnd: HWND,
    d2d_factory: Option<ID2D1Factory1>,
    dwrite_factory: Option<IDWriteFactory>,
    resolved_fonts: ResolvedFonts,
    gpu: Option<GpuTarget>,
    gpu_strikes: u8,
    software_latched: bool,
    last_active: Instant,
    text_cache: HashMap<TextCacheKey, CachedTextLayout>,
    sw_text_cache: SwTextCache,
    decoded_images: HashMap<String, DecodedArtwork>,
    sw_buffer: Vec<u32>,
    last_glass: Option<(GlassMode, bool)>,
    canvas_w_px: u32,
    canvas_h_px: u32,
    dpi_scale: f32,
}

impl OverlayRenderer {
    /// Creates a new renderer starting in Software DIB mode on frame 0 (`< 20 ms` cold paint).
    pub fn new(visual_hwnd: HWND, canvas_w_px: u32, canvas_h_px: u32, dpi_scale: f32) -> Self {
        // SAFETY: Single-threaded D2D1 and shared DirectWrite factories require no window handles.
        let d2d_factory: Option<ID2D1Factory1> =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None).ok() };
        // SAFETY: Shared DirectWrite factory creation.
        let dwrite_factory: Option<IDWriteFactory> =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED).ok() };
        let resolved_fonts = dwrite_factory
            .as_ref()
            .map(ResolvedFonts::probe)
            .unwrap_or_default();

        Self {
            visual_hwnd,
            d2d_factory,
            dwrite_factory,
            resolved_fonts,
            gpu: None,
            gpu_strikes: 0,
            software_latched: false,
            last_active: Instant::now(),
            text_cache: HashMap::new(),
            sw_text_cache: SwTextCache::default(),
            decoded_images: HashMap::new(),
            sw_buffer: vec![0u32; (canvas_w_px.max(1) as usize) * (canvas_h_px.max(1) as usize)],
            last_glass: None,
            canvas_w_px: canvas_w_px.max(1),
            canvas_h_px: canvas_h_px.max(1),
            dpi_scale: dpi_scale.max(1.0),
        }
    }

    fn drop_gpu(&mut self) {
        self.gpu = None;
        // Clear cached DirectWrite layouts immediately so zero `ID2D1SolidColorBrush` drawing
        // effects survive past the `ID2D1DeviceContext` that created them (S10).
        self.text_cache.clear();
    }

    /// Updates target pixel size and DPI (recreates GPU target on next active frame if resized).
    pub fn resize(&mut self, canvas_w_px: u32, canvas_h_px: u32, dpi_scale: f32) {
        let w = canvas_w_px.max(1);
        let h = canvas_h_px.max(1);
        if w != self.canvas_w_px
            || h != self.canvas_h_px
            || (dpi_scale - self.dpi_scale).abs() > 0.01
        {
            self.canvas_w_px = w;
            self.canvas_h_px = h;
            self.dpi_scale = dpi_scale.max(1.0);
            self.drop_gpu();
            self.sw_buffer.resize((w as usize) * (h as usize), 0);
        }
    }

    /// Stores a decoded SMTC artwork bitmap for `ImageBlit` rendering.
    pub fn insert_image(&mut self, art: DecodedArtwork) {
        let key = art.key.clone();
        // Keep bounded image cache (latest 4 artworks).
        if self.decoded_images.len() >= 4 {
            self.decoded_images.clear();
            if let Some(gpu) = self.gpu.as_mut() {
                gpu.image_cache.clear();
            }
        }
        self.decoded_images.insert(key, art);
    }

    /// Attempts to initialize the D3D11/DComp/D2D1 GPU pipeline lazily after frame 0.
    pub fn ensure_gpu(&mut self) -> bool {
        if self.software_latched {
            return false;
        }
        if self.gpu.is_some() {
            return true;
        }
        let Some(ref d2d_factory) = self.d2d_factory else {
            self.software_latched = true;
            return false;
        };
        match create_gpu_target(
            self.visual_hwnd,
            d2d_factory,
            self.canvas_w_px,
            self.canvas_h_px,
            self.dpi_scale,
        ) {
            Ok(target) => {
                if target.is_warp {
                    tracing::info!("Direct3D initialized on WARP software adapter");
                }
                self.gpu = Some(target);
                true
            }
            Err(err) => {
                self.gpu_strikes = self.gpu_strikes.saturating_add(1);
                tracing::warn!(strikes = self.gpu_strikes, %err, "GPU init failed");
                if self.gpu_strikes >= MAX_GPU_STRIKES {
                    self.software_latched = true;
                }
                false
            }
        }
    }

    /// Returns `true` when the GPU target is live and has been idle for `>= 30 s`.
    #[must_use]
    pub fn should_park_gpu(&self) -> bool {
        self.gpu.is_some() && self.last_active.elapsed() >= GPU_IDLE_PARK_AFTER
    }

    /// Phase 1 of idle GPU park (ADR-001): renders `scene` into the Software DIB buffer while
    /// the GPU swap chain is still alive so the host can upload it before dropping GPU resources.
    pub fn prepare_park_software_frame(&mut self, scene: &RenderScene) -> bool {
        if !self.should_park_gpu() {
            return false;
        }
        self.render_software(scene);
        true
    }

    /// Phase 2 of idle GPU park (ADR-001): releases GPU swap chain/device after the parked
    /// Software DIB frame has been uploaded onto `island`.
    pub fn finish_park_gpu(&mut self) {
        self.drop_gpu();
    }

    /// Applies opt-in expanded-only DWM Acrylic (default `Smoke` clears Acrylic).
    pub fn sync_glass_mode(&mut self, mode: GlassMode, expanded: bool) {
        let state = (mode, expanded);
        if self.last_glass == Some(state) {
            return;
        }
        self.last_glass = Some(state);
        let enable_acrylic = matches!(mode, GlassMode::AcrylicExpanded) && expanded;
        apply_dwm_acrylic(self.visual_hwnd, enable_acrylic);
    }

    /// Renders `scene` using DirectComposition GPU when available, else Software DIB fallback.
    pub fn render(&mut self, scene: &RenderScene) -> RenderOutcome {
        self.last_active = Instant::now();
        if self.gpu.is_some() || (!self.software_latched && self.ensure_gpu()) {
            let gpu_res = self.render_gpu(scene);
            match gpu_res {
                Ok(()) => {
                    self.gpu_strikes = 0;
                    return RenderOutcome::GpuPresented;
                }
                Err(hr) => {
                    self.drop_gpu();
                    self.gpu_strikes = self.gpu_strikes.saturating_add(1);
                    if hr == D2DERR_RECREATE_TARGET {
                        tracing::warn!(strikes = self.gpu_strikes, "D2DERR_RECREATE_TARGET");
                    } else {
                        tracing::warn!(strikes = self.gpu_strikes, ?hr, "GPU frame render failed");
                    }
                    if self.gpu_strikes >= MAX_GPU_STRIKES {
                        self.software_latched = true;
                    }
                }
            }
        }
        self.render_software(scene);
        RenderOutcome::SoftwareFrameReady
    }

    /// Returns the last rendered premultiplied BGRA software buffer.
    #[must_use]
    pub fn software_pixels(&self) -> &[u32] {
        &self.sw_buffer
    }

    fn render_gpu(&mut self, scene: &RenderScene) -> Result<(), HRESULT> {
        let Some(ref d2d_factory) = self.d2d_factory else {
            return Err(HRESULT(-1));
        };
        let Some(ref mut gpu) = self.gpu else {
            return Err(HRESULT(-1));
        };
        let scale = self.dpi_scale;
        let dwrite = self.dwrite_factory.clone();
        let resolved_fonts = self.resolved_fonts;

        // Populate any missing decoded images into D2D bitmaps before BeginDraw.
        for (key, art) in &self.decoded_images {
            if !gpu.image_cache.contains_key(key) {
                if let Some(bmp) =
                    upload_rgba_to_d2d_bitmap(&gpu.d2d_ctx, art.width, art.height, &art.rgba, false)
                {
                    gpu.image_cache.insert(key.clone(), bmp);
                }
            }
        }

        // SAFETY: Valid D2D1 device context bound to swap chain target bitmap.
        unsafe {
            gpu.d2d_ctx.SetTarget(&gpu.d2d_target_bitmap);
            gpu.d2d_ctx.SetDpi(96.0 * scale, 96.0 * scale);
            gpu.d2d_ctx
                .SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            gpu.d2d_ctx.BeginDraw();
            gpu.d2d_ctx.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let Ok(brush) = gpu.d2d_ctx.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            ) else {
                let _ = gpu.d2d_ctx.EndDraw(None, None);
                return Err(HRESULT(-1));
            };

            let mut clip_stack: Vec<ClipKind> = Vec::new();
            for prim in &scene.primitives {
                draw_primitive_d2d(
                    d2d_factory,
                    &gpu.d2d_ctx,
                    &brush,
                    &mut gpu.hl_brush,
                    dwrite.as_ref(),
                    resolved_fonts,
                    &mut self.text_cache,
                    &mut gpu.sprite_cache,
                    &gpu.image_cache,
                    prim,
                    scale,
                    &mut clip_stack,
                );
            }
            // Guarantee balanced pop even if a malformed scene under-popped.
            while let Some(kind) = clip_stack.pop() {
                match kind {
                    ClipKind::AxisAligned => gpu.d2d_ctx.PopAxisAlignedClip(),
                    ClipKind::Layer => gpu.d2d_ctx.PopLayer(),
                    ClipKind::Skipped => {}
                }
            }

            let mut tag1 = 0u64;
            let mut tag2 = 0u64;
            gpu.d2d_ctx.EndDraw(Some(&mut tag1), Some(&mut tag2))?;
            let hr = gpu
                .swap_chain
                .Present(1, windows::Win32::Graphics::Dxgi::DXGI_PRESENT(0));
            if hr.is_err() {
                return Err(hr);
            }
            gpu.dcomp_device.Commit()?;
        }
        Ok(())
    }

    fn render_software(&mut self, scene: &RenderScene) {
        let w = self.canvas_w_px as usize;
        let h = self.canvas_h_px as usize;
        if self.sw_buffer.len() != w * h {
            self.sw_buffer.resize(w * h, 0);
        }
        self.sw_buffer.fill(0);
        let scale = self.dpi_scale;
        let resolved_fonts = self.resolved_fonts;
        let mut clip_stack: Vec<ClipShape> = Vec::new();

        for prim in &scene.primitives {
            match prim {
                ScenePrimitive::NotchSilhouetteFill {
                    silhouette,
                    fill,
                    border_color,
                    border_width_dp,
                } => {
                    sw_fill_silhouette(
                        &mut self.sw_buffer,
                        w,
                        h,
                        scale,
                        silhouette,
                        *fill,
                        *border_color,
                        *border_width_dp,
                        &clip_stack,
                    );
                }
                ScenePrimitive::RoundedRect {
                    rect,
                    radius_dp,
                    fill,
                    border_color,
                    border_width_dp,
                } => {
                    sw_fill_rounded_rect(
                        &mut self.sw_buffer,
                        w,
                        h,
                        scale,
                        *rect,
                        *radius_dp,
                        *fill,
                        *border_color,
                        *border_width_dp,
                        &clip_stack,
                    );
                }
                ScenePrimitive::LinearGradient {
                    rect,
                    radius_dp,
                    start,
                    end,
                    stops,
                } => {
                    sw_fill_linear_gradient(
                        &mut self.sw_buffer,
                        w,
                        h,
                        scale,
                        *rect,
                        *radius_dp,
                        *start,
                        *end,
                        stops,
                        &clip_stack,
                    );
                }
                ScenePrimitive::CircleArc {
                    center,
                    radius_dp,
                    start_angle_deg,
                    sweep_angle_deg,
                    stroke_width_dp,
                    color,
                } => {
                    sw_stroke_circle_arc(
                        &mut self.sw_buffer,
                        w,
                        h,
                        scale,
                        *center,
                        *radius_dp,
                        *start_angle_deg,
                        *sweep_angle_deg,
                        *stroke_width_dp,
                        *color,
                        &clip_stack,
                    );
                }
                ScenePrimitive::SpriteBlit(blit) => {
                    sw_blit_sprite(&mut self.sw_buffer, w, h, scale, blit, &clip_stack);
                }
                ScenePrimitive::ImageBlit(blit) => {
                    if let Some(art) = self.decoded_images.get(&blit.image_key) {
                        sw_blit_image(&mut self.sw_buffer, w, h, scale, art, blit, &clip_stack);
                    }
                }
                ScenePrimitive::TextRun(run) => {
                    sw_draw_text_gdi(
                        &mut self.sw_text_cache,
                        resolved_fonts,
                        &mut self.sw_buffer,
                        w,
                        h,
                        scale,
                        run,
                        &clip_stack,
                    );
                }
                ScenePrimitive::ClipPush(shape) => {
                    clip_stack.push(*shape);
                }
                ScenePrimitive::ClipPop => {
                    let _ = clip_stack.pop();
                }
            }
        }
        clip_stack.clear();
    }
}

const fn min_line_height_mult(font_family: FontFamily) -> f32 {
    match font_family {
        FontFamily::UiSerif => 1.32,
        FontFamily::UiSans | FontFamily::UiSansDisplay | FontFamily::UiMono => 1.25,
    }
}

impl TextMeasurer for OverlayRenderer {
    fn measure_text_width(
        &self,
        _text_id: u64,
        text: &str,
        font_family: FontFamily,
        font_size_dp: f32,
        font_weight: u16,
    ) -> f32 {
        if let Some(ref dwrite) = self.dwrite_factory {
            if let Some(layout) = create_text_layout(
                dwrite,
                self.resolved_fonts,
                text,
                font_family,
                font_size_dp,
                font_weight,
                min_line_height_mult(font_family),
                32_768.0,
                200.0,
                TextAlign::Left,
                false,
                false,
            ) {
                let mut metrics = DWRITE_TEXT_METRICS::default();
                // SAFETY: Valid layout & out-pointer.
                if unsafe { layout.GetMetrics(&mut metrics) }.is_ok() {
                    return metrics.widthIncludingTrailingWhitespace;
                }
            }
        }
        let approx = match font_family {
            FontFamily::UiSerif => 0.54,
            FontFamily::UiMono => 0.60,
            FontFamily::UiSansDisplay => 0.57,
            FontFamily::UiSans => 0.56,
        };
        text.chars().count() as f32 * font_size_dp * approx
    }

    fn measure_word_ranges(
        &self,
        _text_id: u64,
        text: &str,
        font_family: FontFamily,
        font_size_dp: f32,
        font_weight: u16,
        ranges_u16: &[Utf16Span],
    ) -> Vec<(f32, f32)> {
        if let Some(ref dwrite) = self.dwrite_factory {
            if let Some(layout) = create_text_layout(
                dwrite,
                self.resolved_fonts,
                text,
                font_family,
                font_size_dp,
                font_weight,
                min_line_height_mult(font_family),
                32_768.0,
                200.0,
                TextAlign::Left,
                false,
                false,
            ) {
                let mut out = Vec::with_capacity(ranges_u16.len());
                for span in ranges_u16 {
                    let mut hit =
                        windows::Win32::Graphics::DirectWrite::DWRITE_HIT_TEST_METRICS::default();
                    let mut actual = 0u32;
                    // SAFETY: Single-element stack buffer matching max count 1.
                    let ok = unsafe {
                        layout
                            .HitTestTextRange(
                                span.start,
                                span.len,
                                0.0,
                                0.0,
                                Some(std::slice::from_mut(&mut hit)),
                                &mut actual,
                            )
                            .is_ok()
                    };
                    if ok && actual > 0 {
                        out.push((hit.left, hit.width.max(0.0)));
                    } else {
                        out.push((0.0, 0.0));
                    }
                }
                return out;
            }
        }
        let approx = match font_family {
            FontFamily::UiSerif => 0.54,
            FontFamily::UiMono => 0.60,
            FontFamily::UiSansDisplay => 0.57,
            FontFamily::UiSans => 0.56,
        };
        ranges_u16
            .iter()
            .map(|s| {
                let x = s.start as f32 * font_size_dp * approx;
                let w = s.len as f32 * font_size_dp * approx;
                (x, w)
            })
            .collect()
    }
}

enum ClipKind {
    AxisAligned,
    Layer,
    /// Placeholder pushed on failed `ClipPush` so the matching `ClipPop` never pops an enclosing clip.
    Skipped,
}

fn create_gpu_target(
    visual_hwnd: HWND,
    d2d_factory: &ID2D1Factory1,
    width_px: u32,
    height_px: u32,
    dpi_scale: f32,
) -> Result<GpuTarget, String> {
    let levels = [
        D3D_FEATURE_LEVEL_11_1,
        D3D_FEATURE_LEVEL_11_0,
        D3D_FEATURE_LEVEL_10_1,
        D3D_FEATURE_LEVEL_10_0,
    ];
    let mut d3d_device_opt = None;
    // SAFETY: Standard D3D11 hardware device creation with BGRA support for D2D interop.
    unsafe {
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut d3d_device_opt),
            None,
            None,
        )
        .map_err(|e| format!("D3D11CreateDevice failed: {e}"))?;
    }
    let d3d_device = d3d_device_opt.ok_or_else(|| "D3D11 device was null".to_owned())?;
    let dxgi_device: IDXGIDevice = d3d_device
        .cast()
        .map_err(|e| format!("cast IDXGIDevice failed: {e}"))?;

    // Check for WARP software adapter (vendor 0x1414, device 0x8C).
    // SAFETY: Queries adapter description from valid DXGI device.
    let is_warp = unsafe {
        dxgi_device
            .GetAdapter()
            .ok()
            .and_then(|a| a.GetDesc().ok())
            .is_some_and(|desc| desc.VendorId == 0x1414 && desc.DeviceId == 0x008C)
    };

    // SAFETY: Creates D2D1 device & context bound to the DXGI device.
    let d2d_device = unsafe {
        d2d_factory
            .CreateDevice(&dxgi_device)
            .map_err(|e| format!("ID2D1Factory1::CreateDevice failed: {e}"))?
    };
    // SAFETY: `d2d_device` is valid and owned by this function.
    let d2d_ctx = unsafe {
        d2d_device
            .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
            .map_err(|e| format!("CreateDeviceContext failed: {e}"))?
    };

    // SAFETY: Queries DXGI factory to create composition swap chain (premultiplied alpha).
    let dxgi_adapter = unsafe {
        dxgi_device
            .GetAdapter()
            .map_err(|e| format!("GetAdapter failed: {e}"))?
    };
    // SAFETY: `dxgi_adapter` is valid and queries its owning `IDXGIFactory2`.
    let dxgi_factory: IDXGIFactory2 = unsafe {
        dxgi_adapter
            .GetParent()
            .map_err(|e| format!("GetParent(IDXGIFactory2) failed: {e}"))?
    };
    let sc_desc = DXGI_SWAP_CHAIN_DESC1 {
        Width: width_px,
        Height: height_px,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        BufferCount: 2,
        Scaling: DXGI_SCALING_STRETCH,
        SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
        AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
        ..Default::default()
    };
    // SAFETY: Creates fixed-max swap chain for DirectComposition.
    let swap_chain = unsafe {
        dxgi_factory
            .CreateSwapChainForComposition(&dxgi_device, &sc_desc, None)
            .map_err(|e| format!("CreateSwapChainForComposition failed: {e}"))?
    };

    // SAFETY: Retrieves back buffer 0 from the newly created swap chain.
    let surface: IDXGISurface = unsafe {
        swap_chain
            .GetBuffer(0)
            .map_err(|e| format!("GetBuffer(0) failed: {e}"))?
    };
    let bmp_props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0 * dpi_scale,
        dpiY: 96.0 * dpi_scale,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        ..Default::default()
    };
    // SAFETY: `d2d_ctx`, `surface`, and `bmp_props` are valid and matched in format.
    let d2d_target_bitmap = unsafe {
        d2d_ctx
            .CreateBitmapFromDxgiSurface(&surface, Some(&bmp_props))
            .map_err(|e| format!("CreateBitmapFromDxgiSurface failed: {e}"))?
    };

    // SAFETY: Dynamically loads `dcomp.dll` strictly from System32 (ADR-001).
    let dcomp_module = unsafe {
        LoadLibraryExW(w!("dcomp.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
            .map_err(|e| format!("LoadLibraryExW(dcomp.dll) failed: {e}"))?
    };
    let dcomp_mod = DCompModule(dcomp_module);
    // SAFETY: `dcomp_mod.0` is a loaded handle to `dcomp.dll` and symbol name is static ASCII.
    let Some(proc_ptr) = (unsafe { GetProcAddress(dcomp_mod.0, s!("DCompositionCreateDevice")) })
    else {
        return Err("missing DCompositionCreateDevice export".to_owned());
    };
    // SAFETY: `DCompositionCreateDevice` matches official Microsoft `dcomp.h` signature.
    let create_fn: DCompCreateDeviceFn = unsafe { std::mem::transmute(proc_ptr) };
    let mut raw_dcomp: *mut c_void = ptr::null_mut();
    let hr = unsafe {
        create_fn(
            dxgi_device.as_raw(),
            &IDCompositionDevice::IID,
            &mut raw_dcomp,
        )
    };
    if hr.is_err() || raw_dcomp.is_null() {
        return Err(format!("DCompositionCreateDevice failed: {hr:?}"));
    }
    // SAFETY: Takes ownership of the COM pointer returned with refcount 1.
    let dcomp_device = unsafe { IDCompositionDevice::from_raw(raw_dcomp) };

    // SAFETY: Binds swap chain to visual and attaches visual to `visual_hwnd` target.
    let dcomp_target = unsafe {
        dcomp_device
            .CreateTargetForHwnd(visual_hwnd, true)
            .map_err(|e| format!("CreateTargetForHwnd failed: {e}"))?
    };
    // SAFETY: Creates a DirectComposition visual owned by `dcomp_device`.
    let dcomp_visual = unsafe {
        dcomp_device
            .CreateVisual()
            .map_err(|e| format!("CreateVisual failed: {e}"))?
    };
    // SAFETY: Binds valid `swap_chain` to `dcomp_visual`, sets root, and commits batch.
    unsafe {
        dcomp_visual
            .SetContent(&swap_chain)
            .map_err(|e| format!("SetContent failed: {e}"))?;
        dcomp_target
            .SetRoot(&dcomp_visual)
            .map_err(|e| format!("SetRoot failed: {e}"))?;
        dcomp_device
            .Commit()
            .map_err(|e| format!("DComp Commit failed: {e}"))?;
    }

    Ok(GpuTarget {
        _dcomp_target: dcomp_target,
        _dcomp_visual: dcomp_visual,
        dcomp_device,
        _dcomp_module: dcomp_mod,
        d2d_target_bitmap,
        d2d_ctx,
        hl_brush: None,
        swap_chain,
        _d3d_device: d3d_device,
        sprite_cache: HashMap::new(),
        image_cache: HashMap::new(),
        is_warp,
    })
}

/// # Safety
///
/// Caller must invoke this strictly within an active `BeginDraw` / `EndDraw` bracket on a
/// valid `ctx`, with `factory`, `brush`, and any cached bitmaps/layouts belonging to `ctx`.
#[allow(clippy::too_many_arguments)]
unsafe fn draw_primitive_d2d(
    factory: &ID2D1Factory1,
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    hl_brush_slot: &mut Option<ID2D1SolidColorBrush>,
    dwrite: Option<&IDWriteFactory>,
    resolved_fonts: ResolvedFonts,
    text_cache: &mut HashMap<TextCacheKey, CachedTextLayout>,
    sprite_cache: &mut HashMap<SpriteCacheKey, ID2D1Bitmap1>,
    image_cache: &HashMap<String, ID2D1Bitmap1>,
    prim: &ScenePrimitive,
    dpi_scale: f32,
    clip_stack: &mut Vec<ClipKind>,
) {
    // SAFETY: Caller guarantees active BeginDraw/EndDraw session on valid D2D1 context.
    unsafe {
        match prim {
            ScenePrimitive::NotchSilhouetteFill {
                silhouette,
                fill,
                border_color,
                border_width_dp,
            } => {
                if let Some(geom) = build_silhouette_geometry(factory, silhouette) {
                    brush.SetColor(&to_d2d_color(*fill));
                    ctx.FillGeometry(&geom, brush, None);
                    if let Some(bc) = border_color {
                        if *border_width_dp > 0.0 {
                            brush.SetColor(&to_d2d_color(*bc));
                            ctx.DrawGeometry(&geom, brush, *border_width_dp, None);
                        }
                    }
                }
            }
            ScenePrimitive::RoundedRect {
                rect,
                radius_dp,
                fill,
                border_color,
                border_width_dp,
            } => {
                let rr = D2D1_ROUNDED_RECT {
                    rect: to_d2d_rect(*rect),
                    radiusX: *radius_dp,
                    radiusY: *radius_dp,
                };
                brush.SetColor(&to_d2d_color(*fill));
                ctx.FillRoundedRectangle(&rr, brush);
                if let Some(bc) = border_color {
                    if *border_width_dp > 0.0 {
                        brush.SetColor(&to_d2d_color(*bc));
                        ctx.DrawRoundedRectangle(&rr, brush, *border_width_dp, None);
                    }
                }
            }
            ScenePrimitive::LinearGradient {
                rect,
                radius_dp,
                start,
                end,
                stops,
            } => {
                if stops.len() >= 2 {
                    let d2d_stops: Vec<D2D1_GRADIENT_STOP> = stops
                        .iter()
                        .map(|s| D2D1_GRADIENT_STOP {
                            position: s.offset,
                            color: to_d2d_color(s.color),
                        })
                        .collect();
                    if let Ok(coll) = ctx.CreateGradientStopCollection(
                        &d2d_stops,
                        D2D1_COLOR_SPACE_SRGB,
                        D2D1_COLOR_SPACE_SRGB,
                        D2D1_BUFFER_PRECISION_8BPC_UNORM,
                        D2D1_EXTEND_MODE_CLAMP,
                        D2D1_COLOR_INTERPOLATION_MODE_STRAIGHT,
                    ) {
                        let mut props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default();
                        props.startPoint.X = start.x;
                        props.startPoint.Y = start.y;
                        props.endPoint.X = end.x;
                        props.endPoint.Y = end.y;
                        if let Ok(grad_brush) = ctx.CreateLinearGradientBrush(&props, None, &coll) {
                            let rr = D2D1_ROUNDED_RECT {
                                rect: to_d2d_rect(*rect),
                                radiusX: *radius_dp,
                                radiusY: *radius_dp,
                            };
                            ctx.FillRoundedRectangle(&rr, &grad_brush);
                        }
                    }
                }
            }
            ScenePrimitive::CircleArc {
                center,
                radius_dp,
                start_angle_deg,
                sweep_angle_deg,
                stroke_width_dp,
                color,
            } => {
                if *radius_dp > 0.0 && sweep_angle_deg.abs() > 0.1 {
                    if let Some(geom) = build_arc_geometry(
                        factory,
                        center.x,
                        center.y,
                        *radius_dp,
                        *start_angle_deg,
                        *sweep_angle_deg,
                    ) {
                        brush.SetColor(&to_d2d_color(*color));
                        ctx.DrawGeometry(&geom, brush, *stroke_width_dp, None);
                    }
                }
            }
            ScenePrimitive::SpriteBlit(blit) => {
                draw_sprite_d2d(ctx, sprite_cache, blit, dpi_scale);
            }
            ScenePrimitive::ImageBlit(blit) => {
                draw_image_d2d(factory, ctx, image_cache, blit);
            }
            ScenePrimitive::TextRun(run) => {
                if let Some(dw) = dwrite {
                    draw_text_d2d(
                        ctx,
                        brush,
                        hl_brush_slot,
                        dw,
                        resolved_fonts,
                        text_cache,
                        run,
                    );
                }
            }
            ScenePrimitive::ClipPush(shape) => match shape {
                ClipShape::Rect(r) => {
                    ctx.PushAxisAlignedClip(&to_d2d_rect(*r), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE);
                    clip_stack.push(ClipKind::AxisAligned);
                }
                ClipShape::RoundedRect { rect, radius_dp } => {
                    let rr = D2D1_ROUNDED_RECT {
                        rect: to_d2d_rect(*rect),
                        radiusX: *radius_dp,
                        radiusY: *radius_dp,
                    };
                    if let Ok(geom) = factory.CreateRoundedRectangleGeometry(&rr) {
                        if let Ok(layer) = ctx.CreateLayer(None) {
                            push_geometry_layer(ctx, &layer, &geom);
                            clip_stack.push(ClipKind::Layer);
                        } else {
                            clip_stack.push(ClipKind::Skipped);
                        }
                    } else {
                        clip_stack.push(ClipKind::Skipped);
                    }
                }
                ClipShape::Silhouette(sil) => {
                    if let Some(geom) = build_silhouette_geometry(factory, sil) {
                        if let Ok(layer) = ctx.CreateLayer(None) {
                            push_geometry_layer(ctx, &layer, &geom);
                            clip_stack.push(ClipKind::Layer);
                        } else {
                            clip_stack.push(ClipKind::Skipped);
                        }
                    } else {
                        clip_stack.push(ClipKind::Skipped);
                    }
                }
            },
            ScenePrimitive::ClipPop => {
                if let Some(kind) = clip_stack.pop() {
                    match kind {
                        ClipKind::AxisAligned => ctx.PopAxisAlignedClip(),
                        ClipKind::Layer => ctx.PopLayer(),
                        ClipKind::Skipped => {}
                    }
                }
            }
        }
    }
}

fn identity_params() -> D2D1_LAYER_PARAMETERS1 {
    let mut lp = D2D1_LAYER_PARAMETERS1::default();
    lp.maskTransform.M11 = 1.0;
    lp.maskTransform.M22 = 1.0;
    lp
}

/// # Safety
///
/// Caller must invoke this inside an active `BeginDraw` / `EndDraw` bracket on `ctx` with a
/// valid `layer` and `geom` created from `ctx`'s factory, and pair with a matching `PopLayer`.
unsafe fn push_geometry_layer(ctx: &ID2D1DeviceContext, layer: &ID2D1Layer, geom: &impl Interface) {
    let params = D2D1_LAYER_PARAMETERS1 {
        contentBounds: D2D_RECT_F {
            left: -4096.0,
            top: -4096.0,
            right: 4096.0,
            bottom: 4096.0,
        },
        geometricMask: std::mem::ManuallyDrop::new(
            geom.cast::<windows::Win32::Graphics::Direct2D::ID2D1Geometry>()
                .ok(),
        ),
        opacity: 1.0,
        opacityBrush: std::mem::ManuallyDrop::new(None),
        maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        maskTransform: identity_params().maskTransform,
        layerOptions: windows::Win32::Graphics::Direct2D::D2D1_LAYER_OPTIONS1_NONE,
    };
    // SAFETY: Caller pushes matched `ClipKind::Layer` to pop cleanly; `ManuallyDrop` fields
    // are explicitly released below right after `PushLayer` finishes reading them.
    unsafe {
        ctx.PushLayer(&params, layer);
        let _ = std::mem::ManuallyDrop::into_inner(params.geometricMask);
        let _ = std::mem::ManuallyDrop::into_inner(params.opacityBrush);
    }
}

/// # Safety
///
/// Caller must invoke this inside an active `BeginDraw` / `EndDraw` bracket on `ctx`, with
/// `cache` storing bitmaps created on `ctx`.
unsafe fn draw_sprite_d2d(
    ctx: &ID2D1DeviceContext,
    cache: &mut HashMap<SpriteCacheKey, ID2D1Bitmap1>,
    blit: &SpriteBlit,
    dpi_scale: f32,
) {
    let key = SpriteCacheKey {
        sheet: blit.sheet,
        state: blit.state,
        frame_idx: blit.frame_idx,
        hue_slot: blit.hue_slot,
        mirror_x: blit.mirror_x,
    };
    let sheet: SpriteSheet = blit.sheet.into();
    let state: SpriteState = blit.state.into();
    let (sw, sh) = sheet.dimensions();
    if !cache.contains_key(&key) {
        let (dw, dh, mut rgba) =
            decode_sprite_rgba(sheet, state, blit.frame_idx as usize, blit.hue_slot);
        if blit.mirror_x {
            flip_rgba_horizontal(&mut rgba, dw as usize, dh as usize);
        }
        if let Some(bmp) = upload_rgba_to_d2d_bitmap(ctx, dw, dh, &rgba, true) {
            cache.insert(
                SpriteCacheKey {
                    sheet: blit.sheet,
                    state: blit.state,
                    frame_idx: blit.frame_idx,
                    hue_slot: blit.hue_slot,
                    mirror_x: blit.mirror_x,
                },
                bmp,
            );
        }
    }
    let Some(bmp) = cache.get(&key) else {
        return;
    };

    // Strict pixel sharpness (ADR-006): identity matrix + integer physical-pixel snapping!
    let (sx, sy, rw, rh) = snap_sprite_rect_dip(
        blit.dest.x,
        blit.dest.y,
        blit.dest.w,
        blit.dest.h,
        sw,
        sh,
        dpi_scale,
    );
    let dst = to_d2d_rect(Rect::new(sx, sy, rw, rh));
    let id_mat = identity_params().maskTransform;
    // SAFETY: Draws with strictly identity matrix and nearest-neighbor filtering.
    unsafe {
        ctx.SetTransform(&id_mat);
        ctx.DrawBitmap(
            bmp,
            Some(&dst),
            blit.opacity.clamp(0.0, 1.0),
            D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
            None,
            None,
        );
    }
}

/// # Safety
///
/// Caller must invoke this inside an active `BeginDraw` / `EndDraw` bracket on `ctx`, with
/// `factory` matching `ctx` and `cache` storing bitmaps created on `ctx`.
unsafe fn draw_image_d2d(
    factory: &ID2D1Factory1,
    ctx: &ID2D1DeviceContext,
    cache: &HashMap<String, ID2D1Bitmap1>,
    blit: &ImageBlit,
) {
    let Some(bmp) = cache.get(&blit.image_key) else {
        return;
    };
    // SAFETY: `bmp` is a live `ID2D1Bitmap1` owned by `cache`.
    let (bw, bh) = unsafe {
        let sz = bmp.GetPixelSize();
        (sz.width as f32, sz.height as f32)
    };
    if bw <= 0.0 || bh <= 0.0 {
        return;
    }
    let (src_crop_rect, dest) = compute_image_rects(blit.dest, bw, bh, blit.fit, blit.src_crop);
    let src_rect = src_crop_rect.map(to_d2d_rect);

    let mut pushed_layer = false;
    if blit.corner_radius_dp > 0.0 {
        let rr = D2D1_ROUNDED_RECT {
            rect: to_d2d_rect(blit.dest),
            radiusX: blit.corner_radius_dp,
            radiusY: blit.corner_radius_dp,
        };
        // SAFETY: Valid D2D factory, context, rounded-rect geometry, and paired PopLayer below.
        if let Ok(geom) = unsafe { factory.CreateRoundedRectangleGeometry(&rr) } {
            // SAFETY: Valid active D2D device context.
            if let Ok(layer) = unsafe { ctx.CreateLayer(None) } {
                // SAFETY: Valid layer & geometry; popped after DrawBitmap.
                unsafe { push_geometry_layer(ctx, &layer, &geom) };
                pushed_layer = true;
            }
        }
    }

    // Rotation permitted strictly on linear `ImageBlit` (spinning vinyl art).
    if blit.rotation_deg.abs() > 0.01 {
        let c = blit.dest.center();
        let rad = blit.rotation_deg.to_radians();
        let cos = rad.cos();
        let sin = rad.sin();
        let mut lp = identity_params();
        lp.maskTransform.M11 = cos;
        lp.maskTransform.M12 = sin;
        lp.maskTransform.M21 = -sin;
        lp.maskTransform.M22 = cos;
        lp.maskTransform.M31 = c.x - c.x * cos + c.y * sin;
        lp.maskTransform.M32 = c.y - c.x * sin - c.y * cos;
        // SAFETY: Valid active context and stack matrix.
        unsafe { ctx.SetTransform(&lp.maskTransform) };
    }

    let d2d_dest = to_d2d_rect(dest);
    let id_mat = identity_params().maskTransform;
    // SAFETY: Draws valid bitmap with linear filtering, resets transform, and pops layer if pushed.
    unsafe {
        ctx.DrawBitmap(
            bmp,
            Some(&d2d_dest),
            blit.opacity.clamp(0.0, 1.0),
            D2D1_INTERPOLATION_MODE_LINEAR,
            src_rect.as_ref().map(|r| r as *const _),
            None,
        );
        ctx.SetTransform(&id_mat);
        if pushed_layer {
            ctx.PopLayer();
        }
    }
}

/// # Safety
///
/// Caller must invoke this inside an active `BeginDraw` / `EndDraw` bracket on `ctx`, with
/// `brush` created on `ctx` and `dwrite` matching the cached `IDWriteTextLayout` objects.
unsafe fn draw_text_d2d(
    ctx: &ID2D1DeviceContext,
    brush: &ID2D1SolidColorBrush,
    hl_brush_slot: &mut Option<ID2D1SolidColorBrush>,
    dwrite: &IDWriteFactory,
    resolved_fonts: ResolvedFonts,
    cache: &mut HashMap<TextCacheKey, CachedTextLayout>,
    run: &TextRun,
) {
    if run.text.is_empty() {
        return;
    }
    if cache.len() >= MAX_TEXT_CACHE {
        cache.clear();
    }
    let is_marquee = run.scroll_offset_x_dp > 0.0;
    let layout_w = if is_marquee {
        run.rect.w.max(4096.0)
    } else {
        run.rect.w.max(1.0)
    };
    let layout_h = run.rect.h.max(1.0);
    let key = TextCacheKey {
        text_id: run.text_id,
        text_len: run.text.len(),
        font_family: run.font_family,
        size_tenths: (run.font_size_dp * 10.0).round() as u32,
        weight: run.font_weight,
        max_w_tenths: (layout_w * 10.0).round() as u32,
        max_h_tenths: (layout_h * 10.0).round() as u32,
        line_height_tenths: (run.line_height_mult.max(1.0) * 10.0).round() as u32,
        ellipsis: run.ellipsis,
        align: run.align,
    };
    if !cache.contains_key(&key) {
        if let Some(layout) = create_text_layout(
            dwrite,
            resolved_fonts,
            &run.text,
            run.font_family,
            run.font_size_dp,
            run.font_weight,
            run.line_height_mult,
            layout_w,
            layout_h,
            run.align,
            run.ellipsis,
            !is_marquee,
        ) {
            let utf16_len = u32::try_from(run.text.encode_utf16().count()).unwrap_or(u32::MAX);
            cache.insert(
                TextCacheKey {
                    text_id: run.text_id,
                    text_len: run.text.len(),
                    font_family: run.font_family,
                    size_tenths: (run.font_size_dp * 10.0).round() as u32,
                    weight: run.font_weight,
                    max_w_tenths: (layout_w * 10.0).round() as u32,
                    max_h_tenths: (layout_h * 10.0).round() as u32,
                    line_height_tenths: (run.line_height_mult.max(1.0) * 10.0).round() as u32,
                    ellipsis: run.ellipsis,
                    align: run.align,
                },
                CachedTextLayout {
                    layout,
                    utf16_len,
                    has_highlight: false,
                },
            );
        }
    }
    let Some(entry) = cache.get_mut(&key) else {
        return;
    };

    // Clear any prior karaoke drawing effect before applying a new span (or plain redraw)
    // so backward seeks and replays never leave stale highlighted characters.
    if entry.has_highlight && entry.utf16_len > 0 {
        let full_range = DWRITE_TEXT_RANGE {
            startPosition: 0,
            length: entry.utf16_len,
        };
        // SAFETY: Passing `None` clears drawing effects across the valid UTF-16 range.
        unsafe {
            let _ = entry
                .layout
                .SetDrawingEffect(None::<&windows_core::IUnknown>, full_range);
        }
        entry.has_highlight = false;
    }

    // Apply UTF-16 karaoke highlight range via reused per-device `hl_brush` (S10).
    if let (Some(span), Some(hl_color)) = (run.highlight_span_utf16, run.highlight_color) {
        if span.len > 0 {
            if hl_brush_slot.is_none() {
                // SAFETY: Valid active D2D device context creating one reusable highlight brush.
                if let Ok(created) =
                    unsafe { ctx.CreateSolidColorBrush(&to_d2d_color(hl_color), None) }
                {
                    *hl_brush_slot = Some(created);
                }
            }
            if let Some(ref hl_brush) = hl_brush_slot {
                let sweep_len =
                    ((span.len as f32) * run.highlight_progress.clamp(0.0, 1.0)).round() as u32;
                let range = DWRITE_TEXT_RANGE {
                    startPosition: span.start,
                    length: sweep_len.max(1).min(span.len),
                };
                // SAFETY: Updates color on device-scoped brush and applies it to valid range.
                unsafe {
                    hl_brush.SetColor(&to_d2d_color(hl_color));
                    if entry.layout.SetDrawingEffect(hl_brush, range).is_ok() {
                        entry.has_highlight = true;
                    }
                }
            }
        }
    }

    let mut origin_props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default();
    origin_props.startPoint.X = run.rect.x - run.scroll_offset_x_dp;
    origin_props.startPoint.Y = run.rect.y;
    let origin = origin_props.startPoint;
    let draw_opts = if is_marquee {
        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT
    } else {
        D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT
    };
    // SAFETY: Draws cached DirectWrite layout within active `BeginDraw`/`EndDraw`.
    unsafe {
        brush.SetColor(&to_d2d_color(run.color));
        ctx.DrawTextLayout(origin, &entry.layout, brush, draw_opts);
    }
}

#[allow(clippy::too_many_arguments)]
fn create_text_layout(
    dwrite: &IDWriteFactory,
    resolved_fonts: ResolvedFonts,
    text: &str,
    font_family: FontFamily,
    font_size_dp: f32,
    font_weight: u16,
    line_height_mult: f32,
    max_w: f32,
    max_h: f32,
    align: TextAlign,
    ellipsis: bool,
    clip_trim: bool,
) -> Option<IDWriteTextLayout> {
    let family = resolved_fonts.family_pcwstr(font_family);
    // SAFETY: Creates DirectWrite text format with system-first fonts (zero bundled .ttf).
    let format: IDWriteTextFormat = unsafe {
        dwrite
            .CreateTextFormat(
                family,
                None,
                DWRITE_FONT_WEIGHT(i32::from(font_weight.clamp(100, 950))),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size_dp.max(8.0),
                w!("vi-VN"),
            )
            .ok()?
    };
    let dwrite_align = match align {
        TextAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
        TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
        TextAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
    };
    // SAFETY: Configures valid newly created `IDWriteTextFormat`.
    unsafe {
        let _ = format.SetTextAlignment(dwrite_align);
        let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
        let _ = format.SetReadingDirection(DWRITE_READING_DIRECTION_LEFT_TO_RIGHT);
        if ellipsis {
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        } else if format
            .SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)
            .is_err()
        {
            let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
        }
        if clip_trim {
            let trimming = DWRITE_TRIMMING {
                granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                delimiter: 0,
                delimiterCount: 0,
            };
            if let Ok(sign) = dwrite.CreateEllipsisTrimmingSign(&format) {
                let _ = format.SetTrimming(&trimming, &sign);
            } else {
                let _ = format.SetTrimming(&trimming, None);
            }
        }
        let eff_mult = line_height_mult.max(min_line_height_mult(font_family));
        let line_h = font_size_dp.max(8.0) * eff_mult;
        let baseline_factor = if matches!(font_family, FontFamily::UiSerif) {
            1.04
        } else {
            0.96
        };
        let _ = format.SetLineSpacing(
            DWRITE_LINE_SPACING_METHOD_UNIFORM,
            line_h,
            font_size_dp.max(8.0) * baseline_factor,
        );
    }

    let wide: Vec<u16> = text.encode_utf16().collect();
    // SAFETY: `wide` slice matches exact UTF-16 code-unit length.
    unsafe {
        dwrite
            .CreateTextLayout(&wide, &format, max_w.max(1.0), max_h.max(1.0))
            .ok()
    }
}

fn build_silhouette_geometry(
    factory: &ID2D1Factory1,
    sil: &NotchSilhouette,
) -> Option<ID2D1PathGeometry1> {
    if sil.width_dp <= 0.0 || sil.height_dp <= 0.0 {
        return None;
    }
    let half_w = sil.width_dp * 0.5;
    let left = sil.center_x - half_w;
    let right = sil.center_x + half_w;
    let h = sil.height_dp;

    let pt = |x: f32, y: f32| {
        let mut p = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default();
        p.startPoint.X = x;
        p.startPoint.Y = y;
        p.startPoint
    };

    // SAFETY: Direct2D geometry sink open/build/close sequence paired strictly in this fn.
    unsafe {
        let geom = factory.CreatePathGeometry().ok()?;
        let sink = geom.Open().ok()?;
        if sil.floating {
            let rt = sil.top_radius_dp.max(0.0).min(half_w).min(h * 0.5);
            let rb = sil.bottom_radius_dp.max(0.0).min(half_w).min(h - rt);
            sink.BeginFigure(pt(left + rt, 0.0), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(pt(right - rt, 0.0));
            if rt > 0.0 {
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: pt(right, rt),
                    size: D2D_SIZE_F {
                        width: rt,
                        height: rt,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
            }
            sink.AddLine(pt(right, h - rb));
            if rb > 0.0 {
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: pt(right - rb, h),
                    size: D2D_SIZE_F {
                        width: rb,
                        height: rb,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
            }
            sink.AddLine(pt(left + rb, h));
            if rb > 0.0 {
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: pt(left, h - rb),
                    size: D2D_SIZE_F {
                        width: rb,
                        height: rb,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
            }
            sink.AddLine(pt(left, rt));
            if rt > 0.0 {
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: pt(left + rt, 0.0),
                    size: D2D_SIZE_F {
                        width: rt,
                        height: rt,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
            }
        } else {
            // Exact circular concave ArcTo matching `NotchSilhouette::contains` (`u^2+v^2 >= 1.0`).
            let rt = sil.top_radius_dp.max(0.0).min(h * 0.5);
            let rb = sil.bottom_radius_dp.max(0.0).min(half_w).min(h - rt);
            sink.BeginFigure(pt(left - rt, 0.0), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddLine(pt(right + rt, 0.0));
            if rt > 0.0 {
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: pt(right, rt),
                    size: D2D_SIZE_F {
                        width: rt,
                        height: rt,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
            }
            sink.AddLine(pt(right, h - rb));
            if rb > 0.0 {
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: pt(right - rb, h),
                    size: D2D_SIZE_F {
                        width: rb,
                        height: rb,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
            }
            sink.AddLine(pt(left + rb, h));
            if rb > 0.0 {
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: pt(left, h - rb),
                    size: D2D_SIZE_F {
                        width: rb,
                        height: rb,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
            }
            sink.AddLine(pt(left, rt));
            if rt > 0.0 {
                sink.AddArc(&D2D1_ARC_SEGMENT {
                    point: pt(left - rt, 0.0),
                    size: D2D_SIZE_F {
                        width: rt,
                        height: rt,
                    },
                    rotationAngle: 0.0,
                    sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                    arcSize: D2D1_ARC_SIZE_SMALL,
                });
            }
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close().ok()?;
        Some(geom)
    }
}

fn build_arc_geometry(
    factory: &ID2D1Factory1,
    cx: f32,
    cy: f32,
    r: f32,
    start_deg: f32,
    sweep_deg: f32,
) -> Option<ID2D1PathGeometry1> {
    let clamped_sweep = sweep_deg.clamp(-359.9, 359.9);
    let a0 = start_deg.to_radians();
    let a1 = (start_deg + clamped_sweep).to_radians();
    let pt = |x: f32, y: f32| {
        let mut p = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES::default();
        p.startPoint.X = x;
        p.startPoint.Y = y;
        p.startPoint
    };
    let p0 = pt(cx + r * a0.cos(), cy + r * a0.sin());
    let p1 = pt(cx + r * a1.cos(), cy + r * a1.sin());
    let sweep_dir = if clamped_sweep >= 0.0 {
        D2D1_SWEEP_DIRECTION_CLOCKWISE
    } else {
        D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE
    };
    let arc_size = if clamped_sweep.abs() > 180.0 {
        D2D1_ARC_SIZE_LARGE
    } else {
        D2D1_ARC_SIZE_SMALL
    };
    // SAFETY: Paired open/figure/close on newly created path geometry.
    unsafe {
        let geom = factory.CreatePathGeometry().ok()?;
        let sink = geom.Open().ok()?;
        sink.BeginFigure(p0, D2D1_FIGURE_BEGIN_HOLLOW);
        sink.AddArc(&D2D1_ARC_SEGMENT {
            point: p1,
            size: D2D_SIZE_F {
                width: r,
                height: r,
            },
            rotationAngle: 0.0,
            sweepDirection: sweep_dir,
            arcSize: arc_size,
        });
        sink.EndFigure(D2D1_FIGURE_END_OPEN);
        sink.Close().ok()?;
        Some(geom)
    }
}

fn upload_rgba_to_d2d_bitmap(
    ctx: &ID2D1DeviceContext,
    w: u32,
    h: u32,
    rgba_straight: &[u8],
    _nearest_hint: bool,
) -> Option<ID2D1Bitmap1> {
    let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
    if w == 0 || h == 0 || rgba_straight.len() < expected {
        return None;
    }
    let mut bgra_premul = vec![0u8; expected];
    for i in (0..expected).step_by(4) {
        let r = u32::from(rgba_straight[i]);
        let g = u32::from(rgba_straight[i + 1]);
        let b = u32::from(rgba_straight[i + 2]);
        let a = u32::from(rgba_straight[i + 3]);
        bgra_premul[i] = ((b * a + 127) / 255) as u8;
        bgra_premul[i + 1] = ((g * a + 127) / 255) as u8;
        bgra_premul[i + 2] = ((r * a + 127) / 255) as u8;
        bgra_premul[i + 3] = a as u8;
    }
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    };
    // SAFETY: `bgra_premul` has length `w * h * 4` matching `pitch = w * 4`.
    unsafe {
        ctx.CreateBitmap(
            D2D_SIZE_U {
                width: w,
                height: h,
            },
            Some(bgra_premul.as_ptr().cast::<c_void>()),
            w * 4,
            &props,
        )
        .ok()
    }
}

fn flip_rgba_horizontal(rgba: &mut [u8], w: usize, h: usize) {
    if w == 0 || h == 0 {
        return;
    }
    for y in 0..h {
        let row = y * w * 4;
        for x in 0..(w / 2) {
            let i0 = row + x * 4;
            let i1 = row + (w - 1 - x) * 4;
            for c in 0..4 {
                rgba.swap(i0 + c, i1 + c);
            }
        }
    }
}

fn compute_image_rects(
    dest: Rect,
    src_w: f32,
    src_h: f32,
    fit: FitMode,
    explicit_crop: Option<Rect>,
) -> (Option<Rect>, Rect) {
    let base_crop = match explicit_crop {
        Some(c) if c.w > 0.0 && c.h > 0.0 => {
            if c.w <= 1.0 && c.h <= 1.0 && c.x <= 1.0 && c.y <= 1.0 {
                Rect::new(c.x * src_w, c.y * src_h, c.w * src_w, c.h * src_h)
            } else {
                c
            }
        }
        _ => Rect::new(0.0, 0.0, src_w, src_h),
    };
    let eff_w = base_crop.w.max(1e-3);
    let eff_h = base_crop.h.max(1e-3);
    match fit {
        FitMode::Stretch => (explicit_crop.map(|_| base_crop), dest),
        FitMode::Contain => {
            let s = (dest.w / eff_w).min(dest.h / eff_h);
            let w = eff_w * s;
            let h = eff_h * s;
            let fit_dest = Rect::new(
                dest.x + (dest.w - w) * 0.5,
                dest.y + (dest.h - h) * 0.5,
                w,
                h,
            );
            (explicit_crop.map(|_| base_crop), fit_dest)
        }
        FitMode::Cover => {
            if dest.w <= 0.0 || dest.h <= 0.0 {
                return (Some(base_crop), dest);
            }
            let src_aspect = eff_w / eff_h;
            let dst_aspect = dest.w / dest.h;
            let crop = if src_aspect > dst_aspect {
                let crop_w = eff_h * dst_aspect;
                Rect::new(
                    base_crop.x + (eff_w - crop_w) * 0.5,
                    base_crop.y,
                    crop_w,
                    eff_h,
                )
            } else if src_aspect < dst_aspect {
                let crop_h = eff_w / dst_aspect;
                Rect::new(
                    base_crop.x,
                    base_crop.y + (eff_h - crop_h) * 0.5,
                    eff_w,
                    crop_h,
                )
            } else {
                base_crop
            };
            (Some(crop), dest)
        }
    }
}

fn to_d2d_color(c: ColorRgba) -> D2D1_COLOR_F {
    let [r, g, b, a] = c.to_straight_f32();
    D2D1_COLOR_F { r, g, b, a }
}

fn to_d2d_rect(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.x + r.w,
        bottom: r.y + r.h,
    }
}

// Software DIB fallback helpers (premultiplied BGRA u32).
fn premul_bgra_u32(c: ColorRgba) -> u32 {
    let a = u32::from(c.a);
    let r = (u32::from(c.r) * a + 127) / 255;
    let g = (u32::from(c.g) * a + 127) / 255;
    let b = (u32::from(c.b) * a + 127) / 255;
    (a << 24) | (r << 16) | (g << 8) | b
}

fn blend_over(dst: u32, src: u32) -> u32 {
    let sa = (src >> 24) & 0xFF;
    if sa == 255 {
        return src;
    }
    if sa == 0 {
        return dst;
    }
    let inv = 255 - sa;
    let da = (dst >> 24) & 0xFF;
    let dr = (dst >> 16) & 0xFF;
    let dg = (dst >> 8) & 0xFF;
    let db = dst & 0xFF;
    let sr = (src >> 16) & 0xFF;
    let sg = (src >> 8) & 0xFF;
    let sb = src & 0xFF;
    let oa = sa + (da * inv + 127) / 255;
    let or = (sr + (dr * inv + 127) / 255).min(255);
    let og = (sg + (dg * inv + 127) / 255).min(255);
    let ob = (sb + (db * inv + 127) / 255).min(255);
    (oa.min(255) << 24) | (or << 16) | (og << 8) | ob
}

fn clip_allows(clips: &[ClipShape], px: f32, py: f32) -> bool {
    clips.iter().all(|c| c.contains(px, py))
}

fn clip_bounds_px(
    clips: &[ClipShape],
    w: usize,
    h: usize,
    scale: f32,
) -> (usize, usize, usize, usize) {
    let (mut x0, mut y0, mut x1, mut y1) = (0usize, 0usize, w, h);
    for c in clips {
        let (cx0, cy0, cx1, cy1) = match *c {
            ClipShape::Rect(r) | ClipShape::RoundedRect { rect: r, .. } => {
                (r.x, r.y, r.x + r.w, r.y + r.h)
            }
            ClipShape::Silhouette(sil) => {
                let ear = if sil.floating {
                    0.0
                } else {
                    sil.top_radius_dp.max(0.0)
                };
                let half_w = sil.width_dp * 0.5 + ear;
                (
                    sil.center_x - half_w,
                    0.0,
                    sil.center_x + half_w,
                    sil.height_dp,
                )
            }
        };
        x0 = x0.max(((cx0 * scale).floor().max(0.0) as usize).min(w));
        y0 = y0.max(((cy0 * scale).floor().max(0.0) as usize).min(h));
        x1 = x1.min(((cx1 * scale).ceil().max(0.0) as usize).min(w));
        y1 = y1.min(((cy1 * scale).ceil().max(0.0) as usize).min(h));
    }
    (x0, y0, x1, y1)
}

#[allow(clippy::too_many_arguments)]
fn sw_fill_silhouette(
    buf: &mut [u32],
    w: usize,
    h: usize,
    scale: f32,
    sil: &NotchSilhouette,
    fill: ColorRgba,
    border_color: Option<ColorRgba>,
    border_width_dp: f32,
    clips: &[ClipShape],
) {
    let src = premul_bgra_u32(fill);
    let border = border_color
        .filter(|_| border_width_dp > 0.0)
        .map(premul_bgra_u32);
    let bw = border_width_dp.max(0.0);
    let (cx0, cy0, cx1, cy1) = clip_bounds_px(clips, w, h, scale);
    let max_y = (((sil.height_dp + 1.0) * scale).ceil().max(0.0) as usize).min(cy1);
    for y in cy0..max_y {
        let py = (y as f32 + 0.5) / scale;
        let row = y * w;
        for x in cx0..cx1 {
            let px = (x as f32 + 0.5) / scale;
            if !sil.contains(px, py) || !clip_allows(clips, px, py) {
                continue;
            }
            let mut dst = blend_over(buf[row + x], src);
            if let Some(bc) = border {
                let is_edge = !sil.contains(px - bw, py)
                    || !sil.contains(px + bw, py)
                    || !sil.contains(px, py - bw)
                    || !sil.contains(px, py + bw);
                if is_edge {
                    dst = blend_over(dst, bc);
                }
            }
            buf[row + x] = dst;
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn sw_fill_rounded_rect(
    buf: &mut [u32],
    w: usize,
    h: usize,
    scale: f32,
    rect: Rect,
    radius_dp: f32,
    fill: ColorRgba,
    border_color: Option<ColorRgba>,
    border_width_dp: f32,
    clips: &[ClipShape],
) {
    let src = premul_bgra_u32(fill);
    let shape = ClipShape::RoundedRect { rect, radius_dp };
    let border = border_color.filter(|_| border_width_dp > 0.0).map(|bc| {
        let inset = Rect::new(
            rect.x + border_width_dp,
            rect.y + border_width_dp,
            (rect.w - border_width_dp * 2.0).max(0.0),
            (rect.h - border_width_dp * 2.0).max(0.0),
        );
        let inner_r = (radius_dp - border_width_dp).max(0.0);
        (
            premul_bgra_u32(bc),
            ClipShape::RoundedRect {
                rect: inset,
                radius_dp: inner_r,
            },
        )
    });
    let (cx0, cy0, cx1, cy1) = clip_bounds_px(clips, w, h, scale);
    let y0 = ((rect.y * scale).floor().max(0.0) as usize)
        .max(cy0)
        .min(cy1);
    let y1 = (((rect.y + rect.h) * scale).ceil().max(0.0) as usize).min(cy1);
    let x0 = ((rect.x * scale).floor().max(0.0) as usize)
        .max(cx0)
        .min(cx1);
    let x1 = (((rect.x + rect.w) * scale).ceil().max(0.0) as usize).min(cx1);
    for y in y0..y1 {
        let py = (y as f32 + 0.5) / scale;
        let row = y * w;
        for x in x0..x1 {
            let px = (x as f32 + 0.5) / scale;
            if !shape.contains(px, py) || !clip_allows(clips, px, py) {
                continue;
            }
            let mut dst = blend_over(buf[row + x], src);
            if let Some((bc, ref inner)) = border {
                if !inner.contains(px, py) {
                    dst = blend_over(dst, bc);
                }
            }
            buf[row + x] = dst;
        }
    }
}

fn sample_gradient_stops(stops: &[GradientStop], t: f32) -> ColorRgba {
    let clamped = t.clamp(0.0, 1.0);
    let first = stops[0];
    if clamped <= first.offset || stops.len() == 1 {
        return first.color;
    }
    for win in stops.windows(2) {
        let (a, b) = (win[0], win[1]);
        if clamped <= b.offset {
            let span = (b.offset - a.offset).max(1e-6);
            let f = ((clamped - a.offset) / span).clamp(0.0, 1.0);
            let lerp = |u: u8, v: u8| -> u8 {
                (f32::from(u) + (f32::from(v) - f32::from(u)) * f)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            return ColorRgba::new(
                lerp(a.color.r, b.color.r),
                lerp(a.color.g, b.color.g),
                lerp(a.color.b, b.color.b),
                lerp(a.color.a, b.color.a),
            );
        }
    }
    stops[stops.len() - 1].color
}

#[allow(clippy::too_many_arguments)]
fn sw_fill_linear_gradient(
    buf: &mut [u32],
    w: usize,
    h: usize,
    scale: f32,
    rect: Rect,
    radius_dp: f32,
    start: Point,
    end: Point,
    stops: &[GradientStop],
    clips: &[ClipShape],
) {
    if stops.is_empty() {
        return;
    }
    if stops.len() == 1 {
        sw_fill_rounded_rect(
            buf,
            w,
            h,
            scale,
            rect,
            radius_dp,
            stops[0].color,
            None,
            0.0,
            clips,
        );
        return;
    }
    let dx = end.x - start.x;
    let dy = end.y - start.y;
    let len_sq = dx * dx + dy * dy;
    let shape = ClipShape::RoundedRect { rect, radius_dp };
    let (cx0, cy0, cx1, cy1) = clip_bounds_px(clips, w, h, scale);
    let y0 = ((rect.y * scale).floor().max(0.0) as usize)
        .max(cy0)
        .min(cy1);
    let y1 = (((rect.y + rect.h) * scale).ceil().max(0.0) as usize).min(cy1);
    let x0 = ((rect.x * scale).floor().max(0.0) as usize)
        .max(cx0)
        .min(cx1);
    let x1 = (((rect.x + rect.w) * scale).ceil().max(0.0) as usize).min(cx1);
    for y in y0..y1 {
        let py = (y as f32 + 0.5) / scale;
        let row = y * w;
        for x in x0..x1 {
            let px = (x as f32 + 0.5) / scale;
            if !shape.contains(px, py) || !clip_allows(clips, px, py) {
                continue;
            }
            let t = if len_sq > 1e-6 {
                ((px - start.x) * dx + (py - start.y) * dy) / len_sq
            } else {
                0.0
            };
            let color = sample_gradient_stops(stops, t);
            buf[row + x] = blend_over(buf[row + x], premul_bgra_u32(color));
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn sw_stroke_circle_arc(
    buf: &mut [u32],
    w: usize,
    h: usize,
    scale: f32,
    center: Point,
    radius_dp: f32,
    start_angle_deg: f32,
    sweep_angle_deg: f32,
    stroke_width_dp: f32,
    color: ColorRgba,
    clips: &[ClipShape],
) {
    if radius_dp <= 0.0 || stroke_width_dp <= 0.0 || sweep_angle_deg.abs() <= 0.1 {
        return;
    }
    let hw = stroke_width_dp * 0.5;
    let aa_px = 0.75 / scale;
    let outer = radius_dp + hw + aa_px;
    let abs_sweep = sweep_angle_deg.abs().min(360.0);
    let (cx0, cy0, cx1, cy1) = clip_bounds_px(clips, w, h, scale);
    let y0 = (((center.y - outer) * scale).floor().max(0.0) as usize)
        .max(cy0)
        .min(cy1);
    let y1 = (((center.y + outer) * scale).ceil().max(0.0) as usize).min(cy1);
    let x0 = (((center.x - outer) * scale).floor().max(0.0) as usize)
        .max(cx0)
        .min(cx1);
    let x1 = (((center.x + outer) * scale).ceil().max(0.0) as usize).min(cx1);
    for y in y0..y1 {
        let py = (y as f32 + 0.5) / scale;
        let dy = py - center.y;
        let row = y * w;
        for x in x0..x1 {
            let px = (x as f32 + 0.5) / scale;
            let dx = px - center.x;
            let dist = (dx * dx + dy * dy).sqrt();
            let ring_dist = (dist - radius_dp).abs();
            if ring_dist > hw + aa_px {
                continue;
            }
            if abs_sweep < 359.9 {
                let theta_deg = dy.atan2(dx).to_degrees();
                let delta = if sweep_angle_deg >= 0.0 {
                    (theta_deg - start_angle_deg).rem_euclid(360.0)
                } else {
                    (start_angle_deg - theta_deg).rem_euclid(360.0)
                };
                if delta > abs_sweep {
                    continue;
                }
            }
            if !clip_allows(clips, px, py) {
                continue;
            }
            let cov = ((hw + aa_px - ring_dist) / (aa_px * 2.0)).clamp(0.0, 1.0);
            let a = (f32::from(color.a) * cov).round() as u8;
            if a == 0 {
                continue;
            }
            let c = ColorRgba::new(color.r, color.g, color.b, a);
            buf[row + x] = blend_over(buf[row + x], premul_bgra_u32(c));
        }
    }
}

fn sw_blit_sprite(
    buf: &mut [u32],
    w: usize,
    h: usize,
    scale: f32,
    blit: &SpriteBlit,
    clips: &[ClipShape],
) {
    let sheet: SpriteSheet = blit.sheet.into();
    let state: SpriteState = blit.state.into();
    let (sw, sh, mut rgba) =
        decode_sprite_rgba(sheet, state, blit.frame_idx as usize, blit.hue_slot);
    if blit.mirror_x {
        flip_rgba_horizontal(&mut rgba, sw as usize, sh as usize);
    }
    let (sx_dip, sy_dip, sw_dip, sh_dip) = snap_sprite_rect_dip(
        blit.dest.x,
        blit.dest.y,
        blit.dest.w,
        blit.dest.h,
        sw,
        sh,
        scale,
    );
    let dx0 = (sx_dip * scale).round() as isize;
    let dy0 = (sy_dip * scale).round() as isize;
    let dw = (sw_dip * scale).round().max(1.0) as usize;
    let dh = (sh_dip * scale).round().max(1.0) as usize;
    let op = blit.opacity.clamp(0.0, 1.0);
    for py in 0..dh {
        let ty = dy0 + py as isize;
        if ty < 0 || ty >= h as isize {
            continue;
        }
        let py_dip = (ty as f32 + 0.5) / scale;
        let sy = (py * sh as usize) / dh;
        for px in 0..dw {
            let tx = dx0 + px as isize;
            if tx < 0 || tx >= w as isize {
                continue;
            }
            let px_dip = (tx as f32 + 0.5) / scale;
            if !clip_allows(clips, px_dip, py_dip) {
                continue;
            }
            let sx = (px * sw as usize) / dw;
            let i = (sy * sw as usize + sx) * 4;
            if i + 3 >= rgba.len() {
                continue;
            }
            let a = ((rgba[i + 3] as f32) * op).round() as u8;
            if a == 0 {
                continue;
            }
            let c = ColorRgba::new(rgba[i], rgba[i + 1], rgba[i + 2], a);
            let dst_idx = (ty as usize) * w + (tx as usize);
            buf[dst_idx] = blend_over(buf[dst_idx], premul_bgra_u32(c));
        }
    }
}

fn sw_blit_image(
    buf: &mut [u32],
    w: usize,
    h: usize,
    scale: f32,
    art: &DecodedArtwork,
    blit: &ImageBlit,
    clips: &[ClipShape],
) {
    if art.width == 0 || art.height == 0 || blit.dest.w <= 0.0 || blit.dest.h <= 0.0 {
        return;
    }
    let (src_opt, fit_dest) = compute_image_rects(
        blit.dest,
        art.width as f32,
        art.height as f32,
        blit.fit,
        blit.src_crop,
    );
    let src = src_opt.unwrap_or_else(|| Rect::new(0.0, 0.0, art.width as f32, art.height as f32));
    if src.w <= 0.0 || src.h <= 0.0 || fit_dest.w <= 0.0 || fit_dest.h <= 0.0 {
        return;
    }
    let corner_mask = (blit.corner_radius_dp > 0.0).then_some(ClipShape::RoundedRect {
        rect: blit.dest,
        radius_dp: blit.corner_radius_dp,
    });
    let rotated = blit.rotation_deg.abs() > 0.01;
    let center = blit.dest.center();
    let rad = -blit.rotation_deg.to_radians();
    let (cos_r, sin_r) = (rad.cos(), rad.sin());
    let op = blit.opacity.clamp(0.0, 1.0);
    let (cx0, cy0, cx1, cy1) = clip_bounds_px(clips, w, h, scale);
    let pad = if rotated {
        let diag = (blit.dest.w * blit.dest.w + blit.dest.h * blit.dest.h).sqrt() * 0.5;
        Rect::new(center.x - diag, center.y - diag, diag * 2.0, diag * 2.0)
    } else {
        fit_dest
    };
    let y0 = ((pad.y * scale).floor().max(0.0) as usize)
        .max(cy0)
        .min(cy1);
    let y1 = (((pad.y + pad.h) * scale).ceil().max(0.0) as usize).min(cy1);
    let x0 = ((pad.x * scale).floor().max(0.0) as usize)
        .max(cx0)
        .min(cx1);
    let x1 = (((pad.x + pad.w) * scale).ceil().max(0.0) as usize).min(cx1);
    let iw = art.width as usize;
    let ih = art.height as usize;

    for y in y0..y1 {
        let py_dip = (y as f32 + 0.5) / scale;
        let row = y * w;
        for x in x0..x1 {
            let px_dip = (x as f32 + 0.5) / scale;
            if let Some(ref mask) = corner_mask {
                if !mask.contains(px_dip, py_dip) {
                    continue;
                }
            }
            if !clip_allows(clips, px_dip, py_dip) {
                continue;
            }
            let (lx, ly) = if rotated {
                let dx = px_dip - center.x;
                let dy = py_dip - center.y;
                (
                    center.x + dx * cos_r - dy * sin_r,
                    center.y + dx * sin_r + dy * cos_r,
                )
            } else {
                (px_dip, py_dip)
            };
            if !fit_dest.contains(lx, ly) {
                continue;
            }
            let u = ((lx - fit_dest.x) / fit_dest.w).clamp(0.0, 1.0);
            let v = ((ly - fit_dest.y) / fit_dest.h).clamp(0.0, 1.0);
            let sx = ((src.x + u * src.w).floor() as isize).clamp(0, (iw - 1) as isize) as usize;
            let sy = ((src.y + v * src.h).floor() as isize).clamp(0, (ih - 1) as isize) as usize;
            let idx = (sy * iw + sx) * 4;
            if idx + 3 >= art.rgba.len() {
                continue;
            }
            let a = (f32::from(art.rgba[idx + 3]) * op).round() as u8;
            if a == 0 {
                continue;
            }
            let c = ColorRgba::new(art.rgba[idx], art.rgba[idx + 1], art.rgba[idx + 2], a);
            buf[row + x] = blend_over(buf[row + x], premul_bgra_u32(c));
        }
    }
}

/// Renders UTF-16 text using a cached memory DC, scratch DIBSection, and cached `HFONT`
/// handles (S13), then composites onto `buf` so parked/software frames remain legible.
#[allow(clippy::too_many_arguments)]
fn sw_draw_text_gdi(
    cache: &mut SwTextCache,
    resolved_fonts: ResolvedFonts,
    buf: &mut [u32],
    w: usize,
    h: usize,
    scale: f32,
    run: &TextRun,
    clips: &[ClipShape],
) {
    if run.text.is_empty() || run.color.a == 0 || run.rect.w <= 0.0 || run.rect.h <= 0.0 {
        return;
    }
    let dw = (run.rect.w * scale).ceil().clamp(1.0, w as f32) as i32;
    let dh = (run.rect.h * scale).ceil().clamp(1.0, h as f32) as i32;
    let dx0 = (run.rect.x * scale).round() as isize;
    let dy0 = (run.rect.y * scale).round() as isize;
    let scroll_px = (run.scroll_offset_x_dp * scale).round() as i32;

    if !cache.ensure_surface(dw, dh) {
        return;
    }
    let font_h = -((run.font_size_dp * scale).round().max(8.0) as i32);
    let weight = i32::from(run.font_weight.clamp(100, 950));
    let hfont = cache.get_or_create_font(run.font_family, font_h, weight, resolved_fonts);

    let mut wide: Vec<u16> = run.text.encode_utf16().collect();
    let mut flags = DT_TOP | DT_NOPREFIX;
    flags |= match run.align {
        TextAlign::Left => DT_LEFT,
        TextAlign::Center => DT_CENTER,
        TextAlign::Right => DT_RIGHT,
    };
    if run.ellipsis && scroll_px == 0 {
        flags |= DT_SINGLELINE | DT_END_ELLIPSIS;
    } else if run.ellipsis {
        flags |= DT_SINGLELINE;
    } else if scroll_px == 0 {
        flags |= DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS;
    } else {
        flags |= DT_SINGLELINE;
    }

    let stride = cache.dib_w as usize;
    let dw_u = dw as usize;
    let dh_u = dh as usize;

    // SAFETY: Reuses validated `cache.mem_dc` and top-down DIBSection of size `(dib_w, dib_h)`
    // with `dib_w >= dw && dib_h >= dh`. Clears only the active `[0..dh, 0..dw]` region.
    unsafe {
        let total = stride.saturating_mul(cache.dib_h as usize);
        let dib_slice = std::slice::from_raw_parts_mut(cache.bits_ptr.cast::<u32>(), total);
        for py in 0..dh_u {
            let row = py * stride;
            dib_slice[row..row + dw_u].fill(0);
        }

        let prev_font = hfont.map(|hf| SelectObject(cache.mem_dc, HGDIOBJ(hf.0)));
        let _ = SetBkMode(cache.mem_dc, TRANSPARENT);
        let _ = SetTextColor(
            cache.mem_dc,
            windows::Win32::Foundation::COLORREF(0x00FF_FFFF),
        );
        let mut rc = windows::Win32::Foundation::RECT {
            left: -scroll_px,
            top: 0,
            right: dw,
            bottom: dh,
        };
        let _ = DrawTextW(cache.mem_dc, &mut wide, &mut rc, flags);
        let _ = GdiFlush();

        for py in 0..dh_u {
            let ty = dy0 + py as isize;
            if ty < 0 || ty >= h as isize {
                continue;
            }
            let py_dip = (ty as f32 + 0.5) / scale;
            let src_row = py * stride;
            let dst_row = (ty as usize) * w;
            for px in 0..dw_u {
                let p = dib_slice[src_row + px];
                let cov = ((p >> 16) & 0xFF).max((p >> 8) & 0xFF).max(p & 0xFF);
                if cov == 0 {
                    continue;
                }
                let tx = dx0 + px as isize;
                if tx < 0 || tx >= w as isize {
                    continue;
                }
                let px_dip = (tx as f32 + 0.5) / scale;
                if !clip_allows(clips, px_dip, py_dip) {
                    continue;
                }
                let a = ((cov * u32::from(run.color.a)) + 127) / 255;
                if a == 0 {
                    continue;
                }
                let c = ColorRgba::new(run.color.r, run.color.g, run.color.b, a as u8);
                buf[dst_row + (tx as usize)] =
                    blend_over(buf[dst_row + (tx as usize)], premul_bgra_u32(c));
            }
        }

        if let Some(pf) = prev_font {
            let _ = SelectObject(cache.mem_dc, pf);
        }
    }
}

/// Optional expanded-only DWM Acrylic via undocumented `SetWindowCompositionAttribute`.
#[repr(C)]
struct AccentPolicy {
    accent_state: u32,
    accent_flags: u32,
    gradient_color: u32,
    animation_id: u32,
}

#[repr(C)]
struct WindowCompositionAttribData {
    attrib: u32,
    pv_data: *mut c_void,
    cb_data: usize,
}

type SetWindowCompositionAttributeFn =
    unsafe extern "system" fn(HWND, *mut WindowCompositionAttribData) -> windows_core::BOOL;

fn cached_set_window_composition_attribute() -> Option<SetWindowCompositionAttributeFn> {
    use std::sync::OnceLock;
    static PROC_ADDR: OnceLock<usize> = OnceLock::new();
    let addr = *PROC_ADDR.get_or_init(|| {
        // SAFETY: `user32.dll` is permanently loaded in every Win32 GUI process; resolve once.
        unsafe {
            let module = GetModuleHandleW(w!("user32.dll"))
                .or_else(|_| LoadLibraryExW(w!("user32.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32));
            let Ok(hmod) = module else {
                return 0;
            };
            GetProcAddress(hmod, s!("SetWindowCompositionAttribute"))
                .map(|p| p as usize)
                .unwrap_or(0)
        }
    });
    if addr == 0 {
        return None;
    }
    // SAFETY: Non-zero address came from `GetProcAddress("SetWindowCompositionAttribute")`
    // on permanently-loaded `user32.dll` matching Microsoft's ABI signature.
    Some(unsafe { std::mem::transmute::<usize, SetWindowCompositionAttributeFn>(addr) })
}

fn apply_dwm_acrylic(hwnd: HWND, enable: bool) {
    let Some(set_fn) = cached_set_window_composition_attribute() else {
        return;
    };
    let mut policy = AccentPolicy {
        // 4 = ACCENT_ENABLE_ACRYLICBLURBEHIND, 0 = ACCENT_DISABLED
        accent_state: if enable { 4 } else { 0 },
        accent_flags: 2,
        gradient_color: if enable { 0xCC12_0C0A } else { 0 },
        animation_id: 0,
    };
    let mut data = WindowCompositionAttribData {
        attrib: 19, // WCA_ACCENT_POLICY
        pv_data: (&mut policy as *mut AccentPolicy).cast::<c_void>(),
        cb_data: std::mem::size_of::<AccentPolicy>(),
    };
    // SAFETY: Valid HWND and stack-pinned `WindowCompositionAttribData` / `AccentPolicy`.
    unsafe {
        let _ = set_fn(hwnd, &mut data);
    }
}
