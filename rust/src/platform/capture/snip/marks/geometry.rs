use windows_sys::Win32::Foundation::POINT;

use super::{Kind, Mark, Point, Rect};

pub(super) fn span((x, y): Point, (u, v): Point) -> Rect {
    Rect::new(x.min(u), y.min(v), (x - u).abs() + 1, (y - v).abs() + 1)
}

pub(super) fn around(r: Rect, pad: i32) -> Rect {
    Rect::new(r.x - pad, r.y - pad, r.w + 2 * pad, r.h + 2 * pad)
}

pub(super) fn union(a: Rect, b: Rect) -> Rect {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}

pub(super) fn constrained((x, y): Point, (u, v): Point, square: bool, clip: Option<Rect>) -> Point {
    let (dx, dy) = (u - x, v - y);
    let (w, h) = (dx.abs(), dy.abs());
    if !square {
        // tan(22.5°) separates horizontal/vertical from the nearest diagonal.
        if h * 1000 <= w * 414 {
            return (u, y);
        }
        if w * 1000 <= h * 414 {
            return (x, v);
        }
    }
    let mut side = if square { w.max(h) } else { (w + h + 1) / 2 };
    let axis = |delta: i32, backward: i32, forward: i32| {
        // A square drawn along a single axis has no pointer direction on the
        // other axis. Prefer the usual positive side unless it would shorten
        // the square and the opposite side has more room.
        if delta < 0 || (delta == 0 && forward < side && backward > forward) {
            (-1, backward)
        } else {
            (1, forward)
        }
    };
    let (sx, sy) = if let Some(r) = clip {
        let (sx, room_x) = axis(dx, x - r.x, r.right() - 1 - x);
        let (sy, room_y) = axis(dy, y - r.y, r.bottom() - 1 - y);
        // Shorten along the snapped ray, rather than clamping x and y
        // independently and losing the 45° direction.
        side = side.min(room_x).min(room_y);
        (sx, sy)
    } else {
        (if dx < 0 { -1 } else { 1 }, if dy < 0 { -1 } else { 1 })
    };
    (x + sx * side, y + sy * side)
}

pub(super) fn native((x, y): Point) -> POINT {
    POINT { x, y }
}

fn point(p: POINT) -> Point {
    (p.x, p.y)
}

pub(super) struct Ink {
    pub bounds: Rect,
    line: Vec<POINT>,
    straight: Option<[POINT; 2]>,
}

impl Ink {
    pub fn new(at: Point) -> Self {
        Self { bounds: span(at, at), line: vec![native(at)], straight: None }
    }

    pub fn points(&self) -> &[POINT] {
        match &self.straight {
            Some(pair) => pair,
            None => &self.line,
        }
    }

    pub fn dot(&self) -> bool {
        let pts = self.points();
        pts.len() == 1 || (pts.len() == 2 && point(pts[0]) == point(pts[1]))
    }

    pub fn constrain(&mut self, end: Option<Point>) {
        self.straight = end.map(|at| [self.line[0], native(at)]);
    }

    // Midpoint quadratic adapted from LingCore/WinShun src/capture/LiveStroke.cpp
    // (MIT), centreline/flatten. Only the trailing straight segment is unsettled.
    // Keep flattened GDI points so neither repaint nor erasing rebuilds a path.
    pub fn push(&mut self, at: Point) {
        let last = *self.line.last().unwrap();
        if point(last) == at {
            return;
        }
        self.bounds = union(self.bounds, span(at, at));
        if self.line.len() > 1 {
            self.line.pop();
            let from = *self.line.last().unwrap();
            let step = |a: i32, b: i32, c: i32, t: i32| {
                let s = 4 - t;
                (2 * s * s * a + 4 * s * t * b + t * t * (b + c) + 16).div_euclid(32)
            };
            for t in 1..=4 {
                let p = (step(from.x, last.x, at.0, t), step(from.y, last.y, at.1, t));
                if p != at && p != point(*self.line.last().unwrap()) {
                    self.line.push(native(p));
                }
            }
        }
        self.line.push(native(at));
    }
}

pub(super) fn disc(at: Point, width: i32, digits: usize) -> Rect {
    let radius = 12 + 2 * width;
    let extra = (digits as i32 - 2).max(0) * radius / 2;
    Rect::new(at.0 - radius - extra, at.1 - radius, 2 * (radius + extra) + 1, 2 * radius + 1)
}

pub(super) fn head_radius(width: i32) -> i32 {
    (width * 2 + 2).max(7)
}

// Tip, left wing, notch (where the shaft ends), right wing. Short arrows
// shrink the cap rather than pointing backwards through the tail.
pub(super) fn cap(a: Point, b: Point, width: i32) -> [Point; 4] {
    let (dx, dy) = ((b.0 - a.0) as f64, (b.1 - a.1) as f64);
    let length = dx.hypot(dy).max(1.0);
    let depth = (width as f64 * 4.0).max(12.0).min(length);
    let wing = (depth * 0.48).min(head_radius(width) as f64);
    let offset = |back: f64, side: f64| {
        (
            b.0 - ((back * dx + side * dy) / length).round() as i32,
            b.1 - ((back * dy - side * dx) / length).round() as i32,
        )
    };
    [b, offset(depth, wing), offset(depth * 0.76, 0.0), offset(depth, -wing)]
}

fn distance2(a: Point, b: Point, p: Point) -> f64 {
    let (dx, dy) = ((b.0 - a.0) as f64, (b.1 - a.1) as f64);
    let (x, y) = ((p.0 - a.0) as f64, (p.1 - a.1) as f64);
    let t = ((x * dx + y * dy) / (dx * dx + dy * dy).max(1.0)).clamp(0.0, 1.0);
    (x - t * dx).powi(2) + (y - t * dy).powi(2)
}

fn side(a: Point, b: Point, p: Point) -> i64 {
    let cross = (b.0 - a.0) as i64 * (p.1 - a.1) as i64
        - (b.1 - a.1) as i64 * (p.0 - a.0) as i64;
    cross.signum()
}

// Swept eraser, not just end-point tests: coalesced mouse messages can skip
// right over a one-pixel stroke. Hollow objects only hit along their outlines.
impl Mark {
    pub(super) fn hit(&self, a: Point, b: Point, radius: i32) -> bool {
        let pad = radius + (self.style.width + 1) / 2;
        let sweep = around(span(a, b), pad);
        let near = |p, q| {
            if !sweep.overlaps(span(p, q)) {
                return false;
            }
            let r2 = (pad as f64).powi(2);
            (side(a, b, p) * side(a, b, q) < 0 && side(p, q, a) * side(p, q, b) < 0)
                || distance2(a, b, p) <= r2 || distance2(a, b, q) <= r2
                || distance2(p, q, a) <= r2 || distance2(p, q, b) <= r2
        };
        let edges = |r: Rect| {
            let (x, y, u, v) = (r.x, r.y, r.right() - 1, r.bottom() - 1);
            near((x, y), (u, y)) || near((u, y), (u, v))
                || near((u, v), (x, v)) || near((x, v), (x, y))
        };
        let arrow = || {
            let [tip, l, _, r] = cap(self.start, self.end, self.style.width);
            near(self.start, self.end) || near(tip, l) || near(tip, r) || near(l, r)
                || [a, b].into_iter().any(|p| {
                    let s = side(tip, l, p);
                    s != 0 && s == side(l, r, p) && s == side(r, tip, p)
                })
        };
        match &self.kind {
            Kind::Rectangle => edges(span(self.start, self.end)),
            Kind::Ellipse => ellipse_hit(span(self.start, self.end), a, b, pad as f64),
            Kind::Line => near(self.start, self.end),
            Kind::Arrow => arrow(),
            Kind::Ink { path, .. } => {
                let pts = path.points();
                if pts.len() == 1 {
                    near(self.start, self.start)
                } else {
                    pts.windows(2).any(|p| near(point(p[0]), point(p[1])))
                }
            }
            Kind::Number { digits, .. } => {
                let r = disc(self.start, self.style.width, digits.len());
                r.contains(a) || edges(r) || (!r.contains(self.end) && arrow())
            }
            Kind::Mosaic | Kind::Text(_) => self.bounds.contains(a) || edges(self.bounds),
        }
    }
}

fn ellipse_hit(r: Rect, a: Point, b: Point, pad: f64) -> bool {
    let (rx, ry) = ((r.w - 1) as f64 / 2.0, (r.h - 1) as f64 / 2.0);
    let xy = |p: Point| ((p.0 - r.x) as f64 - rx, (p.1 - r.y) as f64 - ry);
    let ((x, y), (u, v)) = (xy(a), xy(b));
    let inner = |x: f64, y: f64| {
        rx > pad && ry > pad && (x / (rx - pad)).powi(2) + (y / (ry - pad)).powi(2) < 1.0
    };
    if inner(x, y) && inner(u, v) {
        return false;
    }
    // Map the outer ellipse to a unit circle; test the closest point of AB.
    let (dx, dy) = ((u - x) / (rx + pad), (v - y) / (ry + pad));
    let (x, y) = (x / (rx + pad), y / (ry + pad));
    let t = (-(x * dx + y * dy) / (dx * dx + dy * dy).max(f64::EPSILON)).clamp(0.0, 1.0);
    (x + t * dx).powi(2) + (y + t * dy).powi(2) <= 1.0
}
