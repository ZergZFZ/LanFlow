//! The overlay owns a local right-button press until its matching release.
use super::{Overlay, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN};

pub(super) fn is_press(msg: u32) -> bool {
    matches!(msg, WM_RBUTTONDOWN | WM_RBUTTONDBLCLK)
}

#[derive(Default)]
pub(super) enum RightClick {
    #[default]
    Idle,
    CancelOnRelease,
    Drain, // The editor or Esc already handled this cancellation.
}

impl RightClick {
    pub(super) fn held(&self) -> bool {
        !matches!(self, Self::Idle)
    }

    fn press(&mut self, drain: bool) {
        if !self.held() {
            *self = if drain {
                Self::Drain
            } else {
                Self::CancelOnRelease
            };
        }
    }

    pub(super) fn drain(&mut self) {
        if self.held() {
            *self = Self::Drain;
        }
    }

    fn release(&mut self) -> bool {
        matches!(std::mem::take(self), Self::CancelOnRelease)
    }

    fn abandon(&mut self) -> bool {
        std::mem::take(self).held()
    }
}

impl Overlay {
    pub(super) fn finished(&self) -> bool {
        self.confirmed.is_some() || self.quit || self.color.is_some()
    }

    pub(super) fn ready_to_exit(&self) -> bool {
        self.finished() && !self.right_click.held()
    }

    pub(super) fn press_right(&mut self, editor_handled: bool) {
        if !self.finished() {
            self.right_click.press(editor_handled || self.typing);
        }
    }

    pub(super) fn release_right(&mut self) {
        if !self.right_click.release() || self.finished() {
            return;
        }
        // A pressed toolbar button is also an in-progress left gesture. Only
        // clear that press; width scrubs instead use escape's rollback path.
        if self.width_start.is_some() || self.pressed.take().is_none() {
            self.escape();
        }
    }

    /// Focus loss and other abnormal exits must not wait for input we may never get.
    pub(super) fn request_exit(&mut self, wait_for_right: bool) -> bool {
        if self.ready_to_exit() {
            return false;
        }
        self.quit = true;
        if wait_for_right && self.right_click.held() {
            self.right_click.drain();
            return false;
        }
        self.right_click.abandon();
        true
    }

    pub(super) fn capture_lost(&mut self) -> (bool, bool) {
        let was_held = self.right_click.abandon();
        self.pressed = None;
        let redraw = self.width_start.is_some();
        self.end_width(false);
        // Post a deferred Esc exit now that we can no longer own the right up,
        // or preserve the existing abort of a drag when its capture is stolen.
        let quit = if self.finished() {
            was_held
        } else if self.dragging() {
            self.quit = true;
            true
        } else {
            false
        };
        (redraw, quit)
    }
}
