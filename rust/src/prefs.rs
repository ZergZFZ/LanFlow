use flickd_preview::{platform::Hotkey, store::Store};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const DEFAULT_PANEL_HOTKEY: &str = "Shift,Shift";
pub(crate) const DEFAULT_CAPTURE_HOTKEY: &str = "Alt,Alt";
const LEGACY_CAPTURE_HOTKEY: &str = "Ctrl+Alt+S";
pub(crate) const SIDEBAR_WIDTH_MIN: u16 = 80;
pub(crate) const SIDEBAR_WIDTH_MAX: u16 = 240;
pub(crate) const SIDEBAR_WIDTH_DEFAULT: u16 = 182;
const R5_SIDEBAR_WIDTH_MAX: u16 = 280;

// Login is deliberately not a preference: a copied file must never enable it.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(default = "Prefs::legacy_defaults", deny_unknown_fields)]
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
    #[serde(skip_serializing_if = "is_legacy_capture")]
    pub capture_hotkey: String,
    pub hide_outside: bool,
    pub close_to_tray: bool,
    pub hotkey: String,
    pub density: u8,
    pub icon_size: u8,
    #[serde(skip_serializing_if = "is_default_sidebar_width")]
    pub sidebar_width: u16,
    pub labels: bool,
    pub accent: u8,
    pub opacity: u8,
}

fn is_enabled(flag: &bool) -> bool { *flag }
fn is_legacy_capture(key: &str) -> bool { key == LEGACY_CAPTURE_HOTKEY }
fn is_default_sidebar_width(width: &u16) -> bool { *width == SIDEBAR_WIDTH_DEFAULT }

impl Default for Prefs {
    fn default() -> Self {
        Self::defaults(DEFAULT_PANEL_HOTKEY, true, DEFAULT_CAPTURE_HOTKEY, 85)
    }
}

impl Prefs {
    // Missing keys in existing JSON retain their historical meaning. In
    // particular, the old writer omitted false capture_key and Ctrl+Alt+S.
    fn legacy_defaults() -> Self {
        Self::defaults("Ctrl+Alt+F10", false, LEGACY_CAPTURE_HOTKEY, 72)
    }

    fn defaults(hotkey: &str, capture_key: bool, capture_hotkey: &str, opacity: u8) -> Self {
        Self {
            dark: true, glass: true, blur: false, motion: true, follow_cursor: true,
            hover_groups: true, capture_key, capture_hotkey: capture_hotkey.into(),
            hide_outside: true, close_to_tray: true, hotkey: hotkey.into(),
            density: 1, icon_size: 46, sidebar_width: SIDEBAR_WIDTH_DEFAULT, labels: true, accent: 0, opacity,
        }
    }

    /// An unreadable profile is not a first run. Do not register either shortcut.
    pub(crate) fn recovery_defaults() -> Self {
        Self { hotkey: String::new(), ..Self::legacy_defaults() }
    }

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
            || !(35..=95).contains(&self.opacity)
            || !(SIDEBAR_WIDTH_MIN..=SIDEBAR_WIDTH_MAX).contains(&self.sidebar_width) {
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
        Self::decode(Store::preferences_in(root)?).map(|(store, prefs, _)| (store, prefs))
    }

    /// The third value is true only when neither a profile nor a seed supplied bytes.
    pub fn open() -> Result<(Store, Self, bool), String> {
        Self::decode(Store::open_preferences()?)
    }

    fn decode((store, bytes): (Store, Option<Vec<u8>>)) -> Result<(Store, Self, bool), String> {
        let is_new = bytes.is_none();
        let mut value: Self = match bytes {
            None => Self::default(),
            Some(bytes) => {
                // A derived struct deserializer can also accept positional arrays;
                // the on-disk preference format only supports a JSON object.
                if bytes.iter().copied().find(|b| !b.is_ascii_whitespace()) != Some(b'{') {
                    return Err("偏好文件必须是 JSON 对象".into());
                }
                serde_json::from_slice(&bytes).map_err(|e| e.to_string())?
            }
        };
        // Only stored values that were valid in R5 are migrated, in memory.
        // Fresh drafts still use the strict range in validate().
        if value.sidebar_width > SIDEBAR_WIDTH_MAX && value.sidebar_width <= R5_SIDEBAR_WIDTH_MAX {
            value.sidebar_width = SIDEBAR_WIDTH_MAX;
        }
        value.validate()?;
        Ok((store, value, is_new))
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
    fn fresh_defaults_are_clear_blue_and_serialize_both_double_taps() {
        let prefs = Prefs::default();
        assert!(prefs.dark && prefs.glass && !prefs.blur);
        assert_eq!((prefs.accent, prefs.opacity), (0, 85));
        assert_eq!(prefs.hotkey, "Shift,Shift");
        assert_eq!(prefs.capture_binding(), Some("Alt,Alt"));
        let json = serde_json::to_value(&prefs).unwrap();
        assert_eq!(json["capture_key"], true);
        assert_eq!(json["capture_hotkey"], "Alt,Alt");
        assert_eq!(json["hotkey"], "Shift,Shift");
        assert_eq!(json["opacity"], 85);
        assert_eq!(serde_json::from_value::<Prefs>(json).unwrap(), prefs);

        let mut canonical = Prefs { hotkey: " shift，SHIFT ".into(),
            capture_hotkey: " alt, ALT ".into(), ..prefs.clone() };
        canonical.validate().unwrap();
        assert_eq!(canonical, prefs);
        canonical.set_capture_input(" shift,SHIFT ");
        assert!(canonical.validate().unwrap_err().contains("Shift,Shift"));
    }

    #[test]
    fn legacy_capture_toggle_loads_default_and_disabled_custom_chord_round_trips() {
        for (json, enabled) in [("{}", false), (r#"{"capture_key":true}"#, true),
            (r#"{"capture_key":false,"capture_hotkey":"Ctrl+Alt+S","opacity":72}"#, false)] {
            let mut prefs: Prefs = serde_json::from_str(json).unwrap();
            prefs.validate().unwrap();
            assert_eq!(prefs.capture_binding(), enabled.then_some("Ctrl+Alt+S"));
            assert_eq!(prefs.capture_hotkey, "Ctrl+Alt+S");
            assert_eq!(prefs.hotkey, "Ctrl+Alt+F10");
            assert_eq!(prefs.opacity, 72);
            let serialized = serde_json::to_value(&prefs).unwrap();
            assert_eq!(serialized.get("capture_key").and_then(serde_json::Value::as_bool), enabled.then_some(true));
            assert!(serialized.get("capture_hotkey").is_none());
            assert_eq!(serde_json::from_value::<Prefs>(serialized).unwrap(), prefs);
        }
        let mut prefs: Prefs = serde_json::from_str(
            r#"{"hotkey":"Shift,Shift","capture_hotkey":" shift + control + f9 "}"#,
        ).unwrap();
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
        let mut prefs: Prefs = serde_json::from_str(r#"{"hotkey":"alt + control + s"}"#).unwrap();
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
    fn sidebar_width_defaults_for_old_preferences_and_validates_bounds() {
        let mut old: Prefs = serde_json::from_str(r#"{"density":2,"icon_size":64,"labels":false}"#).unwrap();
        old.validate().unwrap();
        assert_eq!(old.sidebar_width, 182);
        assert_eq!((old.density, old.icon_size, old.labels), (2, 64, false));
        assert!(serde_json::to_value(&old).unwrap().get("sidebar_width").is_none());
        for (width, valid) in [(79, false), (80, true), (240, true), (241, false), (280, false), (281, false)] {
            let mut prefs = Prefs { sidebar_width: width, ..old.clone() };
            assert_eq!(prefs.validate().is_ok(), valid, "width={width}");
        }
    }

    #[test]
    fn loading_r5_sidebar_width_migrates_only_the_width_without_rewriting_preferences() {
        let t = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let root = t.path().join("rust");
        let (mut store, _) = Prefs::load(root.clone()).unwrap();
        assert!(!root.exists());
        let expected = Prefs {
            sidebar_width: 240, hotkey: "Shift,Shift".into(), capture_key: true,
            capture_hotkey: "Ctrl+Shift+F9".into(), density: 2, opacity: 67, labels: false,
            ..Prefs::default()
        };
        let path = root.join("preferences.json");
        for (saved_width, read_width) in [(80, 80), (240, 240), (241, 240), (256, 240), (280, 240)] {
            let old = Prefs { sidebar_width: saved_width, ..expected.clone() };
            let old = serde_json::to_vec_pretty(&old).unwrap();
            store.save(&old).unwrap();
            assert_eq!(Prefs::load(root.clone()).unwrap().1, Prefs { sidebar_width: read_width, ..expected.clone() });
            assert_eq!(fs::read(&path).unwrap(), old);
        }
        for bad in [r#"{"sidebar_width":79}"#, r#"{"sidebar_width":281}"#,
            r#"{"sidebar_width":-1}"#, r#"{"sidebar_width":240.5}"#,
            r#"{"sidebar_width":280,"hotkey":"A"}"#,
            r#"{"sidebar_width":280,"capture_key":true,"hotkey":"Ctrl+Alt+S"}"#] {
            store.save(bad.as_bytes()).unwrap();
            assert!(Prefs::load(root.clone()).is_err(), "{bad}");
            assert_eq!(fs::read_to_string(&path).unwrap(), bad);
        }
    }

    #[test]
    fn first_open_detects_absence_not_legacy_seed_and_leaves_disk_untouched() {
        let t = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let root = t.path().join("rust");
        let (mut store, fresh, is_new) = Prefs::decode(Store::preferences_in(root.clone()).unwrap()).unwrap();
        assert!(is_new);
        assert_eq!(fresh, Prefs::default());
        assert_eq!(Prefs::load(root.clone()).unwrap().1, fresh);
        // Simulate the profile layer supplying bytes from the legacy location.
        let (seed_target, _) = Store::preferences_in(root.clone()).unwrap();
        let (_, seed, is_new) = Prefs::decode((seed_target, Some(b"{}".to_vec()))).unwrap();
        assert!(!is_new);
        assert_eq!(seed, Prefs::legacy_defaults());
        let (seed_target, _) = Store::preferences_in(root.clone()).unwrap();
        assert!(Prefs::decode((seed_target, Some(Vec::new()))).is_err());
        assert!(!root.exists());

        let path = root.join("preferences.json");
        for bytes in [b"{}".as_slice(), br#"{"capture_key":true}"#] {
            store.save(bytes).unwrap();
            let (_, legacy, is_new) = Prefs::decode(Store::preferences_in(root.clone()).unwrap()).unwrap();
            assert!(!is_new);
            assert_eq!(legacy.opacity, 72);
            assert_eq!(legacy.hotkey, "Ctrl+Alt+F10");
            assert_eq!(legacy.capture_hotkey, "Ctrl+Alt+S");
            assert_eq!(legacy.capture_key, bytes != b"{}");
            assert_eq!(fs::read(&path).unwrap(), bytes);
        }

        fresh.save(&mut store).unwrap();
        let (_, reopened, is_new) = Prefs::decode(Store::preferences_in(root.clone()).unwrap()).unwrap();
        assert!(!is_new);
        assert_eq!(reopened, fresh);
    }

    #[test]
    fn cleared_shortcuts_keep_the_last_capture_key_after_reopen() {
        let t = tempfile::tempdir_in(std::env::current_exe().unwrap().parent().unwrap()).unwrap();
        let root = t.path().join("rust");
        let (mut store, mut prefs) = Prefs::load(root.clone()).unwrap();
        prefs.hotkey.clear();
        for (input, expected) in [("Alt,Alt", "Alt,Alt"), ("control+shift+f9", "Ctrl+Shift+F9"),
            ("Ctrl+Alt+S", "Ctrl+Alt+S")] {
            prefs.set_capture_input(input);
            prefs.validate().unwrap();
            prefs.set_capture_input(" ");
            prefs.save(&mut store).unwrap();
            let (_, reopened) = Prefs::load(root.clone()).unwrap();
            assert!(reopened.hotkey.is_empty());
            assert_eq!(reopened.capture_binding(), None);
            assert_eq!(reopened.capture_hotkey, expected);
        }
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
        value.sidebar_width = 240;
        value.validate().unwrap();
        value.save(&mut store).unwrap();
        assert!(!root.join("workspace.json").exists());
        assert!(Prefs::default().save(&mut second).is_err());
        assert_eq!(Prefs::load(root.clone()).unwrap().1, value);
        let path = root.join("preferences.json");
        for invalid in ["", "{", "null", "[]", r#"{"startup":true}"#, r#"{"density":3}"#, r#"{"hotkey":"A"}"#] {
            fs::write(&path, invalid).unwrap();
            assert!(Prefs::load(root.clone()).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), invalid);
        }
        let mut recovery = Prefs::recovery_defaults();
        recovery.validate().unwrap();
        assert_eq!(recovery.opacity, 72);
        assert!(recovery.hotkey.is_empty());
        assert_eq!(recovery.capture_binding(), None);
    }
}
