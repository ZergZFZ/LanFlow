use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN, VK_CONTROL, VK_F1, VK_MENU, VK_SHIFT, VK_SPACE,
};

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

fn main_key(token: &str) -> Option<(u16, String)> {
    let name = token.to_ascii_uppercase();
    let key = match name.as_bytes() {
        b"SPACE" => return Some((VK_SPACE, "Space".into())),
        [key] if key.is_ascii_alphanumeric() => u16::from(*key),
        [b'F', b'1'..=b'9'] | [b'F', b'1'..=b'2', b'0'..=b'9'] => {
            let number = name[1..].parse::<u16>().ok()?;
            if number > 24 {
                return None;
            }
            VK_F1 + number - 1
        }
        _ => return None,
    };
    Some((key, name))
}

pub(super) fn parse(binding: &str) -> Result<(Binding, String), String> {
    if let Some((first, second)) = binding.split_once([',', '，']) {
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

    let mut parts = binding.split('+').map(str::trim);
    let (key, name) = parts
        .next_back()
        .and_then(main_key)
        .ok_or("主键应为字母、数字、Space 或 F1–F24，例如 Ctrl+Alt+F10")?;
    let mut modifiers = 0;
    for part in parts {
        let bit = modifier(part).ok_or("修饰键应为 Ctrl、Alt、Shift 或 Win")?;
        if modifiers & bit != 0 {
            return Err("修饰键不能重复".into());
        }
        modifiers |= bit;
    }
    if modifiers == 0 {
        return Err("请至少使用一个修饰键，例如 Alt+Space".into());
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
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_0, VK_F10, VK_F24, VK_Z};

    #[test]
    fn normalizes_and_resolves_chords() {
        for (input, canonical, flags, vk) in [
            (" alt + CONTROL + f10 ", "Ctrl+Alt+F10", MOD_CONTROL | MOD_ALT, VK_F10),
            ("alt+space", "Alt+Space", MOD_ALT, VK_SPACE),
            ("windows+shift+z", "Shift+Win+Z", MOD_SHIFT | MOD_WIN, VK_Z),
            ("Ctrl+0", "Ctrl+0", MOD_CONTROL, VK_0),
            ("Shift+F1", "Shift+F1", MOD_SHIFT, VK_F1),
            ("Alt+F24", "Alt+F24", MOD_ALT, VK_F24),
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
            "", "A", "F10", "Ctrl", "Ctrl+", "+A", "Ctrl++A", "Ctrl+Alt", "Ctrl+Control+B",
            "Ctrl+A+B", "Alt+F0", "Win+F01", "Shift+F25", "Ctrl+é", "Ctrl+10", "Alt,Shift",
            "Win,Win", "A,A", "Ctrl+A,Ctrl+A", "Ctrl,Ctrl,Ctrl", ",", "Shift,",
        ] {
            assert!(Hotkey::normalize(input).is_err(), "{input}");
        }
    }
}
