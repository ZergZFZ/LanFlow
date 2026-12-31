//! Only the focused record button handles KeyDown, for one chord at a time.
use super::*;
use flickd_preview::platform::Hotkey;
use std::time::Instant;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VkKeyScanW;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Shortcut { Panel, Capture }

#[derive(Clone,Copy)]
pub(super) struct Recording {
    pub(super) target:Shortcut,
    held:Option<(&'static str,Instant)>,
    first:Option<(&'static str,Instant)>,
    mixed:bool,
}

impl Recording {
    pub(super) fn new(target:Shortcut) -> Self {
        Self { target,held:None,first:None,mixed:false }
    }

    // Match the global gesture's two short presses, but only listen while
    // the user has focused this specific row and explicitly started recording.
    fn update(&mut self,m:Modifiers,now:Instant) -> Option<String> {
        if m.modified() {
            let name = match (m.control,m.shift,m.alt,m.platform || m.function) {
                (true,false,false,false) => "Ctrl",
                (false,true,false,false) => "Shift",
                (false,false,true,false) => "Alt",
                _ => { self.mixed = true; self.first = None; return None; }
            };
            if self.held.is_none() { self.held = Some((name,now)); }
            return None;
        }
        let down = self.held.take();
        if std::mem::take(&mut self.mixed) { return None; }
        let (name,start) = down?;
        if now.duration_since(start).as_millis() > 250 { self.first = None; return None; }
        if self.first.take().is_some_and(|(last,time)| last == name && now.duration_since(time).as_millis() <= 400) {
            return Some(format!("{name},{name}"));
        }
        self.first = Some((name,now));
        None
    }
}

impl Shortcut {
    pub(super) fn input(self, s: &Settings) -> &Entity<InputState> {
        match self {
            Self::Panel => &s.hotkey,
            Self::Capture => &s.capture_hotkey,
        }
    }
}

fn chord(stroke: &Keystroke, shift_down: bool) -> Result<String, String> {
    let mut m = stroke.modifiers;
    let mut key = stroke.key.clone();
    // GPUI Windows folds Shift+digit to the shifted character and clears
    // modifiers.shift. Reverse that layout mapping, not a US-only symbol table.
    if let Ok(ch) = key.parse::<char>() && !ch.is_ascii_alphanumeric() && ch.len_utf16() == 1 {
        let vk = unsafe { VkKeyScanW(ch as u16) };
        if vk != -1 && let Some(symbol) = Hotkey::recorded_symbol(vk as u8 as u16) {
            key = symbol;
            m.shift |= shift_down && vk & 0x100 != 0;
        }
    }
    if m.function {
        return Err("系统未提供 Fn 的独立按键，请使用其他组合。".into());
    }
    let mut value = String::new();
    for (pressed, prefix) in [(m.control,"Ctrl+"), (m.alt,"Alt+"), (m.shift,"Shift+"), (m.platform,"Win+")] {
        if pressed { value.push_str(prefix); }
    }
    value.push_str(&key);
    Hotkey::normalize(&value)
}

impl Settings {
    fn active_recorder(&self, win: &Window) -> Option<Shortcut> {
        self.recording.map(|r|r.target).filter(|&target| self.page == Page::Hotkey && win.is_window_active()
            && self.record_focus[target as usize].is_focused(win))
    }

    fn accept_chord(&mut self, target: Shortcut, value: Result<String, String>, win: &mut Window,
        cx: &mut Context<Launcher>) -> Result<(), String> {
        self.recording = None;
        // Do not let the corresponding Enter/Space key-up re-click the button.
        self.focus.focus(win);
        let value = value?;
        let other = match target { Shortcut::Panel => &self.capture_hotkey, Shortcut::Capture => &self.hotkey };
        if Hotkey::normalize(other.read(cx).value().trim()).ok().as_ref() == Some(&value) {
            return Err(format!("截图和面板不能共用 {value}，请重新录制。"));
        }
        target.input(self).update(cx, |input, cx| input.set_value(value, win, cx));
        Ok(())
    }
}

impl Launcher {
    /// Isolated GPUI smoke: no synthetic OS input, registration or preference write.
    pub(crate) fn smoke_shortcut_draft(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        assert!(self.smoke && self.hotkey.is_none());
        let before = self.prefs.clone();
        let s = self.settings.as_mut().unwrap();
        s.select_page(Page::Hotkey);
        s.hotkey.update(cx, |input, cx| input.set_value("alt+control+f10", win, cx));
        s.capture_hotkey.update(cx, |input, cx| input.set_value("Ctrl+Alt+F10", win, cx));
        self.save_settings_draft(win, cx);
        assert!(!self.saving && self.message.contains("不能共用"));
        let s = self.settings.as_mut().unwrap();
        s.recording = Some(Recording::new(Shortcut::Capture));
        let key = Keystroke { key: "f9".into(), modifiers: Modifiers { control: true, shift: true,
            ..Default::default() }, ..Default::default() };
        s.accept_chord(Shortcut::Capture, chord(&key, true), win, cx).unwrap();
        assert!(s.recording.is_none());
        let mut draft = s.values(cx);
        draft.validate().unwrap();
        assert_eq!(draft.capture_binding(), Some("Ctrl+Shift+F9"));
        assert_eq!(draft.hotkey, "Ctrl+Alt+F10");
        s.recording = Some(Recording::new(Shortcut::Capture));
        assert!(s.accept_chord(Shortcut::Capture, Ok(draft.hotkey), win, cx).is_err());
        assert!(s.recording.is_none());
        s.recording = Some(Recording::new(Shortcut::Capture));
        assert!(self.stop_recording(None, cx));
        let s = self.settings.as_mut().unwrap();
        s.recording = Some(Recording::new(Shortcut::Panel));
        s.select_page(Page::General);
        assert!(s.recording.is_none());
        assert_eq!(s.values(cx).capture_hotkey, "Ctrl+Shift+F9");
        s.capture_hotkey.update(cx,|input,cx|input.set_value("",win,cx));
        assert!(s.values(cx).capture_binding().is_none());
        self.reset_settings_draft(win, cx);
        let reset = self.settings.as_ref().unwrap().values(cx);
        assert!(!reset.capture_key && reset.capture_hotkey == "Ctrl+Alt+S");
        assert_eq!(self.prefs, before);
        eprintln!("shortcut draft smoke ok: conflict, record, disable, switch, reset");
    }

    pub(super) fn stop_recording(&mut self, target: Option<Shortcut>, cx: &mut Context<Self>) -> bool {
        let Some(s) = &mut self.settings else { return false; };
        if s.recording.is_none() || (target.is_some() && s.recording.map(|r|r.target) != target) { return false; }
        s.recording = None;
        cx.notify();
        true
    }

    pub(super) fn record_modifier(&mut self,event:&ModifiersChangedEvent,win:&mut Window,cx:&mut Context<Self>) {
        let Some(s) = &mut self.settings else { return; };
        let Some(target) = s.active_recorder(win) else { return; };
        if let Some(key) = s.recording.as_mut().and_then(|r|r.update(event.modifiers,Instant::now())) {
            self.message = s.accept_chord(target,Ok(key),win,cx).err().unwrap_or_default();
            cx.notify();
        }
    }

    pub(super) fn record_key_down(&mut self, event: &KeyDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        let Some(s) = &mut self.settings else { return; };
        let Some(target) = s.active_recorder(win) else { return; };
        cx.stop_propagation();
        win.prevent_default();
        if event.is_held { return; }
        if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
            self.stop_recording(None, cx);
            return;
        }
        let value = chord(&event.keystroke, win.modifiers().shift);
        self.message = s.accept_chord(target, value, win, cx).err().unwrap_or_default();
        cx.notify();
    }

    // Windows routes an already-owned combination to WM_HOTKEY rather than
    // the focused button. Only reuse our own chord while that button is active.
    pub(crate) fn record_registered_shortcut(&mut self, capture: bool, win: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(s) = &mut self.settings else { return false; };
        let Some(target) = s.active_recorder(win) else { return false; };
        let key = if capture { &self.prefs.capture_hotkey } else { &self.prefs.hotkey };
        self.message = s.accept_chord(target, Ok(key.clone()), win, cx).err().unwrap_or_default();
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Keystroke, Modifiers, chord, Recording, Shortcut, Instant};

    #[test]
    fn local_recording_requires_two_clean_modifier_releases() {
        let mut state = Recording::new(Shortcut::Capture);
        let time = Instant::now();
        let mut feed = |ms,shift,control| state.update(Modifiers { shift,control,..Default::default() },
            time + std::time::Duration::from_millis(ms));
        assert_eq!(feed(0,true,false),None);
        assert_eq!(feed(20,true,true),None);
        assert_eq!(feed(40,false,false),None);
        assert_eq!(feed(100,true,false),None);
        assert_eq!(feed(120,false,false),None);
        assert_eq!(feed(210,true,false),None);
        assert_eq!(feed(230,false,false).as_deref(),Some("Shift,Shift"));
    }

    #[test]
    fn gpui_chords_use_logical_key_not_typed_text() {
        let mut stroke = Keystroke { modifiers: Modifiers { control: true, alt: true, ..Default::default() },
            key: "s".into(), key_char: Some("ß".into()) };
        assert_eq!(chord(&stroke, false).unwrap(), "Ctrl+Alt+S");
        stroke.modifiers = Modifiers { shift: true, platform: true, ..Default::default() };
        for (key, expected) in [("space", "Shift+Win+Space"), ("f24", "Shift+Win+F24")] {
            stroke.key = key.into();
            assert_eq!(chord(&stroke, true).unwrap(), expected);
        }
        stroke.key = "enter".into();
        assert_eq!(chord(&stroke, true).unwrap(),"Shift+Win+Enter");
        stroke.key = "s".into();
        stroke.modifiers = Modifiers::default();
        assert!(chord(&stroke, false).is_err());
    }
}
