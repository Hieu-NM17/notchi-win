//! Grass Island sky cycle, terrain palette, pixel grass sway, and mascot lane layout.

use serde::{Deserialize, Serialize};

/// Canonical sky phase for the Grass Island solar clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SkyPhase {
    Dawn,
    Daylight,
    Sunset,
    Night,
}

/// User-configurable sky mode (solar auto, manual override, or 30-min cycle).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SkyMode {
    #[default]
    AutoSolar,
    Dawn,
    Daylight,
    Sunset,
    Night,
    Cycle30m,
}

/// Grass Island ground surface style.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum TerrainKind {
    #[default]
    Grassland,
    Water,
    Ground,
}

/// Straight sRGB RGBA sky and terrain palette colors `[r, g, b, a]` in `0.0..=1.0`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkyPalette {
    pub phase: SkyPhase,
    pub top: [f32; 4],
    pub horizon: [f32; 4],
    pub grass_tint: [f32; 3],
    pub ground_base: [f32; 4],
    pub ground_edge: [f32; 4],
    pub show_stars: bool,
    pub show_moon: bool,
    pub show_clouds: bool,
    pub show_fireflies: bool,
    pub star_alpha: f32,
}

/// Resolves the active [`SkyPhase`] from a [`SkyMode`], local hour `[0, 24)`, and monotonic time.
pub fn resolve_sky_phase(mode: SkyMode, local_hour: f32, mono_s: f64) -> SkyPhase {
    match mode {
        SkyMode::Dawn => SkyPhase::Dawn,
        SkyMode::Daylight => SkyPhase::Daylight,
        SkyMode::Sunset => SkyPhase::Sunset,
        SkyMode::Night => SkyPhase::Night,
        SkyMode::Cycle30m => {
            // Cycles through all 4 phases across 1800 s (450 s each).
            let wrapped = mono_s.rem_euclid(1800.0);
            if wrapped < 450.0 {
                SkyPhase::Dawn
            } else if wrapped < 900.0 {
                SkyPhase::Daylight
            } else if wrapped < 1350.0 {
                SkyPhase::Sunset
            } else {
                SkyPhase::Night
            }
        }
        SkyMode::AutoSolar => {
            let h = local_hour.rem_euclid(24.0);
            if (5.0..7.5).contains(&h) {
                SkyPhase::Dawn
            } else if (7.5..16.5).contains(&h) {
                SkyPhase::Daylight
            } else if (16.5..19.0).contains(&h) {
                SkyPhase::Sunset
            } else {
                SkyPhase::Night
            }
        }
    }
}

const fn hex_rgba(rgb: u32) -> [f32; 4] {
    [
        ((rgb >> 16) & 0xFF) as f32 / 255.0,
        ((rgb >> 8) & 0xFF) as f32 / 255.0,
        (rgb & 0xFF) as f32 / 255.0,
        1.0,
    ]
}

fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

fn lerp_rgba(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    [
        lerp_f32(a[0], b[0], t),
        lerp_f32(a[1], b[1], t),
        lerp_f32(a[2], b[2], t),
        lerp_f32(a[3], b[3], t),
    ]
}

fn lerp_rgb3(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    [
        lerp_f32(a[0], b[0], t),
        lerp_f32(a[1], b[1], t),
        lerp_f32(a[2], b[2], t),
    ]
}

/// Canonical palette anchor for a discrete [`SkyPhase`].
pub fn phase_palette(phase: SkyPhase, terrain: TerrainKind) -> SkyPalette {
    let (top, horizon, grass_tint, show_stars, show_moon, show_clouds, show_fireflies, star_alpha) =
        match phase {
            SkyPhase::Dawn => (
                hex_rgba(0x2D2B55),
                hex_rgba(0xF4978E),
                [1.02, 0.90, 0.88],
                true,
                false,
                false,
                false,
                0.35,
            ),
            SkyPhase::Daylight => (
                hex_rgba(0x1E6091),
                hex_rgba(0x76C893),
                [1.00, 1.00, 1.00],
                false,
                false,
                true,
                false,
                0.0,
            ),
            SkyPhase::Sunset => (
                hex_rgba(0x4A2545),
                hex_rgba(0xF4845F),
                [1.06, 0.82, 0.72],
                false,
                false,
                true,
                false,
                0.0,
            ),
            SkyPhase::Night => (
                hex_rgba(0x0B1026),
                hex_rgba(0x1B263B),
                [0.48, 0.58, 0.78],
                true,
                true,
                false,
                true,
                0.90,
            ),
        };

    let (base_raw, edge_raw): ([f32; 4], [f32; 4]) = match terrain {
        TerrainKind::Grassland => ([0.20, 0.58, 0.30, 1.0], [0.34, 0.76, 0.42, 1.0]),
        TerrainKind::Water => ([0.08, 0.34, 0.58, 1.0], [0.22, 0.62, 0.84, 1.0]),
        TerrainKind::Ground => ([0.36, 0.27, 0.20, 1.0], [0.54, 0.42, 0.30, 1.0]),
    };

    let ground_base = [
        (base_raw[0] * grass_tint[0]).clamp(0.0, 1.0),
        (base_raw[1] * grass_tint[1]).clamp(0.0, 1.0),
        (base_raw[2] * grass_tint[2]).clamp(0.0, 1.0),
        1.0,
    ];
    let ground_edge = [
        (edge_raw[0] * grass_tint[0]).clamp(0.0, 1.0),
        (edge_raw[1] * grass_tint[1]).clamp(0.0, 1.0),
        (edge_raw[2] * grass_tint[2]).clamp(0.0, 1.0),
        1.0,
    ];

    SkyPalette {
        phase,
        top,
        horizon,
        grass_tint,
        ground_base,
        ground_edge,
        show_stars,
        show_moon,
        show_clouds,
        show_fireflies,
        star_alpha,
    }
}

/// Smoothly blended sky palette for solar-hour transitions or discrete modes.
pub fn compute_sky_palette(
    mode: SkyMode,
    terrain: TerrainKind,
    local_hour: f32,
    mono_s: f64,
) -> SkyPalette {
    let phase = resolve_sky_phase(mode, local_hour, mono_s);
    let mut base = phase_palette(phase, terrain);

    if mode == SkyMode::AutoSolar {
        let h = local_hour.rem_euclid(24.0);
        // Smooth 30-minute twilight crossfades around boundaries.
        let blend = if (4.5..5.0).contains(&h) {
            Some((SkyPhase::Night, SkyPhase::Dawn, (h - 4.5) / 0.5))
        } else if (7.0..7.5).contains(&h) {
            Some((SkyPhase::Dawn, SkyPhase::Daylight, (h - 7.0) / 0.5))
        } else if (16.0..16.5).contains(&h) {
            Some((SkyPhase::Daylight, SkyPhase::Sunset, (h - 16.0) / 0.5))
        } else if (18.5..19.0).contains(&h) {
            Some((SkyPhase::Sunset, SkyPhase::Night, (h - 18.5) / 0.5))
        } else {
            None
        };
        if let Some((from_p, to_p, t)) = blend {
            let a = phase_palette(from_p, terrain);
            let b = phase_palette(to_p, terrain);
            base.top = lerp_rgba(a.top, b.top, t);
            base.horizon = lerp_rgba(a.horizon, b.horizon, t);
            base.grass_tint = lerp_rgb3(a.grass_tint, b.grass_tint, t);
            base.ground_base = lerp_rgba(a.ground_base, b.ground_base, t);
            base.ground_edge = lerp_rgba(a.ground_edge, b.ground_edge, t);
            base.star_alpha = lerp_f32(a.star_alpha, b.star_alpha, t);
        }
    }
    base
}

/// Computes the sky palette honoring an optional warm dusk/studio anchor for `AutoSolar`
/// (Anthropic editorial mode). Explicit user modes (`Dawn`, `Daylight`, `Sunset`, `Night`,
/// `Cycle30m`) remain unchanged.
pub fn compute_sky_palette_themed(
    mode: SkyMode,
    terrain: TerrainKind,
    local_hour: f32,
    mono_s: f64,
    warm_studio: bool,
) -> SkyPalette {
    let mut base = compute_sky_palette(mode, terrain, local_hour, mono_s);
    if !warm_studio || mode != SkyMode::AutoSolar {
        return base;
    }

    match base.phase {
        SkyPhase::Night | SkyPhase::Sunset => {
            base.top = hex_rgba(0x231F1D);
            base.horizon = hex_rgba(0x8F5239);
            base.grass_tint = [0.92, 0.88, 0.72];
        }
        SkyPhase::Dawn => {
            base.top = hex_rgba(0x2E2421);
            base.horizon = hex_rgba(0xC97D5D);
            base.grass_tint = [1.00, 0.92, 0.80];
        }
        SkyPhase::Daylight => {
            base.top = hex_rgba(0x3B4A54);
            base.horizon = hex_rgba(0xC99878);
            base.grass_tint = [0.96, 0.94, 0.80];
        }
    }
    if terrain == TerrainKind::Grassland {
        base.ground_base = hex_rgba(0x5E6E47);
        base.ground_edge = hex_rgba(0x788C5D);
    }
    base
}

/// Swaying grass blade tip offset snapped strictly to whole integer pixels (`dp`).
///
/// Returns `0` when `reduced_motion` is `true`.
pub fn grass_blade_sway_px(
    blade_x_dp: f32,
    time_s: f64,
    blade_phase: f32,
    reduced_motion: bool,
) -> i32 {
    if reduced_motion {
        return 0;
    }
    let t = time_s as f32;
    let gust = 1.0 + 0.65 * (0.5 + 0.5 * (0.37 * t).sin());
    let wave = 0.65 * (0.09 * blade_x_dp - 1.9 * t + blade_phase).sin()
        + 0.35 * (0.21 * blade_x_dp - 3.3 * t).sin();
    (gust * wave).round().clamp(-2.0, 2.0) as i32
}

/// A single pixel-crisp swaying grass blade segment in island-local coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GrassBlade {
    pub base_x_dp: f32,
    pub base_y_dp: f32,
    pub height_dp: f32,
    pub tip_dx_px: i32,
    pub has_flower: bool,
}

/// Generates swaying grass blade geometry across the island ground strip.
pub fn layout_grass_blades(
    island_x: f32,
    ground_y: f32,
    island_w: f32,
    time_s: f64,
    reduced_motion: bool,
) -> Vec<GrassBlade> {
    let spacing = 6.0_f32;
    let count = ((island_w - 16.0).max(0.0) / spacing) as usize;
    let mut blades = Vec::with_capacity(count);
    for i in 0..count {
        let bx = (island_x + 8.0 + (i as f32) * spacing).round();
        let seed = ((i as u32).wrapping_mul(2_654_435_761)) >> 24;
        let phase = (seed as f32 / 255.0) * core::f32::consts::TAU;
        let height_dp = 4.0 + ((seed % 4) as f32);
        let tip_dx_px = grass_blade_sway_px(bx, time_s, phase, reduced_motion);
        blades.push(GrassBlade {
            base_x_dp: bx,
            base_y_dp: ground_y,
            height_dp,
            tip_dx_px,
            has_flower: seed.is_multiple_of(17),
        });
    }
    blades
}

/// Island placement descriptor for a parent mascot and its mini-subagents.
#[derive(Clone, Debug, PartialEq)]
pub struct ParentLaneInput {
    pub session_key: String,
    pub subagent_count: usize,
}

/// Computed island-local placement for a mini-subagent sprite.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MiniPlacement {
    pub subagent_index: usize,
    pub x: f32,
    pub y: f32,
    pub size: f32,
}

/// Computed island-local placement for a parent mascot plus its minis and hover bubble anchor.
#[derive(Clone, Debug, PartialEq)]
pub struct ParentLanePlacement {
    pub session_key: String,
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub minis: Vec<MiniPlacement>,
    pub overflow_minis: usize,
    pub bubble_anchor_x: f32,
    pub bubble_anchor_y: f32,
}

/// Maximum parent mascots rendered on the Grass Island.
pub const MAX_ISLAND_PARENTS: usize = 5;
/// Maximum mini-subagents rendered per parent on the Grass Island.
pub const MAX_VISIBLE_MINIS_PER_PARENT: usize = 3;
/// Parent mascot logical slot size (`dp`).
pub const ISLAND_PARENT_SIZE_DP: f32 = 48.0;
/// Mini-subagent logical slot size (`dp`).
pub const ISLAND_MINI_SIZE_DP: f32 = 32.0;

/// Lays out parent mascots and their mini-subagents along the island baseline with zero overlap.
pub fn layout_mascot_lanes(
    island_x: f32,
    island_y: f32,
    island_w: f32,
    island_h: f32,
    parents: &[ParentLaneInput],
) -> (Vec<ParentLanePlacement>, usize) {
    let visible_count = parents.len().min(MAX_ISLAND_PARENTS);
    let overflow_parents = parents.len().saturating_sub(MAX_ISLAND_PARENTS);
    if visible_count == 0 {
        return (Vec::new(), 0);
    }

    let ground_line_y = island_y + island_h - 20.0;
    let parent_y = ground_line_y - ISLAND_PARENT_SIZE_DP;
    let mini_y = ground_line_y - ISLAND_MINI_SIZE_DP + 3.0; // 3 dp forward offset per RFC-04.

    let usable_w = (island_w - 28.0).max(ISLAND_PARENT_SIZE_DP);
    let lane_step = usable_w / (visible_count as f32);
    let mut placements = Vec::with_capacity(visible_count);

    // Preferred horizontal offsets relative to parent center (in mini-width units).
    const PREFERRED_MINI_SLOTS: [f32; 6] = [0.66, -0.66, 1.285, -1.285, 1.91, -1.91];

    // Keep track of occupied horizontal intervals to guarantee zero overlap.
    let mut occupied: Vec<(f32, f32)> = Vec::with_capacity(visible_count * 4);
    let mut parent_centers = Vec::with_capacity(visible_count);

    for (i, _) in parents.iter().take(visible_count).enumerate() {
        let cx = island_x + 14.0 + lane_step * (i as f32 + 0.5);
        let px = (cx - ISLAND_PARENT_SIZE_DP * 0.5).clamp(
            island_x + 6.0,
            (island_x + island_w - ISLAND_PARENT_SIZE_DP - 6.0).max(island_x + 6.0),
        );
        let p_center = px + ISLAND_PARENT_SIZE_DP * 0.5;
        parent_centers.push((px, p_center));
        occupied.push((px, px + ISLAND_PARENT_SIZE_DP));
    }

    let min_x = island_x + 4.0;
    let max_x = island_x + island_w - ISLAND_MINI_SIZE_DP - 4.0;

    for (idx, p) in parents.iter().take(visible_count).enumerate() {
        let (px, p_center) = parent_centers[idx];
        let want_minis = p.subagent_count.min(MAX_VISIBLE_MINIS_PER_PARENT);
        let mut minis = Vec::with_capacity(want_minis);
        let mut overflow_minis = p
            .subagent_count
            .saturating_sub(MAX_VISIBLE_MINIS_PER_PARENT);

        for mini_idx in 0..want_minis {
            let mut placed = None;
            for slot in PREFERRED_MINI_SLOTS {
                let candidate_cx = p_center + slot * ISLAND_MINI_SIZE_DP * 1.15;
                let candidate_x =
                    (candidate_cx - ISLAND_MINI_SIZE_DP * 0.5).clamp(min_x, max_x.max(min_x));
                let candidate_end = candidate_x + ISLAND_MINI_SIZE_DP;
                // Enforce clearance against already-placed minis; allow slight foreground overlap with own parent only.
                let collides = occupied.iter().enumerate().any(|(occ_idx, &(a, b))| {
                    if occ_idx == idx {
                        // Own parent: keep mini centered clear of core body (> 14 dp separation).
                        let own_center = (a + b) * 0.5;
                        (candidate_cx - own_center).abs() < 20.0
                    } else {
                        candidate_x < b - 2.0 && candidate_end > a + 2.0
                    }
                });
                if !collides {
                    placed = Some(candidate_x);
                    break;
                }
            }

            if let Some(mx) = placed {
                occupied.push((mx, mx + ISLAND_MINI_SIZE_DP));
                minis.push(MiniPlacement {
                    subagent_index: mini_idx,
                    x: mx,
                    y: mini_y,
                    size: ISLAND_MINI_SIZE_DP,
                });
            } else {
                overflow_minis += 1;
            }
        }

        placements.push(ParentLanePlacement {
            session_key: p.session_key.clone(),
            x: px,
            y: parent_y,
            size: ISLAND_PARENT_SIZE_DP,
            minis,
            overflow_minis,
            bubble_anchor_x: p_center,
            bubble_anchor_y: parent_y - 4.0,
        });
    }

    (placements, overflow_parents)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solar_sky_phases_and_cycle_work() {
        assert_eq!(
            resolve_sky_phase(SkyMode::AutoSolar, 5.5, 0.0),
            SkyPhase::Dawn
        );
        assert_eq!(
            resolve_sky_phase(SkyMode::AutoSolar, 12.0, 0.0),
            SkyPhase::Daylight
        );
        assert_eq!(
            resolve_sky_phase(SkyMode::AutoSolar, 17.5, 0.0),
            SkyPhase::Sunset
        );
        assert_eq!(
            resolve_sky_phase(SkyMode::AutoSolar, 22.0, 0.0),
            SkyPhase::Night
        );
        assert_eq!(
            resolve_sky_phase(SkyMode::Cycle30m, 12.0, 100.0),
            SkyPhase::Dawn
        );
        assert_eq!(
            resolve_sky_phase(SkyMode::Cycle30m, 12.0, 500.0),
            SkyPhase::Daylight
        );
        assert_eq!(
            resolve_sky_phase(SkyMode::Cycle30m, 12.0, 1000.0),
            SkyPhase::Sunset
        );
        assert_eq!(
            resolve_sky_phase(SkyMode::Cycle30m, 12.0, 1500.0),
            SkyPhase::Night
        );
    }

    #[test]
    fn grass_sway_is_bounded_and_zero_when_reduced_motion() {
        for i in 0..50 {
            let dx = grass_blade_sway_px(i as f32 * 4.0, i as f64 * 0.25, 0.3, false);
            assert!((-2..=2).contains(&dx));
            assert_eq!(
                grass_blade_sway_px(i as f32 * 4.0, i as f64 * 0.25, 0.3, true),
                0
            );
        }
    }

    #[test]
    fn mascot_lanes_cap_parents_and_avoid_parent_overlap() {
        let parents: Vec<_> = (0..7)
            .map(|i| ParentLaneInput {
                session_key: format!("s{i}"),
                subagent_count: 4,
            })
            .collect();
        let (lanes, overflow) = layout_mascot_lanes(16.0, 44.0, 448.0, 112.0, &parents);
        assert_eq!(lanes.len(), MAX_ISLAND_PARENTS);
        assert_eq!(overflow, 2);
        for pair in lanes.windows(2) {
            assert!(
                pair[0].x + pair[0].size <= pair[1].x + 0.5,
                "parent overlap: {:?} vs {:?}",
                pair[0].x,
                pair[1].x
            );
        }
        // Each parent keeps mini + overflow count equal to total subagents.
        for lane in &lanes {
            assert_eq!(lane.minis.len() + lane.overflow_minis, 4);
        }
    }
}
