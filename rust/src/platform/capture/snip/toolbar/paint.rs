//! The caller owns the overlay clip. Paint UI shapes into local alpha tiles,
//! then draw the existing native text and palette without touching the source.

use windows_sys::{
    Win32::{Foundation::{RECT, SIZE}, Graphics::Gdi::*},
    core::w,
};

use super::{ACCENT, Action, Appearance, COLORS, Command, EDGE, Marks, PANEL, Properties, Rect, STEPS,
    Tool, Toolbar, enabled, icons, raster::{Raster, Tile}, readout};

mod palette;

// COLORREF, not CSS RGB.
const HOVER: u32 = 0x412f29;
const ACTIVE: u32 = 0x603c30;
const INK: u32 = 0xfcf5f4;
const SOFT: u32 = 0xc8b2ab;
const MUTED: u32 = 0x897e74;
const DARK: u32 = 0x221815;

fn inset(r: Rect, d: i32) -> Rect {
    Rect::new(r.x + d, r.y + d, r.w - 2 * d, r.h - 2 * d)
}

fn title(tool: Tool) -> (&'static str, &'static str) {
    match tool {
        Tool::Select => ("选择", "V"),
        Tool::Rectangle => ("矩形", "R"),
        Tool::Ellipse => ("椭圆", "E"),
        Tool::Arrow => ("箭头", "A"),
        Tool::Line => ("直线", "L"),
        Tool::Pen => ("画笔", "P"),
        Tool::Highlight => ("荧光笔", "H"),
        Tool::Mosaic => ("马赛克", "M"),
        Tool::Number => ("序号", "N"),
        Tool::Text => ("文字", "T"),
        Tool::Eraser => ("橡皮擦", "X"),
    }
}

fn property_name(tool: Tool) -> &'static str {
    match tool {
        Tool::Text => "字号",
        Tool::Mosaic => "粒度",
        Tool::Eraser => "半径",
        _ => "粗细",
    }
}

fn label(dc: HDC, r: Rect, text: &str, ink: u32) {
    let value: Vec<u16> = text.encode_utf16().collect();
    unsafe {
        SetTextColor(dc, ink);
        DrawTextW(dc, value.as_ptr(), value.len() as i32, &mut r.native(),
            DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX);
    }
}

impl Toolbar {
    pub fn paint(&self, dc: HDC, appearance: Appearance, hover: Option<Command>,
        pressed: Option<Command>, marks: &Marks) -> bool {
        let (tool, style) = (appearance.tool, appearance.preset);
        let saved = unsafe { SaveDC(dc) };
        if saved == 0 {
            return false;
        }
        // One scaled UI font for captions, values and key labels; RestoreDC
        // releases the selected objects before any of them are deleted.
        let font = unsafe {
            let font = CreateFontW(-self.px(14).max(1), 0, 0, 0, FW_NORMAL as i32, 0, 0, 0,
                DEFAULT_CHARSET as u32, 0, 0, ANTIALIASED_QUALITY as u32, 0, w!("Microsoft YaHei UI"));
            if !font.is_null() { SelectObject(dc, font); }
            SetBkMode(dc, TRANSPARENT as i32);
            font
        };
        let hover = hover.filter(|&cmd| enabled(cmd, marks));
        let mut raster = Raster::new(dc);
        raster.paint(self.panel, |tile| {
            tile.rounded(self.panel, self.radius(9.0), PANEL, EDGE);
            for button in &self.buttons {
                let r = button.rect;
                let cmd = button.command;
                if matches!(cmd, Command::Color(_) | Command::Width(_)) { continue; }
                if button.separator { self.separator(tile, r.x - self.px(6), r.y); }
                let (ink, background) = button_colors(cmd, tool, hover, pressed, marks);
                if let Some((fill, edge)) = background {
                    tile.rounded(inset(r, self.px(1)), self.radius(6.0), fill, edge);
                }
                self.icon(tile, r, cmd, ink);
            }
        });
        if let Some(properties) = &self.properties {
            self.properties(dc, &mut raster, properties, tool);
        }
        for button in &self.buttons {
            let r = button.rect;
            let cmd = button.command;
            let hot = Some(cmd) == hover;
            match cmd {
                Command::Color(color) => {
                    palette::swatch(dc, r, color, color == style.color, hot, hot && pressed == Some(cmd));
                    continue;
                }
                Command::Width(n) => {
                    if n == 1 {
                        palette::slider(dc, r, style.width, hover, matches!(pressed, Some(Command::Width(_))));
                        let area = Rect::new(r.x + STEPS * r.w, r.y, readout(self.cell), r.h);
                        if raster.visible(area) {
                            label(dc, area, &format!("{} px", self.readout_size(&appearance)), INK);
                        }
                    }
                    continue;
                }
                _ => {}
            }
            if let Command::Output(action @ (Action::Ocr | Action::Copy)) = cmd && raster.visible(r) {
                let (ink, _) = button_colors(cmd, tool, hover, pressed, marks);
                let primary = action == Action::Copy;
                let name = if action == Action::Copy { "复制" } else { "识字" };
                let caption = Rect::new(r.x + self.px(30), r.y, self.px(34), r.h);
                label(dc, caption, name, ink);
                if primary {
                    let enter = Rect::new(r.x + self.px(64), r.y, self.px(16), r.h);
                    label(dc, enter, "↵", ink);
                }
            }
        }
        let tip = self.buttons.iter().find(|b| Some(b.command) == hover && pressed.is_none());
        let tip_font = tip.filter(|_| raster.visible(self.tip)).map(|b| {
            let hint = if tool == Tool::Text && b.command == Command::Width(style.width) {
                width_hint(tool, self.readout_size(&appearance))
            } else {
                self.hint(tool, b.command)
            };
            self.tooltip(dc, &mut raster, hint, b.rect.x + b.rect.w / 2)
        });
        let painted = raster.finish();
        unsafe {
            RestoreDC(dc, saved);
            for object in [font].into_iter().chain(tip_font) {
                if !object.is_null() {
                    DeleteObject(object);
                }
            }
        }
        painted
    }

    fn radius(&self, dip: f32) -> f32 {
        self.cell as f32 * dip / 32.0
    }

    fn icon(&self, tile: &mut Tile<'_>, r: Rect, cmd: Command, ink: u32) {
        if !tile.visible(r) { return; }
        if cmd == Command::Tool(Tool::Mosaic) {
            let size = self.px(5).max(1);
            for i in 0..3 {
                for j in 0..3 {
                    let x = r.x + self.px(8 + i * 6);
                    let y = r.y + self.px(8 + j * 6);
                    if let Some(square) = r.intersect(Rect::new(x, y, size, size)) {
                        tile.fill(square, if (i + j) % 2 == 0 { ink } else { MUTED });
                    }
                }
            }
        } else {
            icons::draw(tile, r, cmd, ink);
        }
    }

    fn separator(&self, tile: &mut Tile<'_>, x: i32, y: i32) {
        tile.fill(Rect::new(x, y + self.px(6), self.px(1).max(1), self.px(20)), EDGE);
    }

    fn properties(&self, dc: HDC, raster: &mut Raster, p: &Properties, tool: Tool) {
        if !raster.visible(p.panel) { return; }
        let r = p.title;
        let (name, shortcut) = title(tool);
        let key = Rect::new(r.x + self.px(86), r.y + self.px(6), self.px(22), self.px(20));
        raster.paint(p.panel, |tile| {
            tile.rounded(p.panel, self.radius(8.0), PANEL, EDGE);
            self.icon(tile, r, Command::Tool(tool), ACCENT);
            tile.rounded(key, self.radius(4.0), HOVER, EDGE);
            if p.panel.w > r.w + self.px(12) {
                self.separator(tile, r.right() - self.px(6), r.y);
            }
            if p.label.y == r.y && p.label.x > r.right() {
                self.separator(tile, p.label.x, p.label.y);
            }
        });
        label(dc, Rect::new(r.x + self.px(32), r.y, self.px(48), r.h), name, INK);
        label(dc, key, shortcut, SOFT);
        label(dc, p.label, property_name(tool), SOFT);
    }

    fn tooltip(&self, dc: HDC, raster: &mut Raster, hint: String, center: i32) -> HFONT {
        let text: Vec<u16> = hint.encode_utf16().collect();
        let len = text.len() as i32;
        let mut size = SIZE { cx: 0, cy: 0 };
        let font = unsafe {
            let font = CreateFontW(-self.px(12), 0, 0, 0, 500, 0, 0, 0, DEFAULT_CHARSET as u32,
                0, 0, ANTIALIASED_QUALITY as u32, 0, w!("Microsoft YaHei UI"));
            if !font.is_null() {
                SelectObject(dc, font);
            }
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, INK);
            if GetTextExtentPoint32W(dc, text.as_ptr(), len, &mut size) == 0 {
                size.cx = self.px(140);
            }
            font
        };
        let w = size.cx + self.px(16);
        let r = Rect::new(center - w / 2, self.tip.y + self.px(3), w, self.px(26)).inside(self.tip);
        raster.paint(r, |tile| tile.rounded(r, self.radius(6.0), PANEL, EDGE));
        let mut area = RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() };
        unsafe {
            DrawTextW(dc, text.as_ptr(), len, &mut area, DT_CENTER | DT_VCENTER | DT_NOPREFIX | DT_SINGLELINE);
        }
        font
    }

    pub(super) fn hint(&self, tool: Tool, command: Command) -> String {
        match command {
            Command::Tool(Tool::Text) => "文字 T · 单击改样式，双击改内容",
            Command::Tool(t) => {
                let (name, key) = title(t);
                return format!("{name}   {key}");
            }
            Command::Undo => "撤销   Ctrl+Z",
            Command::Redo => "重做   Ctrl+Y",
            Command::Clear => "清除全部标注",
            Command::Output(Action::Pin) => "贴图   F3",
            Command::Output(Action::Ocr | Action::CopyText) => "识别文字 O · 直接复制文字 Shift+C",
            Command::Output(Action::Save) => "保存   Ctrl+S",
            Command::Output(Action::Copy) => "复制图片   Enter / Ctrl+C",
            Command::Cancel => "取消   Esc",
            Command::Color(color) => {
                let names = ["红色", "黄色", "绿色", "蓝色", "白色", "黑色"];
                let i = COLORS.iter().position(|&c| c == color).unwrap_or(0);
                return format!("{}   {}", names[i], i + 1);
            }
            Command::Width(n) => {
                return width_hint(tool, self.display_size(tool, n));
            }
        }.to_owned()
    }
}

fn width_hint(tool: Tool, size: i32) -> String {
    format!("{} {size} px   拖动、[ ] 或滚轮", property_name(tool))
}

fn button_colors(cmd: Command, tool: Tool, hover: Option<Command>, pressed: Option<Command>,
    marks: &Marks) -> (u32, Option<(u32, u32)>) {
    let active = cmd == Command::Tool(tool);
    let hot = Some(cmd) == hover;
    let primary = cmd == Command::Output(Action::Copy);
    let down = hot && pressed == Some(cmd);
    let ink = if primary || down { DARK } else if !enabled(cmd, marks) { MUTED }
        else if active || hot { ACCENT } else { INK };
    let background = (primary || hot || active).then(|| {
        let fill = match (primary, down, active, hot) {
            (true, true, _, _) => SOFT,
            (true, _, _, true) => INK,
            (true, _, _, _) | (_, true, _, _) => ACCENT,
            (_, _, true, _) => ACTIVE,
            _ => HOVER,
        };
        let edge = if active && hot { INK } else if active { ACCENT } else { fill };
        (fill, edge)
    });
    (ink, background)
}
