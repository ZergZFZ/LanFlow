//! Vector annotations in frozen desktop pixels. The selection is a viewport, not
//! an origin: preview and export replay the same document on the caller's DC.
//! Interaction reference: LingCore/WinShun (MIT, Copyright 2026 LingCore),
//! src/capture/AnnotationRender.cpp (single-pass marker, numbered leader) and
//! LiveStroke.cpp (incremental quadratic centreline, adapted in geometry.rs).

mod geometry;
mod paint;
#[cfg(test)]
mod tests;

use windows_sys::Win32::Graphics::Gdi::HDC;

use super::selection::{Point, Rect};
use super::{Style, Tool};
use geometry::{Ink, around, constrained, span, union};

struct Mark {
    style: Style,
    start: Point,
    end: Point,
    bounds: Rect,
    kind: Kind,
}

enum Kind {
    Rectangle,
    Ellipse,
    Line,
    Arrow,
    Ink { path: Ink, highlight: bool },
    Mosaic,
    Number { value: usize, digits: Vec<u16> },
    Text(Vec<u16>),
}

impl Mark {
    fn update(&mut self, at: Point, shift: bool) {
        let square = matches!(self.kind, Kind::Rectangle | Kind::Ellipse | Kind::Mosaic);
        self.end = if shift { constrained(self.start, at, square) } else { at };
        let width = self.style.width;
        let rect = span(self.start, self.end);
        self.bounds = match &mut self.kind {
            Kind::Ink { path, .. } => {
                path.push(at, shift);
                if shift { around(rect, width) } else { around(path.bounds, width) }
            }
            Kind::Mosaic if rect.w <= 3 && rect.h <= 3 => {
                // A click covers a short line; a drag specifies the exact box.
                let cell = cell_size(width);
                Rect::new(self.start.0 - 4 * cell, self.start.1 - cell, 8 * cell, 2 * cell)
            }
            Kind::Mosaic => rect,
            Kind::Number { digits, .. } => {
                let disc = geometry::disc(self.start, width, digits.len());
                union(disc, around(rect, geometry::head_radius(width)))
            }
            Kind::Arrow => around(rect, geometry::head_radius(width)),
            _ => around(rect, width),
        };
    }

    fn visible(&self) -> bool {
        match self.kind {
            Kind::Rectangle | Kind::Ellipse => self.start.0 != self.end.0 && self.start.1 != self.end.1,
            Kind::Line | Kind::Arrow => self.start != self.end,
            _ => true,
        }
    }
}

fn cell_size(width: i32) -> i32 {
    (width * 2 + 4).clamp(8, 64)
}

type Removed = Vec<(usize, Mark)>;

enum Gesture {
    Draw(Mark),
    Erase { at: Point, radius: i32, removed: Removed, bounds: Rect },
}

// Record indices in the order of removal. Each index refers to the then-current
// stack; inserting in reverse recovers the original layering, even across drags.
// Large paths and strings move between the document and history, never clone.
enum Edit {
    Remove(Vec<usize>),
    Restore(Removed),
}

impl Edit {
    fn apply(self, marks: &mut Vec<Mark>) -> Self {
        match self {
            Self::Remove(indices) => Self::Restore(
                indices.into_iter().map(|i| (i, marks.remove(i))).collect(),
            ),
            Self::Restore(removed) => {
                let indices = removed.iter().map(|(i, _)| *i).collect();
                for (i, mark) in removed.into_iter().rev() {
                    marks.insert(i, mark);
                }
                Self::Remove(indices)
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Marks {
    items: Vec<Mark>,
    active: Option<Gesture>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
}

impl Marks {
    pub fn begin(&mut self, tool: Tool, style: Style, at: Point) {
        self.cancel();
        let kind = match tool {
            Tool::Select | Tool::Text => return,
            Tool::Line => Kind::Line,
            Tool::Arrow => Kind::Arrow,
            Tool::Rectangle => Kind::Rectangle,
            Tool::Ellipse => Kind::Ellipse,
            Tool::Pen | Tool::Highlight => Kind::Ink {
                path: Ink::new(at),
                highlight: tool == Tool::Highlight,
            },
            Tool::Mosaic => Kind::Mosaic,
            Tool::Number => {
                let value = self.items.iter().rev().find_map(|m| match m.kind {
                    Kind::Number { value, .. } => Some(value + 1),
                    _ => None,
                }).unwrap_or(1);
                Kind::Number { value, digits: value.to_string().encode_utf16().collect() }
            }
            Tool::Eraser => {
                let radius = style.width.max(4);
                self.active = Some(Gesture::Erase {
                    at, radius, removed: Vec::new(), bounds: around(span(at, at), radius),
                });
                self.update(at, false);
                return;
            }
        };
        let mut mark = Mark { style, start: at, end: at, bounds: span(at, at), kind };
        mark.update(at, false);
        self.active = Some(Gesture::Draw(mark));
    }

    pub fn update(&mut self, at: Point, shift: bool) {
        match &mut self.active {
            Some(Gesture::Draw(mark)) => mark.update(at, shift),
            Some(Gesture::Erase { at: last, radius, removed, bounds }) => {
                let sweep = around(span(*last, at), *radius);
                for i in (0..self.items.len()).rev() {
                    let mark = &self.items[i];
                    if mark.bounds.overlaps(sweep) && mark.hit(*last, at, *radius) {
                        *bounds = union(*bounds, mark.bounds);
                        removed.push((i, self.items.remove(i)));
                    }
                }
                *last = at;
            }
            None => {}
        }
    }

    fn commit(&mut self, mark: Mark) {
        self.undo.push(Edit::Remove(vec![self.items.len()]));
        self.items.push(mark);
        self.redo.clear();
    }

    pub fn finish(&mut self) {
        match self.active.take() {
            Some(Gesture::Draw(mark)) if mark.visible() => self.commit(mark),
            Some(Gesture::Erase { removed, .. }) if !removed.is_empty() => {
                self.undo.push(Edit::Restore(removed));
                self.redo.clear();
            }
            _ => {}
        }
    }

    pub fn cancel(&mut self) {
        if let Some(Gesture::Erase { removed, .. }) = self.active.take() {
            for (i, mark) in removed.into_iter().rev() {
                self.items.insert(i, mark);
            }
        }
    }

    pub fn drawing(&self) -> bool {
        self.active.is_some()
    }

    pub fn text(&mut self, at: Point, style: Style, value: String) {
        self.cancel();
        if value.trim().is_empty() {
            return;
        }
        let text: Vec<_> = value.encode_utf16().collect();
        let bounds = paint::measure(at, style, &text);
        self.commit(Mark { style, start: at, end: at, bounds, kind: Kind::Text(text) });
    }

    pub fn undo(&mut self) {
        self.cancel();
        if let Some(edit) = self.undo.pop() {
            self.redo.push(edit.apply(&mut self.items));
        }
    }

    pub fn redo(&mut self) {
        self.cancel();
        if let Some(edit) = self.redo.pop() {
            self.undo.push(edit.apply(&mut self.items));
        }
    }

    pub fn clear(&mut self) {
        self.cancel();
        if !self.items.is_empty() {
            let removed = self.items.drain(..).enumerate().rev().collect();
            self.undo.push(Edit::Restore(removed));
            self.redo.clear();
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn dirty(&self) -> Option<Rect> {
        match self.active.as_ref()? {
            Gesture::Draw(mark) => Some(mark.bounds),
            Gesture::Erase { bounds, .. } => Some(*bounds),
        }
    }

    fn layers(&self) -> impl Iterator<Item = &Mark> {
        let live = match &self.active {
            Some(Gesture::Draw(mark)) if mark.visible() => Some(mark),
            _ => None,
        };
        self.items.iter().chain(live)
    }

    /// Restore complete sampling boxes before replay, including mosaics whose
    /// samples depend on an earlier mosaic. The caller clips to the selection.
    pub fn expand_dirty(&self, mut dirty: Rect) -> Rect {
        loop {
            let before = dirty;
            for mark in self.layers() {
                if matches!(mark.kind, Kind::Mosaic) && mark.bounds.overlaps(dirty) {
                    dirty = union(dirty, mark.bounds);
                }
            }
            if before == dirty {
                return dirty;
            }
        }
    }

    pub fn paint(&self, dc: HDC, dirty: Rect) {
        if !dc.is_null() && dirty.w > 0 && dirty.h > 0 {
            paint::replay(dc, dirty, self.layers().filter(|m| m.bounds.overlaps(dirty)));
        }
    }
}
