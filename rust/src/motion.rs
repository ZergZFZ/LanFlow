//! Frame-rate-independent scalar motion for interruptible UI transitions.

const SNAP_DISTANCE: f64 = 0.0001;

#[derive(Debug, Clone, Copy)]
pub struct Motion {
    value: f64,
}

impl Motion {
    pub fn new(value: f32) -> Self {
        Self {
            value: if value.is_finite() { value.into() } else { 0.0 },
        }
    }

    pub fn value(&self) -> f32 {
        self.value as f32
    }

    /// Advances toward `target` with an exponential decay rate of `speed` per
    /// second. Returns whether another frame is needed; always read `value()`
    /// after stepping, even if this call finished the transition.
    /// Invalid targets or nonpositive/nonfinite timing inputs do not animate.
    pub fn step(&mut self, target: f32, dt: f32, speed: f32) -> bool {
        if !target.is_finite() {
            return false;
        }
        let target = f64::from(target);
        let gap = target - self.value;
        if gap.abs() <= SNAP_DISTANCE {
            self.value = target;
            return false;
        }
        if !(dt.is_finite() && dt > 0.0 && speed.is_finite() && speed > 0.0) {
            return false;
        }

        let weight = -(-f64::from(dt) * f64::from(speed)).exp_m1();
        let next = self.value + gap * weight;
        if (target - next).abs() <= SNAP_DISTANCE
            || next as f32 == target as f32
            || next == self.value
        {
            self.value = target;
            false
        } else {
            self.value = next;
            true
        }
    }

    /// Immediately adopts a finite target, with no time integration.
    pub fn snap(&mut self, target: f32) {
        if target.is_finite() {
            self.value = target.into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Motion;

    #[test]
    fn matches_elapsed_time_at_60_and_144_hz() {
        fn sample(hz: u32) -> f32 {
            let mut motion = Motion::new(0.0);
            for _ in 0..hz / 4 {
                assert!(motion.step(1.0, 1.0 / hz as f32, 8.0));
            }
            motion.value()
        }
        let expected = 1.0 - (-2.0_f32).exp();
        assert!((sample(60) - expected).abs() < 1e-6);
        assert!((sample(144) - expected).abs() < 1e-6);
    }

    #[test]
    fn can_reverse_or_snap_in_midflight() {
        let mut motion = Motion::new(0.0);
        assert!(motion.step(1.0, 1.0 / 60.0, 12.0));
        let forward = motion.value();
        assert!(motion.step(0.0, 1.0 / 60.0, 12.0));
        assert!((0.0..forward).contains(&motion.value()));
        motion.snap(0.75);
        assert_eq!(motion.value(), 0.75);
        assert!(!motion.step(0.75, 1.0 / 60.0, 12.0));
    }

    #[test]
    fn settles_exactly_and_stops_at_both_refresh_rates() {
        for hz in [60, 144] {
            let mut motion = Motion::new(-1.0);
            let dt = 1.0 / hz as f32;
            let finished = (0..hz).any(|_| !motion.step(1.0, dt, 16.0));
            assert!(finished);
            assert_eq!(motion.value(), 1.0);
            assert!(!motion.step(1.0, dt, 16.0));
        }
    }

    #[test]
    fn invalid_inputs_do_not_spin_or_poison_motion() {
        let mut motion = Motion::new(0.5);
        assert!(!motion.step(f32::NAN, 0.1, 8.0));
        assert!(!motion.step(1.0, 0.0, 8.0));
        assert!(!motion.step(1.0, 0.1, -1.0));
        assert_eq!(motion.value(), 0.5);
        assert!(motion.step(1.0, 0.1, 8.0));
    }
}
