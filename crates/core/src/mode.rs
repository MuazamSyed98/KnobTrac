use std::fmt;

use serde::{Deserialize, Serialize};

/// A dial mode. The order modes are listed in the picker comes from the settings.
///
/// Rust note: `Copy` means a `Mode` is copied like an integer instead of moved, so you can
/// pass it around freely without `.clone()`. That's fine for small value types like this.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    Volume,
    BrowserTabs,
    Scroll,
    WindowSwitcher,
    Brightness,
    UndoRedo,
    Arrows,
    Clipboard,
    Launcher,
}

impl Mode {
    pub const ALL: [Mode; 9] = [
        Mode::Volume,
        Mode::BrowserTabs,
        Mode::Scroll,
        Mode::WindowSwitcher,
        Mode::Brightness,
        Mode::UndoRedo,
        Mode::Arrows,
        Mode::Clipboard,
        Mode::Launcher,
    ];

    /// The text shown in the overlay.
    pub fn label(self) -> &'static str {
        match self {
            Mode::Volume => "Volume",
            Mode::BrowserTabs => "Browser tabs",
            Mode::Scroll => "Scroll",
            Mode::WindowSwitcher => "Window switcher",
            Mode::Brightness => "Brightness",
            Mode::UndoRedo => "Undo / Redo",
            Mode::Arrows => "Arrow keys",
            Mode::Clipboard => "Clipboard",
            Mode::Launcher => "Launcher",
        }
    }
}

impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}
