//! The controller wires device routing, input normalization and the mode engine together for
//! the **global media-key mode**, and decides which system keys must be blocked.
//!
//! Why this exists (hardware evidence, 2026-12-19, knob 0925:1234):
//! * Every knob action arrives as one HID Consumer report from the knob's own device handle,
//!   so actions can be attributed to the knob with Raw Input.
//! * Windows also turns each report into a VK_* media key with no source device. That key is
//!   what changes the volume, and Raw Input cannot stop it.
//! * The knob has no onboard remapping.
//!
//! So: actions come from the attributed HID reports, and a low-level keyboard hook blocks the
//! media keys while they would do the wrong thing. Verified on hardware: with the hook active,
//! the volume does not move in Tabs or Scroll mode. The hook cannot tell the knob from other
//! devices, which is why this mode is opt-in and affects every device's keys.
//!
//! **The knob's built-in zoom layer** (hardware evidence, 2026-12-20): a fast double press makes
//! the knob itself switch layers, and it sends nothing when it does. In the zoom layer it sends
//! keyboard shortcuts from its keyboard collection instead: Ctrl+= for a right turn, Ctrl+- for
//! a left turn and Ctrl+S for a click. Another double press switches back. knobTrac treats both
//! layers as the same knob ([`ZoomKey`]), the hook blocks the shortcuts, and a change of layer
//! between two events is reported as [`Input::DoubleClick`]: that's how a double press opens
//! the picker, at the first turn or click after it.
//!
//! This module stays pure: the hook just reads [`BlockPolicy`].

use crate::clicks::{ClickResolver, Resolved};
use crate::device::{DeviceIdentity, DeviceInstance, DeviceRouter, RouteState};
use crate::engine::{
    Action, ClickAction, ConfigError, Context, Engine, Input, ListEvent, ListKind, Output,
    PickerEvent,
};
use crate::input::{ControlCode, InputPath, Normalizer, RawEvent, RawSignal, SourceId};
use crate::mode::Mode;
use crate::settings::Settings;

/// Which Windows media keys the hook must swallow right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BlockPolicy {
    /// VK_VOLUME_UP / VK_VOLUME_DOWN.
    pub volume_keys: bool,
    /// VK_VOLUME_MUTE. The knob's click runs knobTrac's click action instead.
    pub mute_key: bool,
    /// VK_MEDIA_NEXT_TRACK / VK_MEDIA_PREV_TRACK (only when press-and-turn opens the picker).
    pub track_keys: bool,
    /// The zoom layer's Ctrl+= / Ctrl+- / Ctrl+S, recognised by their machine timing.
    pub zoom_keys: bool,
}

/// What the knob sends from its built-in zoom layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZoomKey {
    /// Ctrl+= (turned right).
    ZoomIn,
    /// Ctrl+- (turned left).
    ZoomOut,
    /// Ctrl+S (clicked).
    Save,
}

/// Which built-in layer the knob is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    Media,
    Zoom,
}

/// What the picker overlay should show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerView {
    /// Enabled modes in order.
    pub modes: Vec<Mode>,
    pub highlight: Mode,
    pub current: Mode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Ask the OS layer to perform an action.
    Run(Action),
    /// Briefly show the mode display (fades by itself).
    Hud {
        mode: Mode,
        title: String,
        detail: Option<String>,
    },
    /// Show or update the picker (`Some`), or hide it (`None`).
    Picker(Option<PickerView>),
    /// Open, move or close a list overlay (clipboard history, launcher).
    List(ListEvent),
    /// A status line for the log / dashboard.
    Status(String),
}

#[derive(Debug, Clone)]
pub struct Controller {
    router: DeviceRouter,
    normalizer: Normalizer,
    engine: Engine,
    clicks: ClickResolver,
    /// Unknown until the knob's first event (it may already be in the zoom layer).
    layer: Option<Layer>,
}

impl Controller {
    pub fn new(settings: &Settings) -> Result<Self, ConfigError> {
        let mut bindings = settings.input.bindings.clone();
        bindings.path = InputPath::HidConsumer;
        Ok(Controller {
            router: DeviceRouter::new(
                settings.input.device.clone(),
                settings.input.device_path.clone(),
            ),
            normalizer: Normalizer::new(bindings, settings.input.release_tracking),
            engine: Engine::new(settings.engine_config())?,
            clicks: ClickResolver::new(settings.picker.double_click_ms as u64),
            layer: None,
        })
    }

    /// Apply changed settings (from the tray menu). Keeps the device binding.
    pub fn apply_settings(&mut self, settings: &Settings) -> Result<Vec<Command>, ConfigError> {
        let out = self.engine.set_config(settings.engine_config())?;
        self.clicks = ClickResolver::new(settings.picker.double_click_ms as u64);
        Ok(self.map(out))
    }

    /// Bind to a newly chosen knob (from automatic detection).
    pub fn set_device(&mut self, identity: DeviceIdentity, path: String) -> Vec<Command> {
        let before = self.router.state().clone();
        self.router.set_wanted(Some(identity), Some(path));
        if *self.router.state() != before {
            vec![self.route_status()]
        } else {
            Vec::new()
        }
    }

    pub fn list_open(&self) -> Option<ListKind> {
        self.engine.list()
    }

    /// When the OS layer should call [`tick`](Self::tick): a click is waiting to see whether
    /// a second one follows.
    pub fn click_deadline(&self) -> Option<u64> {
        self.clicks.deadline()
    }

    /// Time has passed: a waiting click may now be a single click.
    pub fn tick(&mut self, now_ms: u64, ctx: Context) -> Vec<Command> {
        match self.clicks.expire(now_ms) {
            Some(r) => self.resolved(r, ctx),
            None => Vec::new(),
        }
    }

    /// A list overlay timed out.
    pub fn close_list(&mut self, ctx: Context) -> Vec<Command> {
        let out = self.engine.handle(Input::CloseList, ctx);
        self.map(out)
    }

    fn resolved(&mut self, r: Resolved, ctx: Context) -> Vec<Command> {
        let input = match r {
            Resolved::Single => Input::Click,
            Resolved::Double => Input::DoubleClick,
        };
        let out = self.engine.handle(input, ctx);
        self.map(out)
    }

    /// Note which layer an event came from. The knob says nothing when it switches, so a
    /// change between two events means the user double-pressed in between.
    fn layer_changed(&mut self, now: Layer) -> bool {
        let changed = self.layer.is_some_and(|before| before != now);
        self.layer = Some(now);
        changed
    }

    /// Route one normalized input, through double-click detection when it's wanted.
    /// `native_volume`: the knob's own volume key goes through, so Volume mode sends nothing.
    fn feed(
        &mut self,
        input: Input,
        ctx: Context,
        now_ms: u64,
        native_volume: bool,
    ) -> Vec<Command> {
        let mut out = Vec::new();
        if input == Input::Click && self.engine.wants_double_click() {
            for r in self.clicks.press(now_ms) {
                out.extend(self.resolved(r, ctx));
            }
            return out;
        }
        // Anything else settles a waiting click first, so order is preserved.
        if let Some(r) = self.clicks.flush() {
            out.extend(self.resolved(r, ctx));
        }
        let outputs = self.engine.handle(input, ctx);
        out.extend(self.map_with(outputs, native_volume));
        out
    }

    /// A key combination from the knob's zoom layer (recognised and blocked by the hook).
    pub fn zoom_key(&mut self, key: ZoomKey, ctx: Context, now_ms: u64) -> Vec<Command> {
        if !matches!(self.router.state(), RouteState::Bound(_)) {
            return Vec::new();
        }
        let mut out = Vec::new();
        let input = if self.layer_changed(Layer::Zoom) {
            out.push(Command::Status(
                "knob double press (now in its zoom layer)".into(),
            ));
            Input::DoubleClick
        } else {
            match key {
                ZoomKey::ZoomIn => Input::Turn(1),
                ZoomKey::ZoomOut => Input::Turn(-1),
                ZoomKey::Save => Input::Click,
            }
        };
        // Nothing reaches Windows from this layer, so Volume mode must send the volume keys.
        out.extend(self.feed(input, ctx, now_ms, false));
        out
    }

    pub fn mode(&self) -> Mode {
        self.engine.mode()
    }

    pub fn is_paused(&self) -> bool {
        self.engine.is_paused()
    }

    pub fn picker_open(&self) -> bool {
        self.engine.picker().is_some()
    }

    pub fn route_state(&self) -> &RouteState {
        self.router.state()
    }

    /// * Volume mode with the picker closed: volume keys pass, so volume changes natively.
    /// * Any other mode, or the picker open: volume keys are blocked (turns navigate instead).
    /// * Mute is blocked whenever active; the click runs the mode's click action instead.
    /// * Track keys are blocked only when press-and-turn opens the picker.
    /// * Nothing is blocked while paused or while the knob is not bound.
    pub fn policy(&self) -> BlockPolicy {
        let active =
            !self.engine.is_paused() && matches!(self.router.state(), RouteState::Bound(_));
        BlockPolicy {
            mute_key: active,
            volume_keys: active && (self.engine.mode() != Mode::Volume || self.picker_open()),
            track_keys: active && self.engine.config().press_turn_opens_picker,
            zoom_keys: active,
        }
    }

    fn route_status(&self) -> Command {
        Command::Status(match self.router.state() {
            RouteState::Unconfigured => "no knob configured".into(),
            RouteState::Waiting => "knob not connected — normal media keys restored".into(),
            RouteState::Bound(_) => "knob connected".into(),
            RouteState::NeedsSelection(ids) => {
                format!("{} identical knobs connected — choose one", ids.len())
            }
        })
    }

    pub fn device_arrived(&mut self, inst: DeviceInstance) -> Vec<Command> {
        let before = self.router.state().clone();
        self.router.arrived(inst);
        if *self.router.state() != before {
            vec![self.route_status()]
        } else {
            Vec::new()
        }
    }

    pub fn device_removed(&mut self, source: SourceId) -> Vec<Command> {
        let before = self.router.state().clone();
        self.router.removed(source);
        self.normalizer.forget_source(source);
        let mut out = Vec::new();
        if *self.router.state() != before {
            out.push(self.route_status());
            if !matches!(self.router.state(), RouteState::Bound(_)) {
                // A replugged knob starts in its media layer, but don't assume it.
                self.layer = None;
                // Don't leave a picker on screen for a knob that's gone.
                let closed = self.engine.handle(
                    Input::ClosePicker,
                    Context {
                        foreground: crate::engine::Foreground::Unknown,
                    },
                );
                out.extend(self.map(closed));
            }
        }
        out
    }

    pub fn toggle_pause(&mut self) -> Vec<Command> {
        let mode = self.engine.mode();
        // While paused the knob's layer switches aren't seen, so forget what we knew.
        self.layer = None;
        if self.engine.is_paused() {
            self.engine.resume();
            vec![
                Command::Status("resumed".into()),
                Command::Hud {
                    mode,
                    title: mode.label().into(),
                    detail: Some("Resumed".into()),
                },
            ]
        } else {
            self.clicks.cancel();
            let closed = self.engine.pause();
            let mut out = self.map(closed);
            out.push(Command::Status(
                "paused — the knob works as a normal volume knob".into(),
            ));
            out.push(Command::Hud {
                mode,
                title: "Paused".into(),
                detail: Some("Knob works normally".into()),
            });
            out
        }
    }

    /// The picker hotkey was pressed (works whether or not the knob is connected).
    pub fn toggle_picker(&mut self, ctx: Context) -> Vec<Command> {
        let out = self.engine.handle(Input::TogglePicker, ctx);
        self.map(out)
    }

    pub fn close_picker(&mut self, ctx: Context) -> Vec<Command> {
        let out = self.engine.handle(Input::ClosePicker, ctx);
        self.map(out)
    }

    /// A mode was clicked with the mouse in the picker.
    pub fn pick(&mut self, mode: Mode, ctx: Context) -> Vec<Command> {
        let out = self.engine.handle(Input::Pick(mode), ctx);
        self.map(out)
    }

    /// One HID report from a Consumer Control collection: the usages active in it
    /// (empty = neutral / released).
    pub fn hid_report(
        &mut self,
        source: SourceId,
        consumer_usages: &[u16],
        ctx: Context,
        now_ms: u64,
    ) -> Vec<Command> {
        if !self.router.accepts(source) {
            return Vec::new();
        }
        let signals: Vec<RawSignal> = if consumer_usages.is_empty() {
            vec![RawSignal::Neutral]
        } else {
            consumer_usages
                .iter()
                .map(|&usage| RawSignal::Button {
                    code: ControlCode::Consumer { usage },
                    pressed: true,
                })
                .collect()
        };
        let mut out = Vec::new();
        for signal in signals {
            let ev = RawEvent {
                source,
                path: InputPath::HidConsumer,
                signal,
                injected: false,
            };
            let Some(input) = self.normalizer.feed(&ev) else {
                continue;
            };
            let input = if self.layer_changed(Layer::Media) {
                out.push(Command::Status(
                    "knob double press (back in its media layer)".into(),
                ));
                Input::DoubleClick
            } else {
                input
            };
            out.extend(self.feed(input, ctx, now_ms, true));
        }
        out
    }

    fn picker_view(&self, highlight: Mode) -> PickerView {
        PickerView {
            modes: self.engine.config().enabled_modes(),
            highlight,
            current: self.engine.mode(),
        }
    }

    fn map(&self, outputs: Vec<Output>) -> Vec<Command> {
        self.map_with(outputs, true)
    }

    fn map_with(&self, outputs: Vec<Output>, native_volume: bool) -> Vec<Command> {
        let mode = self.engine.mode();
        let mut cmds = Vec::new();
        for o in outputs {
            match o {
                Output::ModeChanged { to, .. } => cmds.push(Command::Hud {
                    mode: to,
                    title: to.label().into(),
                    detail: None,
                }),
                // Volume mode lets the knob's own key through, so there is nothing to send.
                Output::Action(Action::AdjustVolume(_)) if native_volume => {}
                Output::Action(Action::Click(a)) => {
                    cmds.push(Command::Run(Action::Click(a)));
                    cmds.push(Command::Hud {
                        mode,
                        title: mode.label().into(),
                        detail: Some(click_feedback(a).into()),
                    });
                }
                Output::Action(a) => cmds.push(Command::Run(a)),
                Output::Notice(n) => cmds.push(Command::Hud {
                    mode,
                    title: mode.label().into(),
                    detail: Some(n.message().into()),
                }),
                Output::Picker(
                    PickerEvent::Opened { highlight } | PickerEvent::Moved { highlight },
                ) => cmds.push(Command::Picker(Some(self.picker_view(highlight)))),
                Output::Picker(PickerEvent::Closed) => cmds.push(Command::Picker(None)),
                Output::List(ev) => cmds.push(Command::List(ev)),
            }
        }
        cmds
    }
}

fn click_feedback(a: ClickAction) -> &'static str {
    match a {
        ClickAction::Mute => "Mute toggled",
        ClickAction::PlayPause => "Play / Pause",
        other => other.label(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::device::DeviceIdentity;
    use crate::engine::TabDirection;
    use crate::input::usage;

    const KNOB: SourceId = 0x29405DB;

    fn identity() -> DeviceIdentity {
        DeviceIdentity {
            vendor_id: 0x0925,
            product_id: 0x1234,
            usage_page: 0x0C,
            usage: 0x01,
        }
    }

    fn settings() -> Settings {
        let mut s = Settings::default();
        s.input.device = Some(identity());
        s
    }

    fn controller_with(s: &Settings) -> Controller {
        let mut c = Controller::new(s).unwrap();
        c.device_arrived(DeviceInstance {
            source: KNOB,
            identity: identity(),
            path: "col02".into(),
            name: "USB Controller".into(),
        });
        c
    }

    fn controller() -> Controller {
        controller_with(&settings())
    }

    /// The knob's real pattern from the diagnostic: usage report, then a neutral report.
    fn tap(c: &mut Controller, u: u16, ctx: Context) -> Vec<Command> {
        tap_at(c, u, ctx, 0)
    }

    fn tap_at(c: &mut Controller, u: u16, ctx: Context, now: u64) -> Vec<Command> {
        let mut out = c.hid_report(KNOB, &[u], ctx, now);
        out.extend(c.hid_report(KNOB, &[], ctx, now));
        out
    }

    fn runs(cmds: &[Command]) -> Vec<Action> {
        cmds.iter()
            .filter_map(|c| {
                if let Command::Run(a) = c {
                    Some(*a)
                } else {
                    None
                }
            })
            .collect()
    }

    #[test]
    fn volume_mode_passes_volume_and_click_mutes_via_knobtrac() {
        let mut c = controller();
        assert_eq!(
            c.policy(),
            BlockPolicy {
                volume_keys: false,
                mute_key: true,
                track_keys: false,
                zoom_keys: true
            }
        );
        assert!(
            tap(&mut c, usage::VOLUME_INCREMENT, Context::browser()).is_empty(),
            "native volume, nothing injected"
        );
        assert_eq!(
            runs(&tap(&mut c, usage::MUTE, Context::browser())),
            vec![Action::Click(ClickAction::Mute)]
        );
    }

    #[test]
    fn picker_flow_with_knob() {
        let mut c = controller();
        let open = c.toggle_picker(Context::other());
        assert_eq!(
            open,
            vec![Command::Picker(Some(PickerView {
                modes: Mode::ALL.to_vec(),
                highlight: Mode::Volume,
                current: Mode::Volume
            }))]
        );
        assert!(
            c.policy().volume_keys,
            "volume keys blocked while the picker is open, even in Volume mode"
        );
        let moved = tap(&mut c, usage::VOLUME_INCREMENT, Context::other());
        assert!(
            matches!(&moved[..], [Command::Picker(Some(v))] if v.highlight == Mode::BrowserTabs)
        );
        let chosen = tap(&mut c, usage::MUTE, Context::other());
        assert_eq!(
            chosen,
            vec![
                Command::Picker(None),
                Command::Hud {
                    mode: Mode::BrowserTabs,
                    title: "Browser tabs".into(),
                    detail: None
                }
            ]
        );
        assert!(runs(&chosen).is_empty(), "choosing a mode never mutes");
        assert_eq!(
            runs(&tap(&mut c, usage::VOLUME_INCREMENT, Context::browser())),
            vec![Action::SwitchTab {
                direction: TabDirection::Next,
                count: 1
            }]
        );
    }

    #[test]
    fn mouse_pick_and_cancel() {
        let mut c = controller();
        c.toggle_picker(Context::other());
        c.pick(Mode::Scroll, Context::other());
        assert_eq!(c.mode(), Mode::Scroll);
        assert!(!c.picker_open());
        c.toggle_picker(Context::other());
        assert_eq!(
            c.close_picker(Context::other()),
            vec![Command::Picker(None)]
        );
        assert_eq!(c.mode(), Mode::Scroll);
    }

    #[test]
    fn mode_click_actions() {
        let mut c = controller();
        c.pick(Mode::BrowserTabs, Context::browser());
        assert_eq!(
            runs(&tap(&mut c, usage::MUTE, Context::browser())),
            vec![Action::Click(ClickAction::NewTab)]
        );
        let other = tap(&mut c, usage::MUTE, Context::other());
        assert!(runs(&other).is_empty());
        assert!(other
            .iter()
            .any(|c| matches!(c, Command::Hud { detail: Some(d), .. } if d == "Focus a browser")));
        c.pick(Mode::Scroll, Context::browser());
        assert_eq!(
            runs(&tap(&mut c, usage::VOLUME_DECREMENT, Context::other())),
            vec![Action::Scroll(-1)]
        );
        assert_eq!(
            runs(&tap(&mut c, usage::MUTE, Context::other())),
            vec![Action::Click(ClickAction::JumpTop)]
        );
    }

    #[test]
    fn press_turn_ignored_by_default_and_opens_picker_when_enabled() {
        let mut c = controller();
        assert!(tap(&mut c, usage::NEXT_TRACK, Context::browser()).is_empty());
        assert!(!c.policy().track_keys);

        let mut s = settings();
        s.picker.press_turn_opens = true;
        let mut c = controller_with(&s);
        assert!(
            c.policy().track_keys,
            "track keys blocked so press-and-turn doesn't also skip songs"
        );
        let out = tap(&mut c, usage::NEXT_TRACK, Context::browser());
        assert!(matches!(&out[..], [Command::Picker(Some(v))] if v.highlight == Mode::Volume));
        let out = tap(&mut c, usage::NEXT_TRACK, Context::browser());
        assert!(matches!(&out[..], [Command::Picker(Some(v))] if v.highlight == Mode::BrowserTabs));
    }

    #[test]
    fn pause_unblocks_everything_and_closes_picker() {
        let mut c = controller();
        c.toggle_picker(Context::other());
        let out = c.toggle_pause();
        assert_eq!(out[0], Command::Picker(None));
        assert_eq!(c.policy(), BlockPolicy::default());
        assert!(tap(&mut c, usage::VOLUME_INCREMENT, Context::browser()).is_empty());
        assert!(
            c.toggle_picker(Context::other()).is_empty(),
            "picker can't open while paused"
        );
        c.toggle_pause();
        assert!(c.policy().mute_key);
    }

    #[test]
    fn unplug_unblocks_closes_picker_and_replug_resumes_after_identity_check() {
        let mut c = controller();
        c.pick(Mode::BrowserTabs, Context::browser());
        c.toggle_picker(Context::other());
        let out = c.device_removed(KNOB);
        assert!(matches!(&out[0], Command::Status(s) if s.contains("not connected")));
        assert_eq!(out[1], Command::Picker(None));
        assert_eq!(c.policy(), BlockPolicy::default());
        let mut other = identity();
        other.product_id = 0x9999;
        c.device_arrived(DeviceInstance {
            source: 7,
            identity: other,
            path: "x".into(),
            name: "other".into(),
        });
        assert_eq!(c.policy(), BlockPolicy::default());
        c.device_arrived(DeviceInstance {
            source: 8,
            identity: identity(),
            path: "col02".into(),
            name: "USB Controller".into(),
        });
        assert!(
            c.policy().volume_keys,
            "mode survives unplug, so blocking resumes in Tabs mode"
        );
    }

    #[test]
    fn other_sources_are_ignored() {
        let mut c = controller();
        assert!(c
            .hid_report(1234, &[usage::MUTE], Context::browser(), 0)
            .is_empty());
    }

    #[test]
    fn double_click_detection_with_timing() {
        let mut s = settings();
        s.picker.software_double_click = true;
        let mut c = controller_with(&s);
        let b = Context::browser();
        // First click waits.
        assert!(tap_at(&mut c, usage::MUTE, b, 1000).is_empty());
        assert_eq!(c.click_deadline(), Some(1450));
        // Second click inside the window: picker opens, nothing muted.
        let out = tap_at(&mut c, usage::MUTE, b, 1300);
        assert!(matches!(&out[..], [Command::Picker(Some(_))]));
        assert!(runs(&out).is_empty());
        c.close_picker(b);
        // A lone click acts only after the window.
        assert!(tap_at(&mut c, usage::MUTE, b, 5000).is_empty());
        assert!(c.tick(5449, b).is_empty());
        assert_eq!(
            runs(&c.tick(5450, b)),
            vec![Action::Click(ClickAction::Mute)]
        );
    }

    #[test]
    fn turning_settles_a_waiting_click_first() {
        let mut s = settings();
        s.picker.software_double_click = true;
        let mut c = controller_with(&s);
        let b = Context::browser();
        tap_at(&mut c, usage::MUTE, b, 0);
        let out = tap_at(&mut c, usage::VOLUME_INCREMENT, b, 100);
        assert_eq!(
            runs(&out),
            vec![Action::Click(ClickAction::Mute)],
            "the click happened before the turn"
        );
        assert_eq!(c.click_deadline(), None);
    }

    #[test]
    fn clipboard_flow_through_controller() {
        let mut c = controller();
        let b = Context::browser();
        c.pick(Mode::Clipboard, b);
        // Clicks are immediate until the list is open.
        assert_eq!(
            tap_at(&mut c, usage::VOLUME_INCREMENT, b, 0),
            vec![Command::List(ListEvent::Opened(ListKind::Clipboard))]
        );
        assert_eq!(
            tap_at(&mut c, usage::VOLUME_INCREMENT, b, 50),
            vec![Command::List(ListEvent::Moved(ListKind::Clipboard, 1))]
        );
        assert!(c.policy().volume_keys, "volume keys blocked while browsing");
        let out = tap_at(&mut c, usage::MUTE, b, 1000);
        assert_eq!(
            out,
            vec![
                Command::Run(Action::ClipboardPaste),
                Command::List(ListEvent::Closed(ListKind::Clipboard))
            ]
        );
    }

    #[test]
    fn detection_binds_a_new_knob() {
        let mut c = Controller::new(&Settings::default()).unwrap();
        c.device_arrived(DeviceInstance {
            source: KNOB,
            identity: identity(),
            path: "col02".into(),
            name: "x".into(),
        });
        assert_eq!(c.policy(), BlockPolicy::default());
        let out = c.set_device(identity(), "col02".into());
        assert!(matches!(&out[..], [Command::Status(s)] if s == "knob connected"));
        assert!(c.policy().mute_key);
    }

    #[test]
    fn unconfigured_blocks_nothing() {
        let c = Controller::new(&Settings::default()).unwrap();
        assert_eq!(c.policy(), BlockPolicy::default());
    }

    // ---- the knob's built-in zoom layer (hardware capture 2026-12-20) ----

    fn statuses(cmds: &[Command]) -> Vec<&str> {
        cmds.iter()
            .filter_map(|c| match c {
                Command::Status(s) => Some(s.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn zoom_layer_works_like_the_media_layer() {
        let mut c = controller();
        let b = Context::browser();
        c.pick(Mode::BrowserTabs, b);
        // knobTrac started with the knob already in its zoom layer: no double press reported.
        let out = c.zoom_key(ZoomKey::ZoomIn, b, 0);
        assert_eq!(
            runs(&out),
            vec![Action::SwitchTab {
                direction: TabDirection::Next,
                count: 1
            }]
        );
        assert_eq!(
            runs(&c.zoom_key(ZoomKey::ZoomOut, b, 10)),
            vec![Action::SwitchTab {
                direction: TabDirection::Previous,
                count: 1
            }]
        );
        assert_eq!(
            runs(&c.zoom_key(ZoomKey::Save, b, 20)),
            vec![Action::Click(ClickAction::NewTab)],
            "the knob's Ctrl+S runs the mode's click, never Save"
        );
        assert!(c.policy().zoom_keys);
    }

    #[test]
    fn volume_mode_sends_volume_from_the_zoom_layer() {
        let mut c = controller();
        let b = Context::browser();
        assert_eq!(
            runs(&c.zoom_key(ZoomKey::ZoomIn, b, 0)),
            vec![Action::AdjustVolume(1)],
            "the zoom layer sends no volume key, so knobTrac has to"
        );
    }

    #[test]
    fn a_layer_switch_is_a_double_press_that_opens_the_picker() {
        let mut c = controller();
        let b = Context::browser();
        // Media layer turn, then the user double-presses (the knob sends nothing), then turns.
        assert!(tap(&mut c, usage::VOLUME_INCREMENT, b).is_empty());
        let out = c.zoom_key(ZoomKey::ZoomIn, b, 100);
        assert_eq!(
            statuses(&out),
            vec!["knob double press (now in its zoom layer)"]
        );
        assert!(
            matches!(out.last(), Some(Command::Picker(Some(v))) if v.highlight == Mode::Volume)
        );
        assert!(runs(&out).is_empty(), "the revealing turn is used up");
        // Now turns move the highlight and a click picks.
        let moved = c.zoom_key(ZoomKey::ZoomIn, b, 200);
        assert!(
            matches!(&moved[..], [Command::Picker(Some(v))] if v.highlight == Mode::BrowserTabs)
        );
        let chosen = c.zoom_key(ZoomKey::Save, b, 300);
        assert_eq!(chosen[0], Command::Picker(None));
        assert_eq!(c.mode(), Mode::BrowserTabs);
        // Double press back: the next media-layer event opens the picker again.
        let out = tap(&mut c, usage::VOLUME_DECREMENT, b);
        assert_eq!(
            statuses(&out),
            vec!["knob double press (back in its media layer)"]
        );
        assert!(c.picker_open());
        // And a second double press closes it.
        let out = c.zoom_key(ZoomKey::ZoomOut, b, 400);
        assert!(out.contains(&Command::Picker(None)));
    }

    #[test]
    fn layer_switch_with_the_option_off_is_ignored() {
        let mut s = settings();
        s.picker.double_press_opens = false;
        let mut c = controller_with(&s);
        let b = Context::browser();
        tap(&mut c, usage::VOLUME_INCREMENT, b);
        let out = c.zoom_key(ZoomKey::ZoomIn, b, 0);
        assert!(!c.picker_open());
        assert!(runs(&out).is_empty());
    }

    #[test]
    fn unplug_and_pause_forget_the_layer() {
        let mut c = controller();
        let b = Context::browser();
        c.zoom_key(ZoomKey::ZoomIn, b, 0);
        c.device_removed(KNOB);
        c.device_arrived(DeviceInstance {
            source: KNOB,
            identity: identity(),
            path: "col02".into(),
            name: "USB Controller".into(),
        });
        // Replugged knob starts in the media layer: not a double press.
        assert!(statuses(&tap(&mut c, usage::VOLUME_INCREMENT, b)).is_empty());
        c.toggle_pause();
        c.toggle_pause();
        assert!(statuses(&c.zoom_key(ZoomKey::ZoomIn, b, 0)).is_empty());
        assert!(!c.picker_open());
    }

    #[test]
    fn zoom_keys_need_a_bound_knob() {
        let mut c = Controller::new(&settings()).unwrap();
        assert!(c
            .zoom_key(ZoomKey::ZoomIn, Context::browser(), 0)
            .is_empty());
        assert!(!c.policy().zoom_keys);
    }
}
