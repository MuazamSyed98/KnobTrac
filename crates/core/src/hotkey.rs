//! Parse and print keyboard shortcuts such as `Ctrl+Alt+Space`.
//!
//! At least one of Ctrl, Alt or Win is required, so a shortcut can never swallow an ordinary
//! letter or number while you type.

use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Hotkey {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
    /// Windows virtual-key code.
    pub vk: u16,
}

/// Chosen by the user on 2026-12-19 after Ctrl+Alt+Space, Ctrl+Alt+K and
/// Ctrl+Alt+Shift+Space turned out to be taken by other apps on their PC.
pub const DEFAULT_PICKER_HOTKEY: &str = "Ctrl+Alt+N";

/// Tried in order when the configured shortcut is already registered by another app.
pub const FALLBACK_PICKER_HOTKEYS: &[&str] = &[
    "Ctrl+Alt+N",
    "Ctrl+Alt+Shift+K",
    "Ctrl+Alt+Shift+M",
    "Ctrl+Alt+F12",
];

/// Reserved for knobTrac's emergency pause and quit.
pub const EMERGENCY_PAUSE: Hotkey = Hotkey {
    ctrl: true,
    alt: true,
    shift: true,
    win: false,
    vk: b'P' as u16,
};
pub const EMERGENCY_QUIT: Hotkey = Hotkey {
    ctrl: true,
    alt: true,
    shift: true,
    win: false,
    vk: b'Q' as u16,
};

fn key_vk(name: &str) -> Option<u16> {
    let upper = name.to_ascii_uppercase();
    if upper.len() == 1 {
        let c = upper.as_bytes()[0];
        if c.is_ascii_uppercase() || c.is_ascii_digit() {
            return Some(c as u16);
        }
    }
    if let Some(n) = upper.strip_prefix('F').and_then(|n| n.parse::<u16>().ok()) {
        if (1..=24).contains(&n) {
            return Some(0x70 + n - 1);
        }
    }
    Some(match upper.as_str() {
        "SPACE" => 0x20,
        "ENTER" | "RETURN" => 0x0D,
        "TAB" => 0x09,
        "BACKSPACE" => 0x08,
        "INSERT" | "INS" => 0x2D,
        "DELETE" | "DEL" => 0x2E,
        "HOME" => 0x24,
        "END" => 0x23,
        "PAGEUP" | "PGUP" => 0x21,
        "PAGEDOWN" | "PGDN" => 0x22,
        "LEFT" => 0x25,
        "UP" => 0x26,
        "RIGHT" => 0x27,
        "DOWN" => 0x28,
        "PAUSE" => 0x13,
        _ => return None,
    })
}

fn vk_key(vk: u16) -> String {
    match vk {
        0x30..=0x39 | 0x41..=0x5A => (vk as u8 as char).to_string(),
        0x70..=0x87 => format!("F{}", vk - 0x70 + 1),
        0x20 => "Space".into(),
        0x0D => "Enter".into(),
        0x09 => "Tab".into(),
        0x08 => "Backspace".into(),
        0x2D => "Insert".into(),
        0x2E => "Delete".into(),
        0x24 => "Home".into(),
        0x23 => "End".into(),
        0x21 => "PageUp".into(),
        0x22 => "PageDown".into(),
        0x25 => "Left".into(),
        0x26 => "Up".into(),
        0x27 => "Right".into(),
        0x28 => "Down".into(),
        0x13 => "Pause".into(),
        other => format!("VK{other:02X}"),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HotkeyError(pub String);

impl fmt::Display for HotkeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for HotkeyError {}

impl FromStr for Hotkey {
    type Err = HotkeyError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let mut hk = Hotkey {
            ctrl: false,
            alt: false,
            shift: false,
            win: false,
            vk: 0,
        };
        let parts: Vec<&str> = s.split('+').map(|p| p.trim()).collect();
        let (key, mods) = parts
            .split_last()
            .ok_or_else(|| HotkeyError("empty shortcut".into()))?;
        for m in mods {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "control" => hk.ctrl = true,
                "alt" => hk.alt = true,
                "shift" => hk.shift = true,
                "win" | "windows" | "super" => hk.win = true,
                other => {
                    return Err(HotkeyError(format!(
                        "unknown modifier \"{other}\" (use Ctrl, Alt, Shift, Win)"
                    )))
                }
            }
        }
        hk.vk = key_vk(key).ok_or_else(|| HotkeyError(format!("unknown key \"{key}\"")))?;
        if !(hk.ctrl || hk.alt || hk.win) {
            return Err(HotkeyError(
                "a shortcut needs Ctrl, Alt or Win so it can't fire while typing".into(),
            ));
        }
        if hk == EMERGENCY_PAUSE || hk == EMERGENCY_QUIT {
            return Err(HotkeyError(
                "Ctrl+Alt+Shift+P and Q are reserved for knobTrac's emergency pause and quit"
                    .into(),
            ));
        }
        Ok(hk)
    }
}

impl fmt::Display for Hotkey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.win {
            parts.push("Win".to_string());
        }
        parts.push(vk_key(self.vk));
        f.write_str(&parts.join("+"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_prints() {
        let hk: Hotkey = "ctrl + alt + space".parse().unwrap();
        assert_eq!(
            hk,
            Hotkey {
                ctrl: true,
                alt: true,
                shift: false,
                win: false,
                vk: 0x20
            }
        );
        assert_eq!(hk.to_string(), "Ctrl+Alt+Space");
        assert_eq!("Win+Shift+F13".parse::<Hotkey>().unwrap().vk, 0x7C);
        assert_eq!("Alt+k".parse::<Hotkey>().unwrap().to_string(), "Alt+K");
    }

    #[test]
    fn default_and_fallbacks_are_valid_and_distinct() {
        let mut seen = std::collections::HashSet::new();
        for s in
            std::iter::once(&DEFAULT_PICKER_HOTKEY).chain(FALLBACK_PICKER_HOTKEYS.iter().skip(1))
        {
            assert!(
                seen.insert(s.parse::<Hotkey>().unwrap()),
                "{s} listed twice"
            );
        }
    }

    #[test]
    fn rejects_unsafe_or_reserved() {
        assert!("Space".parse::<Hotkey>().is_err());
        assert!("Shift+A".parse::<Hotkey>().is_err());
        assert!("Ctrl+Alt+Shift+P".parse::<Hotkey>().is_err());
        assert!("Ctrl+Banana".parse::<Hotkey>().is_err());
        assert!("Hyper+A".parse::<Hotkey>().is_err());
        assert!("".parse::<Hotkey>().is_err());
    }
}
