//! Device-pixel area coverage for filled ellipses and constant-width outlines.

use std::f64::consts::FRAC_PI_2;

use super::Rect;

#[derive(Clone, Copy)]
struct Vertex {
    x: f64,
    y: f64,
}

struct Quadrant(Vec<Vertex>);

impl Quadrant {
    fn new(a: f64, b: f64, offset: f64) -> Option<Self> {
        let inset = -offset;
        if a <= inset.max(0.0) || b <= inset.max(0.0) {
            return None;
        }
        let (mut first, mut last) = (0.0, FRAC_PI_2);
        // For a tight inner turn, the parallel curve doubles back past an
        // axis. Keep only the quadrant where the offset is the convex erosion.
        if a > b && inset * a / b > b {
            first = (((inset * a / b).powi(2) - b * b) / (a * a - b * b))
                .clamp(0.0, 1.0)
                .sqrt()
                .asin();
        } else if b > a && inset * b / a > a {
            last = (((inset * b / a).powi(2) - a * a) / (b * b - a * a))
                .clamp(0.0, 1.0)
                .sqrt()
                .acos();
        }
        let at = |theta: f64| {
            let (s, c) = theta.sin_cos();
            let (nx, ny) = (b * c, a * s);
            let len = nx.hypot(ny);
            Vertex {
                x: a * c + offset * (nx / len),
                y: b * s + offset * (ny / len),
            }
        };
        let start = Vertex { y: 0.0, ..at(first) };
        let end = Vertex { x: 0.0, ..at(last) };
        let mut points = vec![start];
        flatten(&at, first, last, start, end, 0, &mut points);
        Some(Self(points))
    }

    fn height(&self) -> f64 {
        self.0.last().unwrap().y
    }

    fn split(&self, y: f64) -> usize {
        self.0.partition_point(|p| p.y <= y)
    }

    fn extent(&self, y: f64) -> f64 {
        let i = self.split(y);
        self.0.get(i).map_or(0.0, |&b| interpolate(self.0[i - 1], b, y))
    }

    fn strips(&self, lo: f64, hi: f64, mut strip: impl FnMut(f64, f64, f64)) {
        if lo >= hi || lo >= self.height() {
            return;
        }
        let i = self.split(lo);
        let mut start = lo;
        let mut wide = interpolate(self.0[i - 1], self.0[i], lo);
        for &p in &self.0[i..] {
            if p.y >= hi {
                let a = Vertex { x: wide, y: start };
                strip(wide, interpolate(a, p, hi), hi - start);
                break;
            }
            if p.y > start {
                strip(wide, p.x, p.y - start);
            }
            start = p.y;
            wide = p.x;
        }
    }

    fn row(&self, y: f64, mut strip: impl FnMut(f64, f64, f64)) {
        // Fold around the center without changing pixel area. If the center
        // bisects this row, integrate both half rows.
        if y < 0.0 {
            self.strips((-y - 1.0).max(0.0), -y, &mut strip);
        }
        if y + 1.0 > 0.0 {
            self.strips(y.max(0.0), y + 1.0, strip);
        }
    }
}

fn interpolate(a: Vertex, b: Vertex, y: f64) -> f64 {
    a.x + (b.x - a.x) * ((y - a.y) / (b.y - a.y))
}

fn flatten(
    at: &impl Fn(f64) -> Vertex,
    first: f64,
    last: f64,
    a: Vertex,
    b: Vertex,
    depth: u32,
    points: &mut Vec<Vertex>,
) {
    let mid = (first + last) * 0.5;
    let p = at(mid);
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    // Subpixel chord error in output pixels, not in normalized ellipse space.
    // Bounded independently of the size or aspect ratio of a captured desktop.
    if depth < 14 && ((p.x - a.x) * dy - (p.y - a.y) * dx).abs() > dx.hypot(dy) / 128.0 {
        flatten(at, first, mid, a, p, depth + 1, points);
        flatten(at, mid, last, p, b, depth + 1, points);
    } else {
        points.push(b);
    }
}

pub(super) struct Ellipse {
    cx: f64,
    cy: f64,
    outer: Quadrant,
    inner: Option<Quadrant>,
}

impl Ellipse {
    pub(super) fn new(r: Rect, width: Option<i32>) -> Option<Self> {
        let (w, h) = (f64::from(r.w) * 0.5, f64::from(r.h) * 0.5);
        let (cx, cy) = (f64::from(r.x) + w, f64::from(r.y) + h);
        let (a, b, d) = match width {
            // Align the centerline to the same inclusive end pixels as the
            // mark's existing outline hit geometry. A 1px pen fits in `r`.
            Some(width) => (w - 0.5, h - 0.5, f64::from(width.max(1)) * 0.5),
            None => (w, h, 0.0),
        };
        let outer = Quadrant::new(a, b, d)?;
        let inner = if d == 0.0 { None } else { Quadrant::new(a, b, -d) };
        Some(Self { cx, cy, outer, inner })
    }

    pub(super) fn bounds(&self) -> Rect {
        let (top, bottom) = (self.cy - self.outer.height(), self.cy + self.outer.height());
        let (left, right) = self.columns(self.outer.0[0].x);
        Rect::new(left, top.floor() as i32, right - left, bottom.ceil() as i32 - top.floor() as i32)
    }

    fn columns(&self, extent: f64) -> (i32, i32) {
        ((self.cx - extent).floor() as i32, (self.cx + extent).ceil() as i32)
    }

    // An outline is at most two runs per band. Drop columns wholly inside
    // the hole, even for screen-sized marks. Keep both runs disjoint.
    pub(super) fn runs(&self, top: i32, bottom: i32) -> [(i32, i32); 2] {
        let (lo, hi) = (f64::from(top) - self.cy, f64::from(bottom) - self.cy);
        let near = if lo <= 0.0 && hi >= 0.0 { 0.0 } else { lo.abs().min(hi.abs()) };
        if near >= self.outer.height() {
            return [(0, 0); 2];
        }
        let (left, right) = self.columns(self.outer.extent(near));
        let hole = self.inner.as_ref().map_or(0.0, |p| p.extent(lo.abs().max(hi.abs())));
        let u = (self.cx - hole).ceil() as i32;
        let v = (self.cx + hole).floor() as i32;
        if u < v { [(left, u), (v, right)] } else { [(left, right), (0, 0)] }
    }

    pub(super) fn row(&self, x: i32, y: i32, area: &mut [f64]) {
        let y = f64::from(y) - self.cy;
        for (profile, sign) in [(Some(&self.outer), 1.0), (self.inner.as_ref(), -1.0)] {
            let Some(profile) = profile else { continue };
            profile.row(y, |wide, narrow, height| {
                let (left, right) = self.columns(wide);
                let start = left.max(x);
                let end = right.min(x + area.len() as i32);
                let weight = sign * height;
                for column in start..end {
                    let pos = f64::from(column) - self.cx;
                    let (lo, hi, twice) = if pos >= 0.0 {
                        (pos, pos + 1.0, 1.0)
                    } else if pos <= -1.0 {
                        (-pos - 1.0, -pos, 1.0)
                    } else {
                        // The center is on a pixel boundary or at its midpoint.
                        (0.0, 0.5, 2.0)
                    };
                    area[(column - x) as usize] += weight * twice * average(wide, narrow, lo, hi);
                }
            });
        }
    }
}

// Integral of the horizontal overlap over a linear segment of the profile.
// Full and zero coverage avoid cancellation and are the usual interior cases.
fn average(wide: f64, narrow: f64, lo: f64, hi: f64) -> f64 {
    let width = hi - lo;
    if narrow >= hi {
        width
    } else if wide <= lo {
        0.0
    } else if wide - narrow < 1e-8 {
        (wide - lo).clamp(0.0, width)
    } else {
        let primitive = |x: f64| {
            let z = (x - lo).max(0.0);
            let a = z.min(width);
            a * (z - a * 0.5)
        };
        (primitive(wide) - primitive(narrow)) / (wide - narrow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(shape: &Ellipse, x: i32, y: i32) -> f64 {
        let mut area = [0.0];
        shape.row(x, y, &mut area);
        area[0]
    }

    #[test]
    fn collapsed_outline_delegates_to_native_fallback() {
        for (w, h) in [(1, 1), (1, 12), (12, 1), (0, 12), (12, 0)] {
            assert!(Ellipse::new(Rect::new(0, 0, w, h), Some(3)).is_none());
        }
        assert!(Ellipse::new(Rect::new(0, 0, 1, 1), None).is_some());
    }

    #[test]
    fn small_filled_circle_integrates_area_and_keeps_symmetry() {
        let shape = Ellipse::new(Rect::new(-7, -3, 3, 3), None).unwrap();
        assert_eq!(shape.bounds(), Rect::new(-7, -3, 3, 3));
        let center = sample(&shape, -6, -2);
        assert!((center - 1.0).abs() < 1e-12);
        let corner = sample(&shape, -7, -3);
        let edge = sample(&shape, -7, -2);
        assert!(0.0 < corner && corner < edge && edge < 1.0);
        assert!((corner - sample(&shape, -5, -1)).abs() < 1e-12);
        let area = |x, y| sample(&shape, x, y);
        let sum: f64 = (-3..0).flat_map(|y| (-7..-4).map(move |x| area(x, y))).sum();
        assert!((sum - std::f64::consts::PI * 2.25).abs() < 0.05);
        assert_eq!(area(-8, -2), 0.0);
    }

    #[test]
    fn odd_and_even_pens_keep_width_and_smooth_both_sides() {
        let r = Rect::new(0, 0, 101, 61);
        for width in [1, 2, 3, 4, 11, 12] {
            let shape = Ellipse::new(r, Some(width)).unwrap();
            let bounds = shape.bounds();
            let sum: f64 = (bounds.y..30).map(|y| sample(&shape, 50, y)).sum();
            // At the minor-axis extremum the normal thickness is the pen
            // width, with only slight curvature across this pixel column.
            assert!((sum - f64::from(width)).abs() < 0.02, "pen {width}: {sum}");
            assert_eq!(sample(&shape, 50, 30), 0.0);
            let outer = shape.outer.extent(18.0) + shape.cx;
            let inner = shape.inner.as_ref().unwrap().extent(18.0) + shape.cx;
            for x in [outer.floor() as i32, inner.floor() as i32] {
                let covers = (x - 1..=x + 1).any(|px| {
                    let alpha = sample(&shape, px, 48);
                    alpha > 0.01 && alpha < 0.99
                });
                assert!(covers, "missing fractional edge near {x} with pen {width}");
            }
        }
    }

    #[test]
    fn narrow_flat_and_thick_shapes_have_bounded_symmetric_coverage() {
        for (w, h) in [(3, 101), (101, 3), (2, 2), (8, 35), (35, 8)] {
            let r = Rect::new(-30, -10, w, h);
            for width in [1, 2, 3, 4, 12] {
                let shape = Ellipse::new(r, Some(width)).unwrap();
                let transpose = Ellipse::new(Rect::new(r.y, r.x, h, w), Some(width)).unwrap();
                let bound = shape.bounds();
                for y in bound.y..bound.bottom() {
                    for x in bound.x..bound.right() {
                        let alpha = sample(&shape, x, y);
                        let mirror = sample(&shape, 2 * r.x + r.w - 1 - x, 2 * r.y + r.h - 1 - y);
                        assert!((-1e-10..=1.0 + 1e-10).contains(&alpha), "{w}×{h}, {width}, {x},{y}: {alpha}");
                        assert!((alpha - mirror).abs() < 1e-10);
                        assert!((alpha - sample(&transpose, y, x)).abs() < 1e-9);
                    }
                }
            }
        }
    }

    #[test]
    fn dirty_band_runs_cover_exactly_the_same_pixels_as_a_full_row() {
        let shape = Ellipse::new(Rect::new(-100, -50, 320, 160), Some(4)).unwrap();
        for top in (-56..114).step_by(17) {
            let bottom = top + 17;
            let runs = shape.runs(top, bottom);
            for y in top..bottom {
                let mut full = [0.0; 340];
                shape.row(-110, y, &mut full);
                let mut band = [0.0; 340];
                for (l, r) in runs {
                    if r <= l { continue; }
                    for x in (l..r).step_by(7) {
                        let k = (x + 110) as usize;
                        let n = (r - x).min(7) as usize;
                        shape.row(x, y, &mut band[k..k + n]);
                    }
                }
                for (a, b) in full.iter().zip(band) {
                    assert!((a - b).abs() < 1e-12);
                }
            }
        }
    }
}
