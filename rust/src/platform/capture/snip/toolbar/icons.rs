//! Original strokes on a 32-unit grid; no dependency on a particular version
//! of Segoe Fluent Icons or on private-use glyph fallback.

use super::{Action, Command, Rect, Tool, raster::{Tile, coverage, ink}};

const GRID: f32 = 32.0;
const STROKE: f32 = 2.0;
type Vertex = (f32, f32);

struct Segment {
    from: Vertex,
    to: Vertex,
    direction: Vertex,
    inv_length_sq: f32,
}

impl Segment {
    fn new(from: Vertex, to: Vertex) -> Self {
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        Self { from, to, direction: (dx, dy), inv_length_sq: 1.0 / (dx * dx + dy * dy) }
    }

    fn distance_sq(&self, (x, y): Vertex) -> f32 {
        let (dx, dy) = self.direction;
        let (x, y) = (x - self.from.0, y - self.from.1);
        let t = ((x * dx + y * dy) * self.inv_length_sq).clamp(0.0, 1.0);
        let (x, y) = (x - t * dx, y - t * dy);
        x * x + y * y
    }

    fn near(&self, (x, y): Vertex, pad: f32) -> bool {
        x >= self.from.0.min(self.to.0) - pad && x <= self.from.0.max(self.to.0) + pad
            && y >= self.from.1.min(self.to.1) - pad && y <= self.from.1.max(self.to.1) + pad
    }
}

struct Icon {
    segments: Vec<Segment>,
    ellipse: Option<(f32, f32)>,
    scale: f32,
}

impl Icon {
    fn path(&mut self, vertices: &[Vertex]) {
        self.segments.extend(vertices.windows(2).filter(|pair| pair[0] != pair[1])
            .map(|pair| Segment::new(pair[0], pair[1])));
    }

    // De Casteljau subdivision with a physical-pixel tolerance. The union of
    // the round segment capsules gives one smooth stroke without dark joints.
    fn cubic(&mut self, a: Vertex, b: Vertex, c: Vertex, d: Vertex, depth: u8) {
        let chord = Segment::new(a, d);
        let tolerance = 0.16 / self.scale;
        if depth == 8 || (a != d && chord.distance_sq(b).max(chord.distance_sq(c)) <= tolerance * tolerance) {
            self.path(&[a, d]);
            return;
        }
        let mid = |p: Vertex, q: Vertex| ((p.0 + q.0) * 0.5, (p.1 + q.1) * 0.5);
        let (ab, bc, cd) = (mid(a,b), mid(b,c), mid(c,d));
        let (abc, bcd) = (mid(ab,bc), mid(bc,cd));
        let joint = mid(abc,bcd);
        self.cubic(a, ab, abc, joint, depth + 1);
        self.cubic(joint, bcd, cd, d, depth + 1);
    }

    fn alpha(&self, p: Vertex) -> f32 {
        let half = STROKE * 0.5;
        let limit = half + 0.5 / self.scale;
        let mut squared = limit * limit;
        for line in &self.segments {
            if line.near(p, limit) {
                squared = squared.min(line.distance_sq(p));
            }
        }
        let mut distance = squared.sqrt();
        if let Some((rx, ry)) = self.ellipse {
            let (x, y) = (p.0 - 16.0, p.1 - 16.0);
            let ellipse = if rx == ry {
                ((x * x + y * y).sqrt() - rx).abs()
            } else {
                // First-order signed distance from the ellipse's implicit
                // equation. Only its narrow stroke fringe needs precision.
                let (u, v) = (x / rx, y / ry);
                let (gx, gy) = (u / rx, v / ry);
                (u * u + v * v - 1.0).abs() / (2.0 * (gx * gx + gy * gy).sqrt()).max(f32::EPSILON)
            };
            distance = distance.min(ellipse);
        }
        coverage((distance - half) * self.scale)
    }
}

pub(super) fn draw(tile: &mut Tile<'_>, rect: Rect, command: Command, color: u32) {
    if rect.h <= 0 { return; }
    let scale = rect.h as f32 / GRID;
    // All paths and their round caps fit inside 5..27 grid units. Include
    // their half-pixel fringes but never the adjacent caption/hit cells.
    let start = ((5.0 * scale - 0.5).floor() as i32).max(0);
    let end = (27.0 * scale + 0.5).ceil() as i32;
    let area = Rect::new(rect.x + start, rect.y + start,
        end.min(rect.w.min(rect.h)) - start, end.min(rect.h) - start);
    if !tile.visible(area) { return; }
    let icon = glyph(command, scale);
    let start = start as f32;
    tile.shade(area, |x, y| ink(color, icon.alpha(((x + start) / scale, (y + start) / scale))));
}

fn glyph(command: Command, scale: f32) -> Icon {
    let mut icon = Icon { segments: Vec::with_capacity(16), ellipse: None, scale };
    // Most paths are simple grid-aligned strokes; scale only at sampling so
    // 125% / 175% DPI never rounds individual vertices or changes symmetry.
    let mut path = |points: &[(i32, i32)]| {
        icon.segments.extend(points.windows(2).map(|p| Segment::new(
            (p[0].0 as f32, p[0].1 as f32), (p[1].0 as f32, p[1].1 as f32),
        )));
    };
    match command {
        Command::Tool(Tool::Select) => path(&[
            (8, 7), (24, 15), (17, 17), (22, 24), (19, 26), (14, 19), (10, 24), (8, 7),
        ]),
        Command::Tool(Tool::Rectangle) => path(&[(7, 9), (25, 9), (25, 23), (7, 23), (7, 9)]),
        Command::Tool(Tool::Ellipse) => icon.ellipse = Some((9.0, 7.0)),
        Command::Tool(Tool::Arrow) => {
            path(&[(8, 24), (24, 8)]);
            path(&[(14, 8), (24, 8), (24, 18)]);
        }
        Command::Tool(Tool::Line) => path(&[(8, 24), (24, 8)]),
        Command::Tool(Tool::Pen) => {
            path(&[(7, 25), (9, 19), (21, 7), (25, 11), (13, 23), (7, 25)]);
            path(&[(18, 10), (22, 14)]);
        }
        Command::Tool(Tool::Highlight) => {
            path(&[(8, 21), (11, 18), (11, 15), (20, 6), (26, 12), (17, 21), (14, 21), (11, 24)]);
            path(&[(11, 15), (17, 21)]);
            path(&[(6, 26), (24, 26)]);
        }
        Command::Tool(Tool::Number) => {
            icon.ellipse = Some((9.0, 9.0));
            path(&[(14, 14), (16, 12), (16, 20)]);
            path(&[(14, 20), (18, 20)]);
        }
        Command::Tool(Tool::Text) => {
            path(&[(9, 12), (9, 8), (23, 8), (23, 12)]);
            path(&[(16, 8), (16, 24)]);
            path(&[(12, 24), (20, 24)]);
        }
        Command::Tool(Tool::Eraser) => {
            path(&[(12, 24), (6, 18), (18, 6), (26, 14), (16, 24), (12, 24)]);
            path(&[(11, 13), (19, 21)]);
            path(&[(16, 24), (26, 24)]);
        }
        Command::Undo | Command::Redo => {
            let point = |x: f32, y| (if command == Command::Undo { x } else { GRID - x }, y);
            icon.path(&[point(13.0, 7.0), point(7.0, 13.0), point(13.0, 19.0)]);
            let joint = point(16.0, 13.0);
            icon.path(&[point(7.0, 13.0), joint]);
            icon.cubic(joint, point(22.0, 13.0), point(24.0, 16.5), point(24.0, 23.0), 0);
        }
        Command::Clear => {
            path(&[(7, 10), (25, 10)]);
            path(&[(13, 10), (13, 7), (19, 7), (19, 10)]);
            path(&[(9, 10), (10, 25), (22, 25), (23, 10)]);
            path(&[(14, 14), (14, 21)]);
            path(&[(18, 14), (18, 21)]);
        }
        Command::Output(Action::Ocr | Action::CopyText) => {
            for (x, dx) in [(7, 5), (25, -5)] {
                for (y, dy) in [(7, 5), (25, -5)] {
                    path(&[(x + dx, y), (x, y), (x, y + dy)]);
                }
            }
            path(&[(12, 20), (16, 11), (20, 20)]);
            path(&[(13, 17), (19, 17)]);
        }
        Command::Output(Action::Pin) => {
            path(&[(15, 6), (26, 17)]);
            path(&[(17, 8), (12, 12), (7, 13), (19, 25), (20, 20), (24, 15)]);
            path(&[(13, 19), (6, 26)]);
        }
        Command::Output(Action::Save) => {
            path(&[(16, 6), (16, 19)]);
            path(&[(10, 13), (16, 19), (22, 13)]);
            path(&[(7, 19), (7, 24), (25, 24), (25, 19)]);
        }
        Command::Cancel => {
            path(&[(9, 9), (23, 23)]);
            path(&[(9, 23), (23, 9)]);
        }
        Command::Output(Action::Copy) => {
            path(&[(12, 12), (25, 12), (25, 25), (12, 25), (12, 12)]);
            path(&[(9, 20), (7, 20), (7, 7), (20, 7), (20, 9)]);
        }
        // The intentionally square mosaic is drawn by the panel painter.
        Command::Tool(Tool::Mosaic) | Command::Color(_) | Command::Width(_) => {}
    }
    icon
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_and_redo_are_mirrored_continuous_cubic_strokes() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 4.0] {
            let left = glyph(Command::Undo, scale);
            let right = glyph(Command::Redo, scale);
            assert!(left.segments.len() > 6);
            for pair in left.segments[3..].windows(2) {
                assert_eq!(pair[0].to, pair[1].from);
            }
            // Point at t=0.5 on the intended bend, not on the previous elbows.
            assert!(left.alpha((22.25, 15.56)) > 0.90);
            for y in 0..32 {
                for x in 0..32 {
                    let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
                    assert!((left.alpha((x,y)) - right.alpha((32.0-x,y))).abs() < 0.0001);
                }
            }
        }
    }

    #[test]
    fn glyph_diagonal_ellipse_and_corner_have_fractional_edges_at_windows_scales() {
        for cell in [32, 40, 48, 56, 64, 80, 96, 128] {
            let scale = cell as f32 / GRID;
            for cmd in [Command::Tool(Tool::Line), Command::Tool(Tool::Arrow),
                Command::Tool(Tool::Ellipse), Command::Tool(Tool::Number),
                Command::Output(Action::Ocr), Command::Output(Action::Copy), Command::Output(Action::Save)] {
                let icon = glyph(cmd, scale);
                let mut fringe = false;
                let mut solid = false;
                for y in 0..cell {
                    for x in 0..cell {
                        let a = icon.alpha(((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale));
                        fringe |= a > 0.01 && a < 0.99;
                        solid |= a == 1.0;
                        if x == 0 || y == 0 || x == cell - 1 || y == cell - 1 { assert!(a < 0.001); }
                    }
                }
                assert!(fringe && solid);
            }
        }
    }
}
