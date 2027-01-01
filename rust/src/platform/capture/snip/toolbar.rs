//! Tool groups, primary copy key and outward-opening rows adapted from
//! LingCore/WinShun (MIT), 52f9611ef1eba3f502a8642884af3e0b978981a3:
//! AnnotateToolbar.qml, CaptureToolbarButtons.qml, ToolbarLayout.h and
//! Geometry.cpp::placeToolbar. See WINSHUN-NOTICE.txt. All geometry here is
//! in the same physical coordinates as the frozen desktop and mouse events.

mod icons;
mod paint;
pub(super) mod raster;
#[cfg(test)]
mod tests;

use super::selection::{Monitor, Point, Rect};
use super::{Action, Command, Marks, Style, Tool};

// Win32 COLORREF (0x00BBGGRR), in the order of the number keys 1..6.
pub(super) const COLORS: [u32; 6] = [0x4952ff, 0x36c5ff, 0x81d746, 0xff943b, 0xffffff, 0x181818];
const STEPS: i32 = 12;

// An overlay is a separate Win32 surface, not a GPUI window. Reuse the
// preview's opaque dark roles (COLORREF) even above light desktop content.
pub(super) const PANEL: u32 = 0x2e211d;
pub(super) const EDGE: u32 = 0x4c3a34;
pub(super) const ACCENT: u32 = 0xffbfaf;

pub(super) fn enabled(command: Command, marks: &Marks) -> bool {
    match command {
        Command::Undo => marks.can_undo(),
        Command::Redo => marks.can_redo(),
        Command::Clear => marks.can_clear(),
        _ => true,
    }
}

const GROUPS: &[&[Command]] = &[
    &[Command::Tool(Tool::Select)],
    &[
        Command::Tool(Tool::Rectangle), Command::Tool(Tool::Ellipse),
        Command::Tool(Tool::Arrow), Command::Tool(Tool::Line),
    ],
    &[
        Command::Tool(Tool::Pen), Command::Tool(Tool::Highlight),
        Command::Tool(Tool::Number), Command::Tool(Tool::Text),
    ],
    &[Command::Tool(Tool::Mosaic), Command::Tool(Tool::Eraser)],
    &[Command::Undo, Command::Redo, Command::Clear],
    &[Command::Output(Action::Ocr), Command::Output(Action::Pin), Command::Output(Action::Save)],
    &[Command::Cancel, Command::Output(Action::Copy)],
];

struct Button {
    rect: Rect,
    command: Command,
    separator: bool,
}

struct Properties {
    panel: Rect,
    title: Rect,
    label: Rect,
}

pub(super) struct Toolbar {
    monitor: Monitor,
    panel: Rect,
    properties: Option<Properties>,
    tip: Rect,
    buttons: Vec<Button>,
    cell: i32,
}

pub(super) struct Appearance {
    pub tool: Tool,
    pub preset: Style,
    pub focused_text: Option<Style>,
}

impl Toolbar {
    pub fn new(monitor: Monitor, selection: Rect, tool: Tool) -> Self {
        let work = monitor.work;
        // Keep full-size targets on narrow monitors by wrapping before scaling
        // down. On very small work areas, leave room for at least six columns.
        let mut cell = monitor.px(32).min(work.w / 6).max(1);
        // Reserve the maximum expansion when choosing a side, so activating a
        // tool cannot move the very button the pointer just clicked.
        let (mut buttons, w, h, rows) = loop {
            let (buttons, w, h) = arrange(work.w, cell);
            let rows = PropertyLayout::new(w, cell);
            if h + rows.height + cell <= work.h || cell == 1 {
                break (buttons, w, h, rows);
            }
            cell = (cell * 9 / 10).max(1);
        };
        let gap = scaled(cell, 8);
        let below = selection.bottom() + gap;
        let above = selection.y - gap;
        let reserve = h + rows.height + cell;
        let down = below + reserve <= work.bottom();
        let y = if down {
            below
        } else if above - reserve >= work.y {
            above - reserve
        } else {
            selection.bottom() - gap - reserve
        };
        let block = Rect::new(selection.right() - w, y, w, reserve).inside(work);
        let panel = Rect::new(block.x, if down { block.y } else { block.bottom() - h }, w, h);

        // The main row stays nearest the selection. Keep each shorter row
        // centered, using the very same rectangles for rendering and input.
        for row in buttons.chunk_by_mut(|a, b| a.rect.y == b.rect.y) {
            let last = &row[row.len() - 1];
            let dx = panel.x + (w - last.rect.right()) / 2;
            for button in row {
                let r = &mut button.rect;
                r.x += dx;
                r.y = if down { panel.y + r.y } else { panel.bottom() - r.bottom() };
            }
        }
        let properties = (tool != Tool::Select).then(|| rows.place(panel, down, tool, &mut buttons));
        let outer = properties.as_ref().map_or(panel, |p| p.panel);
        let tip = Rect::new(block.x, if down { outer.bottom() } else { outer.y - cell }, w, cell);
        Self { monitor, panel, properties, tip, buttons, cell }
    }

    /// Invalidation and badge avoidance also cover the transient tooltip.
    pub fn bounds(&self) -> Rect {
        let r = self.panel;
        let top = r.y.min(self.tip.y);
        Rect::new(r.x, top, r.w, r.bottom().max(self.tip.bottom()) - top)
    }

    /// Blank panel space blocks drawing, but the tooltip never captures input.
    pub fn contains(&self, at: Point) -> bool {
        self.panel.contains(at) || self.properties.as_ref().is_some_and(|p| p.panel.contains(at))
    }

    pub fn hit(&self, at: Point) -> Option<Command> {
        self.buttons.iter().find(|b| b.rect.contains(at)).map(|b| b.command)
    }

    /// Only during capture of a width press: tolerate vertical drift and
    /// clamp to the end stops without accidentally activating other tools.
    pub fn drag_width(&self, at: Point) -> Option<Command> {
        let first = self.buttons.iter().find(|b| b.command == Command::Width(1))?.rect;
        let step = at.0.saturating_sub(first.x) / first.w;
        Some(Command::Width(1 + step.clamp(0, STEPS - 1)))
    }

    fn display_size(&self, tool: Tool, width: i32) -> i32 {
        // Match the editor's physical pixels, not the toolbar's own scale.
        let physical = self.monitor.px(width).clamp(1, 48);
        match tool {
            Tool::Text => text_em(physical),
            Tool::Mosaic => super::marks::cell_size(physical),
            Tool::Highlight => (physical * 4).min(48),
            Tool::Eraser => physical.max(4),
            _ => physical,
        }
    }

    pub(super) fn readout_size(&self, appearance: &Appearance) -> i32 {
        if appearance.tool == Tool::Text && let Some(text) = appearance.focused_text {
            // The slider's nearest stop belongs to this screen; the selected
            // annotation still owns its exact, original physical size.
            return text_em(text.width);
        }
        self.display_size(appearance.tool, appearance.preset.width)
    }

    fn px(&self, dip: i32) -> i32 {
        scaled(self.cell, dip)
    }
}

fn text_em(physical_width: i32) -> i32 { (physical_width * 3 + 14).max(16) }

fn scaled(cell: i32, dip: i32) -> i32 { (cell * dip + 16) / 32 }
fn readout(cell: i32) -> i32 { scaled(cell, 56) }

// A group is at most 4.44 cells; even the narrow layout has room for six.
// Keep each separator outside both of the adjacent hit rectangles.
fn arrange(width: i32, cell: i32) -> (Vec<Button>, i32, i32) {
    let pad = scaled(cell, 6);
    let gap = scaled(cell, 12);
    let limit = width - 2 * pad;
    let mut buttons = Vec::with_capacity(37);
    let (mut x, mut y, mut widest) = (0, pad, 0);
    let span = |cmd| match cmd {
        Command::Output(Action::Ocr) => scaled(cell, 78),
        Command::Output(Action::Copy) => scaled(cell, 84),
        _ => cell,
    };
    for &commands in GROUPS {
        let group_width = commands.iter().copied().map(span).sum::<i32>();
        if x > 0 && x + gap + group_width > limit {
            x = 0;
            y += cell;
        }
        for (i, &command) in commands.iter().enumerate() {
            let step = span(command);
            let separator = i == 0 && x > 0;
            if separator { x += gap; }
            buttons.push(Button { rect: Rect::new(x, y, step, cell), command, separator });
            x += step;
            widest = widest.max(x);
        }
    }
    (buttons, widest + 2 * pad, y + cell + pad)
}

// The title, all six swatches and all twelve width stops are indivisible
// groups. Wrap groups, never individual stops: scrubbing uses a single stride.
struct PropertyLayout {
    cell: i32,
    height: i32,
    title: i32,
    swatch: i32,
    step: i32,
    label: i32,
}

impl PropertyLayout {
    fn new(width: i32, cell: i32) -> Self {
        let px = |dip| scaled(cell, dip);
        let limit = width - 2 * px(6);
        let title = px(124);
        let swatch = px(30).min(limit / COLORS.len() as i32).max(1);
        let label = px(48);
        let step = px(14).min((limit - label - readout(cell)) / STEPS).max(1);
        let mut rows = 1;
        let mut x = title;
        for w in [swatch * COLORS.len() as i32, label + step * STEPS + readout(cell)] {
            if x + w > limit { rows += 1; x = 0; }
            x += w;
        }
        Self { cell, height: rows * cell + 2 * px(6), title, swatch, step, label }
    }

    fn place(&self, main: Rect, down: bool, tool: Tool, buttons: &mut Vec<Button>) -> Properties {
        let cell = self.cell;
        let pad = scaled(cell, 6);
        let mut x = main.x + pad;
        let mut y = if down { main.bottom() + pad } else { main.y - pad - cell };
        let mut right = x;
        let mut lane = |width| {
            if x + width > main.right() - pad {
                x = main.x + pad;
                y += if down { cell } else { -cell };
            }
            let r = Rect::new(x, y, width, cell);
            x = r.right();
            right = right.max(x);
            r
        };
        let title = lane(self.title);
        if !matches!(tool, Tool::Mosaic | Tool::Eraser) {
            let colors = lane(self.swatch * COLORS.len() as i32);
            for (i, color) in COLORS.into_iter().enumerate() {
                let rect = Rect::new(colors.x + i as i32 * self.swatch, colors.y, self.swatch, cell);
                buttons.push(Button { rect, command: Command::Color(color), separator: false });
            }
        }
        let slider = lane(self.label + self.step * STEPS + readout(cell));
        let label = Rect::new(slider.x, slider.y, self.label, cell);
        for n in 0..STEPS {
            let rect = Rect::new(label.right() + self.step * n, slider.y, self.step, cell);
            buttons.push(Button { rect, command: Command::Width(n + 1), separator: false });
        }
        let height = (title.y - slider.y).abs() + cell + 2 * pad;
        let panel = Rect::new(main.x, title.y.min(slider.y) - pad, right + pad - main.x, height);
        Properties { panel, title, label }
    }
}
