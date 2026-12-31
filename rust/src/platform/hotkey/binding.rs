use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

pub(super) enum Binding {
    Chord { modifiers: u32, key: u16 },
    DoubleTap(u16),
}

const MODIFIERS: [(&str, u32); 4] = [
    ("Ctrl", MOD_CONTROL),
    ("Alt", MOD_ALT),
    ("Shift", MOD_SHIFT),
    ("Win", MOD_WIN),
];

fn modifier(token: &str) -> Option<u32> {
    match token.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => Some(MOD_CONTROL),
        "alt" => Some(MOD_ALT),
        "shift" => Some(MOD_SHIFT),
        "win" | "windows" => Some(MOD_WIN),
        _ => None,
    }
}

// Keep one stable name per virtual key, irrespective of aliases or the
// active keyboard layout. In particular ',' and '+' delimit the grammar.
const NAMED_KEYS: &[(u16, &str, &[&str])] = &[
    (VK_SPACE, "Space", &["空格"]),
    (VK_SNAPSHOT, "PrintScreen", &["PrtSc", "PrtScn", "Print Screen", "Snapshot"]),
    (VK_RETURN, "Enter", &["Return", "回车"]),
    (VK_BACK, "Backspace", &[]),
    (VK_TAB, "Tab", &[]),
    (VK_ESCAPE, "Esc", &["Escape"]),
    (VK_INSERT, "Insert", &["Ins"]),
    (VK_DELETE, "Delete", &["Del"]),
    (VK_HOME, "Home", &[]),
    (VK_END, "End", &[]),
    (VK_PRIOR, "PageUp", &["PgUp", "Page Up"]),
    (VK_NEXT, "PageDown", &["PgDn", "Page Down"]),
    (VK_UP, "Up", &["ArrowUp", "↑"]),
    (VK_DOWN, "Down", &["ArrowDown", "↓"]),
    (VK_LEFT, "Left", &["ArrowLeft", "←"]),
    (VK_RIGHT, "Right", &["ArrowRight", "→"]),
    (VK_APPS, "Menu", &[]),
    (VK_BROWSER_BACK, "BrowserBack", &["Back"]),
    (VK_BROWSER_FORWARD, "BrowserForward", &["Forward"]),
    (VK_OEM_COMMA, "Comma", &[",", "，"]),
    (VK_OEM_PERIOD, ".", &["Period"]),
    (VK_OEM_PLUS, "=", &["Plus", "Equal", "Equals", "+"]),
    (VK_OEM_MINUS, "-", &["Minus"]),
    (VK_OEM_1, ";", &["Semicolon"]),
    (VK_OEM_2, "/", &["Slash"]),
    (VK_OEM_3, "`", &["Backquote", "Grave"]),
    (VK_OEM_4, "[", &["BracketLeft"]),
    (VK_OEM_5, "\\", &["Backslash"]),
    (VK_OEM_6, "]", &["BracketRight"]),
    (VK_OEM_7, "'", &["Quote"]),
    (VK_OEM_8, "Oem8", &[]),
    (VK_OEM_102, "Oem102", &[]),
];

impl super::Hotkey {
    /// GPUI reports the typed symbol for OEM keys and shifted digits. Recover
    /// the same physical key name that the registration parser will use.
    pub fn recorded_symbol(key: u16) -> Option<String> {
        if (VK_0..=VK_9).contains(&key) {
            return Some(char::from(key as u8).to_string());
        }
        NAMED_KEYS.iter().find(|&&(vk, _, _)| vk == key).map(|&(_, name, _)| name.to_owned())
    }
}

fn main_key(token: &str) -> Option<(u16, String)> {
    let name = token.to_ascii_uppercase();
    let key = match name.as_bytes() {
        [key] if key.is_ascii_alphanumeric() => u16::from(*key),
        [b'F', b'1'..=b'9'] | [b'F', b'1'..=b'2', b'0'..=b'9'] => {
            let number = name[1..].parse::<u16>().ok()?;
            if number > 24 {
                return None;
            }
            VK_F1 + number - 1
        }
        _ => return NAMED_KEYS.iter().find(|&&(_, label, aliases)| {
            label.eq_ignore_ascii_case(token) || aliases.iter().any(|s| s.eq_ignore_ascii_case(token))
        }).map(|&(key, name, _)| (key, name.to_owned())),
    };
    Some((key, name))
}

pub(super) fn parse(binding: &str) -> Result<(Binding, String), String> {
    if !binding.contains('+') && let Some((first, second)) = binding.split_once([',', '，']) {
        let invalid = "双击仅支持 Shift,Shift、Ctrl,Ctrl 或 Alt,Alt";
        let target = modifier(first.trim()).ok_or(invalid)?;
        if modifier(second.trim()) != Some(target) {
            return Err(invalid.into());
        }
        let (key, name) = match target {
            MOD_SHIFT => (VK_SHIFT, "Shift,Shift"),
            MOD_CONTROL => (VK_CONTROL, "Ctrl,Ctrl"),
            MOD_ALT => (VK_MENU, "Alt,Alt"),
            _ => return Err(invalid.into()),
        };
        return Ok((Binding::DoubleTap(key), name.into()));
    }

    // A trailing literal plus is valid only after a separator (Ctrl++).
    let binding = binding.trim();
    let (prefix, token) = if let Some(rest) = binding.strip_suffix('+') {
        (Some(rest.trim_end().strip_suffix('+').ok_or("请在 + 后输入主键")?), "+")
    } else {
        binding.rsplit_once('+').map_or((None, binding), |(a, b)| (Some(a), b.trim()))
    };
    let (key, name) = main_key(token).ok_or("请输入组合键、F1–F24 或 PrintScreen，例如 Ctrl+Alt+S")?;
    let mut modifiers = 0;
    for part in prefix.into_iter().flat_map(|p| p.split('+')).map(str::trim) {
        let bit = modifier(part).ok_or("修饰键应为 Ctrl、Alt、Shift 或 Win")?;
        if modifiers & bit != 0 {
            return Err("修饰键不能重复".into());
        }
        modifiers |= bit;
    }
    if modifiers == 0 && !matches!(key, VK_F1..=VK_F24 | VK_SNAPSHOT) {
        return Err("仅 F1–F24 和 PrintScreen 可单独使用，其他键请搭配 Ctrl、Alt、Shift 或 Win".into());
    }
    let mut normalized = String::new();
    for (label, bit) in MODIFIERS {
        if modifiers & bit != 0 {
            normalized.push_str(label);
            normalized.push('+');
        }
    }
    normalized.push_str(&name);
    Ok((Binding::Chord { modifiers, key }, normalized))
}

#[cfg(test)]
mod tests {
    use super::super::Hotkey;
    use super::*;

    #[test]
    fn normalizes_and_resolves_chords() {
        for (input, canonical, flags, vk) in [
            (" alt + CONTROL + f10 ", "Ctrl+Alt+F10", MOD_CONTROL | MOD_ALT, VK_F10),
            ("alt+space", "Alt+Space", MOD_ALT, VK_SPACE),
            ("windows+shift+z", "Shift+Win+Z", MOD_SHIFT | MOD_WIN, VK_Z),
            ("Ctrl+0", "Ctrl+0", MOD_CONTROL, VK_0),
            ("Shift+F1", "Shift+F1", MOD_SHIFT, VK_F1),
            ("Alt+F24", "Alt+F24", MOD_ALT, VK_F24),
            ("f1", "F1", 0, VK_F1),
            ("F24", "F24", 0, VK_F24),
            ("PrtSc", "PrintScreen", 0, VK_SNAPSHOT),
            ("Shift+Print Screen", "Shift+PrintScreen", MOD_SHIFT, VK_SNAPSHOT),
            ("Ctrl+pgdn", "Ctrl+PageDown", MOD_CONTROL, VK_NEXT),
            ("Win+←", "Win+Left", MOD_WIN, VK_LEFT),
            ("Alt+return", "Alt+Enter", MOD_ALT, VK_RETURN),
            ("Ctrl+,", "Ctrl+Comma", MOD_CONTROL, VK_OEM_COMMA),
            ("Ctrl++", "Ctrl+=", MOD_CONTROL, VK_OEM_PLUS),
            ("Alt+slash", "Alt+/", MOD_ALT, VK_OEM_2),
        ] {
            let (Binding::Chord { modifiers, key }, name) = parse(input).unwrap() else {
                panic!("expected chord");
            };
            assert_eq!((modifiers, key), (flags, vk));
            assert_eq!(name, canonical);
            assert_eq!(Hotkey::normalize(&name).unwrap(), canonical);
        }
    }

    #[test]
    fn recorded_keys_round_trip_and_named_keys_need_modifiers_except_print_screen() {
        for &(key, name, _) in NAMED_KEYS {
            assert_eq!(Hotkey::recorded_symbol(key).as_deref(), Some(name));
            assert_eq!(parse(name).is_ok(), key == VK_SNAPSHOT, "{name}");
            let binding = format!("Ctrl+{name}");
            let (Binding::Chord { key: actual, .. }, canonical) = parse(&binding).unwrap() else {
                panic!("expected chord: {binding}");
            };
            assert_eq!((actual, canonical), (key, binding));
        }
    }

    #[test]
    fn accepts_only_supported_modifier_pairs() {
        for (input, canonical, vk) in [
            (" Shift ，shift ", "Shift,Shift", VK_SHIFT),
            ("Control,ctrl", "Ctrl,Ctrl", VK_CONTROL),
            ("alt, ALT", "Alt,Alt", VK_MENU),
        ] {
            let (Binding::DoubleTap(key), name) = parse(input).unwrap() else {
                panic!("expected double tap");
            };
            assert_eq!(key, vk);
            assert_eq!(name, canonical);
        }
    }

    #[test]
    fn rejects_ambiguous_or_incomplete_bindings() {
        for input in [
            "", "A", "9", "Space", "Ctrl", "Ctrl+", "+A", "Ctrl++A", "Ctrl+Alt", "Ctrl+Control+B",
            "Ctrl+A+B", "Alt+F0", "Win+F01", "Shift+F25", "Ctrl+é", "Ctrl+10", "Alt,Shift",
            "Win,Win", "A,A", "Ctrl+A,Ctrl+A", "Ctrl,Ctrl,Ctrl", ",", "Shift,",
        ] {
            assert!(Hotkey::normalize(input).is_err(), "{input}");
        }
    }
}
