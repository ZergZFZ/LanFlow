//! Original strokes on a 32-unit grid; no dependency on a particular version
//! of Segoe Fluent Icons or on private-use glyph fallback.

use windows_sys::Win32::{Foundation::POINT, Graphics::Gdi::{Ellipse, HDC, Polyline}};

use super::{Action, Command, Point, Rect, Tool};

// The caller selects a scaled solid pen and a hollow brush.
pub(super) fn draw(dc: HDC, rect: Rect, command: Command) {
    let px = |v: i32| (rect.h * v + 16) / 32;
    let path = |points: &[Point]| {
        let mut vertices = [POINT { x: 0, y: 0 }; 12];
        for (p, &(x, y)) in vertices.iter_mut().zip(points) {
            p.x = rect.x + px(x);
            p.y = rect.y + px(y);
        }
        unsafe { Polyline(dc, vertices.as_ptr(), points.len().min(vertices.len()) as i32) };
    };
    let oval = |top, bottom| unsafe {
        Ellipse(dc, rect.x + px(7), rect.y + px(top), rect.x + px(25), rect.y + px(bottom));
    };
    match command {
        Command::Tool(Tool::Select) => path(&[
            (8, 7), (24, 15), (17, 17), (22, 24), (19, 26), (14, 19), (10, 24), (8, 7),
        ]),
        Command::Tool(Tool::Rectangle) => path(&[(7, 9), (25, 9), (25, 23), (7, 23), (7, 9)]),
        Command::Tool(Tool::Ellipse) => oval(9, 23),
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
            oval(7, 25);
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
            let flip = |v| if command == Command::Undo { v } else { 32 - v };
            path(&[(flip(13), 7), (flip(7), 13), (flip(13), 19)]);
            path(&[(flip(7), 13), (flip(18), 13), (flip(22), 14), (flip(24), 17), (flip(24), 23)]);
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
        Command::Output(Action::Copy) => path(&[(7, 16), (13, 22), (25, 10)]),
        // Filled icons are painted with the card's stock DC_BRUSH.
        Command::Tool(Tool::Mosaic) | Command::Color(_) | Command::Width(_) => {}
    }
}
