//! OS-free types for the diagnostic, so the analysis can be unit-tested on any machine.

use std::fmt::Write as _;

/// Raw Input device handle, as an integer. 0 means "no source device" (synthesized input).
pub type Handle = usize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    Keyboard,
    Mouse,
    Hid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    pub handle: Handle,
    pub kind: DeviceKind,
    pub path: String,
    pub product: Option<String>,
    pub manufacturer: Option<String>,
    pub vendor_id: Option<u16>,
    pub product_id: Option<u16>,
    pub usage_page: Option<u16>,
    pub usage: Option<u16>,
    /// `MI_xx` interface number of a composite USB device.
    pub interface: Option<String>,
    /// `Colxx` top-level collection inside one interface.
    pub collection: Option<String>,
}

impl DeviceInfo {
    /// Groups the interfaces and collections of one physical device.
    pub fn physical_key(&self) -> String {
        match (self.vendor_id, self.product_id) {
            (Some(v), Some(p)) => format!("{v:04X}:{p:04X}"),
            _ => self.path.clone(),
        }
    }

    pub fn ids(&self) -> String {
        match (self.vendor_id, self.product_id) {
            (Some(v), Some(p)) => format!("{v:04X}:{p:04X}"),
            _ => "????:????".into(),
        }
    }

    pub fn label(&self) -> String {
        let name = self.product.clone().unwrap_or_else(|| match self.kind {
            DeviceKind::Keyboard => "(keyboard)".into(),
            DeviceKind::Mouse => "(mouse)".into(),
            DeviceKind::Hid => "(HID device)".into(),
        });
        format!("{name} [{}]", self.ids())
    }

    pub fn collection_label(&self) -> String {
        match (self.usage_page, self.usage) {
            (Some(p), Some(u)) => format!("{} (0x{p:02X}:0x{u:02X})", collection_name(p, u)),
            _ => "unknown collection".into(),
        }
    }

    pub fn describe(&self) -> String {
        let mut s = String::new();
        let _ = write!(
            s,
            "{}  {:?}  {}",
            self.label(),
            self.kind,
            self.collection_label()
        );
        if let Some(m) = &self.manufacturer {
            let _ = write!(s, "  by {m}");
        }
        if let Some(i) = &self.interface {
            let _ = write!(s, "  {i}");
        }
        if let Some(c) = &self.collection {
            let _ = write!(s, "  {c}");
        }
        let _ = write!(s, "\n      handle 0x{:X}  path {}", self.handle, self.path);
        s
    }
}

/// Pull `VID_xxxx`, `PID_xxxx`, `MI_xx` and `Colxx` out of a Windows device path such as
/// `\\?\HID#VID_1234&PID_5678&MI_01&Col02#7&2a...#{4d1e55b2-...}`.
pub fn parse_path(path: &str) -> (Option<u16>, Option<u16>, Option<String>, Option<String>) {
    let upper = path.to_ascii_uppercase();
    let hex_after = |tag: &str| -> Option<u16> {
        let i = upper.find(tag)? + tag.len();
        u16::from_str_radix(upper.get(i..i + 4)?, 16).ok()
    };
    let token_after = |tag: &str, len: usize| -> Option<String> {
        let i = upper.find(tag)?;
        upper.get(i..i + tag.len() + len).map(|s| s.to_string())
    };
    (
        hex_after("VID_"),
        hex_after("PID_"),
        token_after("MI_", 2),
        token_after("COL", 2),
    )
}

#[derive(Debug, Clone, PartialEq)]
pub struct HidValue {
    pub page: u16,
    pub usage: u16,
    pub value: i32,
    pub relative: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum EventKind {
    /// A relevant keyboard key (volume, media, F13–F24). Other keys are never recorded.
    Key {
        vk: u16,
        make: u16,
        down: bool,
    },
    /// One HID input report, decoded with the device's own report descriptor.
    Hid {
        usages: Vec<(u16, u16)>,
        values: Vec<HidValue>,
        raw: Vec<u8>,
    },
    /// Mouse wheel, only from a device chosen with --device.
    Wheel {
        delta: i16,
    },
    DeviceArrived,
    DeviceRemoved,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    /// Milliseconds since the diagnostic started (monotonic clock).
    pub t_ms: f64,
    pub device: Handle,
    pub kind: EventKind,
}

/// What a single event means for the analysis.
#[derive(Debug, Clone, PartialEq)]
pub enum Signal {
    Press(String),
    Release(String),
    /// HID report with nothing active: the release for every usage on that device.
    Neutral,
    Relative(String, i32),
}

impl Event {
    pub fn path(&self) -> &'static str {
        match self.kind {
            EventKind::Key { .. } => "keyboard",
            EventKind::Hid { .. } => "hid",
            EventKind::Wheel { .. } => "mouse",
            EventKind::DeviceArrived | EventKind::DeviceRemoved => "device",
        }
    }

    pub fn signals(&self) -> Vec<Signal> {
        match &self.kind {
            EventKind::Key { vk, down: true, .. } => vec![Signal::Press(format!("key:{vk:02X}"))],
            EventKind::Key {
                vk, down: false, ..
            } => vec![Signal::Release(format!("key:{vk:02X}"))],
            EventKind::Wheel { delta } => {
                vec![Signal::Relative("mouse:wheel".into(), *delta as i32)]
            }
            EventKind::Hid { usages, values, .. } => {
                let mut out: Vec<Signal> = usages
                    .iter()
                    .map(|(p, u)| Signal::Press(format!("hid:{p:02X}:{u:04X}")))
                    .collect();
                for v in values.iter().filter(|v| v.relative && v.value != 0) {
                    out.push(Signal::Relative(
                        format!("hid:{:02X}:{:04X}", v.page, v.usage),
                        v.value,
                    ));
                }
                if out.is_empty() {
                    out.push(Signal::Neutral);
                }
                out
            }
            EventKind::DeviceArrived | EventKind::DeviceRemoved => Vec::new(),
        }
    }

    pub fn describe(&self) -> String {
        match &self.kind {
            EventKind::Key { vk, make, down } => format!(
                "{} ({}) vk=0x{vk:02X} scan=0x{make:02X}",
                vk_name(*vk).or_else(|| any_key_name(*vk)).unwrap_or("key"),
                if *down { "down" } else { "up" }
            ),
            EventKind::Hid {
                usages,
                values,
                raw,
            } => {
                let mut s = String::new();
                if usages.is_empty() {
                    s.push_str("neutral (nothing pressed)");
                } else {
                    let names: Vec<String> = usages
                        .iter()
                        .map(|(p, u)| format!("{} 0x{p:02X}:0x{u:04X}", usage_name(*p, *u)))
                        .collect();
                    s.push_str(&format!("press {}", names.join(" + ")));
                }
                for v in values {
                    if v.relative || v.value != 0 {
                        let _ = write!(
                            s,
                            "  {} {} 0x{:02X}:0x{:04X}={}",
                            if v.relative { "rel" } else { "abs" },
                            usage_name(v.page, v.usage),
                            v.page,
                            v.usage,
                            v.value
                        );
                    }
                }
                let hex: Vec<String> = raw.iter().map(|b| format!("{b:02x}")).collect();
                let _ = write!(s, "  raw=[{}]", hex.join(" "));
                s
            }
            EventKind::Wheel { delta } => format!("wheel delta={delta}"),
            EventKind::DeviceArrived => "device arrived".into(),
            EventKind::DeviceRemoved => "device removed".into(),
        }
    }
}

/// Names for the virtual keys the diagnostic records. Anything not listed is not recorded,
/// which is how ordinary typing stays out of the log.
pub fn vk_name(vk: u16) -> Option<&'static str> {
    Some(match vk {
        0xAD => "Volume Mute",
        0xAE => "Volume Down",
        0xAF => "Volume Up",
        0xB0 => "Next Track",
        0xB1 => "Previous Track",
        0xB2 => "Stop",
        0xB3 => "Play/Pause",
        0x7C => "F13",
        0x7D => "F14",
        0x7E => "F15",
        0x7F => "F16",
        0x80 => "F17",
        0x81 => "F18",
        0x82 => "F19",
        0x83 => "F20",
        0x84 => "F21",
        0x85 => "F22",
        0x86 => "F23",
        0x87 => "F24",
        _ => return None,
    })
}

/// Names for any key, used only to label keys from the knob itself.
pub fn any_key_name(vk: u16) -> Option<&'static str> {
    Some(match vk {
        0x10 => "Shift",
        0x11 => "Ctrl",
        0x12 => "Alt",
        0xA0 => "Left Shift",
        0xA1 => "Right Shift",
        0xA2 => "Left Ctrl",
        0xA3 => "Right Ctrl",
        0xA4 => "Left Alt",
        0xA5 => "Right Alt",
        0x5B => "Left Win",
        0x5C => "Right Win",
        0x0D => "Enter",
        0x1B => "Esc",
        0x20 => "Space",
        0x21 => "Page Up",
        0x22 => "Page Down",
        0x23 => "End",
        0x24 => "Home",
        0x25 => "Left",
        0x26 => "Up",
        0x27 => "Right",
        0x28 => "Down",
        0x6B => "Numpad +",
        0x6D => "Numpad -",
        0xBB => "= / +",
        0xBD => "- / _",
        0x30..=0x39 | 0x41..=0x5A => "letter/digit",
        0x70..=0x7B => "F1–F12",
        _ => return None,
    })
}

pub fn usage_name(page: u16, usage: u16) -> String {
    let name = match (page, usage) {
        (0x0C, 0x00E2) => "Mute",
        (0x0C, 0x00E9) => "Volume Increment",
        (0x0C, 0x00EA) => "Volume Decrement",
        (0x0C, 0x00E0) => "Volume",
        (0x0C, 0x00CD) => "Play/Pause",
        (0x0C, 0x00B5) => "Next Track",
        (0x0C, 0x00B6) => "Previous Track",
        (0x0C, 0x00B7) => "Stop",
        (0x0C, 0x0040) => "Menu",
        (0x0C, 0x0223) => "AC Home",
        (0x0C, 0x0224) => "AC Back",
        (0x0C, 0x0225) => "AC Forward",
        (0x0C, 0x0238) => "AC Pan",
        (0x0C, 0x022D) => "AC Zoom In",
        (0x0C, 0x022E) => "AC Zoom Out",
        (0x0C, 0x022F) => "AC Zoom",
        (0x0C, 0x0233) => "AC Scroll Up",
        (0x0C, 0x0234) => "AC Scroll Down",
        (0x0C, 0x006F) => "Brightness Up",
        (0x0C, 0x0070) => "Brightness Down",
        (0x01, 0x0037) => "Dial",
        (0x01, 0x0038) => "Wheel",
        (0x01, 0x0030) => "X",
        (0x01, 0x0031) => "Y",
        (0x01, 0x0081) => "System Power Down",
        (0x01, 0x0082) => "System Sleep",
        (0x07, _) => "Keyboard key",
        (0x09, _) => "Button",
        (p, _) if p >= 0xFF00 => "Vendor-defined",
        _ => "usage",
    };
    name.to_string()
}

pub fn collection_name(page: u16, usage: u16) -> &'static str {
    match (page, usage) {
        (0x01, 0x02) => "Mouse",
        (0x01, 0x06) => "Keyboard",
        (0x01, 0x80) => "System Control",
        (0x01, 0x0E) => "System Multi-Axis Controller",
        (0x0C, 0x01) => "Consumer Control",
        (0x0D, _) => "Digitizer",
        (p, _) if p >= 0xFF00 => "Vendor-defined",
        _ => "Other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_composite_paths() {
        let (v, p, mi, col) = parse_path(
            r"\\?\HID#VID_1a2b&PID_00C3&MI_01&Col02#7&2a&0&0001#{4d1e55b2-f16f-11cf-88cb-001111000030}",
        );
        assert_eq!((v, p), (Some(0x1A2B), Some(0x00C3)));
        assert_eq!(mi.as_deref(), Some("MI_01"));
        assert_eq!(col.as_deref(), Some("COL02"));
        let (v, _, mi, col) = parse_path(r"\\?\ACPI#PNP0303#4&1d&0#{884b96c3}");
        assert_eq!((v, mi, col), (None, None, None));
    }

    #[test]
    fn hid_signals() {
        let e = Event {
            t_ms: 0.0,
            device: 1,
            kind: EventKind::Hid {
                usages: vec![(0x0C, 0xE9)],
                values: vec![],
                raw: vec![1, 0xE9, 0],
            },
        };
        assert_eq!(e.signals(), vec![Signal::Press("hid:0C:00E9".into())]);
        let n = Event {
            kind: EventKind::Hid {
                usages: vec![],
                values: vec![],
                raw: vec![1, 0, 0],
            },
            ..e.clone()
        };
        assert_eq!(n.signals(), vec![Signal::Neutral]);
        assert!(n.describe().contains("neutral"));
    }

    #[test]
    fn typing_keys_are_not_named() {
        assert!(vk_name(0x41).is_none()); // 'A'
        assert!(vk_name(0x0D).is_none()); // Enter
        assert_eq!(vk_name(0xAF), Some("Volume Up"));
    }
}
