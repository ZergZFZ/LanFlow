//! Physical pixels relative to the frozen desktop, with exclusive right/bottom.
//! Adapted from LingCore/WinShun (MIT, see WINSHUN-NOTICE.txt), revision
//! 52f9611ef1eba3f502a8642884af3e0b978981a3: Geometry.cpp (spanRect, moveInto,
//! handleAt, dragHandle, keepRatio, spanRatio, nudge, placeSizeLabel) and
//! CaptureSession.cpp (Shift constraints and cancelling a drag).

pub(super) type Point = (i32, i32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(self) -> i32 {
        self.x + self.w
    }

    pub fn bottom(self) -> i32 {
        self.y + self.h
    }

    pub fn contains(self, (x, y): Point) -> bool {
        (self.x..self.right()).contains(&x) && (self.y..self.bottom()).contains(&y)
    }

    pub fn clamp_point(self, (x, y): Point) -> Point {
        (x.clamp(self.x, self.right() - 1), y.clamp(self.y, self.bottom() - 1))
    }

    pub(super) fn fits(self, other: Self) -> bool {
        self.contains((other.x, other.y))
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    pub(super) fn overlaps(self, other: Self) -> bool {
        self.x < other.right() && other.x < self.right()
            && self.y < other.bottom() && other.y < self.bottom()
    }

    pub(super) fn inside(self, bounds: Rect) -> Self {
        let w = self.w.min(bounds.w);
        let h = self.h.min(bounds.h);
        Self::new(
            self.x.clamp(bounds.x, bounds.right() - w),
            self.y.clamp(bounds.y, bounds.bottom() - h),
            w,
            h,
        )
    }

    // Both end pixels belong to the crop, including the last physical pixel
    // of a monitor. Unlike an auto-picker, a stationary click picks nothing.
    pub(super) fn span((x, y): Point, (u, v): Point) -> Option<Self> {
        ((x, y) != (u, v)).then(|| {
            Self::new(x.min(u), y.min(v), (x - u).abs() + 1, (y - v).abs() + 1)
        })
    }

    fn moved(self, bounds: Rect, (dx, dy): Point) -> Self {
        Self::new(self.x + dx, self.y + dy, self.w, self.h).inside(bounds)
    }

    fn resized(self, bounds: Rect, handle: Handle, (dx, dy): Point, shift: bool) -> Self {
        let (sx, sy) = handle.axes();
        let x = Axis::drag(self.x, self.w, sx, dx, bounds.x, bounds.w);
        let y = Axis::drag(self.y, self.h, sy, dy, bounds.y, bounds.h);
        let (w, h) = if shift {
            // A corner follows the larger relative change from the original
            // (in either direction); a side drives only its own axis. Compare
            // the changes as exact ratios and then limit the common scale.
            let scale_x = x.size as f64 / self.w as f64;
            let scale_y = y.size as f64 / self.h as f64;
            let change_x = i64::from((x.size - self.w).abs()) * i64::from(self.h);
            let change_y = i64::from((y.size - self.h).abs()) * i64::from(self.w);
            let scale = match (sx, sy) {
                (0, _) => scale_y,
                (_, 0) => scale_x,
                _ if change_x > change_y => scale_x,
                _ if change_y > change_x => scale_y,
                _ => scale_x.max(scale_y), // Prefer expansion when tied.
            }
            .min(x.room as f64 / self.w as f64)
            .min(y.room as f64 / self.h as f64);
            let scaled = |n: i32| ((n as f64 * scale).round() as i32).max(1);
            (scaled(self.w), scaled(self.h))
        } else {
            (x.size, y.size)
        };
        Self::new(x.origin(w), y.origin(h), w, h).inside(bounds)
    }
}

// Work with the first and last *included* pixels. Crossing the anchor flips
// the direction and leaves a one-pixel span at the point of coincidence.
struct Axis {
    anchor: i32,
    direction: i32,
    size: i32,
    room: i32,
}

impl Axis {
    fn drag(start: i32, size: i32, side: i32, delta: i32, min: i32, extent: i32) -> Self {
        if side == 0 {
            return Self { anchor: start, direction: 0, size, room: extent };
        }
        let end = start + size - 1;
        let (anchor, moving) = if side < 0 { (end, start) } else { (start, end) };
        let max = min + extent - 1;
        let offset = (moving + delta).clamp(min, max) - anchor;
        let direction = if offset == 0 { side } else { offset.signum() };
        let room = if direction < 0 { anchor - min + 1 } else { max - anchor + 1 };
        Self { anchor, direction, size: offset.abs() + 1, room }
    }

    fn origin(&self, size: i32) -> i32 {
        match self.direction {
            -1 => self.anchor - size + 1,
            0 => self.anchor + (self.size - size) / 2, // centre a Shift-resized side
            _ => self.anchor,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Handle {
    North,
    South,
    West,
    East,
    NorthWest,
    NorthEast,
    SouthWest,
    SouthEast,
}

impl Handle {
    const ALL: [Self; 8] = [
        Self::North, Self::South, Self::West, Self::East,
        Self::NorthWest, Self::NorthEast, Self::SouthWest, Self::SouthEast,
    ];

    fn axes(self) -> Point {
        match self {
            Self::North => (0, -1),
            Self::South => (0, 1),
            Self::West => (-1, 0),
            Self::East => (1, 0),
            Self::NorthWest => (-1, -1),
            Self::NorthEast => (1, -1),
            Self::SouthWest => (-1, 1),
            Self::SouthEast => (1, 1),
        }
    }
}

pub fn handles(rect: Rect) -> [Point; 8] {
    let xs = [rect.x, rect.x + rect.w / 2, rect.right() - 1];
    let ys = [rect.y, rect.y + rect.h / 2, rect.bottom() - 1];
    Handle::ALL.map(|handle| {
        let (x, y) = handle.axes();
        (xs[(x + 1) as usize], ys[(y + 1) as usize])
    })
}

#[derive(Clone, Copy)]
enum Drag {
    Draw(Point, Option<Rect>),
    Move(Point, Rect),
    Resize(Point, Rect, Handle),
}

#[derive(Clone, Copy, Default)]
pub(super) struct Selection {
    pub rect: Option<Rect>,
    drag: Option<Drag>,
}

impl Selection {
    pub fn pressed(self) -> bool {
        self.drag.is_some()
    }

    pub fn adjusting(self) -> bool {
        self.pressed()
    }

    pub fn moving(self) -> bool {
        matches!(self.drag, Some(Drag::Move(..)))
    }

    pub fn ready(self) -> Option<Rect> {
        self.rect.filter(|_| !self.pressed())
    }

    pub fn handle(&self, (x, y): Point, grip: i32) -> Option<Handle> {
        match self.drag {
            Some(Drag::Resize(_, _, handle)) => return Some(handle),
            Some(_) => return None,
            None => {}
        }
        let rect = self.rect?;
        // Keep the full reach outside but reserve the middle for moving,
        // even if the selection is narrower than two high-DPI grips.
        let side = |p: i32, start: i32, size: i32| {
            let end = start + size;
            let inset = grip.min((size + 1) / 4);
            if p < start - grip || p >= end + grip {
                None
            } else if p < start + inset {
                Some(-1)
            } else if p >= end - inset {
                Some(1)
            } else {
                Some(0)
            }
        };
        let axes = (side(x, rect.x, rect.w)?, side(y, rect.y, rect.h)?);
        Handle::ALL.into_iter().find(|h| h.axes() == axes)
    }

    pub fn press(&mut self, at: Point, grip: i32) {
        if self.pressed() {
            return;
        }
        self.drag = Some(match (self.rect, self.handle(at, grip)) {
            (Some(rect), Some(handle)) => Drag::Resize(at, rect, handle),
            (Some(rect), None) if rect.contains(at) => Drag::Move(at, rect),
            _ => Drag::Draw(at, self.rect.take()),
        });
    }

    pub fn update(&mut self, bounds: Rect, at: Point, shift: bool) {
        let delta = |(x, y): Point| (at.0 - x, at.1 - y);
        self.rect = match self.drag {
            Some(Drag::Draw(from, _)) => {
                let from = bounds.clamp_point(from);
                let to = bounds.clamp_point(at);
                if shift && from != to {
                    // Growing a one-pixel square uses the same anchor and
                    // boundary rules as resizing an existing selection.
                    let seed = Rect::new(from.0, from.1, 1, 1);
                    Some(seed.resized(bounds, Handle::SouthEast, delta(from), true))
                } else {
                    Rect::span(from, to)
                }
            }
            Some(Drag::Move(from, start)) => Some(start.moved(bounds, delta(from))),
            Some(Drag::Resize(from, start, handle)) => {
                Some(start.resized(bounds, handle, delta(from), shift))
            }
            None => return,
        };
    }

    pub fn release(&mut self) {
        self.drag = None;
    }

    pub fn cancel(&mut self) {
        self.rect = match self.drag.take() {
            Some(Drag::Draw(_, previous)) => previous,
            Some(Drag::Move(_, start) | Drag::Resize(_, start, _)) => Some(start),
            None => return,
        };
    }

    pub fn nudge(&mut self, bounds: Rect, delta: Point) {
        if let Some(rect) = self.ready() {
            self.rect = Some(rect.moved(bounds, delta));
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Monitor {
    pub work: Rect,
    pub dpi: i32,
}

impl Monitor {
    pub fn px(self, dip: i32) -> i32 {
        (dip * self.dpi + 48) / 96
    }

    pub fn hint(self) -> Rect {
        let (w, h) = (self.px(332), self.px(36));
        Rect::new(self.work.x + (self.work.w - w) / 2, self.work.y + h, w, h)
            .inside(self.work)
    }

    pub fn badge(self, s: Rect, bar: Option<Rect>) -> Rect {
        let (w, h, gap) = (self.px(150), self.px(26), self.px(8));
        let near = Rect::new(s.x, s.y, w, h).inside(self.work);
        for (x, y) in [
            (near.x, s.y - gap - h),
            (near.x, s.bottom() + gap),
            (s.x - gap - w, near.y),
            (s.right() + gap, near.y),
        ] {
            let r = Rect::new(x, y, w, h);
            if self.work.fits(r) && !bar.is_some_and(|b| b.overlaps(r)) {
                return r;
            }
        }
        let fallback = Rect::new(near.x, s.y + gap, w, h).inside(self.work);
        if let Some(bar) = bar.filter(|bar| bar.overlaps(fallback)) {
            for y in [bar.y - gap - h, bar.bottom() + gap] {
                let candidate = Rect::new(near.x, y, w, h);
                if self.work.fits(candidate) { return candidate; }
            }
        }
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selected(rect: Rect) -> Selection {
        Selection { rect: Some(rect), drag: None }
    }

    #[test]
    fn only_a_released_drag_enables_confirmation() {
        let mut s = Selection::default();
        let bounds = Rect::new(0, 0, 100, 90);
        s.press((6, 7), 5);
        s.update(bounds, (6, 7), true);
        s.release();
        assert_eq!(s.ready(), None);
        s.press((99, 89), 5);
        s.update(bounds, (-10, -30), false);
        assert!(s.pressed() && s.adjusting());
        assert_eq!(s.ready(), None);
        s.release();
        assert_eq!(s.ready(), Some(bounds));
    }

    #[test]
    fn moving_respects_bounds_without_changing_size_or_accumulating_drift() {
        let bounds = Rect::new(0, 0, 100, 90);
        let mut s = Selection::default();
        s.press((19, 20), 8);
        s.update(bounds, (10, 30), false);
        s.release();
        s.press((12, 24), 8);
        s.update(bounds, (-10, 100), true);
        assert_eq!(s.rect, Some(Rect::new(0, 79, 10, 11)));
        s.update(bounds, (13, 25), false);
        s.release();
        assert_eq!(s.ready(), Some(Rect::new(11, 21, 10, 11)));
    }

    #[test]
    fn all_eight_handles_move_only_the_grabbed_edges() {
        use Handle::*;
        let rect = Rect::new(20, 20, 40, 20);
        let bounds = Rect::new(0, 0, 100, 90);
        let cases = [
            (North, (40, 20), Rect::new(20, 23, 40, 17)),
            (South, (40, 39), Rect::new(20, 20, 40, 23)),
            (West, (20, 30), Rect::new(22, 20, 38, 20)),
            (East, (59, 30), Rect::new(20, 20, 42, 20)),
            (NorthWest, (20, 20), Rect::new(22, 23, 38, 17)),
            (NorthEast, (59, 20), Rect::new(20, 23, 42, 17)),
            (SouthWest, (20, 39), Rect::new(22, 20, 38, 23)),
            (SouthEast, (59, 39), Rect::new(20, 20, 42, 23)),
        ];
        assert_eq!(handles(rect), cases.map(|(_, point, _)| point));
        for (handle, (x, y), expected) in cases {
            let mut s = selected(rect);
            assert_eq!(s.handle((x, y), 5), Some(handle));
            s.press((x, y), 5);
            s.update(bounds, (x + 2, y + 3), false);
            assert_eq!(s.handle((0, 0), 5), Some(handle));
            s.release();
            assert_eq!(s.ready(), Some(expected));
        }
    }

    #[test]
    fn tiny_selections_keep_a_move_target_and_exterior_grips() {
        for size in 1..=12 {
            let s = selected(Rect::new(10, 10, size, size));
            let middle = 10 + size / 2;
            assert_eq!(s.handle((middle, middle), 12), None);
            assert_eq!(s.handle((9, middle), 12), Some(Handle::West));
            assert_eq!(s.handle((10 + size, middle), 12), Some(Handle::East));
            assert_eq!(s.handle((9, 9), 12), Some(Handle::NorthWest));
            assert_eq!(s.handle((-3, 9), 12), None);
        }
    }

    #[test]
    fn resizing_preserves_grab_offset_and_can_cross_the_anchor() {
        let bounds = Rect::new(-10, -10, 30, 30);
        let mut s = selected(Rect::new(0, 0, 10, 10));
        s.press((11, 11), 4);
        s.update(bounds, (11, 11), false);
        assert_eq!(s.rect, Some(Rect::new(0, 0, 10, 10)));
        s.update(bounds, (2, 2), false);
        assert_eq!(s.rect, Some(Rect::new(0, 0, 1, 1)));
        s.update(bounds, (-20, -3), false);
        assert_eq!(s.rect, Some(Rect::new(-10, -5, 11, 6)));
        s.update(bounds, (25, 25), false);
        assert_eq!(s.rect, Some(Rect::new(0, 0, 20, 20)));
    }

    #[test]
    fn shift_draws_a_bounded_square_in_both_directions() {
        let bounds = Rect::new(0, 0, 100, 90);
        let mut s = Selection::default();
        s.press((10, 20), 5);
        s.update(bounds, (7, 0), true);
        assert_eq!(s.rect, Some(Rect::new(0, 10, 11, 11)));
        s.update(bounds, (99, 25), true);
        assert_eq!(s.rect, Some(Rect::new(10, 20, 70, 70)));
        s.update(bounds, (99, 25), false);
        assert_eq!(s.rect, Some(Rect::new(10, 20, 90, 6)));
    }

    #[test]
    fn shift_scales_from_original_ratio_at_corner_or_side() {
        let bounds = Rect::new(0, 0, 100, 90);
        let mut s = selected(Rect::new(20, 20, 40, 20));
        s.press((59, 39), 5);
        s.update(bounds, (59, 49), true);
        assert_eq!(s.rect, Some(Rect::new(20, 20, 60, 30)));
        s.update(bounds, (50, 89), true);
        assert_eq!(s.rect, Some(Rect::new(20, 20, 80, 40)));
        s.update(bounds, (50, 89), false);
        assert_eq!(s.rect, Some(Rect::new(20, 20, 31, 70)));
        s.cancel();
        s.press((59, 30), 5);
        s.update(bounds, (79, 40), true);
        assert_eq!(s.rect, Some(Rect::new(20, 15, 60, 30)));
        s.cancel();
        s.press((40, 20), 5);
        s.update(bounds, (39, 30), true);
        assert_eq!(s.rect, Some(Rect::new(30, 30, 20, 10)));
    }

    #[test]
    fn shift_corner_can_shrink_on_one_axis_and_recover_without_moving() {
        let bounds = Rect::new(-30, -30, 160, 130);
        let rect = Rect::new(20, 20, 40, 20);
        for (start, horizontal, vertical, inward_x, inward_y) in [
            ((59, 39), (49, 39), (59, 29), (20, 20), (20, 20)), // SE
            ((20, 39), (30, 39), (20, 29), (30, 20), (40, 20)), // SW
            ((59, 20), (49, 20), (59, 30), (20, 25), (20, 30)), // NE
            ((20, 20), (30, 20), (20, 30), (30, 25), (40, 30)), // NW
        ] {
            let mut s = selected(rect);
            s.press(start, 5);
            s.update(bounds, horizontal, true);
            assert_eq!(s.rect, Some(Rect::new(inward_x.0, inward_x.1, 30, 15)));
            s.update(bounds, vertical, true);
            assert_eq!(s.rect, Some(Rect::new(inward_y.0, inward_y.1, 20, 10)));
            s.update(bounds, vertical, false);
            assert_eq!(s.rect, Some(Rect::new(20, inward_y.1, 40, 10)));
            s.update(bounds, start, true);
            assert_eq!(s.rect, Some(rect));
        }
    }

    #[test]
    fn shift_corner_handles_mixed_directions_and_can_flip_past_the_anchor() {
        let bounds = Rect::new(-10, -10, 100, 90);
        let rect = Rect::new(20, 20, 40, 20);
        let mut s = selected(rect);
        s.press((59, 39), 5);
        s.update(bounds, (69, 29), true); // -50% beats +25%.
        assert_eq!(s.rect, Some(Rect::new(20, 20, 20, 10)));
        s.update(bounds, (69, 34), true); // +25% wins the tie.
        assert_eq!(s.rect, Some(Rect::new(20, 20, 50, 25)));
        s.update(bounds, (1, 39), true); // Flip horizontally across the fixed corner.
        assert_eq!(s.rect, Some(Rect::new(1, 20, 20, 10)));
        s.update(bounds, (1, 11), true); // Now both axes are flipped.
        assert_eq!(s.rect, Some(Rect::new(1, 11, 20, 10)));
        s.cancel();
        assert_eq!(s.ready(), Some(rect));
    }

    #[test]
    fn cancel_restores_the_selection_before_draw_move_or_resize() {
        let bounds = Rect::new(0, 0, 100, 90);
        let rect = Rect::new(20, 20, 40, 20);
        let mut s = Selection::default();
        s.press((0, 0), 5);
        s.update(bounds, (30, 30), false);
        s.cancel();
        assert!(!s.pressed() && s.rect.is_none());
        s.rect = Some(rect);
        for at in [(0, 0), (40, 30), (20, 20)] {
            s.press(at, 5);
            s.update(bounds, (80, 70), false);
            assert_ne!(s.rect, Some(rect));
            s.cancel();
            s.release();
            assert_eq!(s.ready(), Some(rect));
        }
    }

    #[test]
    fn nudges_use_physical_pixel_steps_only_when_ready() {
        let bounds = Rect::new(0, 0, 100, 90);
        let mut s = selected(Rect::new(8, 8, 90, 80));
        s.nudge(bounds, (1, 0));
        assert_eq!(s.ready(), Some(Rect::new(9, 8, 90, 80)));
        s.nudge(bounds, (0, -10));
        s.nudge(bounds, (10, 0));
        let expected = Some(Rect::new(10, 0, 90, 80));
        assert_eq!(s.ready(), expected);
        s.press((50, 40), 5);
        s.nudge(bounds, (-1, 0));
        assert_eq!(s.rect, expected);
    }

    #[test]
    fn badge_stays_on_release_monitor_and_avoids_controls() {
        let m = Monitor { work: Rect::new(1920, 320, 1024, 720), dpi: 144 };
        let bar = Rect::new(1920, 332, 384, 54);
        for s in [
            Rect::new(135, 16, 2550, 1400),
            Rect::new(2050, 980, 140, 60),
            Rect::new(2930, 320, 14, 18),
        ] {
            let badge = m.badge(s, Some(bar));
            assert!(m.work.fits(badge));
            assert!(!bar.overlaps(badge));
            assert_eq!(badge.h, 39);
        }
    }
}
