//! Closed-form analytic damped harmonic oscillator spring physics.
//!
//! Eliminates the mid-flight phase drift of symplectic Euler integrators so
//! motion at 60 Hz, 120 Hz, and 240 Hz matches to IEEE-754 precision.

/// Maximum frame delta applied by [`Spring::step`] when waking from sleep.
pub const MAX_STEP_DT_S: f64 = 0.1;

/// Closed-form damped harmonic spring (`x'' + 2*zeta*w0*x' + w0^2*(x - target) = 0`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    /// Current position.
    pub value: f64,
    /// Equilibrium target position.
    pub target: f64,
    /// Current velocity (units per second).
    pub velocity: f64,
    /// Spring stiffness `k` (must be positive).
    pub stiffness: f64,
    /// Viscous damping `c` (non-negative).
    pub damping: f64,
    /// Position epsilon for settle snapping.
    pub settle_eps: f64,
}

impl Spring {
    /// Creates a spring resting at `initial`.
    pub const fn new(initial: f64, stiffness: f64, damping: f64, settle_eps: f64) -> Self {
        Self {
            value: initial,
            target: initial,
            velocity: 0.0,
            stiffness,
            damping,
            settle_eps,
        }
    }

    /// Sets a new target without disturbing current velocity.
    pub fn set_target(&mut self, target: f64) {
        if target.is_finite() {
            self.target = target;
        }
    }

    /// Switches stiffness, damping, and settle epsilon while preserving state.
    pub fn retune(&mut self, stiffness: f64, damping: f64, settle_eps: f64) {
        self.stiffness = stiffness.max(1e-6);
        self.damping = damping.max(0.0);
        self.settle_eps = settle_eps.max(1e-9);
    }

    /// Snaps position to `value` and zeroes velocity.
    pub fn snap(&mut self, value: f64) {
        let v = if value.is_finite() { value } else { 0.0 };
        self.value = v;
        self.target = v;
        self.velocity = 0.0;
    }

    /// Snaps immediately to the current target.
    pub fn snap_to_target(&mut self) {
        self.value = self.target;
        self.velocity = 0.0;
    }

    /// Advances the spring by `dt_s`, clamped to `[0.0, MAX_STEP_DT_S]` for sleep safety.
    pub fn step(&mut self, dt_s: f64) {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return;
        }
        let clamped = dt_s.min(MAX_STEP_DT_S);
        self.step_exact(clamped);
    }

    /// Advances the spring by an arbitrary non-negative `dt_s` using the exact analytic solution.
    pub fn step_exact(&mut self, dt_s: f64) {
        if !dt_s.is_finite() || dt_s <= 0.0 {
            return;
        }
        let k = self.stiffness.max(1e-9);
        let c = self.damping.max(0.0);
        let omega0 = k.sqrt();
        let zeta = c / (2.0 * omega0);
        let e0 = self.value - self.target;
        let v0 = self.velocity;

        if e0 == 0.0 && v0 == 0.0 {
            return;
        }

        let (e_next, v_next) = if zeta < 1.0 - 1e-7 {
            // Underdamped oscillator.
            let alpha = zeta * omega0;
            let omega_d = omega0 * (1.0 - zeta * zeta).sqrt();
            let decay = (-alpha * dt_s).exp();
            let a = e0;
            let b = (v0 + alpha * e0) / omega_d;
            let sin_t = (omega_d * dt_s).sin();
            let cos_t = (omega_d * dt_s).cos();
            let e = decay * (a * cos_t + b * sin_t);
            let v = decay * ((b * omega_d - a * alpha) * cos_t - (a * omega_d + b * alpha) * sin_t);
            (e, v)
        } else if zeta > 1.0 + 1e-7 {
            // Overdamped oscillator.
            let root = (zeta * zeta - 1.0).sqrt();
            let r1 = omega0 * (-zeta + root);
            let r2 = omega0 * (-zeta - root);
            let denom = r1 - r2;
            let c1 = (v0 - r2 * e0) / denom;
            let c2 = e0 - c1;
            let exp1 = (r1 * dt_s).exp();
            let exp2 = (r2 * dt_s).exp();
            let e = c1 * exp1 + c2 * exp2;
            let v = c1 * r1 * exp1 + c2 * r2 * exp2;
            (e, v)
        } else {
            // Critically damped oscillator.
            let decay = (-omega0 * dt_s).exp();
            let a = e0;
            let b = v0 + omega0 * e0;
            let e = decay * (a + b * dt_s);
            let v = decay * (v0 - omega0 * b * dt_s);
            (e, v)
        };

        if e_next.is_finite() && v_next.is_finite() {
            self.value = self.target + e_next;
            self.velocity = v_next;
        } else {
            self.snap_to_target();
        }
    }

    /// Steps the spring and snaps to target when within epsilon bounds.
    pub fn step_and_settle(&mut self, dt_s: f64) -> bool {
        self.step(dt_s);
        if self.is_settled() {
            self.snap_to_target();
            true
        } else {
            false
        }
    }

    /// Returns `true` when position and velocity are within `settle_eps` bounds.
    pub fn is_settled(&self) -> bool {
        self.is_settled_eps(self.settle_eps)
    }

    /// Returns `true` when `|value - target| < eps` and `|velocity| < eps * 4.0`.
    pub fn is_settled_eps(&self, eps: f64) -> bool {
        (self.value - self.target).abs() < eps && self.velocity.abs() < eps * 4.0
    }

    /// Returns current damping ratio `zeta = c / (2 * sqrt(k))`.
    pub fn damping_ratio(&self) -> f64 {
        let omega0 = self.stiffness.max(1e-9).sqrt();
        self.damping.max(0.0) / (2.0 * omega0)
    }
}

/// Verified spring tuning constants from ADR-006 / RFC-04.
pub mod presets {
    pub const OPEN_W: (f64, f64, f64) = (420.0, 30.80, 0.05);
    pub const OPEN_H: (f64, f64, f64) = (300.0, 26.60, 0.05);
    pub const CLOSE_W: (f64, f64, f64) = (340.0, 36.88, 0.05);
    pub const CLOSE_H: (f64, f64, f64) = (420.0, 41.00, 0.05);
    pub const RADIUS: (f64, f64, f64) = (420.0, 40.99, 0.05);
    pub const CONTENT_ALPHA: (f64, f64, f64) = (700.0, 52.92, 0.002);
    pub const ALERT_POP: (f64, f64, f64) = (520.0, 28.00, 0.01);
    pub const TAB_SLIDE: (f64, f64, f64) = (480.0, 38.00, 0.05);
    pub const PAN_X: (f64, f64, f64) = (220.0, 29.67, 0.05);
    pub const SCROLL_Y: (f64, f64, f64) = (320.0, 35.78, 0.05);
    pub const MASCOT_HOP: (f64, f64, f64) = (560.0, 24.00, 0.02);
}

/// Coordinated springs driving notch morphing, tabs, karaoke, and mascots.
#[derive(Clone, Debug, PartialEq)]
pub struct NotchSprings {
    pub width: Spring,
    pub height: Spring,
    pub top_radius: Spring,
    pub bottom_radius: Spring,
    pub content_alpha: Spring,
    pub tab_slide: Spring,
    pub lyric_pan_x: Spring,
    pub lyric_scroll_y: Spring,
    pub mascot_hop: Spring,
    pub alert_pop: Spring,
    pub reduced_motion: bool,
}

impl NotchSprings {
    /// Initializes springs resting at closed-notch dimensions.
    pub fn new(closed_w: f64, closed_h: f64, top_radius: f64, bottom_radius: f64) -> Self {
        Self {
            width: Spring::new(
                closed_w,
                presets::CLOSE_W.0,
                presets::CLOSE_W.1,
                presets::CLOSE_W.2,
            ),
            height: Spring::new(
                closed_h,
                presets::CLOSE_H.0,
                presets::CLOSE_H.1,
                presets::CLOSE_H.2,
            ),
            top_radius: Spring::new(
                top_radius,
                presets::RADIUS.0,
                presets::RADIUS.1,
                presets::RADIUS.2,
            ),
            bottom_radius: Spring::new(
                bottom_radius,
                presets::RADIUS.0,
                presets::RADIUS.1,
                presets::RADIUS.2,
            ),
            content_alpha: Spring::new(
                0.0,
                presets::CONTENT_ALPHA.0,
                presets::CONTENT_ALPHA.1,
                presets::CONTENT_ALPHA.2,
            ),
            tab_slide: Spring::new(
                0.0,
                presets::TAB_SLIDE.0,
                presets::TAB_SLIDE.1,
                presets::TAB_SLIDE.2,
            ),
            lyric_pan_x: Spring::new(0.0, presets::PAN_X.0, presets::PAN_X.1, presets::PAN_X.2),
            lyric_scroll_y: Spring::new(
                0.0,
                presets::SCROLL_Y.0,
                presets::SCROLL_Y.1,
                presets::SCROLL_Y.2,
            ),
            mascot_hop: Spring::new(
                0.0,
                presets::MASCOT_HOP.0,
                presets::MASCOT_HOP.1,
                presets::MASCOT_HOP.2,
            ),
            alert_pop: Spring::new(
                0.0,
                presets::ALERT_POP.0,
                presets::ALERT_POP.1,
                presets::ALERT_POP.2,
            ),
            reduced_motion: false,
        }
    }

    /// Sets reduced-motion mode, snapping any in-flight springs when enabled.
    pub fn set_reduced_motion(&mut self, reduced: bool) {
        self.reduced_motion = reduced;
        if reduced {
            self.snap_all();
        }
    }

    /// Retargets silhouette and content opacity springs for expanding or collapsing.
    pub fn morph_notch(
        &mut self,
        target_w: f64,
        target_h: f64,
        target_top_r: f64,
        target_bottom_r: f64,
        expanded: bool,
    ) {
        if expanded {
            self.width
                .retune(presets::OPEN_W.0, presets::OPEN_W.1, presets::OPEN_W.2);
            self.height
                .retune(presets::OPEN_H.0, presets::OPEN_H.1, presets::OPEN_H.2);
        } else {
            self.width
                .retune(presets::CLOSE_W.0, presets::CLOSE_W.1, presets::CLOSE_W.2);
            self.height
                .retune(presets::CLOSE_H.0, presets::CLOSE_H.1, presets::CLOSE_H.2);
        }
        self.width.set_target(target_w);
        self.height.set_target(target_h);
        self.top_radius.set_target(target_top_r);
        self.bottom_radius.set_target(target_bottom_r);
        self.content_alpha
            .set_target(if expanded { 1.0 } else { 0.0 });
        if self.reduced_motion {
            self.snap_all();
        }
    }

    /// Updates tab slide indicator target (normalized tab index `0..=3`).
    pub fn set_tab(&mut self, tab_index: f64) {
        self.tab_slide.set_target(tab_index);
        if self.reduced_motion {
            self.tab_slide.snap_to_target();
        }
    }

    /// Retargets horizontal karaoke word-sync pan offset.
    pub fn set_lyric_pan_x(&mut self, pan_x: f64) {
        self.lyric_pan_x.set_target(pan_x.max(0.0));
        if self.reduced_motion {
            self.lyric_pan_x.snap_to_target();
        }
    }

    /// Retargets vertical karaoke column scroll position.
    pub fn set_lyric_scroll_y(&mut self, scroll_y: f64) {
        self.lyric_scroll_y.set_target(scroll_y);
        if self.reduced_motion {
            self.lyric_scroll_y.snap_to_target();
        }
    }

    /// Gives the mascot hop spring a crisp vertical impulse (`dp/s`, negative = up).
    pub fn trigger_mascot_hop(&mut self, impulse_dp_per_s: f64) {
        if self.reduced_motion {
            self.mascot_hop.snap(0.0);
            return;
        }
        self.mascot_hop.velocity = impulse_dp_per_s;
        self.mascot_hop.set_target(0.0);
    }

    /// Sets alert badge pop target (`0.0` hidden, `1.0` visible).
    pub fn set_alert_visible(&mut self, visible: bool) {
        self.alert_pop.set_target(if visible { 1.0 } else { 0.0 });
        if self.reduced_motion {
            self.alert_pop.snap_to_target();
        }
    }

    /// Advances every spring and snaps settled ones.
    pub fn step(&mut self, dt_s: f64) {
        if self.reduced_motion {
            self.snap_all();
            return;
        }
        self.width.step_and_settle(dt_s);
        self.height.step_and_settle(dt_s);
        self.top_radius.step_and_settle(dt_s);
        self.bottom_radius.step_and_settle(dt_s);
        self.content_alpha.step_and_settle(dt_s);
        self.tab_slide.step_and_settle(dt_s);
        self.lyric_pan_x.step_and_settle(dt_s);
        self.lyric_scroll_y.step_and_settle(dt_s);
        self.mascot_hop.step_and_settle(dt_s);
        self.alert_pop.step_and_settle(dt_s);
    }

    /// Snaps every spring immediately to its target.
    pub fn snap_all(&mut self) {
        self.width.snap_to_target();
        self.height.snap_to_target();
        self.top_radius.snap_to_target();
        self.bottom_radius.snap_to_target();
        self.content_alpha.snap_to_target();
        self.tab_slide.snap_to_target();
        self.lyric_pan_x.snap_to_target();
        self.lyric_scroll_y.snap_to_target();
        self.mascot_hop.snap_to_target();
        self.alert_pop.snap_to_target();
    }

    /// Returns `true` if any spring has not yet settled.
    pub fn is_animating(&self) -> bool {
        if self.reduced_motion {
            return false;
        }
        !(self.width.is_settled()
            && self.height.is_settled()
            && self.top_radius.is_settled()
            && self.bottom_radius.is_settled()
            && self.content_alpha.is_settled()
            && self.tab_slide.is_settled()
            && self.lyric_pan_x.is_settled()
            && self.lyric_scroll_y.is_settled()
            && self.mascot_hop.is_settled()
            && self.alert_pop.is_settled())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analytic_spring_matches_60hz_and_120hz_underdamped() {
        let mut s60 = Spring::new(0.0, presets::OPEN_W.0, presets::OPEN_W.1, presets::OPEN_W.2);
        let mut s120 = s60;
        s60.set_target(420.0);
        s120.set_target(420.0);

        let mut max_err = 0.0_f64;
        for _ in 0..60 {
            s60.step(1.0 / 60.0);
            s120.step(1.0 / 120.0);
            s120.step(1.0 / 120.0);
            max_err = max_err.max((s60.value - s120.value).abs());
        }
        assert!(
            max_err < 1e-9,
            "underdamped 60Hz vs 120Hz drift too large: {max_err:e}"
        );
    }

    #[test]
    fn analytic_spring_matches_60hz_and_120hz_critically_and_overdamped() {
        let k = 400.0_f64;
        let c_crit = 2.0 * k.sqrt();
        let mut sc60 = Spring::new(10.0, k, c_crit, 0.01);
        let mut sc120 = sc60;
        sc60.set_target(300.0);
        sc120.set_target(300.0);

        let mut so60 = Spring::new(10.0, k, c_crit * 1.4, 0.01);
        let mut so120 = so60;
        so60.set_target(300.0);
        so120.set_target(300.0);

        let mut max_err_crit = 0.0_f64;
        let mut max_err_over = 0.0_f64;
        for _ in 0..60 {
            sc60.step(1.0 / 60.0);
            sc120.step(1.0 / 120.0);
            sc120.step(1.0 / 120.0);
            max_err_crit = max_err_crit.max((sc60.value - sc120.value).abs());

            so60.step(1.0 / 60.0);
            so120.step(1.0 / 120.0);
            so120.step(1.0 / 120.0);
            max_err_over = max_err_over.max((so60.value - so120.value).abs());
        }
        assert!(max_err_crit < 1e-9, "critical drift: {max_err_crit:e}");
        assert!(max_err_over < 1e-9, "overdamped drift: {max_err_over:e}");
    }

    #[test]
    fn critically_damped_presets_have_zero_overshoot() {
        for (k, c, eps) in [
            presets::CLOSE_W,
            presets::CLOSE_H,
            presets::RADIUS,
            presets::CONTENT_ALPHA,
            presets::PAN_X,
        ] {
            let mut s = Spring::new(0.0, k, c, eps);
            s.set_target(100.0);
            for _ in 0..240 {
                s.step(1.0 / 120.0);
                assert!(
                    s.value <= 100.0 + 1e-9,
                    "preset ({k}, {c}) overshot: {}",
                    s.value
                );
                assert!(s.value >= -1e-9);
            }
            assert!(s.is_settled());
        }
    }

    #[test]
    fn spring_is_stable_for_huge_dt_and_reduced_motion_snaps() {
        let mut s = Spring::new(0.0, presets::OPEN_W.0, presets::OPEN_W.1, presets::OPEN_W.2);
        s.set_target(480.0);
        s.step_exact(10.0);
        assert!(s.value.is_finite());
        assert!((s.value - 480.0).abs() < 1e-6);

        let mut bundle = NotchSprings::new(150.0, 34.0, 6.0, 14.0);
        bundle.set_reduced_motion(true);
        bundle.morph_notch(480.0, 420.0, 20.0, 24.0, true);
        assert!(!bundle.is_animating());
        assert_eq!(bundle.width.value, 480.0);
        assert_eq!(bundle.height.value, 420.0);
        assert_eq!(bundle.content_alpha.value, 1.0);
    }
}
