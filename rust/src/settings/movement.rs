//! Move just the settings sheet; its modal hitbox always covers the viewport.
use super::Ui;
use gpui::{Canvas, Div, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    Pixels, Point, Size, canvas, div, point, prelude::*, px};

pub(super) const WIDTH: Pixels = px(736.);
pub(super) const HEIGHT: Pixels = px(506.);
pub(super) const MARGIN: Pixels = px(14.);

#[derive(Default)]
pub(super) struct Movement {
    // Layout still centers the sheet. All coordinates are logical window pixels.
    pub(super) offset: Point<Pixels>,
    anchor: Option<Point<Pixels>>,
}

fn limited(offset: Point<Pixels>, viewport: Size<Pixels>) -> Point<Pixels> {
    let width = (viewport.width - MARGIN * 2.).clamp(px(0.), WIDTH);
    let height = (viewport.height - MARGIN * 2.).clamp(px(0.), HEIGHT);
    let top = (viewport.height - height) * 0.5;
    // At either edge leave the rail title or >= 110px of header beside Close.
    let reach = ((viewport.width + width) * 0.5 - px(160.)).max(px(0.));
    let bottom = (viewport.height - top - px(64.)).max(px(0.));
    point(offset.x.clamp(-reach, reach), offset.y.clamp(-top, bottom))
}

impl Movement {
    pub(super) fn peek(&mut self, viewport:Size<Pixels>) {
        self.release();
        self.offset = if self.offset == Point::default() {
            // Keep the right end of the title bar, including the return action.
            limited(point(-viewport.width,px(0.)),viewport)
        } else { Point::default() };
    }

    fn press(&mut self, cursor: Point<Pixels>, clicks: usize) {
        if clicks == 2 {
            *self = Self::default();
        } else {
            self.anchor = Some(cursor - self.offset);
        }
    }

    fn follow(&mut self, cursor: Point<Pixels>, held: bool, viewport: Size<Pixels>) -> bool {
        let Some(anchor) = self.anchor else { return false; };
        if !held {
            self.release();
            return false;
        }
        self.offset = limited(cursor - anchor, viewport);
        true
    }

    pub(super) fn release(&mut self) {
        self.anchor = None;
    }

    pub(super) fn resize(&mut self, viewport: Size<Pixels>) {
        self.release();
        self.offset = limited(self.offset, viewport);
    }
}

impl Ui<'_, '_> {
    pub(super) fn drag_handle(&self) -> Div {
        div().cursor_pointer().on_mouse_down(MouseButton::Left, self.cx.listener(
            |this, ev: &MouseDownEvent, win, cx| {
                let Some(s) = &mut this.settings else { return; };
                if !win.is_window_active() || cx.has_active_drag() { return; }
                win.prevent_default(); // Preserve focus and any composition in the editor.
                cx.stop_propagation();
                s.movement.press(ev.position, ev.click_count);
                if ev.click_count == 2 { cx.notify(); }
            },
        ))
    }

    // A div's move/up callbacks only fire over its hitbox. Listen in capture
    // even outside the window and before controls, but only consume our drag.
    pub(super) fn drag_events(&self) -> Canvas<()> {
        let moved = self.cx.listener(|this, ev: &MouseMoveEvent, win, cx| {
            let Some(s) = &mut this.settings else { return; };
            let held = ev.pressed_button == Some(MouseButton::Left) && win.is_window_active();
            if s.movement.follow(ev.position, held, win.viewport_size()) {
                cx.stop_propagation();
                cx.notify();
            }
        });
        let released = self.cx.listener(|this, _: &MouseUpEvent, _, cx| {
            if let Some(s) = &mut this.settings && s.movement.anchor.is_some() {
                s.movement.release();
                cx.stop_propagation();
            }
        });
        canvas(|_, _, _| (), move |_, _, win, _| {
            win.on_mouse_event(move |ev: &MouseMoveEvent, phase, win, cx| {
                if phase.capture() { moved(ev, win, cx); }
            });
            win.on_mouse_event(move |ev: &MouseUpEvent, phase, win, cx| {
                if phase.capture() && ev.button == MouseButton::Left { released(ev, win, cx); }
            });
        }).absolute().size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::{Movement, limited};
    use gpui::{Point, Size, point, px, size};

    #[test]
    fn peek_keeps_return_action_visible_and_toggles_center() {
        let mut m = Movement::default();
        let viewport = size(px(864.),px(588.));
        m.peek(viewport);
        assert_eq!(m.offset,point(px(-640.),px(0.)));
        m.peek(viewport);
        assert_eq!(m.offset,Point::default());
    }

    #[test]
    fn sides_expose_preview_but_leave_a_title_to_grab() {
        for (w, h, left, top) in [(1000., 700., 132., 97.), (640., 440., 14., 14.)] {
            let view = size(px(w), px(h));
            let far = point(px(5000.), px(5000.));
            let lower_right = limited(far, view);
            let upper_left = limited(point(-far.x, -far.y), view);
            assert_eq!(px(left) + lower_right.x, px(w - 160.));
            assert_eq!(px(w - left) + upper_left.x, px(160.));
            assert_eq!(px(top) + upper_left.y, px(0.));
            assert_eq!(px(top) + lower_right.y, px(h - 64.));
        }
    }

    #[test]
    fn regrab_has_no_jump_and_lost_button_or_release_stops_motion() {
        let mut m = Movement::default();
        let view = size(px(900.), px(600.));
        let start = point(px(164.), px(82.));
        let delta = point(px(-70.), px(14.));
        assert!(!m.follow(start, true, view));
        m.press(start, 1);
        assert!(m.follow(start + delta, true, view));
        m.release();
        assert!(!m.follow(start, true, view));
        m.press(start, 1);
        assert!(m.follow(start, true, view));
        assert!(!m.follow(start + delta, false, view));
        assert!(!m.follow(start + delta, true, view));
        assert_eq!(m.offset, delta);
        m.press(start, 2);
        assert_eq!(m.offset, Point::default());
        assert!(!m.follow(start + delta, true, view));
    }

    #[test]
    fn smaller_viewport_reclamps_and_cancels_an_old_drag() {
        let mut m = Movement::default();
        m.press(Point::default(), 1);
        let far = point(px(1500.), px(800.));
        assert!(m.follow(far, true, size(px(1920.), px(1080.))));
        let small = size(px(640.), px(440.));
        m.resize(small);
        assert_eq!(m.offset, point(px(466.), px(362.)));
        assert!(!m.follow(Point::default(), true, small));
        m.resize(Size::default());
        assert_eq!(m.offset, Point::default());
    }
}
