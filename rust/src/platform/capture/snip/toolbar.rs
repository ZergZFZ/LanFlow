//! Tool groups, primary copy key and outward-opening rows adapted from
//! LingCore/WinShun (MIT), 52f9611ef1eba3f502a8642884af3e0b978981a3:
//! AnnotateToolbar.qml, CaptureToolbarButtons.qml, ToolbarLayout.h and
//! Geometry.cpp::placeToolbar. See WINSHUN-NOTICE.txt. All geometry here is
//! in the same physical coordinates as the frozen desktop and mouse events.

mod icons;
mod paint;
#[cfg(test)]
mod tests;

use super::selection::{Monitor, Point, Rect};
use super::{Action, Command, Style, Tool};

// Win32 COLORREF (0x00BBGGRR), in the order of the number keys 1..6.
pub(super) const COLORS: [u32; 6] = [0x4952ff, 0x36c5ff, 0x81d746, 0xff943b, 0xffffff, 0x181818];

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

pub(super) struct Toolbar {
    panel: Rect,
    tip: Rect,
    buttons: Vec<Button>,
    cell: i32,
}

impl Toolbar {
    pub fn new(monitor: Monitor, selection: Rect, tool: Tool) -> Self {
        let work = monitor.work;
        // Keep full-size targets on narrow monitors by wrapping before scaling
        // down. On very small work areas, leave room for at least six columns.
        let mut cell = monitor.px(32).min(work.w / 6).max(1);
        let (mut buttons, w, h) = loop {
            let layout = arrange(work.w, cell, tool);
            if layout.2 + cell <= work.h || cell == 1 {
                break layout;
            }
            cell = (cell * 9 / 10).max(1);
        };
        let gap = cell / 4;
        let below = selection.bottom() + gap;
        let above = selection.y - gap;
        let down = below + h + cell <= work.bottom();
        let y = if down {
            below
        } else if above - h - cell >= work.y {
            above - h - cell
        } else {
            selection.bottom() - gap - h - cell
        };
        let block = Rect::new(selection.right() - w, y, w, h + cell).inside(work);
        let panel = Rect::new(block.x, block.y + if down { 0 } else { cell }, w, h);
        let tip = Rect::new(block.x, if down { panel.bottom() } else { block.y }, w, cell);

        // The main row stays nearest the selection. Keep each shorter row
        // centered, using the very same rectangles for rendering and input.
        for row in buttons.chunk_by_mut(|a, b| a.rect.y == b.rect.y) {
            let dx = panel.x + (w - row[row.len() - 1].rect.right()) / 2;
            for button in row {
                let r = &mut button.rect;
                r.x += dx;
                r.y = if down { panel.y + r.y } else { panel.bottom() - r.bottom() };
            }
        }
        Self { panel, tip, buttons, cell }
    }

    /// Invalidation and badge avoidance also cover the transient tooltip.
    pub fn bounds(&self) -> Rect {
        let r = self.panel;
        Rect::new(r.x, r.y.min(self.tip.y), r.w, r.h + self.tip.h)
    }

    /// Blank panel space blocks drawing, but the tooltip never captures input.
    pub fn contains(&self, at: Point) -> bool {
        self.panel.contains(at)
    }

    pub fn hit(&self, at: Point) -> Option<Command> {
        self.buttons.iter().find(|b| b.rect.contains(at)).map(|b| b.command)
    }

    fn px(&self, dip: i32) -> i32 {
        (self.cell * dip + 16) / 32
    }
}

// Lay out whole groups when possible; split only a group wider than one
// usable row. A separator occupies its own gap, not a clickable button.
fn arrange(width: i32, cell: i32, tool: Tool) -> (Vec<Button>, i32, i32) {
    let pad = cell / 8;
    let gap = cell / 4;
    let limit = width - 2 * pad;
    let mut buttons = Vec::with_capacity(37);
    let (mut x, mut y, mut widest) = (0, pad, 0);
    let mut group = |commands: &[Command], step: i32, new_row: bool| {
        if x > 0 && (new_row || x + gap + step * commands.len() as i32 > limit) {
            x = 0;
            y += cell;
        }
        for (i, &command) in commands.iter().enumerate() {
            if x + step > limit && x > 0 {
                x = 0;
                y += cell;
            }
            let separator = i == 0 && x > 0;
            if separator {
                x += gap;
            }
            buttons.push(Button { rect: Rect::new(x, y, step, cell), command, separator });
            x += step;
            widest = widest.max(x);
        }
    };
    for commands in GROUPS {
        group(commands, cell, false);
    }
    if tool != Tool::Select {
        let step = (cell * 3 / 4).max(1);
        let color = !matches!(tool, Tool::Mosaic | Tool::Eraser);
        if color {
            group(&COLORS.map(Command::Color), step, true);
        }
        let widths: [_; 12] = std::array::from_fn(|i| Command::Width(i as i32 + 1));
        group(&widths, step, !color);
    }
    (buttons, widest + 2 * pad, y + cell + pad)
}
