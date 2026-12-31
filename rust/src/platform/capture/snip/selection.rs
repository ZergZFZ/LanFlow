//! Physical pixels relative to the frozen desktop, with exclusive right/bottom.
//! Geometry adapted from LingCore/WinShun (MIT), revision
//! 52f9611ef1eba3f502a8642884af3e0b978981a3, Geometry.cpp: spanRect,
//! moveInto, dragHandle (Move), placeToolbar and placeSizeLabel.

use super::Action;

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

    fn fits(self, other: Self) -> bool {
        self.contains((other.x, other.y))
            && other.right() <= self.right()
            && other.bottom() <= self.bottom()
    }

    fn overlaps(self, other: Self) -> bool {
        self.x < other.right() && other.x < self.right()
            && self.y < other.bottom() && other.y < self.bottom()
    }

    fn inside(self, bounds: Rect) -> Self {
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
    fn span((x, y): Point, (u, v): Point) -> Option<Self> {
        ((x, y) != (u, v)).then(|| {
            Self::new(x.min(u), y.min(v), (x - u).abs() + 1, (y - v).abs() + 1)
        })
    }
}

#[derive(Clone, Copy)]
enum Drag {
    Draw(Point),
    Move(Point, Rect),
    Button(Action),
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
        matches!(self.drag, Some(Drag::Draw(_) | Drag::Move(..)))
    }

    pub fn ready(self) -> Option<Rect> {
        self.rect.filter(|_| !self.pressed())
    }

    pub fn press(&mut self, at: Point, button: Option<Action>) {
        self.drag = Some(if let Some(action) = button {
            Drag::Button(action)
        } else if let Some(rect) = self.rect.filter(|r| r.contains(at)) {
            Drag::Move(at, rect)
        } else {
            self.rect = None;
            Drag::Draw(at)
        });
    }

    pub fn update(&mut self, bounds: Rect, at: Point) {
        let (x, y) = bounds.clamp_point(at);
        match self.drag {
            Some(Drag::Draw(from)) => self.rect = Rect::span(from, (x, y)),
            Some(Drag::Move((u, v), mut start)) => {
                start.x += x - u;
                start.y += y - v;
                self.rect = Some(start.inside(bounds));
            }
            _ => {}
        }
    }

    pub fn release(&mut self, button: Option<Action>) -> Option<Action> {
        match self.drag.take() {
            Some(Drag::Button(action)) if button == Some(action) => Some(action),
            _ => None,
        }
    }
}

pub(super) const TOOLS: [(Action, &str); 4] = [
    (Action::Copy, "复制"),
    (Action::Save, "保存"),
    (Action::Pin, "贴图"),
    (Action::Ocr, "OCR"),
];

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

    // Put the controls on the release monitor, not in a hole between displays.
    pub fn toolbar(self, s: Rect) -> Rect {
        let (w, h, gap) = (self.px(64) * TOOLS.len() as i32, self.px(36), self.px(8));
        let y = if s.bottom() + gap + h <= self.work.bottom() {
            s.bottom() + gap
        } else if s.y - gap - h >= self.work.y {
            s.y - gap - h
        } else {
            s.bottom() - gap - h
        };
        Rect::new(s.right() - w, y, w, h).inside(self.work)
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

pub(super) fn buttons(bar: Rect) -> impl Iterator<Item = (Rect, Action, &'static str)> {
    let count = TOOLS.len() as i32;
    TOOLS.into_iter().enumerate().map(move |(i, (action, label))| {
        let x = bar.x + bar.w * i as i32 / count;
        let end = bar.x + bar.w * (i as i32 + 1) / count;
        (Rect::new(x, bar.y, end - x, bar.h), action, label)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_released_drag_enables_confirmation() {
        let mut s = Selection::default();
        let bounds = Rect::new(0, 0, 100, 90);
        s.press((6, 7), None);
        s.release(None);
        assert_eq!(s.ready(), None);
        s.press((99, 89), None);
        s.update(bounds, (-10, -30));
        assert_eq!(s.ready(), None);
        assert_eq!(s.release(Some(Action::Save)), None);
        assert_eq!(s.ready(), Some(bounds));
        s.press((10, 20), Some(Action::Save));
        assert_eq!(s.release(Some(Action::Pin)), None);
        s.press((10, 20), Some(Action::Ocr));
        assert_eq!(s.release(Some(Action::Ocr)), Some(Action::Ocr));
    }

    #[test]
    fn moving_respects_bounds_without_changing_size_or_accumulating_drift() {
        let bounds = Rect::new(0, 0, 100, 90);
        let mut s = Selection::default();
        s.press((19, 20), None);
        s.update(bounds, (10, 30));
        s.release(None);
        s.press((12, 24), None);
        s.update(bounds, (-10, 100));
        assert_eq!(s.rect, Some(Rect::new(0, 79, 10, 11)));
        s.update(bounds, (13, 25));
        s.release(None);
        assert_eq!(s.ready(), Some(Rect::new(11, 21, 10, 11)));
    }

    #[test]
    fn controls_stay_on_release_monitor_for_mixed_dpi_cross_screen_drag() {
        let m = Monitor { work: Rect::new(1920, 320, 1024, 720), dpi: 144 };
        for s in [
            Rect::new(135, 16, 2550, 1400),
            Rect::new(2050, 980, 140, 60),
            Rect::new(2930, 320, 14, 18),
        ] {
            let bar = m.toolbar(s);
            let badge = m.badge(s, Some(bar));
            assert!(m.work.fits(bar) && m.work.fits(badge));
            assert!(!bar.overlaps(badge));
            assert_eq!(bar.h, 54);
            assert_eq!(buttons(bar).map(|(r, _, _)| r.w).sum::<i32>(), bar.w);
        }
    }
}
