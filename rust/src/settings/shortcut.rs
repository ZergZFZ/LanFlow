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

// Validate the two visible inputs, not a disabled capture binding retained in
// preferences. Use the registration parser for aliases, modifier order and IME input.
fn shortcut_errors(panel: &str, capture: &str) -> [Option<String>; 2] {
    let [panel, capture] = [panel, capture].map(|raw| {
        let value = raw.trim();
        (!value.is_empty()).then(|| Hotkey::normalize(value)).transpose()
    });
    if let (Ok(Some(a)), Ok(Some(b))) = (&panel, &capture) && a == b {
        return [Some("与「截图」快捷键冲突，请更换或清空其中一项。".into()),
                Some("与「呼出」快捷键冲突，请更换或清空其中一项。".into())];
    }
    [panel.err(), capture.err()]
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
    pub(super) fn shortcut_errors(&self, cx: &App) -> [Option<String>; 2] {
        let mut errors = shortcut_errors(&self.hotkey.read(cx).value(), &self.capture_hotkey.read(cx).value());
        if let Some((target, reason)) = &self.record_error {
            errors[*target as usize] = Some(reason.clone());
        }
        errors
    }

    fn active_recorder(&self, win: &Window) -> Option<Shortcut> {
        self.recording.map(|r|r.target).filter(|&target| self.page == Page::Hotkey && win.is_window_active()
            && self.record_focus[target as usize].is_focused(win))
    }

    fn accept_chord(&mut self, target: Shortcut, value: Result<String, String>, win: &mut Window,
        cx: &mut Context<Launcher>) -> Result<(), String> {
        self.recording = None;
        // Do not let the corresponding Enter/Space key-up re-click the button.
        self.focus.focus(win);
        let other = match target { Shortcut::Panel => &self.capture_hotkey, Shortcut::Capture => &self.hotkey };
        let value = value.and_then(|key| {
            if Hotkey::normalize(other.read(cx).value().trim()).ok().as_ref() == Some(&key) {
                return Err(format!("截图和呼出不能共用 {key}，请重新录入。"));
            }
            Ok(key)
        });
        // A rejected recording must not replace the user's last good input.
        self.record_error = value.as_ref().err().map(|e| (target, e.clone()));
        let value = value?;
        target.input(self).update(cx, |input, cx| input.set_value(value, win, cx));
        Ok(())
    }
}

impl Launcher {
    /// Isolated GPUI smoke: no synthetic OS input, registration or preference write.
    pub(crate) fn smoke_shortcut_draft(&mut self, win: &mut Window, cx: &mut Context<Self>) {
        assert!(self.smoke && self.hotkey.is_none() && self.can_configure() && !self.saving && !self.capture_busy);
        let before = self.prefs.clone();
        let startup_before = self.startup;
        let s = self.settings.as_mut().unwrap();
        assert_eq!(s.values(cx), before);
        assert_eq!(s.startup, startup_before);
        s.startup = !startup_before; // Simulate an unsaved change, not a system startup change.
        s.select_page(Page::Hotkey, win);
        s.hotkey.update(cx, |input, cx| input.set_value("alt+control+f10", win, cx));
        s.capture_hotkey.update(cx, |input, cx| input.set_value("Ctrl+Alt+F10", win, cx));
        self.save_settings_draft(win, cx);
        assert!(!self.saving);
        assert_eq!(self.prefs, before);
        assert_eq!(self.startup, startup_before);
        let s = self.settings.as_mut().unwrap();
        assert_ne!(s.startup, startup_before, "rejected save must keep the draft");
        assert!(s.shortcut_errors(cx).iter().all(Option::is_some));
        s.recording = Some(Recording::new(Shortcut::Capture));
        let key = Keystroke { key: "f9".into(), modifiers: Modifiers { control: true, shift: true,
            ..Default::default() }, ..Default::default() };
        s.accept_chord(Shortcut::Capture, chord(&key, true), win, cx).unwrap();
        assert!(s.recording.is_none());
        assert_eq!(s.shortcut_errors(cx), [None, None]);
        let mut draft = s.values(cx);
        draft.validate().unwrap();
        assert_eq!(draft.capture_binding(), Some("Ctrl+Shift+F9"));
        assert_eq!(draft.hotkey, "Ctrl+Alt+F10");
        s.recording = Some(Recording::new(Shortcut::Capture));
        assert!(s.accept_chord(Shortcut::Capture, Ok(draft.hotkey), win, cx).is_err());
        assert!(s.recording.is_none());
        assert!(s.shortcut_errors(cx)[1].is_some());
        s.record_error = None;
        assert_eq!(s.shortcut_errors(cx), [None, None]);
        s.recording = Some(Recording::new(Shortcut::Capture));
        assert!(self.stop_recording(None, cx));
        let s = self.settings.as_mut().unwrap();
        s.recording = Some(Recording::new(Shortcut::Panel));
        s.select_page(Page::General, win);
        assert!(s.recording.is_none());
        assert_eq!(s.values(cx).capture_hotkey, "Ctrl+Shift+F9");
        s.capture_hotkey.update(cx, |input, cx| input.set_value("", win, cx));
        let mut capture_cleared = s.values(cx);
        capture_cleared.validate().unwrap();
        assert_eq!(capture_cleared.capture_binding(), None);
        assert_eq!(capture_cleared.hotkey, "Ctrl+Alt+F10");
        s.hotkey.update(cx, |input, cx| input.set_value("", win, cx));
        let mut cleared = s.values(cx);
        cleared.validate().unwrap();
        assert!(cleared.hotkey.is_empty() && cleared.capture_binding().is_none());
        assert_eq!(s.shortcut_errors(cx), [None, None]);

        s.smoke_solid_preview(false);
        s.opacity.update(cx, |slider, cx| slider.set_value(60., win, cx));
        assert!(!s.values(cx).glass && s.preview_opacity(cx) == 60);
        // Exercise the same entry points as the settings controls, without
        // starting a screenshot, saving documents or registering global keys.
        for (saving, capture_busy) in [(true, false), (false, true)] {
            let s = self.settings.as_mut().unwrap();
            s.select_page(Page::Hotkey, win);
            s.recording = Some(Recording::new(Shortcut::Capture));
            let value = s.values(cx);
            self.saving = saving;
            self.capture_busy = capture_busy;
            self.select_settings_page(Page::Layout, win, cx);
            self.reset_settings_draft(win, cx);
            self.save_settings_draft(win, cx);
            assert!(!self.record_registered_shortcut(false, win, cx));
            let s = self.settings.as_ref().unwrap();
            assert!(s.page == Page::Hotkey && s.recording.is_some());
            assert_eq!(s.values(cx), value);
            assert_eq!((self.saving, self.capture_busy), (saving, capture_busy));
        }
        self.saving = false;
        self.capture_busy = false;
        self.settings.as_mut().unwrap().select_page(Page::General, win);
        eprintln!("settings busy smoke ok: save/capture block navigation, reset, save and shortcut recording");
        assert_eq!(self.prefs, before);
        assert_eq!(self.startup, startup_before);
        self.reset_settings_draft(win, cx);
        let s = self.settings.as_ref().unwrap();
        let mut reset = s.values(cx);
        reset.validate().unwrap();
        assert_eq!(reset.hotkey, "Shift,Shift");
        assert_eq!(reset.capture_binding(), Some("Alt,Alt"));
        assert!(reset.dark && reset.glass && !reset.blur);
        assert_eq!((reset.accent, reset.opacity, s.preview_opacity(cx)), (0, 85, 85));
        assert_eq!(s.preview_palette().accent, Palette::new(true).accent);
        assert_eq!(s.shortcut_errors(cx), [None, None]);
        assert_eq!(s.startup, startup_before);
        assert_eq!(self.prefs, before);
        assert_eq!(self.startup, startup_before);
        assert!(!self.saving);
        eprintln!("shortcut draft smoke ok: conflict, record, clear, switch, reset to Shift/Alt and dark blue 85% transparent; live settings unchanged");
    }

    pub(super) fn stop_recording(&mut self, target: Option<Shortcut>, cx: &mut Context<Self>) -> bool {
        let Some(s) = &mut self.settings else { return false; };
        if s.recording.is_none() || (target.is_some() && s.recording.map(|r|r.target) != target) { return false; }
        s.recording = None;
        cx.notify();
        true
    }

    pub(super) fn record_modifier(&mut self,event:&ModifiersChangedEvent,win:&mut Window,cx:&mut Context<Self>) {
        if self.settings_busy() { return; }
        let Some(s) = &mut self.settings else { return; };
        let Some(target) = s.active_recorder(win) else { return; };
        if let Some(key) = s.recording.as_mut().and_then(|r|r.update(event.modifiers,Instant::now())) {
            let _ = s.accept_chord(target,Ok(key),win,cx);
            cx.notify();
        }
    }

    pub(super) fn record_key_down(&mut self, event: &KeyDownEvent, win: &mut Window, cx: &mut Context<Self>) {
        if self.settings_busy() { return; }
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
        let _ = s.accept_chord(target, value, win, cx);
        cx.notify();
    }

    // Windows routes an already-owned combination to WM_HOTKEY rather than
    // the focused button. Only reuse our own chord while that button is active.
    pub(crate) fn record_registered_shortcut(&mut self, capture: bool, win: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.settings_busy() { return false; }
        let Some(s) = &mut self.settings else { return false; };
        let Some(target) = s.active_recorder(win) else { return false; };
        let key = if capture { &self.prefs.capture_hotkey } else { &self.prefs.hotkey };
        let _ = s.accept_chord(target, Ok(key.clone()), win, cx);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Keystroke, Modifiers, chord, Recording, Shortcut, Instant, shortcut_errors};

    #[test]
    fn conflict_check_matches_registration_and_supports_disabling_either_action() {
        for (a,b) in [("Alt+Control+F10", "Ctrl+Alt+f10"), ("Control，Ctrl", "ctrl,ctrl"),
                      ("Alt，ALT", "alt,alt"), ("Shift,Shift", "shift，SHIFT"),
                      (" PrtSc ", "PrintScreen"), ("Ctrl+,", "Ctrl+Comma")] {
            assert!(shortcut_errors(a,b).iter().all(Option::is_some));
            assert_eq!(shortcut_errors(a," "), [None,None]);
            assert_eq!(shortcut_errors("",b), [None,None]);
        }
        assert_eq!(shortcut_errors("", ""), [None,None]);
        assert_eq!(shortcut_errors("Shift,Shift", "Alt,Alt"), [None,None]);
        assert_eq!(shortcut_errors("Ctrl+Alt+S", "Ctrl+Alt+F10"), [None,None]);
        assert_eq!(shortcut_errors("Q", "F9").map(|e| e.is_some()), [true,false]);
        assert_eq!(shortcut_errors("F9", "Ctrl+").map(|e| e.is_some()), [false,true]);
    }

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
    fn screenshot_default_records_two_alt_taps_without_system_input() {
        let mut state = Recording::new(Shortcut::Capture);
        let time = Instant::now();
        let mut feed = |ms, alt| state.update(Modifiers { alt, ..Default::default() },
            time + std::time::Duration::from_millis(ms));
        assert_eq!(feed(0, true), None);
        assert_eq!(feed(50, false), None);
        assert_eq!(feed(130, true), None);
        assert_eq!(feed(180, false).as_deref(), Some("Alt,Alt"));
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
