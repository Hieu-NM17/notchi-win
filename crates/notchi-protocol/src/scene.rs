//! OS-agnostic geometry, canonical circular-`ArcTo` notch silhouette, hit-testing,
//! scene-graph primitives, frame-demand scheduling, and text measurement contract.

use serde::{Deserialize, Serialize};

use crate::agent::NotchiState;
use crate::text::Utf16Span;

/// Canonical closed-notch ear radius in DIPs (ADR-007).
pub const CLOSED_TOP_RADIUS_DP: f32 = 6.0;

/// Canonical expanded-panel concave top radius in DIPs (`20.0 + 12.0 = 32.0 dp` even sum, ADR-001).
pub const OPEN_TOP_RADIUS_DP: f32 = 20.0;

/// Canonical expanded-panel bottom corner radius in DIPs (ADR-007).
pub const OPEN_BOTTOM_RADIUS_DP: f32 = 24.0;

/// Canonical expanded-panel hit-test margin in DIPs (ADR-001).
pub const OPEN_HIT_MARGIN_DP: f32 = 12.0;

/// Fixed maximum DirectComposition surface width in DIPs (ADR-001).
pub const MAX_SURFACE_WIDTH_DP: f32 = 624.0;

/// Fixed maximum DirectComposition surface height in DIPs (ADR-001).
pub const MAX_SURFACE_HEIGHT_DP: f32 = 432.0;

/// Straight-alpha sRGB color (`0..=255` per channel).
///
/// Direct2D `D2D1_COLOR_F` consumes straight alpha; software DIB upload paths
/// convert via [`Self::to_premul_f32`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct ColorRgba {
    /// Red channel.
    pub r: u8,
    /// Green channel.
    pub g: u8,
    /// Blue channel.
    pub b: u8,
    /// Straight alpha channel (`0` = transparent, `255` = opaque).
    pub a: u8,
}

impl ColorRgba {
    /// Fully transparent black.
    pub const TRANSPARENT: Self = Self::new(0, 0, 0, 0);
    /// Opaque black.
    pub const BLACK: Self = Self::new(0, 0, 0, 255);
    /// Opaque white.
    pub const WHITE: Self = Self::new(255, 255, 255, 255);

    /// Constructs a straight-alpha RGBA color.
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self { r, g, b, a }
    }

    /// Constructs an opaque RGB color (`a = 255`).
    #[must_use]
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b, a: 255 }
    }

    /// Returns a copy with alpha replaced by `a`.
    #[must_use]
    pub const fn with_alpha(self, a: u8) -> Self {
        Self { a, ..self }
    }

    /// Converts to normalized straight-alpha `[r, g, b, a]` in `0.0..=1.0`.
    #[must_use]
    pub fn to_straight_f32(&self) -> [f32; 4] {
        [
            f32::from(self.r) / 255.0,
            f32::from(self.g) / 255.0,
            f32::from(self.b) / 255.0,
            f32::from(self.a) / 255.0,
        ]
    }

    /// Converts to normalized **premultiplied** `[r*a, g*a, b*a, a]` in `0.0..=1.0`.
    #[must_use]
    pub fn to_premul_f32(&self) -> [f32; 4] {
        let a = f32::from(self.a) / 255.0;
        [
            (f32::from(self.r) / 255.0) * a,
            (f32::from(self.g) / 255.0) * a,
            (f32::from(self.b) / 255.0) * a,
            a,
        ]
    }
}

/// 2D point in device-independent pixels (DIPs).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Point {
    /// Horizontal coordinate in DIPs.
    pub x: f32,
    /// Vertical coordinate in DIPs.
    pub y: f32,
}

impl Point {
    /// Creates a new point.
    #[must_use]
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// Axis-aligned rectangle in device-independent pixels (DIPs).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Rect {
    /// Left coordinate in DIPs.
    pub x: f32,
    /// Top coordinate in DIPs.
    pub y: f32,
    /// Width in DIPs.
    pub w: f32,
    /// Height in DIPs.
    pub h: f32,
}

impl Rect {
    /// Creates a new rectangle.
    #[must_use]
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    /// Returns the right edge (`x + w`).
    #[must_use]
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    /// Returns the bottom edge (`y + h`).
    #[must_use]
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    /// Returns the center point.
    #[must_use]
    pub fn center(&self) -> Point {
        Point::new(self.x + self.w * 0.5, self.y + self.h * 0.5)
    }

    /// Returns `true` when `(px, py)` lies inside or on the boundary of this rectangle.
    #[must_use]
    pub fn contains(&self, px: f32, py: f32) -> bool {
        self.w >= 0.0
            && self.h >= 0.0
            && px >= self.x
            && px <= self.right()
            && py >= self.y
            && py <= self.bottom()
    }

    /// Returns a rectangle inset by `(dx, dy)` on each side.
    #[must_use]
    pub fn inset(&self, dx: f32, dy: f32) -> Self {
        Self {
            x: self.x + dx,
            y: self.y + dy,
            w: (self.w - 2.0 * dx).max(0.0),
            h: (self.h - 2.0 * dy).max(0.0),
        }
    }

    /// Returns `true` when width or height is non-positive.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }
}

/// Canonical notch silhouette shared bit-for-bit between Direct2D circular `ArcTo`
/// rendering and the analytic `u² + v² >= 1.0` hit-mask (ADR-001, ADR-007).
///
/// The body spans horizontally `[center_x - width_dp/2, center_x + width_dp/2]`
/// and vertically `[0.0, height_dp]`. When `floating` is `false`, concave circular
/// ears of radius `top_radius_dp` extend outward to `[left - top_r, right + top_r]`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NotchSilhouette {
    /// Horizontal center of the notch body in canvas DIPs.
    pub center_x: f32,
    /// Body width (excluding concave top ears) in DIPs.
    pub width_dp: f32,
    /// Total height in DIPs.
    pub height_dp: f32,
    /// Top concave ear radius in DIPs (or top convex radius when `floating`).
    pub top_radius_dp: f32,
    /// Bottom convex corner radius in DIPs.
    pub bottom_radius_dp: f32,
    /// When `true`, renders a detached pill/card without top bezel concave ears.
    #[serde(default)]
    pub floating: bool,
}

impl Default for NotchSilhouette {
    fn default() -> Self {
        Self::open(480.0, 420.0, MAX_SURFACE_WIDTH_DP * 0.5)
    }
}

impl NotchSilhouette {
    /// Constructs a closed top-bezel notch (`top_radius_dp = 6.0`, `bottom_radius_dp = 12.0`).
    #[must_use]
    pub const fn closed(width_dp: f32, height_dp: f32, center_x: f32) -> Self {
        Self {
            center_x,
            width_dp,
            height_dp,
            top_radius_dp: CLOSED_TOP_RADIUS_DP,
            bottom_radius_dp: 12.0,
            floating: false,
        }
    }

    /// Constructs an expanded top-bezel panel (`top_radius_dp = 20.0`, `bottom_radius_dp = 24.0`).
    #[must_use]
    pub const fn open(width_dp: f32, height_dp: f32, center_x: f32) -> Self {
        Self {
            center_x,
            width_dp,
            height_dp,
            top_radius_dp: OPEN_TOP_RADIUS_DP,
            bottom_radius_dp: OPEN_BOTTOM_RADIUS_DP,
            floating: false,
        }
    }

    /// Total horizontal span including both concave ears (when anchored to top bezel).
    #[must_use]
    pub fn total_width_with_ears(&self) -> f32 {
        let body = self.width_dp.max(0.0);
        if self.floating {
            body
        } else {
            body + 2.0 * self.top_radius_dp.max(0.0)
        }
    }

    /// Analytic containment check matching the circular `ArcTo` geometry (`0.00 dp` drift).
    ///
    /// For concave top ears (`!floating`), pixels in the ear quadrant are inside iff
    /// `u² + v² >= 1.0`, matching Direct2D's circular arc boundary identically.
    #[must_use]
    pub fn contains(&self, px: f32, py: f32) -> bool {
        if !px.is_finite() || !py.is_finite() || self.width_dp <= 0.0 || self.height_dp <= 0.0 {
            return false;
        }
        let h = self.height_dp;
        if py < 0.0 || py > h {
            return false;
        }
        let half_w = self.width_dp * 0.5;
        let left = self.center_x - half_w;
        let right = self.center_x + half_w;

        if self.floating {
            let r_top = self.top_radius_dp.max(0.0).min(half_w).min(h * 0.5);
            let r_bot = self.bottom_radius_dp.max(0.0).min(half_w).min(h - r_top);
            if px < left || px > right {
                return false;
            }
            if py < r_top && r_top > 0.0 {
                if px < left + r_top {
                    let dx = px - (left + r_top);
                    let dy = py - r_top;
                    return dx * dx + dy * dy <= r_top * r_top;
                }
                if px > right - r_top {
                    let dx = px - (right - r_top);
                    let dy = py - r_top;
                    return dx * dx + dy * dy <= r_top * r_top;
                }
                return true;
            }
            return contains_bottom_corners(px, py, left, right, h, r_bot);
        }

        let r_top = self.top_radius_dp.max(0.0).min(h * 0.5);
        let r_bot = self.bottom_radius_dp.max(0.0).min(half_w).min(h - r_top);

        // Concave circular top ears (`y ∈ [0, r_top)`).
        if py < r_top && r_top > 0.0 {
            if px >= left && px <= right {
                return true;
            }
            if px >= left - r_top && px < left {
                let u = (px - (left - r_top)) / r_top;
                let v = (py - r_top) / r_top;
                return u * u + v * v >= 1.0;
            }
            if px > right && px <= right + r_top {
                let u = (px - (right + r_top)) / r_top;
                let v = (py - r_top) / r_top;
                return u * u + v * v >= 1.0;
            }
            return false;
        }

        if px < left || px > right {
            return false;
        }
        contains_bottom_corners(px, py, left, right, h, r_bot)
    }

    /// Returns a silhouette expanded outward by `margin_dp` for hover hit-mask padding.
    #[must_use]
    pub fn expanded_by(&self, margin_dp: f32) -> Self {
        let m = margin_dp.max(0.0);
        Self {
            center_x: self.center_x,
            width_dp: self.width_dp + 2.0 * m,
            height_dp: self.height_dp + m,
            top_radius_dp: self.top_radius_dp,
            bottom_radius_dp: self.bottom_radius_dp + m,
            floating: self.floating,
        }
    }
}

fn contains_bottom_corners(px: f32, py: f32, left: f32, right: f32, h: f32, r_bot: f32) -> bool {
    if py <= h - r_bot || r_bot <= 0.0 {
        return true;
    }
    if px < left + r_bot {
        let dx = px - (left + r_bot);
        let dy = py - (h - r_bot);
        return dx * dx + dy * dy <= r_bot * r_bot;
    }
    if px > right - r_bot {
        let dx = px - (right - r_bot);
        let dy = py - (h - r_bot);
        return dx * dx + dy * dy <= r_bot * r_bot;
    }
    true
}

/// Clipping or hit-mask shape primitive.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClipShape {
    /// Axis-aligned rectangle.
    Rect(Rect),
    /// Uniformly rounded rectangle.
    RoundedRect {
        /// Bounding rectangle in DIPs.
        rect: Rect,
        /// Corner radius in DIPs.
        radius_dp: f32,
    },
    /// Canonical notch silhouette.
    Silhouette(NotchSilhouette),
}

impl ClipShape {
    /// Returns `true` when `(px, py)` lies inside this shape.
    #[must_use]
    pub fn contains(&self, px: f32, py: f32) -> bool {
        match *self {
            Self::Rect(rect) => rect.contains(px, py),
            Self::RoundedRect { rect, radius_dp } => {
                if !rect.contains(px, py) {
                    return false;
                }
                let r = radius_dp.max(0.0).min(rect.w * 0.5).min(rect.h * 0.5);
                if r <= 0.0 {
                    return true;
                }
                let right = rect.right();
                let bottom = rect.bottom();
                if px < rect.x + r && py < rect.y + r {
                    let dx = px - (rect.x + r);
                    let dy = py - (rect.y + r);
                    dx * dx + dy * dy <= r * r
                } else if px > right - r && py < rect.y + r {
                    let dx = px - (right - r);
                    let dy = py - (rect.y + r);
                    dx * dx + dy * dy <= r * r
                } else if px < rect.x + r && py > bottom - r {
                    let dx = px - (rect.x + r);
                    let dy = py - (bottom - r);
                    dx * dx + dy * dy <= r * r
                } else if px > right - r && py > bottom - r {
                    let dx = px - (right - r);
                    let dy = py - (bottom - r);
                    dx * dx + dy * dy <= r * r
                } else {
                    true
                }
            }
            Self::Silhouette(sil) => sil.contains(px, py),
        }
    }
}

/// Cursor style requested by the active scene or hit zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorKind {
    /// Standard arrow pointer.
    #[default]
    Default,
    /// Clickable hand pointer.
    Pointer,
    /// Text selection I-beam.
    Text,
    /// Horizontal drag/scrub cursor.
    ResizeHorizontal,
}

/// Typed identifier for an interactive hit zone emitted by `notchi-ui`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct HitZoneId(pub u32);

/// Interactive clickable/hoverable region inside a [`HitTestFrame`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HitZone {
    /// Identifier returned on hit.
    pub id: HitZoneId,
    /// Bounding rectangle in canvas DIPs.
    pub rect: Rect,
    /// Optional accessible/debug label.
    #[serde(default)]
    pub label: Option<String>,
    /// Hover cursor style.
    #[serde(default)]
    pub cursor: CursorKind,
}

/// OS-agnostic hit-test classification (no Win32 `HT*` constants leak outside `notchi-win`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HitOutcome {
    /// Pointer landed inside an interactive zone.
    Inside(HitZoneId),
    /// Pointer is outside the notch silhouette / interactive mask.
    Outside,
}

/// Complete hit-mask and interactive zone snapshot for one rendered frame.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HitTestFrame {
    /// Primary notch silhouette geometry.
    pub silhouette: NotchSilhouette,
    /// Extra hover-retention margin in DIPs (`0.0` closed, `12.0` expanded).
    pub extra_margin_dip: f32,
    /// Additional shapes included in the OS click-through mask.
    #[serde(default)]
    pub mask_shapes: Vec<ClipShape>,
    /// Interactive zones ordered back-to-front (topmost zone wins).
    #[serde(default)]
    pub zones: Vec<HitZone>,
    /// When `true`, the host must snap the `alpha = 1/255` hit-mask on frame 0
    /// without throttling so closing animations never swallow clicks (ADR-001).
    #[serde(default)]
    pub shrink_immediate: bool,
}

impl HitTestFrame {
    /// Returns `true` when `(px, py)` falls inside the silhouette (padded by
    /// `extra_margin_dip`) or any entry in `mask_shapes`.
    #[must_use]
    pub fn contains_mask(&self, px: f32, py: f32) -> bool {
        let padded = if self.extra_margin_dip > 0.0 {
            self.silhouette.expanded_by(self.extra_margin_dip)
        } else {
            self.silhouette
        };
        if padded.contains(px, py) {
            return true;
        }
        self.mask_shapes.iter().any(|shape| shape.contains(px, py))
    }

    /// Evaluates the topmost matching [`HitZone`] within the active mask.
    #[must_use]
    pub fn hit_test(&self, px: f32, py: f32) -> HitOutcome {
        if !self.contains_mask(px, py) {
            return HitOutcome::Outside;
        }
        for zone in self.zones.iter().rev() {
            if zone.rect.contains(px, py) {
                return HitOutcome::Inside(zone.id);
            }
        }
        HitOutcome::Outside
    }
}

/// Image scaling mode for [`ImageBlit`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FitMode {
    /// Scale preserving aspect ratio so the entire image fits inside `dest`.
    Contain,
    /// Scale preserving aspect ratio to fill `dest`, cropping overflow.
    #[default]
    Cover,
    /// Stretch independently along X and Y to fill `dest`.
    Stretch,
}

/// Horizontal text alignment within [`TextRun::rect`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TextAlign {
    /// Left-aligned.
    #[default]
    Left,
    /// Horizontally centered.
    Center,
    /// Right-aligned.
    Right,
}

/// Logical system-first font family (ADR-007: zero bundled `.ttf` fonts).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontFamily {
    /// `Segoe UI Variable Text` -> `Segoe UI`.
    #[default]
    UiSans,
    /// `Segoe UI Variable Display` -> `Segoe UI`.
    UiSansDisplay,
    /// `Cambria` (MS Typography `1258 Vietnamese` + lining figures) -> `Palatino Linotype` -> `Georgia`.
    UiSerif,
    /// `Cascadia Mono` -> `Consolas`.
    UiMono,
}

/// Shaped text primitive carrying DirectWrite layout-cache ID and optional word highlight.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextRun {
    /// Stable layout-cache key for DirectWrite `IDWriteTextLayout`.
    pub text_id: u64,
    /// UTF-8 string content.
    pub text: String,
    /// Bounding layout rectangle in DIPs.
    pub rect: Rect,
    /// Logical font family.
    #[serde(default)]
    pub font_family: FontFamily,
    /// Font em size in DIPs.
    pub font_size_dp: f32,
    /// CSS/DirectWrite font weight (`400` regular, `600` semibold, `700` bold).
    #[serde(default = "default_font_weight")]
    pub font_weight: u16,
    /// Line height multiplier (`>= 1.2` recommended for Vietnamese diacritics).
    #[serde(default = "default_line_height_mult")]
    pub line_height_mult: f32,
    /// Base straight-alpha text color.
    pub color: ColorRgba,
    /// Horizontal alignment.
    #[serde(default)]
    pub align: TextAlign,
    /// Ellipsize overflowing lines when `true`.
    #[serde(default)]
    pub ellipsis: bool,
    /// Optional active word highlight range in UTF-16 code units.
    #[serde(default)]
    pub highlight_span_utf16: Option<Utf16Span>,
    /// Optional highlight foreground color for karaoke sweep.
    #[serde(default)]
    pub highlight_color: Option<ColorRgba>,
    /// Progress `0.0..=1.0` across `highlight_span_utf16`.
    #[serde(default)]
    pub highlight_progress: f32,
    /// Horizontal marquee/pan offset in DIPs.
    #[serde(default)]
    pub scroll_offset_x_dp: f32,
}

const fn default_font_weight() -> u16 {
    400
}

const fn default_line_height_mult() -> f32 {
    1.2
}

/// Identifier for the 4 clean-room 4-bpp embedded mascot sprite sheets (ADR-006).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpriteSheetId {
    /// Antigravity 24×24 orbital mascot.
    OrbitBot,
    /// OpenCode 24×24 retro CRT mecha mascot.
    TermMech,
    /// Antigravity 16×16 mini subagent sprite.
    OrbitMini,
    /// OpenCode 16×16 mini subagent sprite.
    TermMini,
}

/// Nearest-neighbor pixel-art sprite draw command.
///
/// By invariant (ADR-001, ADR-006), **`SpriteBlit` carries NO `rotation_deg` field**:
/// mascots always draw with `Matrix3x2::identity()` and integer physical-pixel snapping
/// to preserve razor-sharp pixel art across 100%–200% DPI.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SpriteBlit {
    /// Sprite family identifier.
    pub sheet: SpriteSheetId,
    /// Animation state row.
    pub state: NotchiState,
    /// Discrete animation frame index.
    pub frame_idx: u32,
    /// Palette hue-swap slot (`0..=5`).
    pub hue_slot: u8,
    /// Mirror horizontally when `true`.
    #[serde(default)]
    pub mirror_x: bool,
    /// Destination rectangle in DIPs.
    pub dest: Rect,
    /// Opacity multiplier (`0.0..=1.0`).
    #[serde(default = "default_opacity")]
    pub opacity: f32,
}

/// Linearly filtered bitmap draw command (album art, 16:9 MV thumbnail, spinning vinyl).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ImageBlit {
    /// Host-cached decoded bitmap key.
    pub image_key: String,
    /// Destination rectangle in DIPs.
    pub dest: Rect,
    /// Optional source crop rectangle in normalized or image coordinates.
    #[serde(default)]
    pub src_crop: Option<Rect>,
    /// Scaling/aspect fit mode.
    #[serde(default)]
    pub fit: FitMode,
    /// Corner rounding radius in DIPs.
    #[serde(default)]
    pub corner_radius_dp: f32,
    /// Clockwise rotation in degrees (used strictly for spinning vinyl album art).
    #[serde(default)]
    pub rotation_deg: f32,
    /// Opacity multiplier (`0.0..=1.0`).
    #[serde(default = "default_opacity")]
    pub opacity: f32,
}

const fn default_opacity() -> f32 {
    1.0
}

/// Color stop along a linear gradient.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct GradientStop {
    /// Normalized position along the gradient vector (`0.0..=1.0`).
    pub offset: f32,
    /// Stop color (straight-alpha sRGB).
    pub color: ColorRgba,
}

/// The 8 scene-graph rendering primitives (with paired `ClipPush`/`ClipPop`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScenePrimitive {
    /// Filled canonical notch silhouette with optional border stroke.
    NotchSilhouetteFill {
        /// Silhouette geometry.
        silhouette: NotchSilhouette,
        /// Interior fill color.
        fill: ColorRgba,
        /// Optional hairline border color.
        border_color: Option<ColorRgba>,
        /// Border stroke width in DIPs.
        border_width_dp: f32,
    },
    /// Filled rounded rectangle with optional border stroke.
    RoundedRect {
        /// Bounding rectangle.
        rect: Rect,
        /// Corner radius in DIPs.
        radius_dp: f32,
        /// Interior fill color.
        fill: ColorRgba,
        /// Optional border color.
        border_color: Option<ColorRgba>,
        /// Border stroke width in DIPs.
        border_width_dp: f32,
    },
    /// Rounded-rectangle linear gradient fill.
    LinearGradient {
        /// Bounding rectangle.
        rect: Rect,
        /// Corner radius in DIPs.
        radius_dp: f32,
        /// Gradient start point in canvas DIPs.
        start: Point,
        /// Gradient end point in canvas DIPs.
        end: Point,
        /// Ordered color stops.
        stops: Vec<GradientStop>,
    },
    /// Stroked circular arc (used for collapsed usage ring and spinners).
    CircleArc {
        /// Arc center in canvas DIPs.
        center: Point,
        /// Radius in DIPs.
        radius_dp: f32,
        /// Start angle in degrees (0 = 3 o'clock, increasing clockwise).
        start_angle_deg: f32,
        /// Sweep angle in degrees.
        sweep_angle_deg: f32,
        /// Stroke width in DIPs.
        stroke_width_dp: f32,
        /// Stroke color.
        color: ColorRgba,
    },
    /// Nearest-neighbor mascot sprite draw (no rotation).
    SpriteBlit(SpriteBlit),
    /// Linearly filtered image/thumbnail draw.
    ImageBlit(ImageBlit),
    /// Shaped text run.
    TextRun(TextRun),
    /// Pushes a clip shape onto the renderer stack.
    ClipPush(ClipShape),
    /// Pops the most recently pushed clip shape.
    ClipPop,
}

/// Host frame-scheduling demand driving 0% idle CPU (ADR-001, ADR-005).
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameDemand {
    /// No scheduled redraw until an input or state event arrives.
    #[default]
    Idle,
    /// Sleep until monotonic timestamp `mono_s` (e.g., next lyric line or sleep timer).
    WakeAt {
        /// Target monotonic wakeup time in seconds.
        mono_s: f64,
    },
    /// Continuous animation cadence.
    Animate {
        /// Requested target frame rate (`1..=120`).
        fps: u8,
    },
}

/// Complete renderer-agnostic frame description emitted by `notchi-ui`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RenderScene {
    /// Logical canvas dimensions `(width_dp, height_dp)`.
    pub canvas_size_dp: (f32, f32),
    /// Ordered draw commands (back-to-front).
    pub primitives: Vec<ScenePrimitive>,
    /// Synchronized hit-mask and clickable zones.
    pub hit_test: HitTestFrame,
    /// Scheduling demand for the next frame.
    pub frame_demand: FrameDemand,
    /// Whether the overlay requests keyboard focus (e.g., text input active).
    pub wants_keyboard_focus: bool,
    /// Cursor shape for the currently hovered element.
    pub active_cursor: CursorKind,
}

impl RenderScene {
    /// Returns `true` when every [`ScenePrimitive::ClipPush`] is matched by a
    /// corresponding [`ScenePrimitive::ClipPop`] without ever underflowing.
    #[must_use]
    pub fn has_balanced_clips(&self) -> bool {
        let mut depth: usize = 0;
        for primitive in &self.primitives {
            match primitive {
                ScenePrimitive::ClipPush(_) => depth = depth.saturating_add(1),
                ScenePrimitive::ClipPop => {
                    if depth == 0 {
                        return false;
                    }
                    depth -= 1;
                }
                _ => {}
            }
        }
        depth == 0
    }
}

/// Text layout measurement contract implemented by DirectWrite on Windows and
/// deterministic stubs in Linux tests/headless builds.
pub trait TextMeasurer {
    /// Measures the single-line advance width of `text` in DIPs (cached by `text_id`).
    fn measure_text_width(
        &self,
        text_id: u64,
        text: &str,
        font_family: FontFamily,
        font_size_dp: f32,
        font_weight: u16,
    ) -> f32;

    /// Measures `(start_x_dp, width_dp)` for each UTF-16 span within `text`
    /// (cached by `text_id`).
    fn measure_word_ranges(
        &self,
        text_id: u64,
        text: &str,
        font_family: FontFamily,
        font_size_dp: f32,
        font_weight: u16,
        ranges_u16: &[Utf16Span],
    ) -> Vec<(f32, f32)>;
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    struct StubMeasurer;

    impl TextMeasurer for StubMeasurer {
        fn measure_text_width(
            &self,
            _text_id: u64,
            text: &str,
            _font_family: FontFamily,
            font_size_dp: f32,
            _font_weight: u16,
        ) -> f32 {
            (text.encode_utf16().count() as f32) * font_size_dp * 0.5
        }

        fn measure_word_ranges(
            &self,
            _text_id: u64,
            _text: &str,
            _font_family: FontFamily,
            font_size_dp: f32,
            _font_weight: u16,
            ranges_u16: &[Utf16Span],
        ) -> Vec<(f32, f32)> {
            let unit = font_size_dp * 0.5;
            ranges_u16
                .iter()
                .map(|r| (r.start as f32 * unit, r.len as f32 * unit))
                .collect()
        }
    }

    #[test]
    fn color_straight_and_premul_conversion() {
        let c = ColorRgba::new(255, 128, 0, 128);
        let straight = c.to_straight_f32();
        let premul = c.to_premul_f32();
        assert!((straight[0] - 1.0).abs() < 1e-4);
        assert!((straight[3] - 128.0 / 255.0).abs() < 1e-4);
        assert!((premul[0] - straight[3]).abs() < 1e-4);
        assert!((premul[1] - straight[1] * straight[3]).abs() < 1e-4);
        assert_eq!(premul[2], 0.0);
        assert_eq!(
            ColorRgba::rgb(1, 2, 3).with_alpha(99),
            ColorRgba::new(1, 2, 3, 99)
        );
    }

    #[test]
    fn rect_geometry_helpers() {
        let r = Rect::new(10.0, 20.0, 100.0, 50.0);
        assert_eq!(r.right(), 110.0);
        assert_eq!(r.bottom(), 70.0);
        assert_eq!(r.center(), Point::new(60.0, 45.0));
        assert!(r.contains(10.0, 20.0));
        assert!(r.contains(110.0, 70.0));
        assert!(!r.contains(9.9, 20.0));
        let inset = r.inset(5.0, 10.0);
        assert_eq!(inset, Rect::new(15.0, 30.0, 90.0, 30.0));
        assert!(r.inset(60.0, 0.0).is_empty());
    }

    #[test]
    fn notch_silhouette_open_defaults_and_even_dpi_sum() {
        let sil = NotchSilhouette::open(480.0, 420.0, MAX_SURFACE_WIDTH_DP * 0.5);
        assert_eq!(sil.top_radius_dp, 20.0);
        assert_eq!(sil.bottom_radius_dp, 24.0);
        assert_eq!(sil.top_radius_dp + OPEN_HIT_MARGIN_DP, 32.0);
        assert_eq!(sil.total_width_with_ears(), 520.0);
        assert!(!sil.floating);
    }

    #[test]
    fn notch_silhouette_concave_ear_analytic_hit_math() {
        let sil = NotchSilhouette::open(480.0, 420.0, 312.0);
        let left = 312.0 - 240.0; // 72.0
        let right = 312.0 + 240.0; // 552.0

        // Inside body and bezel edge.
        assert!(sil.contains(312.0, 0.0));
        assert!(sil.contains(312.0, 200.0));
        assert!(sil.contains(312.0, 420.0));
        assert!(!sil.contains(312.0, -0.5));
        assert!(!sil.contains(312.0, 420.5));
        assert!(!sil.contains(f32::NAN, 10.0));

        // Left concave ear tip (u=0, v=-1 -> u²+v²=1.0).
        assert!(sil.contains(left - 20.0, 0.0));
        // Cutout void below concave arc (u=0, v=-0.5 -> 0.25 < 1.0).
        assert!(!sil.contains(left - 20.0, 10.0));
        // Solid corner near top bezel (u=0.9, v=-0.9 -> 1.62 >= 1.0).
        assert!(sil.contains(left - 2.0, 2.0));
        // Symmetric right concave ear.
        assert!(sil.contains(right + 20.0, 0.0));
        assert!(!sil.contains(right + 20.0, 10.0));
        assert!(sil.contains(right + 2.0, 2.0));

        // Convex bottom corners.
        assert!(!sil.contains(left, 420.0));
        assert!(sil.contains(left + 24.0, 396.0));
        assert!(!sil.contains(right, 420.0));
        assert!(sil.contains(right - 24.0, 420.0));
    }

    #[test]
    fn notch_silhouette_floating_and_closed_modes() {
        let closed = NotchSilhouette::closed(300.0, 34.0, 200.0);
        assert_eq!(closed.top_radius_dp, 6.0);
        assert_eq!(closed.total_width_with_ears(), 312.0);
        assert!(closed.contains(44.0, 0.0)); // left ear tip

        let floating = NotchSilhouette {
            floating: true,
            ..closed
        };
        assert_eq!(floating.total_width_with_ears(), 300.0);
        assert!(!floating.contains(44.0, 0.0));
        assert!(!floating.contains(50.0, 0.0)); // top-left rounded corner clipped
        assert!(floating.contains(200.0, 17.0));
    }

    #[test]
    fn hit_test_frame_respects_z_order_margin_mask_and_shrink_immediate() {
        let sil = NotchSilhouette::open(200.0, 100.0, 200.0);
        let frame = HitTestFrame {
            silhouette: sil,
            extra_margin_dip: 12.0,
            mask_shapes: vec![ClipShape::RoundedRect {
                rect: Rect::new(400.0, 10.0, 40.0, 40.0),
                radius_dp: 8.0,
            }],
            zones: vec![
                HitZone {
                    id: HitZoneId(1),
                    rect: Rect::new(100.0, 0.0, 200.0, 100.0),
                    label: Some("body".to_owned()),
                    cursor: CursorKind::Default,
                },
                HitZone {
                    id: HitZoneId(2),
                    rect: Rect::new(150.0, 20.0, 40.0, 30.0),
                    label: Some("btn".to_owned()),
                    cursor: CursorKind::Pointer,
                },
                HitZone {
                    id: HitZoneId(3),
                    rect: Rect::new(405.0, 15.0, 30.0, 30.0),
                    label: Some("pill".to_owned()),
                    cursor: CursorKind::Pointer,
                },
            ],
            shrink_immediate: true,
        };

        assert_eq!(
            frame.hit_test(160.0, 30.0),
            HitOutcome::Inside(HitZoneId(2))
        );
        assert_eq!(
            frame.hit_test(110.0, 50.0),
            HitOutcome::Inside(HitZoneId(1))
        );
        assert_eq!(
            frame.hit_test(420.0, 30.0),
            HitOutcome::Inside(HitZoneId(3))
        );
        assert_eq!(frame.hit_test(10.0, 200.0), HitOutcome::Outside);
        // Margin allows mask hit just outside body bottom.
        assert!(frame.contains_mask(200.0, 111.0));
        assert!(!frame.contains_mask(200.0, 113.0));
    }

    #[test]
    fn clip_shape_rounded_rect_corners() {
        let shape = ClipShape::RoundedRect {
            rect: Rect::new(0.0, 0.0, 40.0, 40.0),
            radius_dp: 10.0,
        };
        assert!(!shape.contains(0.0, 0.0));
        assert!(shape.contains(20.0, 20.0));
        assert!(shape.contains(10.0, 0.0));
        assert!(!shape.contains(40.0, 40.0));
    }

    #[test]
    fn render_scene_clip_balance_and_sprite_blit_has_no_rotation_field() {
        let blit = SpriteBlit {
            sheet: SpriteSheetId::OrbitBot,
            state: NotchiState::Thinking,
            frame_idx: 2,
            hue_slot: 3,
            mirror_x: true,
            dest: Rect::new(10.0, 10.0, 24.0, 24.0),
            opacity: 1.0,
        };
        let blit_json = serde_json::to_value(blit).unwrap();
        assert!(blit_json.get("rotation_deg").is_none());
        assert!(blit_json.get("pivot").is_none());

        let sil = NotchSilhouette::closed(220.0, 34.0, 150.0);
        let mut scene = RenderScene {
            canvas_size_dp: (MAX_SURFACE_WIDTH_DP, MAX_SURFACE_HEIGHT_DP),
            primitives: vec![
                ScenePrimitive::NotchSilhouetteFill {
                    silhouette: sil,
                    fill: ColorRgba::BLACK,
                    border_color: None,
                    border_width_dp: 0.0,
                },
                ScenePrimitive::ClipPush(ClipShape::Silhouette(sil)),
                ScenePrimitive::SpriteBlit(blit),
                ScenePrimitive::ClipPop,
            ],
            hit_test: HitTestFrame {
                silhouette: sil,
                extra_margin_dip: 0.0,
                mask_shapes: vec![],
                zones: vec![],
                shrink_immediate: false,
            },
            frame_demand: FrameDemand::WakeAt { mono_s: 12.5 },
            wants_keyboard_focus: false,
            active_cursor: CursorKind::Default,
        };
        assert!(scene.has_balanced_clips());

        scene.primitives.push(ScenePrimitive::ClipPop);
        assert!(!scene.has_balanced_clips());

        scene.primitives.pop();
        scene
            .primitives
            .push(ScenePrimitive::ClipPush(ClipShape::Rect(Rect::new(
                0.0, 0.0, 1.0, 1.0,
            ))));
        assert!(!scene.has_balanced_clips());
    }

    #[test]
    fn text_measurer_stub_and_scene_serde_roundtrip() {
        let measurer = StubMeasurer;
        let w = measurer.measure_text_width(1, "Em ơi", FontFamily::UiSans, 16.0, 600);
        assert!((w - 40.0).abs() < 1e-4);
        let ranges = measurer.measure_word_ranges(
            1,
            "Em ơi",
            FontFamily::UiSans,
            16.0,
            600,
            &[Utf16Span::new(0, 2), Utf16Span::new(3, 2)],
        );
        assert_eq!(ranges, vec![(0.0, 16.0), (24.0, 16.0)]);

        let img = ScenePrimitive::ImageBlit(ImageBlit {
            image_key: "album_1".to_owned(),
            dest: Rect::new(0.0, 0.0, 88.0, 88.0),
            src_crop: None,
            fit: FitMode::Cover,
            corner_radius_dp: 44.0,
            rotation_deg: 45.0,
            opacity: 1.0,
        });
        let json = serde_json::to_string(&img).unwrap();
        let back: ScenePrimitive = serde_json::from_str(&json).unwrap();
        assert_eq!(img, back);
    }
}
