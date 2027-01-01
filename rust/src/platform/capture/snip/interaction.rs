//! Selection -> annotation -> explicit output, all in desktop-relative physical pixels.
//! Interaction references: WinShun CaptureSession.cpp and CaptureKeys.h (MIT).
use super::*;
use selection::Handle;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

impl Overlay {
    pub(super) fn new(frame: Frame, monitor: Monitor, at: Point, targets: Targets) -> Self {
        let snap = targets.pick(at,0);
        let desktop = frame.desktop;
        let mut damage = repaint::Damage::default();
        damage.add(Rect::new(0,0,desktop.w,desktop.h));
        Self {
            frame, monitor, at, targets, snap, damage, level:0, wheel:0,
            tool: Tool::Select, style: Style { color: toolbar::COLORS[0], width: 3 },
            selection: Selection::default(), marks: Marks::default(),
            hover:None, bar:None, hide_tools:false, pressed:None, text_at:None, typing:false,
            selected_text:None, width_start:None, editor_rect:None,
            confirmed:None, color:None, quit:false, pending_click:None, right_click:RightClick::default(),
        }
    }

    fn bounds(&self) -> Rect { Rect::new(0,0,self.frame.desktop.w,self.frame.desktop.h) }
    pub(super) fn dragging(&self) -> bool {
        self.pending_click.is_some() || self.selection.pressed() || self.marks.drawing()
    }
    pub(super) fn physical_style(&self) -> Style {
        let multiplier = if self.tool == Tool::Highlight { 4 } else { 1 };
        Style { color:self.style.color, width:(self.monitor.px(self.style.width)*multiplier).clamp(1,48) }
    }
    pub(super) fn rebuild_bar(&mut self) {
        self.bar = self.selection.ready().filter(|_| !self.hide_tools && !self.marks.drawing() && !self.typing)
            .map(|s| Toolbar::new(self.monitor,s,self.tool));
        self.hover = self.bar.as_ref().and_then(|b| b.hit(self.at));
    }
    pub(super) fn refresh_selection(&mut self) {
        if let Some(s) = self.selection.rect { self.damage.add(s); }
        if let Some(b) = &self.bar { self.damage.add(b.bounds()); }
    }
    fn set_selection(&mut self, rect: Option<Rect>) {
        self.selection.rect = rect;
        self.hide_tools = false;
        self.snap = None;
        self.rebuild_bar();
    }
    fn change_width(&mut self, delta: i32) {
        self.command(Command::Width((self.style.width + delta).clamp(1,12)));
    }
    fn command(&mut self, command: Command) {
        if self.dragging() || self.typing { return; }
        if matches!(command,Command::Tool(_) | Command::Undo | Command::Redo | Command::Clear) {
            self.focus_text(None);
        }
        match command {
            Command::Tool(tool) => self.tool = if self.tool == tool { Tool::Select } else { tool },
            Command::Color(c) => self.style.color = c,
            Command::Width(w) => self.style.width = w.clamp(1,12),
            Command::Undo => self.marks.undo(),
            Command::Redo => self.marks.redo(),
            Command::Clear => self.marks.clear(),
            Command::Output(action) => self.confirmed = self.selection.ready().map(|s| (s,action)),
            Command::Cancel => self.quit = true,
        }
        if matches!(command,Command::Color(_) | Command::Width(_)) {
            self.restyle_text(matches!(command,Command::Color(_)));
        }
        if matches!(command,Command::Undo | Command::Redo | Command::Clear) { self.refresh_selection(); }
        self.rebuild_bar();
        if let Some(b) = &self.bar { self.damage.add(b.bounds()); }
    }
    pub(super) fn escape(&mut self) {
        if self.width_start.is_some() { self.end_width(false); return; }
        self.pressed = None;
        if self.pending_click.take().is_some() { return; }
        if self.selected_text.is_some() { self.focus_text(None); return; }
        if self.marks.drawing() { self.marks.cancel(); self.refresh_selection(); }
        else if self.selection.pressed() { self.selection.cancel(); }
        else if self.tool != Tool::Select { self.tool = Tool::Select; }
        else { self.quit = true; }
        self.rebuild_bar();
    }
    pub(super) fn cursor(&self) -> PCWSTR {
        if self.bar.as_ref().is_some_and(|b| b.contains(self.at)) { return IDC_ARROW; }
        if self.tool != Tool::Select && self.selection.rect.is_some_and(|s| s.contains(self.at)) {
            return if self.tool == Tool::Text { IDC_IBEAM } else { IDC_CROSS };
        }
        match self.selection.handle(self.at,self.monitor.px(5)) {
            Some(Handle::North | Handle::South) => IDC_SIZENS,
            Some(Handle::West | Handle::East) => IDC_SIZEWE,
            Some(Handle::NorthWest | Handle::SouthEast) => IDC_SIZENWSE,
            Some(Handle::NorthEast | Handle::SouthWest) => IDC_SIZENESW,
            None if self.selection.ready().is_some_and(|s| s.contains(self.at)) => IDC_SIZEALL,
            _ => IDC_CROSS,
        }
    }
    pub(super) fn pointer(&mut self, msg:u32, at:Point, shift:bool) {
        let bounds = self.bounds();
        let at = bounds.clamp_point(at);
        self.at = at;
        if self.typing { return; }
        self.hover = self.bar.as_ref().and_then(|bar| bar.hit(at));
        if self.quit || self.right_click.held() { return; }
        if self.width_start.is_some() {
            self.preview_width(at);
            if msg == WM_LBUTTONUP { self.end_width(true); }
            return;
        }
        if let Some(command) = self.pressed {
            if msg == WM_LBUTTONUP {
                self.pressed = None;
                if self.hover == Some(command) { self.command(command); }
            }
            return;
        }
        // Hold the highlighted window on mouse-down. A few physical pixels of
        // hand movement should not flash the shade or start a tiny crop.
        if let Some(start) = self.pending_click {
            let distance = (start.0-at.0).abs().max((start.1-at.1).abs());
            if distance < self.monitor.px(3) {
                if msg == WM_LBUTTONUP {
                    self.pending_click = None;
                    self.set_selection(self.snap);
                }
                return;
            }
            self.pending_click = None;
            self.snap = None;
            self.selection.press(start,self.monitor.px(5));
        }
        if self.selection.rect.is_none() && !self.selection.pressed() {
            if !self.monitor.work.contains(at) { self.monitor = monitor(self.frame.desktop,at); }
            self.snap = self.targets.pick(at,self.level);
        }
        if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK) && !self.dragging() {
            if self.snap.is_some() && self.selection.rect.is_none() {
                self.pending_click = Some(at);
                return;
            }
            if self.bar.as_ref().is_some_and(|bar| bar.contains(at)) {
                self.pressed = self.hover.filter(|&cmd| toolbar::enabled(cmd, &self.marks));
                if matches!(self.hover,Some(Command::Width(_))) { self.start_width(at); }
                return;
            }
            if self.selection.ready().is_some_and(|s| s.contains(at)) {
                if matches!(self.tool,Tool::Text | Tool::Select) && let Some(id) = self.marks.text_at(at) {
                    self.focus_text(Some(id));
                    if msg == WM_LBUTTONDBLCLK {
                        self.begin_text(at);
                    }
                    return;
                }
                if self.tool == Tool::Text {
                    self.focus_text(None);
                    self.begin_text(at);
                    return;
                }
                if self.tool != Tool::Select {
                    self.marks.begin(self.tool,self.physical_style(),at);
                    self.rebuild_bar();
                    return;
                }
                if msg == WM_LBUTTONDBLCLK { self.command(Command::Output(Action::Copy)); return; }
            }
            self.focus_text(None);
            self.tool = Tool::Select;
            self.selection.press(at,self.monitor.px(5));
            self.rebuild_bar();
        }
        if self.marks.drawing() {
            if let Some(s) = self.selection.rect {
                self.marks.update_in(s,at,shift);
                if msg == WM_LBUTTONUP {
                    if let Some(dirty) = self.marks.dirty() { self.damage.add(dirty); }
                    self.marks.finish();
                    self.rebuild_bar();
                }
            }
        } else if self.selection.pressed() {
            self.selection.update(bounds,at,shift);
            if !self.monitor.work.contains(at) { self.monitor = monitor(self.frame.desktop,at); }
            if msg == WM_LBUTTONUP {
                self.selection.release();
                self.set_selection(self.selection.rect.or(self.snap));
            }
        }
    }
    pub(super) fn shift_changed(&mut self, shift: bool) {
        if self.finished() || self.typing || self.right_click.held()
            || self.pressed.is_some() || self.width_start.is_some()
        {
            return;
        }
        // Do not re-dispatch a mouse move: a pending window click must not turn
        // into a drag and an active stroke must not receive a new ink sample.
        if self.marks.drawing() {
            if let Some(s) = self.selection.rect {
                self.marks.shift_changed(s, self.at, shift);
            }
        } else if self.selection.pressed() {
            self.selection.update(self.bounds(), self.at, shift);
        }
    }
    pub(super) fn scroll(&mut self, delta:i32) {
        if self.quit || self.right_click.held() || self.dragging() || self.typing || self.pressed.is_some() { return; }
        self.wheel += delta;
        let step = self.wheel / 120;
        self.wheel %= 120;
        if step == 0 { return; }
        if self.selection.ready().is_none() {
            self.level = (self.level as i32 + step).clamp(0,2) as u8;
            self.snap = self.targets.pick(self.at,self.level);
        } else if self.tool != Tool::Select { self.change_width(step); }
    }
    pub(super) fn key(&mut self, vk:u16, ctrl:bool, shift:bool, repeat:bool) {
        if self.quit || self.typing { return; }
        if vk == VK_ESCAPE && !repeat {
            self.right_click.drain();
            self.escape();
            return;
        }
        if self.right_click.held() || self.dragging() || self.pressed.is_some() { return; }
        if vk == VK_DELETE && let Some(id) = self.selected_text.take() {
            self.marks.edit_text(id,self.physical_style(),Some(String::new()));
            self.refresh_selection();
            return;
        }
        if vk == VK_C && !ctrl && !shift && self.loupe_visible() {
            self.color = Some(lens::hex(self.frame.color_at(self.at)));
            return;
        }
        if vk == VK_A && ctrl { self.set_selection(Some(self.bounds())); return; }
        if self.selection.ready().is_none() {
            if vk == VK_TAB && !repeat {
                self.level = (self.level + 1) % 3;
                self.snap = self.targets.pick(self.at,self.level);
            } else if matches!(vk,VK_RETURN | VK_F3 | VK_O) || ctrl && matches!(vk,VK_C | VK_S) {
                self.set_selection(self.snap);
            }
            if self.selection.ready().is_none() { return; }
        }
        if vk == VK_SPACE && !repeat {
            self.hide_tools = !self.hide_tools;
            self.rebuild_bar();
            return;
        }
        if let Some(delta) = direction(vk,shift) {
            let before = self.selection.ready();
            self.focus_text(None);
            self.selection.nudge(self.bounds(),delta);
            if let Some(selection) = self.selection.ready() && Some(selection) != before {
                self.monitor = self.targets.selection_monitor(selection,self.monitor);
            }
            self.rebuild_bar();
            return;
        }
        if vk == VK_OEM_4 || vk == VK_OEM_6 { self.change_width(if vk==VK_OEM_4 {-1} else {1}); return; }
        if !repeat && let Some(cmd) = shortcut(vk,ctrl,shift) { self.command(cmd); }
    }
}

fn direction(key:u16, shift:bool) -> Option<Point> {
    let n = if shift { 10 } else { 1 };
    Some(match key { VK_LEFT => (-n,0), VK_RIGHT => (n,0), VK_UP => (0,-n), VK_DOWN => (0,n), _ => return None })
}

fn shortcut(key:u16,ctrl:bool,shift:bool) -> Option<Command> {
    use Command::{Output, Tool as Pick};
    Some(match (ctrl,key) {
        (true,VK_Z) if shift => Command::Redo,
        (true,VK_Z) => Command::Undo,
        (true,VK_Y) => Command::Redo,
        (true,VK_C) | (false,VK_RETURN) => Output(Action::Copy),
        (false,VK_C) if shift => Output(Action::CopyText),
        (true,VK_S) => Output(Action::Save),
        (false,VK_O) => Output(Action::Ocr),
        (false,VK_F3) => Output(Action::Pin),
        (false,VK_V) => Pick(Tool::Select), (false,VK_R) => Pick(Tool::Rectangle),
        (false,VK_E) => Pick(Tool::Ellipse), (false,VK_A) => Pick(Tool::Arrow),
        (false,VK_L) => Pick(Tool::Line), (false,VK_P) => Pick(Tool::Pen),
        (false,VK_H) => Pick(Tool::Highlight), (false,VK_M) => Pick(Tool::Mosaic),
        (false,VK_N) => Pick(Tool::Number), (false,VK_T) => Pick(Tool::Text),
        (false,VK_X) => Pick(Tool::Eraser),
        (false,VK_1..=VK_6) => Command::Color(toolbar::COLORS[(key-VK_1) as usize]),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn accelerator_routes_are_distinct() {
        assert_eq!(shortcut(VK_C,false,false),None);
        assert_eq!(shortcut(VK_C,true,false),Some(Command::Output(Action::Copy)));
        assert_eq!(shortcut(VK_C,false,true),Some(Command::Output(Action::CopyText)));
        assert_eq!(shortcut(VK_S,true,false),Some(Command::Output(Action::Save)));
        assert_eq!(shortcut(VK_F3,false,false),Some(Command::Output(Action::Pin)));
        assert_eq!(shortcut(VK_Z,true,true),Some(Command::Redo));
        assert_eq!(direction(VK_LEFT,true),Some((-10,0)));
    }
}
