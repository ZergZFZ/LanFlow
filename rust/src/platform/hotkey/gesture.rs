// Use the message timestamp, not processing time: the thread may drain a
// backlog. Windows timestamps are 32-bit millisecond ticks and can wrap.
const MAX_HOLD_MS: u32 = 250;
const MAX_INTERVAL_MS: u32 = 400;

#[derive(Default)]
pub(super) struct DoubleTap {
    down: Option<u32>,
    first_release: Option<u32>,
    blocked: bool,
    other_held: bool,
}

impl DoubleTap {
    /// Keep only the candidate's timing, never any key history. Require two
    /// complete taps, including release of the second key before triggering.
    pub(super) fn update(&mut self, target: bool, pressed: bool, time: u32) -> bool {
        if !target {
            self.first_release = None;
            self.other_held = pressed;
            self.blocked = self.down.is_some();
            return false;
        }
        if pressed {
            if self.down.is_some() {
                // Auto-repeat or overlapping left/right modifiers.
                self.blocked = true;
            } else {
                self.down = Some(time);
                self.blocked = self.other_held;
            }
            return false;
        }
        let previous = self.first_release.take();
        let blocked = std::mem::take(&mut self.blocked);
        let Some(start) = self.down.take() else {
            return false;
        };
        if blocked || time.wrapping_sub(start) > MAX_HOLD_MS {
            return false;
        }
        if previous.is_some_and(|last| time.wrapping_sub(last) <= MAX_INTERVAL_MS) {
            return true;
        }
        self.first_release = Some(time);
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap(state: &mut DoubleTap, start: u32) -> bool {
        assert!(!state.update(true, true, start));
        state.update(true, false, start.wrapping_add(30))
    }

    #[test]
    fn consumes_pairs_only_on_release_and_handles_tick_wrap() {
        let mut state = DoubleTap::default();
        assert!(!tap(&mut state, u32::MAX - 100));
        assert!(tap(&mut state, 50));
        assert!(!tap(&mut state, 120));
        assert!(tap(&mut state, 120 + MAX_INTERVAL_MS));
    }

    #[test]
    fn late_tap_starts_a_new_pair() {
        let mut state = DoubleTap::default();
        assert!(!tap(&mut state, 0));
        assert!(!tap(&mut state, MAX_INTERVAL_MS + 1));
        assert!(tap(&mut state, MAX_INTERVAL_MS + 100));
    }

    #[test]
    fn ignores_long_holds_repeats_and_stray_releases() {
        let mut state = DoubleTap::default();
        assert!(!state.update(true, true, 0));
        assert!(!state.update(true, false, MAX_HOLD_MS + 1));
        assert!(!tap(&mut state, 300));
        assert!(!state.update(true, true, 350));
        assert!(!state.update(true, true, 370));
        assert!(!state.update(true, false, 380));
        assert!(!tap(&mut state, 400));
        assert!(!state.update(true, false, 460));
        assert!(!tap(&mut state, 500));
    }

    #[test]
    fn another_held_key_prevents_starting_a_pair() {
        let mut state = DoubleTap::default();
        assert!(!state.update(false, true, 0));
        assert!(!tap(&mut state, 30));
        assert!(!tap(&mut state, 100));
        assert!(!state.update(false, false, 140));
        assert!(!tap(&mut state, 180));
        assert!(tap(&mut state, 250));
    }

    #[test]
    fn other_keys_cancel_between_and_during_taps() {
        let mut state = DoubleTap::default();
        assert!(!tap(&mut state, 0));
        assert!(!state.update(false, true, 50));
        assert!(!state.update(false, false, 60));
        assert!(!tap(&mut state, 100));
        assert!(!state.update(true, true, 170));
        assert!(!state.update(false, true, 180));
        assert!(!state.update(false, false, 185));
        assert!(!state.update(true, false, 190));
        assert!(!tap(&mut state, 230));
        assert!(tap(&mut state, 300));
    }
}
