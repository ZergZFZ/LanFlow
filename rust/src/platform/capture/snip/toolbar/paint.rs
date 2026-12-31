//! Paint only into the overlay DC. The caller owns its clip and font; restore
//! the complete DC state before releasing any of our temporary GDI objects.

use windows_sys::{
    Win32::{Foundation::{RECT, SIZE}, Graphics::Gdi::*},
    core::w,
};

use super::{Action, COLORS, Command, Rect, STEPS, Style, Tool, Toolbar, icons, readout};

mod palette;

// COLORREF, not CSS RGB.
const PANEL: u32 = 0x292421;
const EDGE: u32 = 0x554f49;
const HOVER: u32 = 0x483f39;
const ACTIVE: u32 = 0x49412a;
const ACCENT: u32 = 0xbce04a;
const INK: u32 = 0xf6f1ee;
const MUTED: u32 = 0x79716b;
const DARK: u32 = 0x282411;

fn rounded(dc: HDC, r: Rect, diameter: i32, fill: u32, border: u32) {
    unsafe {
        SelectObject(dc, GetStockObject(DC_PEN));
        SelectObject(dc, GetStockObject(DC_BRUSH));
        SetDCPenColor(dc, border);
        SetDCBrushColor(dc, fill);
        RoundRect(dc, r.x, r.y, r.right(), r.bottom(), diameter, diameter);
    }
}

fn inset(r: Rect, d: i32) -> Rect {
    Rect::new(r.x + d, r.y + d, r.w - 2 * d, r.h - 2 * d)
}

impl Toolbar {
    pub fn paint(&self, dc: HDC, tool: Tool, style: Style, hover: Option<Command>, undo: bool, redo: bool) {
        let saved = unsafe { SaveDC(dc) };
        if saved == 0 {
            return;
        }
        // At most four pens, a readout font and a hover font per paint.
        let colors = [INK, ACCENT, MUTED, DARK];
        let pens = colors.map(|color| unsafe { CreatePen(PS_SOLID, self.px(2).max(1), color) });
        let mut size_font = None;
        rounded(dc, self.panel, self.px(18), PANEL, EDGE);
        for button in &self.buttons {
            let r = button.rect;
            let cmd = button.command;
            if button.separator {
                let gap = if matches!(cmd, Command::Width(_)) { 12 } else { 4 };
                unsafe {
                    SelectObject(dc, GetStockObject(DC_BRUSH));
                    SetDCBrushColor(dc, EDGE);
                    PatBlt(dc, r.x - self.px(gap), r.y + self.px(7), self.px(1).max(1), self.px(18), PATCOPY);
                }
            }
            let hot = Some(cmd) == hover;
            match cmd {
                Command::Color(color) => {
                    palette::swatch(dc, r, color, color == style.color, hot);
                    continue;
                }
                Command::Width(n) => {
                    if n == 1 {
                        palette::slider(dc, r, style.width, hover);
                        let label = Rect::new(r.x + STEPS * r.w, r.y, readout(self.cell), r.h);
                        size_font = Some(self.size_label(dc, label, self.display_size(tool, style.width)));
                    }
                    continue;
                }
                _ => {}
            }
            let active = cmd == Command::Tool(tool);
            let disabled = matches!(cmd, Command::Undo | Command::Clear) && !undo
                || cmd == Command::Redo && !redo;
            let primary = cmd == Command::Output(Action::Copy);
            if primary || hot || active {
                let fill = match (primary, active, hot) {
                    (true, _, true) => 0xd6f67e,
                    (true, _, false) => ACCENT,
                    (_, true, true) => 0x615832,
                    (_, true, false) => ACTIVE,
                    _ => HOVER,
                };
                let edge = if active { ACCENT } else { fill };
                rounded(dc, inset(r, self.px(1)), self.px(12), fill, edge);
            }
            let index = if primary { 3 } else if disabled { 2 } else if active || hot { 1 } else { 0 };
            let ink = colors[index];
            match cmd {
                Command::Tool(Tool::Mosaic) => {
                    let size = self.px(5);
                    unsafe {
                        SelectObject(dc, GetStockObject(DC_BRUSH));
                        for i in 0..3 {
                            for j in 0..3 {
                                let x = r.x + self.px(8 + i * 6);
                                let y = r.y + self.px(8 + j * 6);
                                SetDCBrushColor(dc, if (i + j) % 2 == 0 { ink } else { MUTED });
                                PatBlt(dc, x, y, size, size, PATCOPY);
                            }
                        }
                    }
                }
                _ => {
                    unsafe {
                        SelectObject(dc, GetStockObject(HOLLOW_BRUSH));
                        if pens[index].is_null() {
                            SelectObject(dc, GetStockObject(DC_PEN));
                            SetDCPenColor(dc, ink);
                        } else {
                            SelectObject(dc, pens[index]);
                        }
                    }
                    icons::draw(dc, r, cmd);
                }
            }
        }
        let tip = self.buttons.iter().find(|b| Some(b.command) == hover);
        let font = tip.map(|b| self.tooltip(dc, self.hint(tool, b.command), b.rect.x + b.rect.w / 2));
        unsafe {
            RestoreDC(dc, saved);
            for object in pens.into_iter().chain(size_font).chain(font) {
                if !object.is_null() {
                    DeleteObject(object);
                }
            }
        }
    }

    fn size_label(&self, dc: HDC, r: Rect, pixels: i32) -> HFONT {
        let text: Vec<u16> = format!("{pixels} px").encode_utf16().collect();
        unsafe {
            let font = CreateFontW(-self.px(14), 0, 0, 0, FW_SEMIBOLD as i32, 0, 0, 0,
                DEFAULT_CHARSET as u32, 0, 0, ANTIALIASED_QUALITY as u32, 0, w!("Segoe UI"));
            if !font.is_null() { SelectObject(dc, font); }
            SetBkMode(dc, TRANSPARENT as i32);
            SetTextColor(dc, INK);
            DrawTextW(dc, text.as_ptr(), text.len() as i32, &mut r.native(), DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            font
        }
    }

    fn tooltip(&self, dc: HDC, hint: String, center: i32) -> HFONT {
        let text: Vec<u16> = hint.encode_utf16().collect();
        let len = text.len() as i32;
        let mut size = SIZE { cx: 0, cy: 0 };
        let font = unsafe {
            let font = CreateFontW(-self.px(13), 0, 0, 0, 500, 0, 0, 0, DEFAULT_CHARSET as u32,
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
        let w = size.cx + self.px(18);
        let r = Rect::new(center - w / 2, self.tip.y + self.px(3), w, self.px(26)).inside(self.tip);
        rounded(dc, r, self.px(12), PANEL, EDGE);
        let mut area = RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() };
        unsafe {
            DrawTextW(dc, text.as_ptr(), len, &mut area, DT_CENTER | DT_VCENTER | DT_NOPREFIX | DT_SINGLELINE);
        }
        font
    }

    pub(super) fn hint(&self, tool: Tool, command: Command) -> String {
        match command {
            Command::Tool(Tool::Select) => "选择   V",
            Command::Tool(Tool::Rectangle) => "矩形   R",
            Command::Tool(Tool::Ellipse) => "椭圆   E",
            Command::Tool(Tool::Arrow) => "箭头   A",
            Command::Tool(Tool::Line) => "直线   L",
            Command::Tool(Tool::Pen) => "画笔   P",
            Command::Tool(Tool::Highlight) => "荧光笔   H",
            Command::Tool(Tool::Mosaic) => "马赛克   M",
            Command::Tool(Tool::Number) => "序号   N",
            Command::Tool(Tool::Text) => "文字 T · 单击改样式，双击改内容",
            Command::Tool(Tool::Eraser) => "橡皮擦   X",
            Command::Undo => "撤销   Ctrl+Z",
            Command::Redo => "重做   Ctrl+Y",
            Command::Clear => "清除全部标注",
            Command::Output(Action::Pin) => "贴图   F3",
            Command::Output(Action::Ocr | Action::CopyText) => "识别文字 O · 直接复制文字 Shift+C",
            Command::Output(Action::Save) => "保存   Ctrl+S",
            Command::Output(Action::Copy) => "复制   Ctrl+C",
            Command::Cancel => "取消   Esc",
            Command::Color(color) => {
                let names = ["红色", "黄色", "绿色", "蓝色", "白色", "黑色"];
                let i = COLORS.iter().position(|&c| c == color).unwrap_or(0);
                return format!("{}   {}", names[i], i + 1);
            }
            Command::Width(n) => {
                let name = if tool == Tool::Text { "字号" } else { "粗细" };
                let size = self.display_size(tool, n);
                return format!("{name} {size} px   拖动、[ ] 或滚轮");
            }
        }.to_owned()
    }
}
