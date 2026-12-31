use flickd_preview::{platform::Hotkey, store::Store};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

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

impl Default for Prefs {
    fn default() -> Self {
        Self {
            dark: true, glass: true, blur: false, motion: true, follow_cursor: true,
            hover_groups: true, capture_key: false,
            hide_outside: true, close_to_tray: true, hotkey: "Ctrl+Alt+F10".into(),
            density: 1, icon_size: 46, labels: true, accent: 0, opacity: 72,
        }
    }
}

impl Prefs {
    pub fn validate(&mut self) -> Result<(), String> {
        if self.density > 2 || self.accent > 3 || !(32..=64).contains(&self.icon_size)
            || !(35..=95).contains(&self.opacity) {
            return Err("外观或布局值超出范围".into());
        }
        self.hotkey = if self.hotkey.trim().is_empty() { String::new() }
            else { Hotkey::normalize(self.hotkey.trim())? };
        if self.capture_key && self.hotkey == "Ctrl+Alt+S" {
            return Err("截图和面板不能共用 Ctrl+Alt+S，请先更换面板快捷键".into());
        }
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
