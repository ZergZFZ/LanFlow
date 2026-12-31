use flickd_preview::{platform::Hotkey, store::Store};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub(crate) const DEFAULT_CAPTURE_HOTKEY: &str = "Ctrl+Alt+S";

// Login is deliberately not a preference: a copied file must never enable it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Prefs {
    pub dark: bool,
    pub glass: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub blur: bool,
    pub motion: bool,
    pub follow_cursor: bool,
    #[serde(skip_serializing_if = "is_enabled")]
    pub hover_groups: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub capture_key: bool,
    #[serde(skip_serializing_if = "is_default_capture")]
    pub capture_hotkey: String,
    pub hide_outside: bool,
    pub close_to_tray: bool,
    pub hotkey: String,
    pub density: u8,
    pub icon_size: u8,
    pub labels: bool,
    pub accent: u8,
    pub opacity: u8,
}

fn is_enabled(flag: &bool) -> bool { *flag }
fn is_default_capture(key: &str) -> bool { key == DEFAULT_CAPTURE_HOTKEY }

impl Default for Prefs {
    fn default() -> Self {
        Self {
            dark: true, glass: true, blur: false, motion: true, follow_cursor: true,
            hover_groups: true, capture_key: false, capture_hotkey: DEFAULT_CAPTURE_HOTKEY.into(),
            hide_outside: true, close_to_tray: true, hotkey: "Ctrl+Alt+F10".into(),
            density: 1, icon_size: 46, labels: true, accent: 0, opacity: 72,
        }
    }
}

impl Prefs {
    pub(crate) fn capture_binding(&self) -> Option<&str> {
        self.capture_key.then_some(self.capture_hotkey.as_str())
    }

    // Only the active binding appears in the editor. An empty field turns it
    // off without discarding a legacy user's last saved screenshot shortcut.
    pub(crate) fn set_capture_input(&mut self, value: &str) {
        let value = value.trim();
        self.capture_key = !value.is_empty();
        if self.capture_key {
            self.capture_hotkey = value.to_owned();
        }
    }

    pub fn validate(&mut self) -> Result<(), String> {
        if self.density > 2 || self.accent > 3 || !(32..=64).contains(&self.icon_size)
            || !(35..=95).contains(&self.opacity) {
            return Err("外观或布局值超出范围".into());
        }
        let panel = if self.hotkey.trim().is_empty() { String::new() }
            else { Hotkey::normalize(self.hotkey.trim()).map_err(|e| format!("面板快捷键：{e}"))? };
        let capture = Hotkey::normalize(self.capture_hotkey.trim()).map_err(|e| format!("截图快捷键：{e}"))?;
        if self.capture_key && panel == capture {
            return Err(format!("截图和面板不能共用 {capture}，请更换其中一个快捷键。"));
        }
        self.hotkey = panel;
        self.capture_hotkey = capture;
        Ok(())
    }

    pub fn load(root: PathBuf) -> Result<(Store, Self), String> {
        Self::decode(Store::preferences_in(root)?)
    }

    pub fn open() -> Result<(Store, Self), String> {
        Self::decode(Store::open_preferences()?)
    }

    fn decode((store, bytes): (Store, Option<Vec<u8>>)) -> Result<(Store, Self), String> {
        let mut value: Self = match bytes {
            None => Self::default(),
            Some(bytes) => serde_json::from_slice(&bytes).map_err(|e| e.to_string())?,
        };
        value.validate()?;
        Ok((store, value))
    }

    pub fn save(&self, store: &mut Store) -> Result<(), String> {
        store.save(&serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn legacy_capture_toggle_loads_default_and_disabled_custom_chord_round_trips() {
        for (json, enabled) in [("{}", false), (r#"{"capture_key":true}"#, true)] {
            let mut prefs: Prefs = serde_json::from_str(json).unwrap();
            prefs.validate().unwrap();
            assert_eq!(prefs.capture_key, enabled);
            assert_eq!(prefs.capture_hotkey, "Ctrl+Alt+S");
        }
        let mut prefs = Prefs { hotkey: "Shift,Shift".into(), capture_hotkey: " shift + control + f9 ".into(),
            ..Prefs::default() };
        prefs.validate().unwrap();
        let mut restored: Prefs = serde_json::from_slice(&serde_json::to_vec(&prefs).unwrap()).unwrap();
        assert_eq!(restored.hotkey, "Shift,Shift");
        assert_eq!(restored.capture_binding(), None);
        restored.capture_key = true;
        assert_eq!(restored.capture_binding(), Some("Ctrl+Shift+F9"));
    }

    #[test]
    fn screenshot_input_enables_on_edit_and_preserves_last_binding_on_clear() {
        let mut prefs = Prefs::default();
        for (value, expected) in [(" Ctrl，Ctrl ", "Ctrl,Ctrl"), ("F24", "F24"), ("PrtSc", "PrintScreen")] {
            prefs.set_capture_input(value);
            prefs.validate().unwrap();
            assert_eq!(prefs.capture_binding(), Some(expected));
            prefs.set_capture_input("  ");
            prefs.validate().unwrap();
            assert_eq!(prefs.capture_binding(), None);
            assert_eq!(prefs.capture_hotkey, expected);
        }
        prefs.hotkey = "control,ctrl".into();
        prefs.set_capture_input("Ctrl，Ctrl");
        assert!(prefs.validate().unwrap_err().contains("不能共用"));
    }

    #[test]
    fn screenshot_requires_a_valid_key_and_conflicts_only_while_enabled() {
        let mut prefs = Prefs { hotkey: "alt + control + s".into(), ..Prefs::default() };
        prefs.validate().unwrap(); // Legacy panel-only configuration must still load.
        prefs.capture_key = true;
        prefs.capture_hotkey = " alt + CTRL + S ".into();
        let original = prefs.clone();
        assert!(prefs.validate().unwrap_err().contains("Ctrl+Alt+S"));
        assert_eq!(prefs, original);
        prefs.hotkey.clear();
        prefs.validate().unwrap();
        for invalid in ["", "s", "Ctrl+", "Ctrl+Ctrl+A", "Shift,Alt", "Win，Win", "Alt+F25"] {
            prefs.capture_hotkey = invalid.into();
            assert!(prefs.validate().unwrap_err().contains("截图"), "{invalid}");
        }
    }

    #[test]
    fn alpha_glass_setting_defaults_to_clear_and_keeps_the_saved_tint() {
        let mut p: Prefs = serde_json::from_str(r#"{"glass":true,"opacity":60,"hotkey":"Shift,Shift"}"#).unwrap();
        p.validate().unwrap();
        assert!(p.glass && !p.blur && p.opacity == 60);
        assert!(!serde_json::to_string(&p).unwrap().contains("blur"));
        p.blur = true;
        p.opacity = 35;
        p.validate().unwrap();
        assert_eq!(p,serde_json::from_slice(&serde_json::to_vec(&p).unwrap()).unwrap());
    }

    #[test]
    fn prefs_round_trip_and_conflict_are_independent_of_the_workspace() {
        let t = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let root = t.path().join("rust");
        let (mut store, mut value) = Prefs::load(root.clone()).unwrap();
        let (mut second, _) = Prefs::load(root.clone()).unwrap();
        assert!(!root.exists());
        value.hotkey = "Shift,Shift".into();
        value.accent = 3;
        value.validate().unwrap();
        value.save(&mut store).unwrap();
        assert!(!root.join("workspace.json").exists());
        assert!(Prefs::default().save(&mut second).is_err());
        assert_eq!(Prefs::load(root.clone()).unwrap().1, value);
        let path = root.join("preferences.json");
        for invalid in ["{", r#"{"startup":true}"#, r#"{"density":3}"#, r#"{"hotkey":"A"}"#] {
            fs::write(&path, invalid).unwrap();
            assert!(Prefs::load(root.clone()).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
    }
}
