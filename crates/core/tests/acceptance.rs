//! End-to-end checks mirroring the acceptance list, using simulated reports shaped exactly like
//! the real knob's (usage report followed by a neutral report, as recorded on 2026-12-19).
//! They go through the same Normalizer → Engine path the real dial uses. They prove the logic
//! only; hardware behaviour is tracked in docs/HARDWARE_CHECKLIST.md.

use knobtrac_core::device::{DeviceIdentity, DeviceInstance, DeviceRouter, RouteState};
use knobtrac_core::engine::{
    Action, ClickAction, Context, Engine, EngineConfig, Input, Output, PickerEvent, TabDirection,
};
use knobtrac_core::input::{
    usage, BindingSet, ControlCode, InputPath, Normalizer, RawEvent, RawSignal, ReleaseTracking,
};
use knobtrac_core::Mode;

const KNOB: u64 = 42;

struct Rig {
    router: DeviceRouter,
    normalizer: Normalizer,
    engine: Engine,
}

impl Rig {
    fn with(config: EngineConfig) -> Self {
        let identity = DeviceIdentity {
            vendor_id: 0x0925,
            product_id: 0x1234,
            usage_page: 0x0C,
            usage: 0x01,
        };
        let mut router = DeviceRouter::new(Some(identity.clone()), None);
        router.arrived(DeviceInstance {
            source: KNOB,
            identity,
            path: "p".into(),
            name: "AIMOS".into(),
        });
        Rig {
            router,
            normalizer: Normalizer::new(BindingSet::media_keys(), ReleaseTracking::Auto),
            engine: Engine::new(config).unwrap(),
        }
    }

    fn new() -> Self {
        Rig::with(EngineConfig::default())
    }

    /// The original "click cycles modes" setup, still available as a click action.
    fn cycling() -> Self {
        let mut c = EngineConfig::default();
        for m in &mut c.modes {
            m.click = ClickAction::NextMode;
            // The spec's original three-mode setup.
            m.enabled = matches!(m.mode, Mode::Volume | Mode::BrowserTabs | Mode::Scroll);
        }
        Rig::with(c)
    }

    fn raw(&mut self, source: u64, signal: RawSignal, ctx: Context) -> Vec<Output> {
        if !self.router.accepts(source) {
            return Vec::new();
        }
        let ev = RawEvent {
            source,
            path: InputPath::HidConsumer,
            signal,
            injected: false,
        };
        match self.normalizer.feed(&ev) {
            Some(input) => self.engine.handle(input, ctx),
            None => Vec::new(),
        }
    }

    fn tap(&mut self, u: u16, ctx: Context) -> Vec<Output> {
        let mut out = self.raw(
            KNOB,
            RawSignal::Button {
                code: ControlCode::Consumer { usage: u },
                pressed: true,
            },
            ctx,
        );
        out.extend(self.raw(KNOB, RawSignal::Neutral, ctx));
        out
    }
    fn click(&mut self, ctx: Context) -> Vec<Output> {
        self.tap(usage::MUTE, ctx)
    }
    fn cw(&mut self, ctx: Context) -> Vec<Output> {
        self.tap(usage::VOLUME_INCREMENT, ctx)
    }
    fn hotkey(&mut self, ctx: Context) -> Vec<Output> {
        self.engine.handle(Input::TogglePicker, ctx)
    }
}

fn is_volume_or_mute(o: &Output) -> bool {
    matches!(
        o,
        Output::Action(Action::AdjustVolume(_)) | Output::Action(Action::Click(ClickAction::Mute))
    )
}

#[test]
fn three_clicks_from_volume_return_to_volume_without_mute_in_cycling_setup() {
    let mut rig = Rig::cycling();
    let mut all = Vec::new();
    for _ in 0..3 {
        all.extend(rig.click(Context::browser()));
    }
    assert_eq!(rig.engine.mode(), Mode::Volume);
    assert_eq!(all.len(), 3);
    assert!(
        all.iter().all(|o| matches!(o, Output::ModeChanged { .. })),
        "clicks only ever change mode: {all:?}"
    );
}

#[test]
fn picker_round_trip_through_all_modes_never_mutes() {
    let mut rig = Rig::new();
    let b = Context::browser();
    let mut all = Vec::new();
    for _ in 0..Mode::ALL.len() {
        all.extend(rig.hotkey(b));
        all.extend(rig.cw(b));
        all.extend(rig.click(b));
    }
    assert_eq!(rig.engine.mode(), Mode::Volume);
    assert!(!all.iter().any(is_volume_or_mute), "{all:?}");
}

#[test]
fn one_step_one_tab_and_scroll_without_touching_volume() {
    let mut rig = Rig::new();
    let b = Context::browser();
    rig.engine.handle(Input::Pick(Mode::BrowserTabs), b);
    assert_eq!(
        rig.cw(b),
        vec![Output::Action(Action::SwitchTab {
            direction: TabDirection::Next,
            count: 1
        })]
    );
    rig.engine.handle(Input::Pick(Mode::Scroll), b);
    assert_eq!(rig.cw(b), vec![Output::Action(Action::Scroll(1))]);
}

#[test]
fn volume_never_requested_outside_volume_mode() {
    let mut rig = Rig::new();
    let b = Context::browser();
    let mut out = Vec::new();
    for m in [Mode::BrowserTabs, Mode::Scroll] {
        rig.engine.handle(Input::Pick(m), b);
        for _ in 0..10 {
            out.extend(rig.cw(b));
        }
    }
    assert!(!out
        .iter()
        .any(|o| matches!(o, Output::Action(Action::AdjustVolume(_)))));
}

#[test]
fn held_click_auto_repeat_acts_once() {
    let mut rig = Rig::new();
    let b = Context::browser();
    rig.raw(KNOB, RawSignal::Neutral, b); // device has shown it sends neutral reports
    let press = RawSignal::Button {
        code: ControlCode::Consumer { usage: usage::MUTE },
        pressed: true,
    };
    let mut out = Vec::new();
    for _ in 0..5 {
        out.extend(rig.raw(KNOB, press, b));
    }
    out.extend(rig.raw(KNOB, RawSignal::Neutral, b));
    assert_eq!(out, vec![Output::Action(Action::Click(ClickAction::Mute))]);
}

#[test]
fn picker_ignores_turns_as_actions() {
    let mut rig = Rig::new();
    let b = Context::browser();
    rig.hotkey(b);
    let out = rig.cw(b);
    assert_eq!(
        out,
        vec![Output::Picker(PickerEvent::Moved {
            highlight: Mode::BrowserTabs
        })]
    );
}

#[test]
fn other_devices_and_unplugged_knob_are_not_routed() {
    let mut rig = Rig::new();
    let b = Context::browser();
    assert!(rig
        .raw(
            99,
            RawSignal::Button {
                code: ControlCode::Consumer { usage: usage::MUTE },
                pressed: true
            },
            b
        )
        .is_empty());
    rig.router.removed(KNOB);
    assert_eq!(rig.router.state(), &RouteState::Waiting);
    assert!(rig.click(b).is_empty());
}

#[test]
fn pause_leaves_engine_inert_until_resume() {
    let mut rig = Rig::new();
    let b = Context::browser();
    rig.engine.pause();
    assert!(rig.click(b).is_empty());
    assert!(rig.cw(b).is_empty());
    assert!(rig.hotkey(b).is_empty());
    rig.engine.resume();
    assert_eq!(rig.click(b).len(), 1);
}

#[test]
fn engine_alone_accepts_simple_inputs() {
    let mut e = Engine::new(EngineConfig::default()).unwrap();
    assert_eq!(
        e.handle(Input::Turn(-2), Context::other()),
        vec![Output::Action(Action::AdjustVolume(-2))]
    );
}
