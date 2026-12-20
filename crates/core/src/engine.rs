//! The mode state machine.
//!
//! Feed it an [`Input`] plus a [`Context`] describing the foreground window, and it returns what
//! *should* happen as a list of [`Output`]s. It never touches the OS, so tests can drive it
//! directly and the simulator can print a dry-run log.
//!
//! Two states matter:
//! * **Picker closed:** turns act in the current mode; a click runs that mode's [`ClickAction`].
//! * **Picker open** (opened by the hotkey, or press-and-turn if enabled): turns move the
//!   highlight, a click selects the highlighted mode, nothing else happens.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::mode::Mode;

/// A normalized dial input. Positive steps are clockwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Input {
    Click,
    Turn(i32),
    /// Turning while the knob is held down.
    PressTurn(i32),
    /// The picker hotkey.
    TogglePicker,
    /// The picker timed out or should close without a choice.
    ClosePicker,
    /// A mode chosen directly, e.g. by clicking it in the picker.
    Pick(Mode),
    /// A double press. Usually seen as the knob switching its built-in layer (see
    /// `controller`), or two clicks within the software window (see `clicks::ClickResolver`).
    DoubleClick,
    /// A list overlay (clipboard, launcher) timed out.
    CloseList,
}

/// What kind of window has focus. The OS layer works this out; the engine only reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Foreground {
    Browser,
    Other,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Context {
    pub foreground: Foreground,
}

impl Context {
    pub fn browser() -> Self {
        Context {
            foreground: Foreground::Browser,
        }
    }
    pub fn other() -> Self {
        Context {
            foreground: Foreground::Other,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabDirection {
    /// Ctrl+Shift+Tab
    Previous,
    /// Ctrl+Tab
    Next,
}

/// What a knob click does while the picker is closed. Set per mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClickAction {
    Nothing,
    Mute,
    PlayPause,
    /// Ctrl+T (browsers only)
    NewTab,
    /// Ctrl+Shift+T (browsers only)
    ReopenTab,
    /// Home key
    JumpTop,
    /// End key
    JumpBottom,
    MiddleClick,
    /// The original behaviour: move to the next mode.
    NextMode,
    /// Window switcher: jump to the highlighted window, or open Task View if not switching.
    SelectWindow,
    /// Brightness: dim to 10%, click again to restore.
    ToggleDim,
    /// Ctrl+S
    Save,
    /// Arrow keys: switch between up/down and left/right.
    ToggleArrowAxis,
    /// Enter key
    Enter,
}

impl ClickAction {
    pub const ALL: [ClickAction; 14] = [
        ClickAction::Nothing,
        ClickAction::Mute,
        ClickAction::PlayPause,
        ClickAction::NewTab,
        ClickAction::ReopenTab,
        ClickAction::JumpTop,
        ClickAction::JumpBottom,
        ClickAction::MiddleClick,
        ClickAction::NextMode,
        ClickAction::SelectWindow,
        ClickAction::ToggleDim,
        ClickAction::Save,
        ClickAction::ToggleArrowAxis,
        ClickAction::Enter,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ClickAction::Nothing => "Nothing",
            ClickAction::Mute => "Mute",
            ClickAction::PlayPause => "Play / Pause",
            ClickAction::NewTab => "New tab",
            ClickAction::ReopenTab => "Reopen closed tab",
            ClickAction::JumpTop => "Jump to top",
            ClickAction::JumpBottom => "Jump to bottom",
            ClickAction::MiddleClick => "Middle click",
            ClickAction::NextMode => "Next mode",
            ClickAction::SelectWindow => "Select window",
            ClickAction::ToggleDim => "Dim / restore",
            ClickAction::Save => "Save",
            ClickAction::ToggleArrowAxis => "Switch arrow direction",
            ClickAction::Enter => "Enter",
        }
    }

    fn needs_browser(self) -> bool {
        matches!(self, ClickAction::NewTab | ClickAction::ReopenTab)
    }

    /// The default click for each mode.
    pub fn default_for(mode: Mode) -> ClickAction {
        match mode {
            Mode::Volume => ClickAction::Mute,
            Mode::BrowserTabs => ClickAction::NewTab,
            Mode::Scroll => ClickAction::JumpTop,
            Mode::WindowSwitcher => ClickAction::SelectWindow,
            Mode::Brightness => ClickAction::ToggleDim,
            // Nothing by default so a stray click can never change a document.
            Mode::UndoRedo => ClickAction::Nothing,
            Mode::Arrows => ClickAction::ToggleArrowAxis,
            // List modes handle clicks themselves (open, launch, paste).
            Mode::Clipboard | Mode::Launcher => ClickAction::Nothing,
        }
    }
}

/// An action request for the OS layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Positive raises the system volume. One unit = one volume step.
    AdjustVolume(i32),
    /// Switch `count` tabs in the foreground browser.
    SwitchTab { direction: TabDirection, count: u32 },
    /// Positive scrolls down. One unit = one wheel notch.
    Scroll(i32),
    /// Alt+Tab style: positive = next window. The OS layer holds Alt until a click or a pause.
    SwitchWindow(i32),
    /// Positive = brighter. One unit = one brightness step.
    Brightness(i32),
    /// Positive = redo (Ctrl+Y), negative = undo (Ctrl+Z). One unit = one step.
    History(i32),
    /// Press an arrow key `count` times.
    Arrow { key: ArrowKey, count: u32 },
    /// A click action. Never `Nothing`, `NextMode` or `ToggleArrowAxis`; the engine handles those.
    Click(ClickAction),
    /// Put the highlighted clipboard entry back on the clipboard and paste it (Ctrl+V).
    ClipboardPaste,
    /// Start the highlighted launcher app.
    LaunchSelected,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArrowKey {
    Up,
    Down,
    Left,
    Right,
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Action::AdjustVolume(n) if n > 0 => write!(f, "Raise volume ×{n}"),
            Action::AdjustVolume(n) => write!(f, "Lower volume ×{}", n.unsigned_abs()),
            Action::SwitchTab {
                direction: TabDirection::Next,
                count,
            } => write!(f, "Ctrl+Tab ×{count}"),
            Action::SwitchTab {
                direction: TabDirection::Previous,
                count,
            } => {
                write!(f, "Ctrl+Shift+Tab ×{count}")
            }
            Action::Scroll(n) if n > 0 => write!(f, "Scroll down ×{n}"),
            Action::Scroll(n) => write!(f, "Scroll up ×{}", n.unsigned_abs()),
            Action::SwitchWindow(n) if n > 0 => write!(f, "Next window ×{n}"),
            Action::SwitchWindow(n) => write!(f, "Previous window ×{}", n.unsigned_abs()),
            Action::Brightness(n) if n > 0 => write!(f, "Brighter ×{n}"),
            Action::Brightness(n) => write!(f, "Dimmer ×{}", n.unsigned_abs()),
            Action::History(n) if n > 0 => write!(f, "Redo ×{n}"),
            Action::History(n) => write!(f, "Undo ×{}", n.unsigned_abs()),
            Action::Arrow { key, count } => write!(f, "{key:?} arrow ×{count}"),
            Action::Click(a) => write!(f, "{}", a.label()),
            Action::ClipboardPaste => write!(f, "Paste from history"),
            Action::LaunchSelected => write!(f, "Launch app"),
        }
    }
}

/// A message for the overlay that is not a mode change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Notice {
    /// A browser-only action was requested while a non-browser window had focus. Nothing was sent.
    FocusBrowser,
    /// Arrow keys now send up/down.
    ArrowsVertical,
    /// Arrow keys now send left/right.
    ArrowsHorizontal,
}

impl Notice {
    pub fn message(self) -> &'static str {
        match self {
            Notice::FocusBrowser => "Focus a browser",
            Notice::ArrowsVertical => "Up / Down",
            Notice::ArrowsHorizontal => "Left / Right",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickerEvent {
    Opened { highlight: Mode },
    Moved { highlight: Mode },
    Closed,
}

/// Modes that browse a list in an overlay. The OS layer owns the items and the highlight;
/// the engine only says when the list opens, moves and closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListKind {
    Clipboard,
    Launcher,
}

impl ListKind {
    pub fn for_mode(mode: Mode) -> Option<ListKind> {
        match mode {
            Mode::Clipboard => Some(ListKind::Clipboard),
            Mode::Launcher => Some(ListKind::Launcher),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListEvent {
    Opened(ListKind),
    /// Move the highlight one place; positive = down the list (older clip / next app).
    Moved(ListKind, i32),
    Closed(ListKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// `from` may equal `to` when the user re-selects the current mode in the picker.
    ModeChanged {
        from: Mode,
        to: Mode,
    },
    Action(Action),
    Notice(Notice),
    Picker(PickerEvent),
    List(ListEvent),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModeConfig {
    pub mode: Mode,
    pub enabled: bool,
    /// How many normalized steps make one action. 1 = every step acts.
    pub steps_per_action: u32,
    pub click: ClickAction,
}

impl ModeConfig {
    pub fn new(mode: Mode) -> Self {
        ModeConfig {
            mode,
            enabled: true,
            steps_per_action: 1,
            click: ClickAction::default_for(mode),
        }
    }
}

/// Modes in picker order. Disabled modes are skipped but keep their place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineConfig {
    pub modes: Vec<ModeConfig>,
    /// Press-and-turn opens the picker (for setups without a keyboard).
    pub press_turn_opens_picker: bool,
    /// A knob double press opens the picker (and closes it again).
    pub double_click_opens_picker: bool,
    /// Also detect double-clicks from two separate clicks. Costs single-click latency (see
    /// `clicks`), so it's off by default: knobs like the AIMOS do their own double press.
    pub software_double_click: bool,
}

pub const MAX_STEPS_PER_ACTION: u32 = 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    NoModes,
    NoEnabledModes,
    DuplicateMode(Mode),
    InvalidSensitivity { mode: Mode, value: u32 },
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::NoModes => write!(f, "the mode list is empty"),
            ConfigError::NoEnabledModes => write!(f, "at least one mode must be enabled"),
            ConfigError::DuplicateMode(m) => write!(f, "mode \"{m}\" appears more than once"),
            ConfigError::InvalidSensitivity { mode, value } => write!(
                f,
                "steps per action for \"{mode}\" must be 1–{MAX_STEPS_PER_ACTION}, got {value}"
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Default for EngineConfig {
    fn default() -> Self {
        EngineConfig {
            modes: Mode::ALL.iter().map(|&m| ModeConfig::new(m)).collect(),
            press_turn_opens_picker: false,
            double_click_opens_picker: true,
            software_double_click: false,
        }
    }
}

impl EngineConfig {
    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.modes.is_empty() {
            return Err(ConfigError::NoModes);
        }
        let mut seen = Vec::new();
        for m in &self.modes {
            if seen.contains(&m.mode) {
                return Err(ConfigError::DuplicateMode(m.mode));
            }
            seen.push(m.mode);
            if m.steps_per_action == 0 || m.steps_per_action > MAX_STEPS_PER_ACTION {
                return Err(ConfigError::InvalidSensitivity {
                    mode: m.mode,
                    value: m.steps_per_action,
                });
            }
        }
        if !self.modes.iter().any(|m| m.enabled) {
            return Err(ConfigError::NoEnabledModes);
        }
        Ok(())
    }

    pub fn enabled_modes(&self) -> Vec<Mode> {
        self.modes
            .iter()
            .filter(|m| m.enabled)
            .map(|m| m.mode)
            .collect()
    }

    fn mode_config(&self, mode: Mode) -> Option<&ModeConfig> {
        self.modes.iter().find(|m| m.mode == mode)
    }
}

/// Inputs larger than this in one report are clamped. A real detent is 1; this only guards
/// against a corrupt report turning into hundreds of tab switches.
pub const MAX_STEPS_PER_INPUT: i32 = 64;

#[derive(Debug, Clone)]
pub struct Engine {
    config: EngineConfig,
    current: Mode,
    /// Steps collected towards the next action when `steps_per_action > 1`.
    remainder: i32,
    paused: bool,
    /// `Some(highlighted mode)` while the picker is open.
    picker: Option<Mode>,
    /// Arrow-keys mode sends left/right instead of up/down.
    arrows_horizontal: bool,
    /// The clipboard or launcher list overlay, while it's open.
    list: Option<ListKind>,
}

impl Engine {
    /// Rust note: returning `Result` instead of panicking forces the caller to deal with a
    /// bad config. The `?` operator is the short way to pass the error upward.
    pub fn new(config: EngineConfig) -> Result<Self, ConfigError> {
        config.validate()?;
        let current = config.enabled_modes()[0];
        Ok(Engine {
            config,
            current,
            remainder: 0,
            paused: false,
            picker: None,
            arrows_horizontal: false,
            list: None,
        })
    }

    pub fn mode(&self) -> Mode {
        self.current
    }

    pub fn config(&self) -> &EngineConfig {
        &self.config
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn picker(&self) -> Option<Mode> {
        self.picker
    }

    /// While paused every input is ignored and the picker is closed. The OS layer must also
    /// release interception so the knob behaves exactly as it did before knobTrac.
    pub fn pause(&mut self) -> Vec<Output> {
        self.paused = true;
        self.remainder = 0;
        let mut out = self.close_list();
        out.extend(self.close_picker());
        out
    }

    pub fn list(&self) -> Option<ListKind> {
        self.list
    }

    /// Should knob clicks go through software double-click detection right now? Only when
    /// it's switched on, because detection delays every single click.
    pub fn wants_double_click(&self) -> bool {
        !self.paused && self.config.double_click_opens_picker && self.config.software_double_click
    }

    pub fn resume(&mut self) {
        self.paused = false;
    }

    /// Back to the first enabled mode, unpaused, picker closed.
    pub fn reset(&mut self) -> Vec<Output> {
        self.paused = false;
        self.remainder = 0;
        let mut out = self.close_list();
        out.extend(self.close_picker());
        let first = self.config.enabled_modes()[0];
        out.extend(self.switch_to(first));
        out
    }

    /// Apply new settings. Keeps the current mode if it is still enabled.
    pub fn set_config(&mut self, config: EngineConfig) -> Result<Vec<Output>, ConfigError> {
        config.validate()?;
        self.config = config;
        self.remainder = 0;
        let mut out = self.close_list();
        out.extend(self.close_picker());
        let enabled = self.config.enabled_modes();
        if !enabled.contains(&self.current) {
            out.extend(self.switch_to(enabled[0]));
        }
        Ok(out)
    }

    pub fn handle(&mut self, input: Input, ctx: Context) -> Vec<Output> {
        if self.paused {
            return Vec::new();
        }
        if self.picker.is_some() {
            return self.handle_picker(input);
        }
        if let Some(kind) = self.list {
            return self.handle_list(kind, input);
        }
        let list_mode = ListKind::for_mode(self.current);
        match input {
            // In list modes, the first click or turn opens the list.
            Input::Click | Input::Turn(_) if list_mode.is_some() && input != Input::Turn(0) => {
                self.open_list(list_mode.expect("checked"))
            }
            Input::Click => self.click(ctx),
            Input::DoubleClick if self.config.double_click_opens_picker => self.open_picker(),
            // The knob swallowed both presses itself, so there are no clicks to replay.
            Input::DoubleClick => Vec::new(),
            Input::CloseList => Vec::new(),
            Input::Turn(0) | Input::PressTurn(0) => Vec::new(),
            Input::Turn(steps) => {
                self.turn(steps.clamp(-MAX_STEPS_PER_INPUT, MAX_STEPS_PER_INPUT), ctx)
            }
            Input::PressTurn(_) if self.config.press_turn_opens_picker => self.open_picker(),
            Input::PressTurn(_) => Vec::new(),
            Input::TogglePicker => self.open_picker(),
            Input::ClosePicker => Vec::new(),
            Input::Pick(m) => self.select(m),
        }
    }

    fn handle_picker(&mut self, input: Input) -> Vec<Output> {
        match input {
            Input::Turn(n) | Input::PressTurn(n) if n != 0 => self.move_highlight(n),
            Input::Turn(_) | Input::PressTurn(_) => Vec::new(),
            Input::Click => {
                let m = self.picker.unwrap_or(self.current);
                self.select(m)
            }
            Input::Pick(m) => self.select(m),
            Input::TogglePicker | Input::ClosePicker | Input::DoubleClick => self.close_picker(),
            Input::CloseList => Vec::new(),
        }
    }

    fn handle_list(&mut self, kind: ListKind, input: Input) -> Vec<Output> {
        match input {
            Input::Turn(0) | Input::PressTurn(0) => Vec::new(),
            Input::Turn(n) => vec![Output::List(ListEvent::Moved(kind, n.signum()))],
            Input::PressTurn(_) if !self.config.press_turn_opens_picker => Vec::new(),
            Input::PressTurn(_) | Input::TogglePicker => {
                let mut out = self.close_list();
                out.extend(self.open_picker());
                out
            }
            // A click uses the highlighted entry: paste it, or launch it.
            Input::Click => {
                let action = match kind {
                    ListKind::Clipboard => Action::ClipboardPaste,
                    ListKind::Launcher => Action::LaunchSelected,
                };
                let mut out = vec![Output::Action(action)];
                out.extend(self.close_list());
                out
            }
            // A double press leaves the list without using it, and opens the picker if that
            // option is on.
            Input::DoubleClick => {
                let mut out = self.close_list();
                if self.config.double_click_opens_picker {
                    out.extend(self.open_picker());
                }
                out
            }
            Input::CloseList | Input::ClosePicker => self.close_list(),
            Input::Pick(m) => self.select(m),
        }
    }

    fn open_list(&mut self, kind: ListKind) -> Vec<Output> {
        self.remainder = 0;
        self.list = Some(kind);
        vec![Output::List(ListEvent::Opened(kind))]
    }

    fn close_list(&mut self) -> Vec<Output> {
        match self.list.take() {
            Some(kind) => vec![Output::List(ListEvent::Closed(kind))],
            None => Vec::new(),
        }
    }

    fn open_picker(&mut self) -> Vec<Output> {
        self.remainder = 0;
        self.picker = Some(self.current);
        vec![Output::Picker(PickerEvent::Opened {
            highlight: self.current,
        })]
    }

    fn close_picker(&mut self) -> Vec<Output> {
        if self.picker.take().is_some() {
            vec![Output::Picker(PickerEvent::Closed)]
        } else {
            Vec::new()
        }
    }

    fn move_highlight(&mut self, steps: i32) -> Vec<Output> {
        let enabled = self.config.enabled_modes();
        let len = enabled.len() as i32;
        let at = self
            .picker
            .and_then(|h| enabled.iter().position(|&m| m == h))
            .unwrap_or(0) as i32;
        // rem_euclid keeps the index positive when stepping backwards past the start.
        let next = enabled[(at + steps.signum()).rem_euclid(len) as usize];
        self.picker = Some(next);
        vec![Output::Picker(PickerEvent::Moved { highlight: next })]
    }

    /// Choose a mode (from the picker or directly). Disabled modes are ignored.
    fn select(&mut self, m: Mode) -> Vec<Output> {
        if !self.config.enabled_modes().contains(&m) {
            return Vec::new();
        }
        let mut out = self.close_list();
        out.extend(self.close_picker());
        let from = self.current;
        self.current = m;
        self.remainder = 0;
        out.push(Output::ModeChanged { from, to: m });
        out
    }

    fn switch_to(&mut self, to: Mode) -> Option<Output> {
        self.remainder = 0;
        if to == self.current {
            return None;
        }
        let from = self.current;
        self.current = to;
        Some(Output::ModeChanged { from, to })
    }

    fn click(&mut self, ctx: Context) -> Vec<Output> {
        let action = self
            .config
            .mode_config(self.current)
            .map(|m| m.click)
            .unwrap_or(ClickAction::Nothing);
        match action {
            ClickAction::Nothing => Vec::new(),
            ClickAction::NextMode => {
                let enabled = self.config.enabled_modes();
                let idx = enabled.iter().position(|&m| m == self.current).unwrap_or(0);
                self.switch_to(enabled[(idx + 1) % enabled.len()])
                    .into_iter()
                    .collect()
            }
            ClickAction::ToggleArrowAxis => {
                self.arrows_horizontal = !self.arrows_horizontal;
                vec![Output::Notice(if self.arrows_horizontal {
                    Notice::ArrowsHorizontal
                } else {
                    Notice::ArrowsVertical
                })]
            }
            a if a.needs_browser() && ctx.foreground != Foreground::Browser => {
                vec![Output::Notice(Notice::FocusBrowser)]
            }
            a => vec![Output::Action(Action::Click(a))],
        }
    }

    fn turn(&mut self, steps: i32, ctx: Context) -> Vec<Output> {
        let per_action = self
            .config
            .mode_config(self.current)
            .map(|m| m.steps_per_action as i32)
            .unwrap_or(1);
        self.remainder += steps;
        // Integer division truncates toward zero, so -3 / 2 == -1 with -1 left over.
        let units = self.remainder / per_action;
        self.remainder -= units * per_action;
        if units == 0 {
            return Vec::new();
        }
        let action = match self.current {
            Mode::Volume => Action::AdjustVolume(units),
            Mode::Scroll => Action::Scroll(units),
            Mode::BrowserTabs => {
                if ctx.foreground != Foreground::Browser {
                    return vec![Output::Notice(Notice::FocusBrowser)];
                }
                let direction = if units > 0 {
                    TabDirection::Next
                } else {
                    TabDirection::Previous
                };
                Action::SwitchTab {
                    direction,
                    count: units.unsigned_abs(),
                }
            }
            Mode::WindowSwitcher => Action::SwitchWindow(units),
            Mode::Brightness => Action::Brightness(units),
            Mode::UndoRedo => Action::History(units),
            // List modes never reach here: their turns go to the list overlay.
            Mode::Clipboard | Mode::Launcher => return Vec::new(),
            Mode::Arrows => {
                let key = match (self.arrows_horizontal, units > 0) {
                    (false, true) => ArrowKey::Down,
                    (false, false) => ArrowKey::Up,
                    (true, true) => ArrowKey::Right,
                    (true, false) => ArrowKey::Left,
                };
                Action::Arrow {
                    key,
                    count: units.unsigned_abs(),
                }
            }
        };
        vec![Output::Action(action)]
    }
}

/// Decide whether the foreground process is a supported browser.
/// `exe` is a file name or full path, e.g. `C:\...\chrome.exe`. Matching ignores case.
pub fn classify_foreground(exe: Option<&str>, browsers: &[String]) -> Foreground {
    let Some(exe) = exe else {
        return Foreground::Unknown;
    };
    let file = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
    if browsers.iter().any(|b| b.eq_ignore_ascii_case(file)) {
        Foreground::Browser
    } else {
        Foreground::Other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine() -> Engine {
        Engine::new(EngineConfig::default()).unwrap()
    }

    fn config(modes: &[(Mode, bool, u32)]) -> EngineConfig {
        EngineConfig {
            modes: modes
                .iter()
                .map(|&(mode, enabled, steps_per_action)| ModeConfig {
                    mode,
                    enabled,
                    steps_per_action,
                    click: ClickAction::default_for(mode),
                })
                .collect(),
            press_turn_opens_picker: false,
            double_click_opens_picker: false,
            software_double_click: false,
        }
    }

    fn cycling(modes: &[(Mode, bool, u32)]) -> EngineConfig {
        let mut c = config(modes);
        for m in &mut c.modes {
            m.click = ClickAction::NextMode;
        }
        c
    }

    const B: Context = Context {
        foreground: Foreground::Browser,
    };
    const O: Context = Context {
        foreground: Foreground::Other,
    };

    #[test]
    fn starts_in_volume() {
        assert_eq!(engine().mode(), Mode::Volume);
    }

    #[test]
    fn default_clicks_run_the_mode_action() {
        let mut e = engine();
        assert_eq!(
            e.handle(Input::Click, O),
            vec![Output::Action(Action::Click(ClickAction::Mute))]
        );
        e.handle(Input::Pick(Mode::BrowserTabs), O);
        assert_eq!(
            e.handle(Input::Click, B),
            vec![Output::Action(Action::Click(ClickAction::NewTab))]
        );
        assert_eq!(
            e.handle(Input::Click, O),
            vec![Output::Notice(Notice::FocusBrowser)]
        );
        e.handle(Input::Pick(Mode::Scroll), O);
        assert_eq!(
            e.handle(Input::Click, O),
            vec![Output::Action(Action::Click(ClickAction::JumpTop))]
        );
    }

    #[test]
    fn next_mode_click_order_and_wraparound() {
        let mut e = Engine::new(cycling(&[
            (Mode::Volume, true, 1),
            (Mode::BrowserTabs, true, 1),
            (Mode::Scroll, true, 1),
        ]))
        .unwrap();
        assert_eq!(
            e.handle(Input::Click, O),
            vec![Output::ModeChanged {
                from: Mode::Volume,
                to: Mode::BrowserTabs
            }]
        );
        assert_eq!(
            e.handle(Input::Click, O),
            vec![Output::ModeChanged {
                from: Mode::BrowserTabs,
                to: Mode::Scroll
            }]
        );
        assert_eq!(
            e.handle(Input::Click, O),
            vec![Output::ModeChanged {
                from: Mode::Scroll,
                to: Mode::Volume
            }]
        );
    }

    #[test]
    fn next_mode_skips_disabled_and_single_mode_does_nothing() {
        let mut e = Engine::new(cycling(&[
            (Mode::Volume, true, 1),
            (Mode::BrowserTabs, false, 1),
            (Mode::Scroll, true, 1),
        ]))
        .unwrap();
        e.handle(Input::Click, O);
        assert_eq!(e.mode(), Mode::Scroll);
        let mut e = Engine::new(cycling(&[
            (Mode::Volume, false, 1),
            (Mode::Scroll, true, 1),
        ]))
        .unwrap();
        assert!(e.handle(Input::Click, O).is_empty());
    }

    #[test]
    fn picker_wraps_through_all_default_modes() {
        let mut e = engine();
        e.handle(Input::TogglePicker, O);
        for _ in 0..Mode::ALL.len() {
            e.handle(Input::Turn(1), O);
        }
        assert_eq!(e.picker(), Some(Mode::Volume));
        e.handle(Input::Turn(-1), O);
        assert_eq!(e.picker(), Some(*Mode::ALL.last().unwrap()));
    }

    #[test]
    fn picker_open_navigate_select() {
        let mut e = Engine::new(config(&[
            (Mode::Volume, true, 1),
            (Mode::BrowserTabs, true, 1),
            (Mode::Scroll, true, 1),
        ]))
        .unwrap();
        assert_eq!(
            e.handle(Input::TogglePicker, O),
            vec![Output::Picker(PickerEvent::Opened {
                highlight: Mode::Volume
            })]
        );
        assert_eq!(
            e.handle(Input::Turn(1), O),
            vec![Output::Picker(PickerEvent::Moved {
                highlight: Mode::BrowserTabs
            })]
        );
        assert_eq!(
            e.handle(Input::Turn(1), O),
            vec![Output::Picker(PickerEvent::Moved {
                highlight: Mode::Scroll
            })]
        );
        assert_eq!(
            e.handle(Input::Turn(1), O),
            vec![Output::Picker(PickerEvent::Moved {
                highlight: Mode::Volume
            })],
            "wraps"
        );
        assert_eq!(
            e.handle(Input::Turn(-1), O),
            vec![Output::Picker(PickerEvent::Moved {
                highlight: Mode::Scroll
            })],
            "wraps back"
        );
        assert_eq!(
            e.handle(Input::Click, O),
            vec![
                Output::Picker(PickerEvent::Closed),
                Output::ModeChanged {
                    from: Mode::Volume,
                    to: Mode::Scroll
                }
            ]
        );
        assert_eq!(e.mode(), Mode::Scroll);
        assert_eq!(e.picker(), None);
    }

    #[test]
    fn picker_moves_one_place_per_report_even_on_fast_turns() {
        let mut e = engine();
        e.handle(Input::TogglePicker, O);
        assert_eq!(
            e.handle(Input::Turn(5), O),
            vec![Output::Picker(PickerEvent::Moved {
                highlight: Mode::BrowserTabs
            })]
        );
    }

    #[test]
    fn picker_skips_disabled_modes() {
        let mut e = Engine::new(config(&[
            (Mode::Volume, true, 1),
            (Mode::BrowserTabs, false, 1),
            (Mode::Scroll, true, 1),
        ]))
        .unwrap();
        e.handle(Input::TogglePicker, O);
        assert_eq!(
            e.handle(Input::Turn(1), O),
            vec![Output::Picker(PickerEvent::Moved {
                highlight: Mode::Scroll
            })]
        );
        assert!(
            e.handle(Input::Pick(Mode::BrowserTabs), O).is_empty(),
            "disabled modes can't be picked"
        );
    }

    #[test]
    fn picker_toggle_and_close_cancel_without_change() {
        let mut e = engine();
        e.handle(Input::TogglePicker, O);
        e.handle(Input::Turn(1), O);
        assert_eq!(
            e.handle(Input::TogglePicker, O),
            vec![Output::Picker(PickerEvent::Closed)]
        );
        assert_eq!(e.mode(), Mode::Volume);
        e.handle(Input::TogglePicker, O);
        assert_eq!(
            e.handle(Input::ClosePicker, O),
            vec![Output::Picker(PickerEvent::Closed)]
        );
        assert!(e.handle(Input::ClosePicker, O).is_empty());
    }

    #[test]
    fn picker_mouse_pick_and_reselect_current() {
        let mut e = engine();
        e.handle(Input::TogglePicker, O);
        assert_eq!(
            e.handle(Input::Pick(Mode::Volume), O),
            vec![
                Output::Picker(PickerEvent::Closed),
                Output::ModeChanged {
                    from: Mode::Volume,
                    to: Mode::Volume
                }
            ]
        );
    }

    #[test]
    fn turns_never_act_while_picker_is_open() {
        let mut e = engine();
        e.handle(Input::TogglePicker, O);
        let out = e.handle(Input::Turn(1), B);
        assert!(!out.iter().any(|o| matches!(o, Output::Action(_))));
    }

    #[test]
    fn press_turn_opener_is_opt_in() {
        let mut e = engine();
        assert!(e.handle(Input::PressTurn(1), O).is_empty());
        let mut e = Engine::new(EngineConfig {
            press_turn_opens_picker: true,
            ..Default::default()
        })
        .unwrap();
        assert_eq!(
            e.handle(Input::PressTurn(1), O),
            vec![Output::Picker(PickerEvent::Opened {
                highlight: Mode::Volume
            })]
        );
        assert_eq!(
            e.handle(Input::PressTurn(1), O),
            vec![Output::Picker(PickerEvent::Moved {
                highlight: Mode::BrowserTabs
            })]
        );
        assert_eq!(
            e.handle(Input::Turn(1), O),
            vec![Output::Picker(PickerEvent::Moved {
                highlight: Mode::Scroll
            })]
        );
    }

    #[test]
    fn directions_per_mode() {
        let mut e = engine();
        assert_eq!(
            e.handle(Input::Turn(1), B),
            vec![Output::Action(Action::AdjustVolume(1))]
        );
        assert_eq!(
            e.handle(Input::Turn(-1), B),
            vec![Output::Action(Action::AdjustVolume(-1))]
        );
        e.handle(Input::Pick(Mode::BrowserTabs), B);
        assert_eq!(
            e.handle(Input::Turn(1), B),
            vec![Output::Action(Action::SwitchTab {
                direction: TabDirection::Next,
                count: 1
            })]
        );
        assert_eq!(
            e.handle(Input::Turn(-1), B),
            vec![Output::Action(Action::SwitchTab {
                direction: TabDirection::Previous,
                count: 1
            })]
        );
        e.handle(Input::Pick(Mode::Scroll), B);
        assert_eq!(
            e.handle(Input::Turn(1), B),
            vec![Output::Action(Action::Scroll(1))]
        );
        assert_eq!(
            e.handle(Input::Turn(-1), B),
            vec![Output::Action(Action::Scroll(-1))]
        );
    }

    #[test]
    fn tabs_need_a_browser() {
        let mut e = engine();
        e.handle(Input::Pick(Mode::BrowserTabs), O);
        assert_eq!(
            e.handle(Input::Turn(1), O),
            vec![Output::Notice(Notice::FocusBrowser)]
        );
        assert_eq!(
            e.handle(
                Input::Turn(1),
                Context {
                    foreground: Foreground::Unknown
                }
            ),
            vec![Output::Notice(Notice::FocusBrowser)]
        );
    }

    #[test]
    fn sensitivity_accumulates_and_resets_on_mode_change() {
        let mut e =
            Engine::new(config(&[(Mode::Volume, true, 1), (Mode::Scroll, true, 3)])).unwrap();
        e.handle(Input::Pick(Mode::Scroll), O);
        assert!(e.handle(Input::Turn(1), O).is_empty());
        assert!(e.handle(Input::Turn(1), O).is_empty());
        assert_eq!(
            e.handle(Input::Turn(1), O),
            vec![Output::Action(Action::Scroll(1))]
        );
        e.handle(Input::Turn(2), O); // 2 pending
        e.handle(Input::TogglePicker, O); // opening the picker discards them
        e.handle(Input::TogglePicker, O);
        assert!(e.handle(Input::Turn(1), O).is_empty());
    }

    #[test]
    fn reversing_direction_cancels_pending_steps() {
        let mut e = Engine::new(config(&[(Mode::Scroll, true, 2)])).unwrap();
        assert!(e.handle(Input::Turn(1), O).is_empty());
        assert!(e.handle(Input::Turn(-1), O).is_empty());
        assert!(e.handle(Input::Turn(-1), O).is_empty());
        assert_eq!(
            e.handle(Input::Turn(-1), O),
            vec![Output::Action(Action::Scroll(-1))]
        );
    }

    #[test]
    fn huge_reports_are_clamped() {
        let mut e = engine();
        assert_eq!(
            e.handle(Input::Turn(10_000), O),
            vec![Output::Action(Action::AdjustVolume(MAX_STEPS_PER_INPUT))]
        );
    }

    #[test]
    fn pause_closes_picker_ignores_everything_and_resume_restores() {
        let mut e = engine();
        e.handle(Input::TogglePicker, O);
        assert_eq!(e.pause(), vec![Output::Picker(PickerEvent::Closed)]);
        assert!(e.handle(Input::Click, O).is_empty());
        assert!(e.handle(Input::TogglePicker, O).is_empty());
        assert!(e.handle(Input::Turn(3), O).is_empty());
        e.resume();
        assert_eq!(e.handle(Input::Click, O).len(), 1);
    }

    #[test]
    fn reset_returns_to_first_mode() {
        let mut e = engine();
        e.handle(Input::Pick(Mode::BrowserTabs), O);
        e.pause();
        assert_eq!(
            e.reset(),
            vec![Output::ModeChanged {
                from: Mode::BrowserTabs,
                to: Mode::Volume
            }]
        );
        assert!(!e.is_paused());
    }

    #[test]
    fn set_config_moves_off_a_disabled_mode() {
        let mut e = engine();
        e.handle(Input::Pick(Mode::BrowserTabs), O);
        let out = e
            .set_config(config(&[
                (Mode::Volume, true, 1),
                (Mode::BrowserTabs, false, 1),
                (Mode::Scroll, true, 1),
            ]))
            .unwrap();
        assert_eq!(
            out,
            vec![Output::ModeChanged {
                from: Mode::BrowserTabs,
                to: Mode::Volume
            }]
        );
    }

    #[test]
    fn invalid_configs_are_rejected() {
        assert_eq!(Engine::new(config(&[])).unwrap_err(), ConfigError::NoModes);
        assert_eq!(
            Engine::new(config(&[(Mode::Volume, false, 1)])).unwrap_err(),
            ConfigError::NoEnabledModes
        );
        assert_eq!(
            Engine::new(config(&[(Mode::Volume, true, 1), (Mode::Volume, true, 1)])).unwrap_err(),
            ConfigError::DuplicateMode(Mode::Volume)
        );
        assert!(matches!(
            Engine::new(config(&[(Mode::Volume, true, 0)])),
            Err(ConfigError::InvalidSensitivity { .. })
        ));
        assert!(matches!(
            Engine::new(config(&[(Mode::Volume, true, 21)])),
            Err(ConfigError::InvalidSensitivity { .. })
        ));
        let mut e = engine();
        assert!(e.set_config(config(&[])).is_err());
        assert_eq!(e.config(), &EngineConfig::default());
    }

    #[test]
    fn new_modes_turn_actions() {
        let mut e = engine();
        e.handle(Input::Pick(Mode::WindowSwitcher), O);
        assert_eq!(
            e.handle(Input::Turn(1), O),
            vec![Output::Action(Action::SwitchWindow(1))]
        );
        assert_eq!(
            e.handle(Input::Turn(-1), O),
            vec![Output::Action(Action::SwitchWindow(-1))]
        );
        assert_eq!(
            e.handle(Input::Click, O),
            vec![Output::Action(Action::Click(ClickAction::SelectWindow))]
        );
        e.handle(Input::Pick(Mode::Brightness), O);
        assert_eq!(
            e.handle(Input::Turn(2), O),
            vec![Output::Action(Action::Brightness(2))]
        );
        assert_eq!(
            e.handle(Input::Click, O),
            vec![Output::Action(Action::Click(ClickAction::ToggleDim))]
        );
        e.handle(Input::Pick(Mode::UndoRedo), O);
        assert_eq!(
            e.handle(Input::Turn(-1), O),
            vec![Output::Action(Action::History(-1))]
        );
        assert_eq!(
            e.handle(Input::Turn(1), O),
            vec![Output::Action(Action::History(1))]
        );
        assert!(
            e.handle(Input::Click, O).is_empty(),
            "undo/redo click does nothing by default"
        );
    }

    #[test]
    fn arrow_mode_and_axis_toggle() {
        let mut e = engine();
        e.handle(Input::Pick(Mode::Arrows), O);
        assert_eq!(
            e.handle(Input::Turn(1), O),
            vec![Output::Action(Action::Arrow {
                key: ArrowKey::Down,
                count: 1
            })]
        );
        assert_eq!(
            e.handle(Input::Turn(-1), O),
            vec![Output::Action(Action::Arrow {
                key: ArrowKey::Up,
                count: 1
            })]
        );
        assert_eq!(
            e.handle(Input::Click, O),
            vec![Output::Notice(Notice::ArrowsHorizontal)]
        );
        assert_eq!(
            e.handle(Input::Turn(1), O),
            vec![Output::Action(Action::Arrow {
                key: ArrowKey::Right,
                count: 1
            })]
        );
        assert_eq!(
            e.handle(Input::Turn(-2), O),
            vec![Output::Action(Action::Arrow {
                key: ArrowKey::Left,
                count: 2
            })]
        );
        assert_eq!(
            e.handle(Input::Click, O),
            vec![Output::Notice(Notice::ArrowsVertical)]
        );
    }

    #[test]
    fn launcher_opens_browses_and_launches() {
        let mut e = engine();
        e.handle(Input::Pick(Mode::Launcher), O);
        assert_eq!(
            e.handle(Input::Turn(1), O),
            vec![Output::List(ListEvent::Opened(ListKind::Launcher))],
            "first turn opens the list"
        );
        assert_eq!(
            e.handle(Input::Turn(3), O),
            vec![Output::List(ListEvent::Moved(ListKind::Launcher, 1))],
            "one place per report"
        );
        assert_eq!(
            e.handle(Input::Turn(-1), O),
            vec![Output::List(ListEvent::Moved(ListKind::Launcher, -1))]
        );
        assert_eq!(
            e.handle(Input::Click, O),
            vec![
                Output::Action(Action::LaunchSelected),
                Output::List(ListEvent::Closed(ListKind::Launcher))
            ]
        );
        assert_eq!(
            e.handle(Input::Click, O),
            vec![Output::List(ListEvent::Opened(ListKind::Launcher))],
            "a click also opens it"
        );
        assert_eq!(
            e.handle(Input::CloseList, O),
            vec![Output::List(ListEvent::Closed(ListKind::Launcher))]
        );
    }

    #[test]
    fn clipboard_click_pastes_double_press_leaves() {
        let mut e = engine();
        e.handle(Input::Pick(Mode::Clipboard), O);
        e.handle(Input::Turn(1), O);
        assert!(
            !e.wants_double_click(),
            "clicks are never delayed by default"
        );
        assert_eq!(
            e.handle(Input::Click, O),
            vec![
                Output::Action(Action::ClipboardPaste),
                Output::List(ListEvent::Closed(ListKind::Clipboard))
            ]
        );
        let mut e = Engine::new(EngineConfig {
            double_click_opens_picker: false,
            ..Default::default()
        })
        .unwrap();
        e.handle(Input::Pick(Mode::Clipboard), O);
        e.handle(Input::Turn(1), O);
        assert_eq!(
            e.handle(Input::DoubleClick, O),
            vec![Output::List(ListEvent::Closed(ListKind::Clipboard))],
            "with the picker option off a double press just leaves the list"
        );
        let mut e = Engine::new(EngineConfig::default()).unwrap();
        e.handle(Input::Pick(Mode::Launcher), O);
        e.handle(Input::Turn(1), O);
        assert_eq!(
            e.handle(Input::DoubleClick, O),
            vec![
                Output::List(ListEvent::Closed(ListKind::Launcher)),
                Output::Picker(PickerEvent::Opened {
                    highlight: Mode::Launcher
                })
            ]
        );
    }

    #[test]
    fn lists_close_on_mode_change_picker_and_pause() {
        let mut e = engine();
        e.handle(Input::Pick(Mode::Clipboard), O);
        e.handle(Input::Turn(1), O);
        assert_eq!(
            e.handle(Input::TogglePicker, O),
            vec![
                Output::List(ListEvent::Closed(ListKind::Clipboard)),
                Output::Picker(PickerEvent::Opened {
                    highlight: Mode::Clipboard
                })
            ]
        );
        let out = e.handle(Input::Pick(Mode::Launcher), O);
        assert_eq!(out[0], Output::Picker(PickerEvent::Closed));
        e.handle(Input::Turn(1), O);
        assert_eq!(
            e.pause()[0],
            Output::List(ListEvent::Closed(ListKind::Launcher))
        );
        assert!(!e.wants_double_click());
    }

    #[test]
    fn double_click_opens_and_closes_picker_when_enabled() {
        let mut e = Engine::new(EngineConfig::default()).unwrap();
        assert!(
            !e.wants_double_click(),
            "software detection is off by default"
        );
        assert_eq!(
            e.handle(Input::DoubleClick, O),
            vec![Output::Picker(PickerEvent::Opened {
                highlight: Mode::Volume
            })]
        );
        assert_eq!(
            e.handle(Input::DoubleClick, O),
            vec![Output::Picker(PickerEvent::Closed)]
        );
        // Without the option a double press does nothing (the knob swallowed both clicks).
        let mut e = Engine::new(EngineConfig {
            double_click_opens_picker: false,
            ..Default::default()
        })
        .unwrap();
        assert!(e.handle(Input::DoubleClick, O).is_empty());
        // Software detection only runs when both options are on.
        let e = Engine::new(EngineConfig {
            software_double_click: true,
            ..Default::default()
        })
        .unwrap();
        assert!(e.wants_double_click());
    }

    #[test]
    fn foreground_classification() {
        let browsers = vec!["chrome.exe".to_string(), "msedge.exe".to_string()];
        assert_eq!(
            classify_foreground(
                Some(r"C:\Program Files\Google\Chrome\Application\CHROME.EXE"),
                &browsers
            ),
            Foreground::Browser
        );
        assert_eq!(
            classify_foreground(Some("notepad.exe"), &browsers),
            Foreground::Other
        );
        assert_eq!(classify_foreground(None, &browsers), Foreground::Unknown);
    }
}
