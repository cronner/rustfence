//! Parsing and formatting of the global show/hide hotkey.
//!
//! The hotkey is stored in the config as text such as `Ctrl+Alt+Space`.

use windows::Win32::UI::Input::KeyboardAndMouse::{
    HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_SHIFT, MOD_WIN,
};

pub const DEFAULT: &str = "Ctrl+Alt+Space";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hotkey {
    pub mods: HOT_KEY_MODIFIERS,
    pub vk: u32,
    pub display: String,
}

/// Parse text such as `Ctrl+Alt+Space` into a Win32 hotkey.
/// Requires at least one modifier and a known key name.
pub fn parse(input: &str) -> Option<Hotkey> {
    let mut mods = 0u32;
    let mut key: Option<&str> = None;
    for raw in input.split('+') {
        let part = raw.trim();
        if part.is_empty() {
            return None;
        }
        let lower = part.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" => {
                if key.is_some() {
                    return None;
                }
                mods |= MOD_CONTROL.0;
            }
            "alt" => {
                if key.is_some() {
                    return None;
                }
                mods |= MOD_ALT.0;
            }
            "shift" => {
                if key.is_some() {
                    return None;
                }
                mods |= MOD_SHIFT.0;
            }
            "win" | "windows" => {
                if key.is_some() {
                    return None;
                }
                mods |= MOD_WIN.0;
            }
            _ => {
                if key.is_some() {
                    return None;
                }
                key = Some(part);
            }
        }
    }
    if mods == 0 {
        return None;
    }
    let raw_key = key?;
    let (vk, name) = parse_key(raw_key)?;
    let mut labels: Vec<&str> = Vec::new();
    if mods & MOD_CONTROL.0 != 0 {
        labels.push("Ctrl");
    }
    if mods & MOD_ALT.0 != 0 {
        labels.push("Alt");
    }
    if mods & MOD_SHIFT.0 != 0 {
        labels.push("Shift");
    }
    if mods & MOD_WIN.0 != 0 {
        labels.push("Win");
    }
    labels.push(name);
    Some(Hotkey {
        mods: HOT_KEY_MODIFIERS(mods),
        vk,
        display: labels.join("+"),
    })
}

fn parse_key(raw: &str) -> Option<(u32, &'static str)> {
    let upper = raw.to_ascii_uppercase();
    if upper.len() == 1 {
        let b = upper.as_bytes()[0];
        if b.is_ascii_uppercase() {
            return Some((b as u32, letter_name(b)));
        }
        if b.is_ascii_digit() {
            return Some((b as u32, digit_name(b)));
        }
    }
    if let Some(rest) = upper.strip_prefix('F')
        && let Ok(n) = rest.parse::<u32>()
        && (1..=24).contains(&n)
    {
        return Some((0x70 + n - 1, function_name(n)));
    }
    let key = match upper.as_str() {
        "SPACE" => (0x20, "Space"),
        "ENTER" | "RETURN" => (0x0D, "Enter"),
        "TAB" => (0x09, "Tab"),
        "BACKSPACE" => (0x08, "Backspace"),
        "INSERT" | "INS" => (0x2D, "Insert"),
        "DELETE" | "DEL" => (0x2E, "Delete"),
        "HOME" => (0x24, "Home"),
        "END" => (0x23, "End"),
        "PAGEUP" | "PGUP" => (0x21, "PageUp"),
        "PAGEDOWN" | "PGDN" => (0x22, "PageDown"),
        "UP" => (0x26, "Up"),
        "DOWN" => (0x28, "Down"),
        "LEFT" => (0x25, "Left"),
        "RIGHT" => (0x27, "Right"),
        _ => return None,
    };
    Some(key)
}

fn letter_name(b: u8) -> &'static str {
    const NAMES: [&str; 26] = [
        "A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R",
        "S", "T", "U", "V", "W", "X", "Y", "Z",
    ];
    NAMES[(b - b'A') as usize]
}

fn digit_name(b: u8) -> &'static str {
    const NAMES: [&str; 10] = ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"];
    NAMES[(b - b'0') as usize]
}

fn function_name(n: u32) -> &'static str {
    const NAMES: [&str; 24] = [
        "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12", "F13", "F14",
        "F15", "F16", "F17", "F18", "F19", "F20", "F21", "F22", "F23", "F24",
    ];
    NAMES[(n - 1) as usize]
}

/// Return the canonical spelling of a valid hotkey, or `None` when it cannot be parsed.
pub fn canonical(input: &str) -> Option<String> {
    parse(input).map(|h| h.display)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_parses_to_control_alt_space() {
        let h = parse(DEFAULT).unwrap();
        assert_eq!(h.mods.0, MOD_CONTROL.0 | MOD_ALT.0);
        assert_eq!(h.vk, 0x20);
        assert_eq!(h.display, "Ctrl+Alt+Space");
    }

    #[test]
    fn modifiers_are_order_independent_and_canonical() {
        assert_eq!(canonical("alt + shift + f5").unwrap(), "Alt+Shift+F5");
        assert_eq!(canonical("win+ctrl+m").unwrap(), "Ctrl+Win+M");
        assert_eq!(canonical("shift+1").unwrap(), "Shift+1");
        assert_eq!(canonical("Ctrl+Alt+PageUp").unwrap(), "Ctrl+Alt+PageUp");
        assert_eq!(canonical("Ctrl+Alt+PgDn").unwrap(), "Ctrl+Alt+PageDown");
        assert_eq!(canonical("Ctrl+Alt+Space").unwrap(), DEFAULT);
    }

    #[test]
    fn rejects_bad_hotkeys() {
        assert!(parse("").is_none());
        assert!(parse("Space").is_none());
        assert!(parse("Ctrl+").is_none());
        assert!(parse("Ctrl+Alt").is_none());
        assert!(parse("Ctrl+Alt+NoSuchKey").is_none());
        assert!(parse("Ctrl+Alt+Space+Enter").is_none());
        assert!(parse("Ctrl+Alt+F25").is_none());
        assert!(parse("Foo+Bar").is_none());
    }
}
