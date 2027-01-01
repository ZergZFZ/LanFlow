//! Subpixel scanlines for the union of opaque stroke geometry. Horizontal
//! coverage is integrated exactly on each scanline; only Y is sampled.

use std::collections::BTreeMap;

use super::{Point, Rect};

const CELL: i32 = 32;
const SUB_ROWS: usize = 16;
// Bound temporary index storage even for an adversarial scribble covering the
// entire virtual desktop. Fall back before issuing any blit if exceeded.
const MAX_REFERENCES: usize = 1 << 16;
const MAX_PIECES_PER_CELL: usize = 128;

type Span = (f64, f64);
type XY = (f64, f64);

#[derive(Clone, Copy)]
pub(super) enum Piece {
    Capsule { a: XY, b: XY, radius: f64, body: [XY; 4] },
    Head([XY; 4]),
    Disc { center: XY, radii: XY },
}

impl Piece {
    pub(super) fn capsule(a: Point, b: Point, width: i32) -> Self {
        // Snap axis-aligned strokes to whole-pixel thickness, preserving crisp
        // thin cores even though the round ends and oblique sides are smoothed.
        let phase = f64::from(width.max(1) & 1) * 0.5;
        let a = (f64::from(a.0) + phase, f64::from(a.1) + phase);
        let b = (f64::from(b.0) + phase, f64::from(b.1) + phase);
        let radius = f64::from(width.max(1)) * 0.5;
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let scale = radius / dx.hypot(dy).max(1.0);
        let (u, v) = (-dy * scale, dx * scale);
        let body = [(a.0 + u, a.1 + v), (b.0 + u, b.1 + v), (b.0 - u, b.1 - v), (a.0 - u, a.1 - v)];
        Self::Capsule { a, b, radius, body }
    }

    pub(super) fn head([tip, left, notch, right]: [Point; 4], width: i32) -> Option<Self> {
        let phase = f64::from(width.max(1) & 1) * 0.5;
        let p = [tip, left, notch, right].map(|p| (f64::from(p.0) + phase, f64::from(p.1) + phase));
        let area: f64 = (1..3).map(|i| {
            let (a, b, c) = (p[0], p[i], p[i + 1]);
            (b.0 - a.0) * (c.1 - a.1) - (c.0 - a.0) * (b.1 - a.1)
        }).sum();
        (area.abs() >= 0.5).then_some(Self::Head(p))
    }

    pub(super) fn disc(r: Rect) -> Self {
        let (a, b) = (f64::from(r.w) * 0.5, f64::from(r.h) * 0.5);
        Self::Disc { center: (f64::from(r.x) + a, f64::from(r.y) + b), radii: (a, b) }
    }

    fn vertical(self) -> Span {
        match self {
            Self::Capsule { a, b, radius, .. } => (a.1.min(b.1) - radius, a.1.max(b.1) + radius),
            Self::Head(p) => p.into_iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v.1), hi.max(v.1))),
            Self::Disc { center, radii } => (center.1 - radii.1, center.1 + radii.1),
        }
    }

    fn band(self, lo: f64, hi: f64) -> Span {
        match self {
            Self::Capsule { a, b, radius, .. } => {
                // Centerline restricted to those points whose disc can reach
                // the band. Diagonals therefore visit O(length) cells, not the
                // O(width * height) bounding box of the entire segment.
                let d = b.1 - a.1;
                if d == 0.0 { return (a.0.min(b.0) - radius, a.0.max(b.0) + radius); }
                let at = |y: f64| a.0 + (b.0 - a.0) * ((y - a.1) / d).clamp(0.0, 1.0);
                let (x, z) = (at(lo - radius), at(hi + radius));
                (x.min(z) - radius, x.max(z) + radius)
            }
            Self::Head(p) => p.into_iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(v.0), hi.max(v.0))),
            Self::Disc { center, radii } => (center.0 - radii.0, center.0 + radii.0),
        }
    }

    fn reference_bound(self) -> usize {
        let cell = f64::from(CELL);
        let tiles = |length: f64| ((length / cell).ceil() as usize).saturating_add(1);
        let (lo, hi) = self.vertical();
        let max_width = match self {
            Self::Capsule { a, b, radius, .. } => {
                let ratio = ((cell + 2.0 * radius) / (a.1 - b.1).abs().max(1.0)).min(1.0);
                ratio * (a.0 - b.0).abs() + 2.0 * radius
            }
            _ => { let (l, r) = self.band(lo, hi); r - l }
        };
        tiles(hi - lo).saturating_mul(tiles(max_width))
    }

    fn spans(self, y: f64, write: &mut impl FnMut(Span)) {
        match self {
            Self::Capsule { a, b, radius, body } => {
                let mut extent = None::<Span>;
                let mut merge = |(l, r): Span| {
                    extent = Some(extent.map_or((l, r), |(x, z)| (l.min(x), r.max(z))));
                };
                disc_spans(a, (radius, radius), y, &mut merge);
                if a != b {
                    polygon_spans(body, y, &mut merge);
                    disc_spans(b, (radius, radius), y, &mut merge);
                }
                if let Some(span) = extent { write(span); }
            }
            Self::Head(p) => polygon_spans(p, y, write),
            Self::Disc { center, radii } => disc_spans(center, radii, y, write),
        }
    }
}

fn disc_spans(center: XY, radii: XY, y: f64, write: &mut impl FnMut(Span)) {
    let d = (y - center.1) / radii.1;
    if d.abs() < 1.0 {
        let dx = radii.0 * (1.0 - d * d).sqrt();
        write((center.0 - dx, center.0 + dx));
    }
}

fn polygon_spans(p: [XY; 4], y: f64, write: &mut impl FnMut(Span)) {
    let mut crossings = [0.0; 4];
    let mut count = 0;
    for (a, b) in p.into_iter().zip(p.into_iter().cycle().skip(1)) {
        if a.1.min(b.1) <= y && y < a.1.max(b.1) {
            crossings[count] = a.0 + (b.0 - a.0) * ((y - a.1) / (b.1 - a.1));
            count += 1;
        }
    }
    crossings[..count].sort_unstable_by(f64::total_cmp);
    for pair in crossings[..count].chunks_exact(2) { write((pair[0], pair[1])); }
}

pub(super) struct Tiles {
    clip: Rect,
    // [y, x] keys yield a deterministic tile order including translated DCs.
    cells: BTreeMap<[i32; 2], Option<Vec<Piece>>>,
    references: usize,
}

impl Tiles {
    pub(super) fn new(clip: Rect) -> Self {
        Self { clip, cells: BTreeMap::new(), references: 0 }
    }

    pub(super) fn insert(&mut self, piece: Piece) -> Option<()> {
        // The global budget depends only on the mark, never its damage or
        // selection rect. Full and partial repaint use the same fallback.
        self.references = self.references.saturating_add(piece.reference_bound());
        if self.references > MAX_REFERENCES { return None; }
        let grid_floor = |v: i32| v.div_euclid(CELL) * CELL;
        let grid_ceil = |v: i32| grid_floor(v - 1) + CELL;
        let (lo, hi) = piece.vertical();
        let top = (lo.floor() as i32).max(grid_floor(self.clip.y));
        let bottom = (hi.ceil() as i32).min(grid_ceil(self.clip.bottom()));
        if top >= bottom { return Some(()); }
        for y in (top.div_euclid(CELL) * CELL..bottom).step_by(CELL as usize) {
            // Classify the whole grid cell before intersecting the clip. A
            // sliver on a densely painted cell must not choose a different AA
            // policy than a full repaint of that same cell.
            let (l, r) = piece.band(f64::from(y), f64::from(y + CELL));
            let left = (l.floor() as i32).max(grid_floor(self.clip.x));
            let right = (r.ceil() as i32).min(grid_ceil(self.clip.right()));
            if left >= right { continue; }
            for x in (left.div_euclid(CELL) * CELL..right).step_by(CELL as usize) {
                let cell = self.cells.entry([y, x]).or_insert_with(|| Some(Vec::new()));
                if let Some(entries) = cell {
                    if entries.len() >= MAX_PIECES_PER_CELL {
                        *cell = None;
                    } else {
                        entries.push(piece);
                    }
                }
            }
        }
        Some(())
    }

    pub(super) fn into_clipped(self) -> impl Iterator<Item = (Rect, Option<Vec<Piece>>)> {
        self.cells.into_iter().filter_map(move |([y, x], pieces)| {
                self.clip.intersect(Rect::new(x, y, CELL, CELL)).map(|r| (r, pieces))
        })
    }
}

#[derive(Default)]
pub(super) struct Scanline(Vec<Span>);

impl Scanline {
    pub(super) fn shade(&mut self, pieces: &[Piece], x: i32, y: i32, area: &mut [f64]) {
        let left = f64::from(x);
        let right = left + area.len() as f64;
        for s in 0..SUB_ROWS {
            let y = f64::from(y) + (s as f64 + 0.5) / SUB_ROWS as f64;
            self.0.clear();
            for &p in pieces {
                p.spans(y, &mut |(l, r)| {
                    let (l, r) = (l.max(left), r.min(right));
                    if l < r { self.0.push((l, r)); }
                });
            }
            self.0.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
            let mut spans = self.0.iter().copied();
            let Some(mut run) = spans.next() else { continue; };
            for (l, r) in spans {
                if l <= run.1 {
                    run.1 = run.1.max(r);
                } else {
                    accumulate(area, left, run);
                    run = (l, r);
                }
            }
            accumulate(area, left, run);
        }
    }
}

fn accumulate(area: &mut [f64], left: f64, (l, r): Span) {
    let (a, b) = (l - left, r - left);
    let start = a.floor() as usize;
    let end = (b.ceil() as usize).min(area.len());
    for (i, alpha) in (start..end).zip(&mut area[start..end]) {
        let i = i as f64;
        *alpha += (b.min(i + 1.0) - a.max(i)) / SUB_ROWS as f64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shade(pieces: &[Piece], x: i32, y: i32, width: usize) -> Vec<f64> {
        let mut area = vec![0.0; width];
        Scanline::default().shade(pieces, x, y, &mut area);
        area
    }

    #[test]
    fn axis_aligned_pens_keep_opaque_core_and_exact_width() {
        for width in 1..=6 {
            let vertical = Piece::capsule((0, -20), (0, 20), width);
            let horizontal = Piece::capsule((-20, 0), (20, 0), width);
            let row = shade(&[vertical], -5, 0, 11);
            assert_eq!(row.iter().sum::<f64>(), f64::from(width));
            for (i, alpha) in row.into_iter().enumerate() {
                assert!(alpha == 0.0 || alpha == 1.0);
                assert_eq!(shade(&[horizontal], 0, i as i32 - 5, 1)[0], alpha);
            }
        }
    }

    #[test]
    fn diagonal_has_fractional_edges_and_round_caps() {
        let line = Piece::capsule((1, 1), (15, 15), 1);
        let center = shade(&[line], 3, 5, 5);
        assert!(center[1] > 0.0 && center[1] < center[2]);
        assert!(center[2] > 0.85);
        assert!((center[1] - center[3]).abs() < 1e-12);
        assert_eq!(center[0], 0.0);
        let endpoint = Piece::capsule((0, 0), (20, 0), 3);
        let end = shade(&[endpoint], -1, -1, 3);
        assert!(0.0 < end[0] && end[0] < end[1] && end[2] == 1.0);
    }

    #[test]
    fn crossings_and_arrow_badge_joins_are_a_single_union() {
        let shaft = Piece::capsule((-12, 0), (17, 0), 3);
        let crossing = Piece::capsule((0, -10), (0, 10), 1);
        let head = Piece::head([(25, 0), (13, -5), (17, 0), (13, 5)], 3).unwrap();
        let badge = Piece::disc(Rect::new(-18, -6, 13, 13));
        let pieces = [shaft, crossing, head, badge];
        for y in -10..11 {
            let single = shade(&pieces, -22, y, 54);
            let doubled = shade(&pieces.repeat(2), -22, y, 54);
            assert_eq!(single, doubled);
            assert!(single.iter().all(|&a| (0.0..=1.0 + 1e-12).contains(&a)));
            if y == 0 {
                // Solid under the join with either the badge or the head.
                assert!(single[10..44].iter().all(|&a| a > 0.999));
            }
        }
    }

    #[test]
    fn tiled_and_clipped_stroke_matches_unsplit_coverage() {
        let pieces = [Piece::capsule((-51, -31), (63, 52), 5),
                      Piece::capsule((-14, 35), (0, -33), 3),
                      Piece::disc(Rect::new(-4, -20, 19, 11))];
        let clip = Rect::new(-19, -36, 63, 75);
        let mut tiles = Tiles::new(clip);
        for piece in pieces { tiles.insert(piece).unwrap(); }
        let mut clipped = vec![0.0f64; (clip.w * clip.h) as usize];
        let mut seen = vec![false; clipped.len()];
        for (r, pieces) in tiles.into_clipped() {
            let pieces = pieces.unwrap();
            for y in r.y..r.bottom() {
                let offset = ((y - clip.y) * clip.w + r.x - clip.x) as usize;
                let end = offset + r.w as usize;
                assert!(seen[offset..end].iter().all(|&marked| !marked));
                seen[offset..end].fill(true);
                Scanline::default().shade(&pieces, r.x, y, &mut clipped[offset..end]);
            }
        }
        for y in clip.y..clip.bottom() {
            let start = ((y - clip.y) * clip.w) as usize;
            for (a, b) in shade(&pieces, clip.x, y, clip.w as usize).into_iter()
                .zip(&clipped[start..start + clip.w as usize])
            {
                assert!((a - b).abs() < 1e-12);
            }
        }
    }

    #[test]
    fn large_diagonals_index_only_touched_bands_and_bound_scribbles() {
        let span = Piece::capsule((0, 0), (3_839, 2_159), 3);
        let mut screen = Tiles::new(Rect::new(0, 0, 3_840, 2_160));
        screen.insert(span).unwrap();
        assert!(screen.cells.len() < 260, "indexed {} cells", screen.cells.len());
        let mut strip = Tiles::new(Rect::new(1_000, 570, 32, 1));
        strip.insert(span).unwrap();
        assert!(strip.cells.len() <= 2);
        let mut remote = Tiles::new(Rect::new(20, 2_000, 32, 10));
        remote.insert(span).unwrap();
        assert!(remote.cells.is_empty());
    }

    #[test]
    fn fallback_budget_does_not_change_between_full_and_dirty_repaint() {
        let stroke = Piece::capsule((6, 7), (9, 8), 3);
        for clip in [Rect::new(0, 0, 64, 64), Rect::new(1, 1, 1, 1), Rect::new(55, 55, 1, 1)] {
            let mut dense = Tiles::new(clip);
            for _ in 0..=MAX_PIECES_PER_CELL { dense.insert(stroke).unwrap(); }
            assert_eq!(dense.cells.get(&[0, 0]).map(Option::is_none), (clip.x < 32).then_some(true));
            let mut total = Tiles::new(clip);
            for _ in 0..MAX_REFERENCES / stroke.reference_bound() { total.insert(stroke).unwrap(); }
            assert!(total.insert(stroke).is_none());
        }
    }
}
