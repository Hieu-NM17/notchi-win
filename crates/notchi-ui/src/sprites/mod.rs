//! Clean-room 4-bpp palette-indexed embedded pixel-art mascot sprites.
//!
//! Zero external or copyrighted assets: `OrbitBot` (Antigravity orbital bot),
//! `TermMech` (OpenCode terminal mecha bot), `OrbitMini`, and `TermMini` are
//! original designs packed at compile time into `.rodata` (`288 B` per `24x24`
//! frame, `128 B` per `16x16` frame, `36 B` per `12x6` visor overlay).

pub mod orbit;
pub mod term;

use notchi_protocol::{NotchiState, SpriteSheetId};
use serde::{Deserialize, Serialize};

/// Parent mascot sprite dimensions (pixels).
pub const PARENT_SIZE: u32 = 24;
/// Mini-subagent sprite dimensions (pixels).
pub const MINI_SIZE: u32 = 16;
/// Decoupled visor overlay dimensions (pixels).
pub const VISOR_W: u32 = 12;
/// Decoupled visor overlay height (pixels).
pub const VISOR_H: u32 = 6;
/// Visor overlay anchor `(x, y)` inside `24x24` parent sprites.
pub const VISOR_ANCHOR_X: u32 = 6;
/// Visor overlay anchor Y inside `24x24` parent sprites.
pub const VISOR_ANCHOR_Y: u32 = 8;

/// Number of packed bytes in a `24x24` 4-bpp frame (`24 * 24 / 2`).
pub const PARENT_FRAME_BYTES: usize = 288;
/// Number of packed bytes in a `16x16` 4-bpp frame (`16 * 16 / 2`).
pub const MINI_FRAME_BYTES: usize = 128;
/// Number of packed bytes in a `12x6` 4-bpp visor overlay (`12 * 6 / 2`).
pub const VISOR_FRAME_BYTES: usize = 36;

/// Mascot sprite sheet selector (original clean-room families + mini subagents).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpriteSheet {
    /// Antigravity cosmic/orbital floating bot (`24x24`).
    OrbitBot,
    /// OpenCode retro CRT terminal mecha bot (`24x24`).
    TermMech,
    /// Antigravity mini orbital drone (`16x16`).
    OrbitMini,
    /// OpenCode mini terminal cube (`16x16`).
    TermMini,
}

impl SpriteSheet {
    /// Native sprite `(width, height)` in pixels.
    pub const fn dimensions(self) -> (u32, u32) {
        match self {
            Self::OrbitBot | Self::TermMech => (PARENT_SIZE, PARENT_SIZE),
            Self::OrbitMini | Self::TermMini => (MINI_SIZE, MINI_SIZE),
        }
    }

    /// Returns `true` for `16x16` mini-subagent sheets.
    pub const fn is_mini(self) -> bool {
        matches!(self, Self::OrbitMini | Self::TermMini)
    }

    /// Returns the matching `16x16` mini sheet for a parent family.
    pub const fn mini(self) -> Self {
        match self {
            Self::OrbitBot | Self::OrbitMini => Self::OrbitMini,
            Self::TermMech | Self::TermMini => Self::TermMini,
        }
    }
}

/// Animation state matching the 8-state `NotchiStateMachine`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SpriteState {
    Idle,
    Working,
    Reading,
    Thinking,
    WaitingPermission,
    AskingQuestion,
    Compacting,
    Sleeping,
}

impl SpriteState {
    /// All 8 canonical states in order.
    pub const ALL: [Self; 8] = [
        Self::Idle,
        Self::Working,
        Self::Reading,
        Self::Thinking,
        Self::WaitingPermission,
        Self::AskingQuestion,
        Self::Compacting,
        Self::Sleeping,
    ];

    /// Target animation frames per second.
    pub const fn fps(self) -> f32 {
        match self {
            Self::Compacting => 6.0,
            Self::Working => 4.0,
            Self::Idle
            | Self::Reading
            | Self::Thinking
            | Self::WaitingPermission
            | Self::AskingQuestion => 3.0,
            Self::Sleeping => 2.0,
        }
    }

    /// Vertical bob amplitude in `dp` (snapped to integer physical pixels on render).
    pub const fn bob_amp_dp(self) -> f32 {
        match self {
            Self::Working | Self::WaitingPermission => 1.5,
            Self::Idle | Self::Reading | Self::Thinking | Self::AskingQuestion => 1.0,
            Self::Compacting | Self::Sleeping => 0.0,
        }
    }
}

impl From<NotchiState> for SpriteState {
    fn from(value: NotchiState) -> Self {
        match value {
            NotchiState::Idle => Self::Idle,
            NotchiState::Working => Self::Working,
            NotchiState::Reading => Self::Reading,
            NotchiState::Thinking => Self::Thinking,
            NotchiState::WaitingPermission => Self::WaitingPermission,
            NotchiState::AskingQuestion => Self::AskingQuestion,
            NotchiState::Compacting => Self::Compacting,
            NotchiState::Sleeping => Self::Sleeping,
        }
    }
}

impl From<SpriteSheet> for SpriteSheetId {
    fn from(value: SpriteSheet) -> Self {
        match value {
            SpriteSheet::OrbitBot => Self::OrbitBot,
            SpriteSheet::TermMech => Self::TermMech,
            SpriteSheet::OrbitMini => Self::OrbitMini,
            SpriteSheet::TermMini => Self::TermMini,
        }
    }
}

impl From<SpriteSheetId> for SpriteSheet {
    fn from(value: SpriteSheetId) -> Self {
        match value {
            SpriteSheetId::OrbitBot => Self::OrbitBot,
            SpriteSheetId::TermMech => Self::TermMech,
            SpriteSheetId::OrbitMini => Self::OrbitMini,
            SpriteSheetId::TermMini => Self::TermMini,
        }
    }
}

/// Decoupled `12x6` emotion visor overlays composited onto parent mascots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum VisorOverlay {
    Calm,
    Focus,
    Curiosity,
    Happy,
    Elated,
    Sad,
    Sob,
}

/// Number of session palette hue variants (`hue_slot` `0..=5`).
pub const HUE_SLOT_COUNT: usize = 6;

/// Human-readable hue names in slot order `0..=5`.
pub const HUE_NAMES: [&str; HUE_SLOT_COUNT] =
    ["Cyan", "Blue", "Emerald", "Amber", "Purple", "Pink"];

/// Swappable primary ramp (`indices 1..=4`: highlight, body, shadow, glow).
pub const HUE_RAMPS: [[[u8; 4]; 4]; HUE_SLOT_COUNT] = [
    // 0: Cyan (195 deg) — OrbitBot signature
    [
        [0x7D, 0xD3, 0xFC, 0xFF],
        [0x38, 0xBD, 0xF8, 0xFF],
        [0x02, 0x84, 0xC7, 0xFF],
        [0xA7, 0x8B, 0xFA, 0xFF],
    ],
    // 1: Blue (218 deg)
    [
        [0x93, 0xC5, 0xFD, 0xFF],
        [0x3B, 0x82, 0xF6, 0xFF],
        [0x1D, 0x4E, 0xD8, 0xFF],
        [0x38, 0xBD, 0xF8, 0xFF],
    ],
    // 2: Emerald (158 deg) — TermMech signature
    [
        [0x6E, 0xE7, 0xB7, 0xFF],
        [0x10, 0xB9, 0x81, 0xFF],
        [0x04, 0x78, 0x57, 0xFF],
        [0xFB, 0xBF, 0x24, 0xFF],
    ],
    // 3: Amber (38 deg)
    [
        [0xFD, 0xE6, 0x8A, 0xFF],
        [0xF5, 0x9E, 0x0B, 0xFF],
        [0xB4, 0x53, 0x09, 0xFF],
        [0x38, 0xBD, 0xF8, 0xFF],
    ],
    // 4: Purple (265 deg)
    [
        [0xDD, 0xD6, 0xFE, 0xFF],
        [0x8B, 0x5C, 0xF6, 0xFF],
        [0x5B, 0x21, 0xB6, 0xFF],
        [0xF4, 0x72, 0xB6, 0xFF],
    ],
    // 5: Pink (330 deg)
    [
        [0xFB, 0xCF, 0xE8, 0xFF],
        [0xEC, 0x48, 0x99, 0xFF],
        [0x9D, 0x17, 0x4D, 0xFF],
        [0x67, 0xE8, 0xF9, 0xFF],
    ],
];

/// Builds the 16-entry straight-alpha RGBA palette for a family + hue slot.
///
/// Only indices `1..=4` change across `hue_slot` values; indices `0` and
/// `5..=15` (transparent, outline ink, visor glass, bright eyes, alert/warn,
/// chassis metals, FX) stay invariant for crisp contrast.
pub const fn build_palette(is_term: bool, hue_slot: u8) -> [[u8; 4]; 16] {
    let ramp = HUE_RAMPS[(hue_slot as usize) % HUE_SLOT_COUNT];
    let outline = if is_term {
        [0x0B, 0x12, 0x10, 0xFF]
    } else {
        [0x0E, 0x11, 0x20, 0xFF]
    };
    let visor = if is_term {
        [0x07, 0x13, 0x10, 0xFF]
    } else {
        [0x0B, 0x10, 0x26, 0xFF]
    };
    let eye = if is_term {
        [0xD1, 0xFA, 0xE5, 0xFF]
    } else {
        [0xF0, 0xF9, 0xFF, 0xFF]
    };
    let (metal_hi, metal_mid, metal_lo) = if is_term {
        (
            [0x94, 0xA3, 0xB8, 0xFF],
            [0x47, 0x55, 0x69, 0xFF],
            [0x1E, 0x29, 0x3B, 0xFF],
        )
    } else {
        (
            [0xCB, 0xD5, 0xE1, 0xFF],
            [0x64, 0x74, 0x8B, 0xFF],
            [0x33, 0x41, 0x55, 0xFF],
        )
    };
    let zzz = if is_term {
        [0x6E, 0xE7, 0xB7, 0xFF]
    } else {
        [0x93, 0xC5, 0xFD, 0xFF]
    };

    [
        [0x00, 0x00, 0x00, 0x00], // 0: transparent
        ramp[0],                  // 1: highlight (hue-swapped)
        ramp[1],                  // 2: primary body (hue-swapped)
        ramp[2],                  // 3: shadow (hue-swapped)
        ramp[3],                  // 4: glow / orbit / LED (hue-swapped)
        outline,                  // 5: dark ink outline
        visor,                    // 6: visor / CRT dark glass
        eye,                      // 7: eye / phosphor bright
        [0xFF, 0x45, 0x3A, 0xFF], // 8: alert red / blush
        [0xFF, 0xD6, 0x0A, 0xFF], // 9: warning amber
        metal_hi,                 // 10: metal hi
        metal_mid,                // 11: metal mid
        metal_lo,                 // 12: metal lo
        [0xFF, 0xFF, 0xFF, 0xFF], // 13: spark white
        zzz,                      // 14: Zzz / soft glow
        [0x60, 0xA5, 0xFA, 0xFF], // 15: tear / aqua
    ]
}

/// Converts a single legend ASCII character to its 4-bit palette index.
pub const fn char_to_nibble(b: u8) -> u8 {
    match b {
        b'.' => 0,
        b'H' => 1,
        b'P' => 2,
        b'S' => 3,
        b'G' => 4,
        b'#' => 5,
        b'V' => 6,
        b'E' => 7,
        b'R' => 8,
        b'Y' => 9,
        b'L' => 10,
        b'M' => 11,
        b'D' => 12,
        b'W' => 13,
        b'Z' => 14,
        b'T' => 15,
        _ => 0,
    }
}

/// Packs a `24x24` ASCII art grid into 288 4-bpp bytes (high nibble = even `x`).
pub const fn pack_24x24(rows: [&[u8; 24]; 24]) -> [u8; PARENT_FRAME_BYTES] {
    let mut out = [0u8; PARENT_FRAME_BYTES];
    let mut y = 0;
    while y < 24 {
        let mut x = 0;
        while x < 24 {
            let hi = char_to_nibble(rows[y][x]);
            let lo = char_to_nibble(rows[y][x + 1]);
            out[y * 12 + x / 2] = (hi << 4) | lo;
            x += 2;
        }
        y += 1;
    }
    out
}

/// Packs a `16x16` ASCII art grid into 128 4-bpp bytes (high nibble = even `x`).
pub const fn pack_16x16(rows: [&[u8; 16]; 16]) -> [u8; MINI_FRAME_BYTES] {
    let mut out = [0u8; MINI_FRAME_BYTES];
    let mut y = 0;
    while y < 16 {
        let mut x = 0;
        while x < 16 {
            let hi = char_to_nibble(rows[y][x]);
            let lo = char_to_nibble(rows[y][x + 1]);
            out[y * 8 + x / 2] = (hi << 4) | lo;
            x += 2;
        }
        y += 1;
    }
    out
}

/// Packs a `12x6` ASCII visor overlay into 36 4-bpp bytes (high nibble = even `x`).
pub const fn pack_12x6(rows: [&[u8; 12]; 6]) -> [u8; VISOR_FRAME_BYTES] {
    let mut out = [0u8; VISOR_FRAME_BYTES];
    let mut y = 0;
    while y < 6 {
        let mut x = 0;
        while x < 12 {
            let hi = char_to_nibble(rows[y][x]);
            let lo = char_to_nibble(rows[y][x + 1]);
            out[y * 6 + x / 2] = (hi << 4) | lo;
            x += 2;
        }
        y += 1;
    }
    out
}

/// Returns the static packed frame slice list for `(sheet, state)`.
pub fn sheet_frames(sheet: SpriteSheet, state: SpriteState) -> &'static [&'static [u8]] {
    match sheet {
        SpriteSheet::OrbitBot => orbit::parent_frames(state),
        SpriteSheet::TermMech => term::parent_frames(state),
        SpriteSheet::OrbitMini => orbit::mini_frames(state),
        SpriteSheet::TermMini => term::mini_frames(state),
    }
}

/// Returns the decoupled `12x6` visor overlay frame bytes for an emotion class.
pub fn visor_overlay_bytes(is_term: bool, visor: VisorOverlay) -> &'static [u8; VISOR_FRAME_BYTES] {
    match (is_term, visor) {
        (false, VisorOverlay::Calm) => &VISOR_ORBIT_CALM,
        (false, VisorOverlay::Focus) => &VISOR_ORBIT_FOCUS,
        (false, VisorOverlay::Curiosity) => &VISOR_ORBIT_CURIOSITY,
        (false, VisorOverlay::Happy) => &VISOR_ORBIT_HAPPY,
        (false, VisorOverlay::Elated) => &VISOR_ORBIT_ELATED,
        (false, VisorOverlay::Sad) => &VISOR_ORBIT_SAD,
        (false, VisorOverlay::Sob) => &VISOR_ORBIT_SOB,
        (true, VisorOverlay::Calm) => &VISOR_TERM_CALM,
        (true, VisorOverlay::Focus) => &VISOR_TERM_FOCUS,
        (true, VisorOverlay::Curiosity) => &VISOR_TERM_CURIOSITY,
        (true, VisorOverlay::Happy) => &VISOR_TERM_HAPPY,
        (true, VisorOverlay::Elated) => &VISOR_TERM_ELATED,
        (true, VisorOverlay::Sad) => &VISOR_TERM_SAD,
        (true, VisorOverlay::Sob) => &VISOR_TERM_SOB,
    }
}

/// Decodes a packed 4-bpp mascot frame into a straight-alpha RGBA pixel buffer.
///
/// Returns `(width, height, rgba_bytes)` with `rgba_bytes.len() == width * height * 4`.
pub fn decode_sprite_rgba(
    sheet: SpriteSheet,
    state: SpriteState,
    frame: usize,
    hue_slot: u8,
) -> (u32, u32, Vec<u8>) {
    let (w, h) = sheet.dimensions();
    let is_term = matches!(sheet, SpriteSheet::TermMech | SpriteSheet::TermMini);
    let palette = build_palette(is_term, hue_slot);
    let frames = sheet_frames(sheet, state);
    let packed = frames[frame % frames.len()];
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);

    for &byte in packed {
        let hi = (byte >> 4) as usize;
        let lo = (byte & 0x0F) as usize;
        rgba.extend_from_slice(&palette[hi]);
        rgba.extend_from_slice(&palette[lo]);
    }

    (w, h, rgba)
}

/// Decodes a mascot frame and optionally composites a `12x6` emotion visor overlay.
///
/// Non-zero visor pixels replace the base visor area at `(VISOR_ANCHOR_X, VISOR_ANCHOR_Y)`.
pub fn decode_sprite_with_visor_rgba(
    sheet: SpriteSheet,
    state: SpriteState,
    frame: usize,
    hue_slot: u8,
    visor: Option<VisorOverlay>,
) -> (u32, u32, Vec<u8>) {
    let (w, h, mut rgba) = decode_sprite_rgba(sheet, state, frame, hue_slot);
    if sheet.is_mini()
        || matches!(
            state,
            SpriteState::Sleeping | SpriteState::WaitingPermission
        )
    {
        return (w, h, rgba);
    }
    if let Some(v) = visor {
        let is_term = matches!(sheet, SpriteSheet::TermMech | SpriteSheet::TermMini);
        let palette = build_palette(is_term, hue_slot);
        let overlay = visor_overlay_bytes(is_term, v);
        for vy in 0..VISOR_H {
            for vx in 0..VISOR_W {
                let idx = (vy * VISOR_W + vx) as usize;
                let packed = overlay[idx / 2];
                let nibble = if idx.is_multiple_of(2) {
                    (packed >> 4) as usize
                } else {
                    (packed & 0x0F) as usize
                };
                if nibble != 0 {
                    let dx = VISOR_ANCHOR_X + vx;
                    let dy = VISOR_ANCHOR_Y + vy;
                    let off = ((dy * w + dx) * 4) as usize;
                    let c = palette[nibble];
                    rgba[off..off + 4].copy_from_slice(&c);
                }
            }
        }
    }
    (w, h, rgba)
}

/// Snaps a sprite destination box to an exact integer multiple of `native_w x native_h`
/// physical pixels, centered inside the logical slot (zero mixels at 125% / 150% DPI).
pub fn snap_sprite_rect_dip(
    dst_x: f32,
    dst_y: f32,
    dst_w: f32,
    dst_h: f32,
    native_w: u32,
    native_h: u32,
    dpi_scale: f32,
) -> (f32, f32, f32, f32) {
    let scale = dpi_scale.max(0.5);
    let target_px_w = dst_w * scale;
    let target_px_h = dst_h * scale;
    let kw = (target_px_w / native_w as f32).floor().max(1.0);
    let kh = (target_px_h / native_h as f32).floor().max(1.0);
    let k = kw.min(kh);
    let snapped_px_w = (native_w as f32) * k;
    let snapped_px_h = (native_h as f32) * k;
    let snapped_dip_w = snapped_px_w / scale;
    let snapped_dip_h = snapped_px_h / scale;
    let centered_x = (((dst_x + (dst_w - snapped_dip_w) * 0.5) * scale).round()) / scale;
    let centered_y = (((dst_y + (dst_h - snapped_dip_h) * 0.5) * scale).round()) / scale;
    (centered_x, centered_y, snapped_dip_w, snapped_dip_h)
}

/// Deterministic FNV-1a 64-bit hash used for sprite loop phase offsets and IDs.
pub const fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        i += 1;
    }
    hash
}

/// Seeds a per-session loop phase offset inside `[0, 120.0)` seconds so
/// sibling mascots never bob in robotic lockstep.
pub fn sprite_phase_offset_s(session_id: &str, sheet: SpriteSheet, state: SpriteState) -> f64 {
    let mut h = fnv1a_64(session_id.as_bytes());
    h ^= (sheet as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    h = h.wrapping_mul(0x0000_0100_0000_01b3);
    h ^= (state as u64).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    ((h % 120_000) as f64) / 1000.0
}

/// Deterministic default hue slot (`0..=5`) derived from a session identifier.
pub fn default_hue_slot(session_id: &str, is_opencode: bool) -> u8 {
    let h = fnv1a_64(session_id.as_bytes());
    let base = if is_opencode { 2 } else { 0 };
    (((h as usize) + base) % HUE_SLOT_COUNT) as u8
}

// ---------------------------------------------------------------------------
// Decoupled 12x6 emotion visor overlays (anchor: x=6, y=8 inside 24x24 frame)
// ---------------------------------------------------------------------------

const VISOR_ORBIT_CALM: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVVVVVVVV",
    b"VVVVVVVVVVVV",
    b"VVEEVVVVEEVV",
    b"VVEEVVVVEEVV",
    b"VVVVVVVVVVVV",
    b"VVVVVVVVVVVV",
]);

const VISOR_ORBIT_FOCUS: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVVVVVVVV",
    b"VVVVVVVVVVVV",
    b"VEEEVVVVEEEV",
    b"VVEEVVVVEEVV",
    b"VVVVVVVVVVVV",
    b"VVVVVVVVVVVV",
]);

const VISOR_ORBIT_CURIOSITY: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVVVVVVVV",
    b"VVVVVVVEEEVV",
    b"VVEEVVVE.EVV",
    b"VVEEVVVEEEVV",
    b"VVVVVVVVVVVV",
    b"VVVVVVVVVVVV",
]);

const VISOR_ORBIT_HAPPY: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVVVVVVVV",
    b"VVEEVVVVEEVV",
    b"VEVVEVVEVVEV",
    b"VVVVVVVVVVVV",
    b"VRVVVVVVVVRV",
    b"VVVVVVVVVVVV",
]);

const VISOR_ORBIT_ELATED: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VWVVVVVVVVWV",
    b"VVEEVVVVEEVV",
    b"VEVVEVVEVVEV",
    b"VVVVVVVVVVVV",
    b"VRRVVVVVVRRV",
    b"VVVVVVVVVVVV",
]);

const VISOR_ORBIT_SAD: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVVVVVVVV",
    b"VVVVVVVVVVVV",
    b"VVVVVVVVVVVV",
    b"VEEEVVVVEEEV",
    b"VVTTEEEETTVV",
    b"VVVVVVVVVVVV",
]);

const VISOR_ORBIT_SOB: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVVVVVVVV",
    b"VEVVEVVEVVEV",
    b"VVEEVVVVEEVV",
    b"VEVVEVVEVVEV",
    b"VVTVVVVVVTVV",
    b"VVTVVVVVVTVV",
]);

const VISOR_TERM_CALM: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVVVVVVVV",
    b"VVEVVVVVVVVV",
    b"VVVEVVVVVVVV",
    b"VVEVVVVEEEVV",
    b"VVVVVVVVVVVV",
    b"VVVVVVVVVVVV",
]);

const VISOR_TERM_FOCUS: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVVVVVVVV",
    b"VEEVVVVVVVEV",
    b"VVEEVVVVVEVV",
    b"VEEVVVVEEEVV",
    b"VVVVVVVVVVVV",
    b"VVVVVVVVVVVV",
]);

const VISOR_TERM_CURIOSITY: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVVVVVVVV",
    b"VVEVVVVVYVVV",
    b"VVVEVVVVYVVV",
    b"VVEVVVVVVVVV",
    b"VVVVVVVVYVVV",
    b"VVVVVVVVVVVV",
]);

const VISOR_TERM_HAPPY: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVVVVVVVV",
    b"VVEEVVVVEEVV",
    b"VEVVEVVEVVEV",
    b"VVVVVVVVVVVV",
    b"VVVEEEEVVVVV",
    b"VVVVVVVVVVVV",
]);

const VISOR_TERM_ELATED: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVWVVVVVV",
    b"VVEEVVVVEEVV",
    b"VEVVEVVEVVEV",
    b"VRVVWWWWVVRV",
    b"VVVVWWWWVVVV",
    b"VVVVVVVVVVVV",
]);

const VISOR_TERM_SAD: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVVVVVVVV",
    b"VVVVVVVVVVVV",
    b"VVEEVVVVEEVV",
    b"VVVVEEEEVVVV",
    b"VVTVVVVVVVVV",
    b"VVVVVVVVVVVV",
]);

const VISOR_TERM_SOB: [u8; VISOR_FRAME_BYTES] = pack_12x6([
    b"VVVVVVVVVVVV",
    b"VEVVEVVEVVEV",
    b"VVEEVVVVEEVV",
    b"VEVVEVVEVVEV",
    b"VVTVVVVVVTVV",
    b"VVTVVVVVVTVV",
]);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_sheets_and_states_have_exact_packed_bytes_and_valid_rgba() {
        for sheet in [
            SpriteSheet::OrbitBot,
            SpriteSheet::TermMech,
            SpriteSheet::OrbitMini,
            SpriteSheet::TermMini,
        ] {
            let (ew, eh) = sheet.dimensions();
            let expected_packed = (ew * eh / 2) as usize;
            for state in SpriteState::ALL {
                let frames = sheet_frames(sheet, state);
                assert!(!frames.is_empty());
                for (fi, frame) in frames.iter().enumerate() {
                    assert_eq!(frame.len(), expected_packed);
                    let (w, h, rgba) = decode_sprite_rgba(sheet, state, fi, (fi % 6) as u8);
                    assert_eq!((w, h), (ew, eh));
                    assert_eq!(rgba.len(), (ew * eh * 4) as usize);
                    let opaque = rgba
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .filter(|p| p[3] == 255)
                        .count();
                    assert!(opaque >= 20, "frame {sheet:?}/{state:?}/{fi} looks empty");
                }
            }
        }
    }

    #[test]
    fn hue_swap_only_modifies_indices_1_to_4() {
        for is_term in [false, true] {
            let p0 = build_palette(is_term, 0);
            for slot in 1..HUE_SLOT_COUNT {
                let p = build_palette(is_term, slot as u8);
                assert_eq!(p[0], p0[0], "transparent index altered");
                for idx in 5..16 {
                    assert_eq!(p[idx], p0[idx], "fixed index {idx} altered for slot {slot}");
                }
                assert_ne!(p[2], p0[2], "primary body hue did not swap for slot {slot}");
            }
        }
    }

    #[test]
    fn integer_pixel_snap_avoids_mixels_across_windows_dpis() {
        for dpi in [1.0_f32, 1.25, 1.5, 2.0] {
            let (_, _, w, h) = snap_sprite_rect_dip(0.0, 0.0, 48.0, 48.0, 24, 24, dpi);
            let px_w = (w * dpi).round();
            let px_h = (h * dpi).round();
            assert!(
                (px_w % 24.0).abs() < 1e-3,
                "mixel at dpi={dpi}: px_w={px_w}"
            );
            assert!(
                (px_h % 24.0).abs() < 1e-3,
                "mixel at dpi={dpi}: px_h={px_h}"
            );
        }
    }

    #[test]
    fn visor_overlay_composites_cleanly_on_parents() {
        let outline_orbit = build_palette(false, 0)[5];
        for state in [
            SpriteState::Idle,
            SpriteState::Working,
            SpriteState::Reading,
            SpriteState::Thinking,
            SpriteState::AskingQuestion,
            SpriteState::Compacting,
        ] {
            let (w, h, base) = decode_sprite_rgba(SpriteSheet::OrbitBot, state, 0, 0);
            let (_, _, happy) = decode_sprite_with_visor_rgba(
                SpriteSheet::OrbitBot,
                state,
                0,
                0,
                Some(VisorOverlay::Happy),
            );
            assert_eq!((w, h), (24, 24));
            assert_ne!(
                base, happy,
                "visor overlay should visibly change eye pixels for {state:?}"
            );
            // Left and right visor bezel outline columns (x=5, x=18) must stay intact.
            for y in VISOR_ANCHOR_Y..VISOR_ANCHOR_Y + VISOR_H {
                let left_off = ((y * w + (VISOR_ANCHOR_X - 1)) * 4) as usize;
                let right_off = ((y * w + (VISOR_ANCHOR_X + VISOR_W)) * 4) as usize;
                assert_eq!(
                    &happy[left_off..left_off + 4],
                    &outline_orbit,
                    "left bezel overwritten in {state:?} row {y}"
                );
                assert_eq!(
                    &happy[right_off..right_off + 4],
                    &outline_orbit,
                    "right bezel overwritten in {state:?} row {y}"
                );
            }
        }
    }

    #[test]
    fn phase_offset_is_deterministic_and_bounded() {
        let a = sprite_phase_offset_s("sess-a", SpriteSheet::OrbitBot, SpriteState::Working);
        let b = sprite_phase_offset_s("sess-a", SpriteSheet::OrbitBot, SpriteState::Working);
        let c = sprite_phase_offset_s("sess-b", SpriteSheet::OrbitBot, SpriteState::Working);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!((0.0..120.0).contains(&a));
    }
}
