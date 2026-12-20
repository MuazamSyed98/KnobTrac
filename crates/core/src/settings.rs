//! Versioned settings stored as JSON in the app configuration directory.
//!
//! * Validated before use; an invalid file never reaches the engine.
//! * Saved atomically: write `settings.json.tmp`, flush to disk, then rename over the old file,
//!   so a crash mid-save can't leave a half-written config.
//! * A malformed or too-new file is renamed to `settings.json.bad-<unix time>` and defaults are
//!   used, so nothing the user wrote is ever silently overwritten.

use std::fmt;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::device::DeviceIdentity;
use crate::engine::{ClickAction, EngineConfig, ModeConfig};
use crate::hotkey::{Hotkey, DEFAULT_PICKER_HOTKEY};
use crate::input::{BindingSet, ReleaseTracking};
use crate::mode::Mode;

pub const SETTINGS_VERSION: u32 = 1;
pub const SETTINGS_FILE: &str = "settings.json";

/// How knob events reach knobTrac. Starts as `Simulated` until the hardware path is proven.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputMethod {
    /// Only the built-in simulator drives the engine.
    Simulated,
    /// The knob is reprogrammed to send unused keys (e.g. F13–F15). Nothing needs blocking.
    DeviceShortcuts,
    /// Opt-in: intercept media keys globally. Also affects keyboard volume keys.
    GlobalMediaKeys,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModeSettings {
    pub mode: Mode,
    pub enabled: bool,
    pub steps_per_action: u32,
    /// What a knob click does in this mode. Missing = the mode's default.
    #[serde(default)]
    pub click: Option<ClickAction>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickerSettings {
    /// Keyboard shortcut that opens the mode picker, e.g. "Ctrl+Alt+N".
    pub hotkey: String,
    /// Press-and-turn the knob opens the picker (for setups without a keyboard).
    /// Turning this on also blocks Next/Previous Track keys while knobTrac is active.
    pub press_turn_opens: bool,
    /// Close the picker after this long without input.
    pub auto_close_ms: u32,
    /// Double-pressing the knob opens the picker. On knobs like the AIMOS the double press is
    /// done by the knob itself (it switches to its built-in zoom layer), so single clicks
    /// are never delayed.
    #[serde(default = "default_true")]
    pub double_press_opens: bool,
    /// Also detect double-clicks from two separate clicks, for knobs that don't do their own
    /// double press. Single clicks then wait `double_click_ms`. (Called `double_click_opens`
    /// in 0.1.0 settings files.)
    #[serde(default, alias = "double_click_opens")]
    pub software_double_click: bool,
    /// How close two clicks must be to count as a software double-click.
    #[serde(default = "default_double_click_ms")]
    pub double_click_ms: u32,
}

fn default_true() -> bool {
    true
}

fn default_double_click_ms() -> u32 {
    450
}

/// An app in Launcher mode.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LauncherApp {
    /// Shown in the overlay.
    pub name: String,
    /// An .exe, a shortcut (.lnk / .url), or anything Windows can open.
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClipboardSettings {
    /// How many different copies to keep (in memory only).
    pub history: u32,
    /// Larger copies are skipped, in megabytes.
    pub max_item_mb: u32,
}

impl Default for ClipboardSettings {
    fn default() -> Self {
        ClipboardSettings {
            history: 10,
            max_item_mb: 32,
        }
    }
}

impl Default for PickerSettings {
    fn default() -> Self {
        PickerSettings {
            hotkey: DEFAULT_PICKER_HOTKEY.into(),
            press_turn_opens: false,
            auto_close_ms: 5000,
            double_press_opens: true,
            software_double_click: false,
            double_click_ms: default_double_click_ms(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputSettings {
    pub method: InputMethod,
    pub bindings: BindingSet,
    #[serde(default)]
    pub release_tracking: ReleaseTracking,
    #[serde(default)]
    pub device: Option<DeviceIdentity>,
    #[serde(default)]
    pub device_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverlaySettings {
    pub enabled: bool,
    /// `#RRGGBB`
    pub accent: String,
    pub fade_ms: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub version: u32,
    /// Click order.
    pub modes: Vec<ModeSettings>,
    pub input: InputSettings,
    pub overlay: OverlaySettings,
    #[serde(default)]
    pub picker: PickerSettings,
    #[serde(default)]
    pub launcher: Vec<LauncherApp>,
    #[serde(default)]
    pub clipboard: ClipboardSettings,
    /// Executable names that count as browsers for tab switching.
    pub browsers: Vec<String>,
    pub launch_at_login: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: SETTINGS_VERSION,
            modes: Mode::ALL
                .iter()
                .map(|&mode| ModeSettings {
                    mode,
                    enabled: true,
                    steps_per_action: 1,
                    click: Some(ClickAction::default_for(mode)),
                })
                .collect(),
            input: InputSettings {
                method: InputMethod::Simulated,
                bindings: BindingSet::media_keys(),
                release_tracking: ReleaseTracking::Auto,
                device: None,
                device_path: None,
            },
            overlay: OverlaySettings {
                enabled: true,
                accent: "#22D3EE".into(),
                fade_ms: 1500,
            },
            picker: PickerSettings::default(),
            launcher: Vec::new(),
            clipboard: ClipboardSettings::default(),
            browsers: [
                "chrome.exe",
                "msedge.exe",
                "firefox.exe",
                "brave.exe",
                "opera.exe",
                "vivaldi.exe",
                "arc.exe",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            launch_at_login: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsError {
    Malformed(String),
    UnsupportedVersion(u32),
    Invalid(Vec<String>),
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SettingsError::Malformed(e) => {
                write!(f, "settings file is not valid JSON for this app: {e}")
            }
            SettingsError::UnsupportedVersion(v) => {
                write!(f, "settings version {v} is not supported (this build reads version {SETTINGS_VERSION})")
            }
            SettingsError::Invalid(problems) => {
                write!(f, "invalid settings: {}", problems.join("; "))
            }
        }
    }
}

impl std::error::Error for SettingsError {}

impl Settings {
    pub fn validate(&self) -> Result<(), SettingsError> {
        let mut problems = Vec::new();
        if self.version != SETTINGS_VERSION {
            return Err(SettingsError::UnsupportedVersion(self.version));
        }
        if let Err(e) = self.engine_config().validate() {
            problems.push(e.to_string());
        }
        if !is_hex_colour(&self.overlay.accent) {
            problems.push(format!(
                "accent colour \"{}\" must look like #22D3EE",
                self.overlay.accent
            ));
        }
        if !(200..=10_000).contains(&self.overlay.fade_ms) {
            problems.push(format!(
                "overlay fade must be 200–10000 ms, got {}",
                self.overlay.fade_ms
            ));
        }
        if self.input.bindings.bindings.is_empty() && !self.input.bindings.relative_axis {
            problems.push("input bindings are empty".into());
        }
        if let Err(e) = self.picker_hotkey() {
            problems.push(format!("picker shortcut \"{}\": {e}", self.picker.hotkey));
        }
        if !(1000..=60_000).contains(&self.picker.auto_close_ms) {
            problems.push(format!(
                "picker auto-close must be 1000–60000 ms, got {}",
                self.picker.auto_close_ms
            ));
        }
        if !(200..=1000).contains(&self.picker.double_click_ms) {
            problems.push(format!(
                "double-click window must be 200–1000 ms, got {}",
                self.picker.double_click_ms
            ));
        }
        if !(1..=50).contains(&self.clipboard.history) {
            problems.push(format!(
                "clipboard history must keep 1–50 items, got {}",
                self.clipboard.history
            ));
        }
        if !(1..=512).contains(&self.clipboard.max_item_mb) {
            problems.push(format!(
                "clipboard item limit must be 1–512 MB, got {}",
                self.clipboard.max_item_mb
            ));
        }
        if self
            .launcher
            .iter()
            .any(|a| a.path.trim().is_empty() || a.name.trim().is_empty())
        {
            problems.push("a launcher app has an empty name or path".into());
        }
        if self.browsers.iter().any(|b| b.trim().is_empty()) {
            problems.push("browser list contains an empty name".into());
        }
        if problems.is_empty() {
            Ok(())
        } else {
            Err(SettingsError::Invalid(problems))
        }
    }

    pub fn engine_config(&self) -> EngineConfig {
        EngineConfig {
            modes: self
                .modes
                .iter()
                .map(|m| ModeConfig {
                    mode: m.mode,
                    enabled: m.enabled,
                    steps_per_action: m.steps_per_action,
                    click: m.click.unwrap_or(ClickAction::default_for(m.mode)),
                })
                .collect(),
            press_turn_opens_picker: self.picker.press_turn_opens,
            double_click_opens_picker: self.picker.double_press_opens,
            software_double_click: self.picker.software_double_click,
        }
    }

    pub fn picker_hotkey(&self) -> Result<Hotkey, crate::hotkey::HotkeyError> {
        self.picker.hotkey.parse()
    }

    /// Parse and validate. Checks the version before the full shape so a file from a newer
    /// build gets a clear message instead of a confusing field error.
    pub fn from_json(json: &str) -> Result<Settings, SettingsError> {
        let value: serde_json::Value =
            serde_json::from_str(json).map_err(|e| SettingsError::Malformed(e.to_string()))?;
        match value.get("version").and_then(|v| v.as_u64()) {
            Some(v) if v == SETTINGS_VERSION as u64 => {}
            Some(v) => {
                return Err(SettingsError::UnsupportedVersion(
                    v.min(u32::MAX as u64) as u32
                ))
            }
            None => return Err(SettingsError::Malformed("missing \"version\"".into())),
        }
        let mut settings: Settings =
            serde_json::from_value(value).map_err(|e| SettingsError::Malformed(e.to_string()))?;
        // Modes added in later versions appear (enabled) at the end of an older file's list.
        // An empty list stays empty so validation still rejects it.
        let known = !settings.modes.is_empty();
        for &mode in Mode::ALL.iter() {
            if known && !settings.modes.iter().any(|m| m.mode == mode) {
                settings.modes.push(ModeSettings {
                    mode,
                    enabled: true,
                    steps_per_action: 1,
                    click: Some(ClickAction::default_for(mode)),
                });
            }
        }
        settings.validate()?;
        Ok(settings)
    }

    pub fn to_json(&self) -> String {
        // Serializing plain structs cannot fail, so unwrap is acceptable here.
        serde_json::to_string_pretty(self).expect("settings serialize")
    }
}

fn is_hex_colour(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

#[derive(Debug)]
pub enum LoadOutcome {
    Loaded(Settings),
    /// No file yet; defaults returned (nothing written).
    Defaults(Settings),
    /// The file was unusable. It was moved to `backup` and defaults returned.
    Recovered {
        settings: Settings,
        backup: PathBuf,
        reason: SettingsError,
    },
}

impl LoadOutcome {
    pub fn settings(&self) -> &Settings {
        match self {
            LoadOutcome::Loaded(s) | LoadOutcome::Defaults(s) => s,
            LoadOutcome::Recovered { settings, .. } => settings,
        }
    }
}

pub fn load(path: &Path) -> io::Result<LoadOutcome> {
    let text = match fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            return Ok(LoadOutcome::Defaults(Settings::default()))
        }
        Err(e) if e.kind() == io::ErrorKind::InvalidData => {
            // Not UTF-8: treat as malformed.
            let backup = preserve(path)?;
            return Ok(LoadOutcome::Recovered {
                settings: Settings::default(),
                backup,
                reason: SettingsError::Malformed("file is not UTF-8 text".into()),
            });
        }
        Err(e) => return Err(e),
    };
    match Settings::from_json(&text) {
        Ok(s) => Ok(LoadOutcome::Loaded(s)),
        Err(reason) => {
            let backup = preserve(path)?;
            Ok(LoadOutcome::Recovered {
                settings: Settings::default(),
                backup,
                reason,
            })
        }
    }
}

/// Move an unusable settings file aside without overwriting an earlier backup.
fn preserve(path: &Path) -> io::Result<PathBuf> {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let base = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(SETTINGS_FILE)
        .to_string();
    let mut n = 0;
    loop {
        let name = if n == 0 {
            format!("{base}.bad-{secs}")
        } else {
            format!("{base}.bad-{secs}-{n}")
        };
        let candidate = path.with_file_name(name);
        if !candidate.exists() {
            fs::rename(path, &candidate)?;
            return Ok(candidate);
        }
        n += 1;
    }
}

#[derive(Debug)]
pub enum SaveError {
    Invalid(SettingsError),
    Io(io::Error),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Invalid(e) => write!(f, "{e}"),
            SaveError::Io(e) => write!(f, "could not save settings: {e}"),
        }
    }
}

impl std::error::Error for SaveError {}

impl From<io::Error> for SaveError {
    fn from(e: io::Error) -> Self {
        SaveError::Io(e)
    }
}

pub fn save(path: &Path, settings: &Settings) -> Result<(), SaveError> {
    settings.validate().map_err(SaveError::Invalid)?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(settings.to_json().as_bytes())?;
        f.sync_all()?;
    }
    // On Windows, std::fs::rename replaces an existing file (MoveFileEx with REPLACE_EXISTING).
    fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("knobtrac-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn defaults_are_valid_and_safe() {
        let s = Settings::default();
        s.validate().unwrap();
        assert!(!s.launch_at_login);
        assert_eq!(s.input.method, InputMethod::Simulated);
        assert_eq!(s.modes[0].mode, Mode::Volume);
    }

    #[test]
    fn round_trip() {
        let s = Settings::default();
        assert_eq!(Settings::from_json(&s.to_json()).unwrap(), s);
    }

    #[test]
    fn rejects_empty_mode_list_and_all_disabled() {
        let mut s = Settings::default();
        s.modes.clear();
        assert!(matches!(
            Settings::from_json(&s.to_json()),
            Err(SettingsError::Invalid(_))
        ));
        let mut s = Settings::default();
        for m in &mut s.modes {
            m.enabled = false;
        }
        assert!(matches!(s.validate(), Err(SettingsError::Invalid(_))));
    }

    #[test]
    fn rejects_bad_values() {
        let mut s = Settings::default();
        s.overlay.accent = "cyan".into();
        s.modes[1].steps_per_action = 0;
        match s.validate() {
            Err(SettingsError::Invalid(p)) => assert_eq!(p.len(), 2),
            other => panic!("expected two problems, got {other:?}"),
        }
    }

    #[test]
    fn picker_settings_validate_and_default_when_missing() {
        let mut s = Settings::default();
        s.picker.hotkey = "Q".into();
        assert!(matches!(s.validate(), Err(SettingsError::Invalid(_))));
        // A file written before picker settings existed still loads, with defaults.
        let mut v: serde_json::Value =
            serde_json::from_str(&Settings::default().to_json()).unwrap();
        v.as_object_mut().unwrap().remove("picker");
        for m in v["modes"].as_array_mut().unwrap() {
            m.as_object_mut().unwrap().remove("click");
        }
        let s = Settings::from_json(&v.to_string()).unwrap();
        assert_eq!(s.picker, PickerSettings::default());
        assert_eq!(s.engine_config().modes[0].click, ClickAction::Mute);
    }

    #[test]
    fn older_files_gain_new_modes_at_the_end() {
        let mut v: serde_json::Value =
            serde_json::from_str(&Settings::default().to_json()).unwrap();
        v["modes"].as_array_mut().unwrap().truncate(3);
        let s = Settings::from_json(&v.to_string()).unwrap();
        assert_eq!(s.modes.len(), Mode::ALL.len());
        assert_eq!(s.modes[3].mode, Mode::WindowSwitcher);
        assert_eq!(s.modes[6].click, Some(ClickAction::ToggleArrowAxis));
    }

    #[test]
    fn version_handling() {
        assert!(matches!(
            Settings::from_json(r#"{"version": 99}"#),
            Err(SettingsError::UnsupportedVersion(99))
        ));
        assert!(matches!(
            Settings::from_json(r#"{"modes": []}"#),
            Err(SettingsError::Malformed(_))
        ));
        assert!(matches!(
            Settings::from_json("not json"),
            Err(SettingsError::Malformed(_))
        ));
    }

    #[test]
    fn missing_file_gives_defaults_without_writing() {
        let d = temp_dir("missing");
        let p = d.join(SETTINGS_FILE);
        assert!(matches!(load(&p).unwrap(), LoadOutcome::Defaults(_)));
        assert!(!p.exists());
    }

    #[test]
    fn malformed_file_is_preserved() {
        let d = temp_dir("malformed");
        let p = d.join(SETTINGS_FILE);
        fs::write(&p, "{ oops").unwrap();
        let out = load(&p).unwrap();
        let LoadOutcome::Recovered { backup, .. } = out else {
            panic!("expected recovery")
        };
        assert_eq!(fs::read_to_string(&backup).unwrap(), "{ oops");
        assert!(!p.exists());
        // A second bad file in the same second gets its own backup name.
        fs::write(&p, "{ again").unwrap();
        let LoadOutcome::Recovered { backup: b2, .. } = load(&p).unwrap() else {
            panic!()
        };
        assert_ne!(backup, b2);
    }

    #[test]
    fn save_is_atomic_and_refuses_invalid() {
        let d = temp_dir("save");
        let p = d.join("nested").join(SETTINGS_FILE);
        let mut s = Settings::default();
        s.overlay.enabled = false;
        save(&p, &s).unwrap();
        assert!(!p.with_extension("json.tmp").exists());
        assert!(matches!(load(&p).unwrap(), LoadOutcome::Loaded(l) if l == s));
        let before = fs::read_to_string(&p).unwrap();
        s.modes.clear();
        assert!(matches!(save(&p, &s), Err(SaveError::Invalid(_))));
        assert_eq!(
            fs::read_to_string(&p).unwrap(),
            before,
            "invalid save must not touch the file"
        );
    }

    #[test]
    fn old_double_click_setting_becomes_the_software_option() {
        let old = r#"{"hotkey":"Ctrl+Alt+N","press_turn_opens":false,"auto_close_ms":5000,
            "double_click_opens":true,"double_click_ms":450}"#;
        let p: PickerSettings = serde_json::from_str(old).unwrap();
        assert!(p.software_double_click);
        assert!(p.double_press_opens, "new option defaults to on");
    }
}
