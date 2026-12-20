//! Raw report → clean [`Input`].
//!
//! The OS layer translates whatever Windows gives it into [`RawEvent`]s. The [`Normalizer`]
//! then applies the rules that keep the engine honest:
//!
//! * **One path only.** If the same physical step shows up as both a HID consumer report and
//!   a keyboard event, only the configured [`InputPath`] counts. No timing heuristics.
//! * **Injected events are dropped**, so keys knobTrac sends can never loop back in.
//! * **Neutral reports** (all controls released, a relative delta of 0) produce nothing.
//! * **Auto-repeat** while a control is held is dropped, but only once the device has shown it
//!   sends release reports. Until then every press counts. This avoids assuming a separate
//!   release signal exists (see [`ReleaseTracking`]).

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::engine::Input;

/// Opaque id for a physical input source. On Windows this is the Raw Input device handle.
pub type SourceId = u64;

/// Which event path a report arrived on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InputPath {
    /// HID reports on the Consumer page (media keys), via Raw Input.
    HidConsumer,
    /// Keyboard virtual keys (e.g. F13–F15 or VK_VOLUME_*), via Raw Input.
    Keyboard,
    /// The simulator.
    Simulated,
}

/// Identifies one control on a device.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ControlCode {
    /// A usage on the HID Consumer page (0x0C).
    Consumer { usage: u16 },
    /// A Windows virtual-key code.
    VirtualKey { vk: u16 },
}

/// Common HID Consumer page usages.
pub mod usage {
    pub const MUTE: u16 = 0x00E2;
    pub const VOLUME_INCREMENT: u16 = 0x00E9;
    pub const VOLUME_DECREMENT: u16 = 0x00EA;
    /// Sent by the AIMOS knob for press-and-turn clockwise.
    pub const NEXT_TRACK: u16 = 0x00B5;
    /// Sent by the AIMOS knob for press-and-turn counterclockwise.
    pub const PREVIOUS_TRACK: u16 = 0x00B6;
}

/// Windows virtual-key codes we care about.
pub mod vk {
    pub const F13: u16 = 0x7C;
    pub const F14: u16 = 0x7D;
    pub const F15: u16 = 0x7E;
    pub const VOLUME_MUTE: u16 = 0xAD;
    pub const VOLUME_DOWN: u16 = 0xAE;
    pub const VOLUME_UP: u16 = 0xAF;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawSignal {
    /// A button-like control changed state.
    Button { code: ControlCode, pressed: bool },
    /// A relative axis report, such as a HID Dial. 0 is neutral.
    Relative { delta: i32 },
    /// A report in which no control is active (typically "everything released").
    Neutral,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RawEvent {
    pub source: SourceId,
    pub path: InputPath,
    pub signal: RawSignal,
    /// True when the OS marks the event as synthesized (e.g. by SendInput).
    pub injected: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Gesture {
    TurnClockwise,
    TurnCounterclockwise,
    Click,
    PressTurnClockwise,
    PressTurnCounterclockwise,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Binding {
    pub code: ControlCode,
    pub gesture: Gesture,
}

/// Which codes on which path mean what.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BindingSet {
    pub path: InputPath,
    pub bindings: Vec<Binding>,
    /// Treat relative axis reports on this path as turns.
    #[serde(default)]
    pub relative_axis: bool,
}

impl BindingSet {
    /// The knob's factory behaviour: Volume Increment / Decrement / Mute on the Consumer page.
    pub fn media_keys() -> Self {
        BindingSet {
            path: InputPath::HidConsumer,
            bindings: vec![
                Binding {
                    code: ControlCode::Consumer {
                        usage: usage::VOLUME_INCREMENT,
                    },
                    gesture: Gesture::TurnClockwise,
                },
                Binding {
                    code: ControlCode::Consumer {
                        usage: usage::VOLUME_DECREMENT,
                    },
                    gesture: Gesture::TurnCounterclockwise,
                },
                Binding {
                    code: ControlCode::Consumer { usage: usage::MUTE },
                    gesture: Gesture::Click,
                },
                Binding {
                    code: ControlCode::Consumer {
                        usage: usage::NEXT_TRACK,
                    },
                    gesture: Gesture::PressTurnClockwise,
                },
                Binding {
                    code: ControlCode::Consumer {
                        usage: usage::PREVIOUS_TRACK,
                    },
                    gesture: Gesture::PressTurnCounterclockwise,
                },
            ],
            relative_axis: false,
        }
    }

    /// The preferred setup if the knob can be reprogrammed: three otherwise unused keys.
    pub fn function_keys() -> Self {
        BindingSet {
            path: InputPath::Keyboard,
            bindings: vec![
                Binding {
                    code: ControlCode::VirtualKey { vk: vk::F13 },
                    gesture: Gesture::TurnCounterclockwise,
                },
                Binding {
                    code: ControlCode::VirtualKey { vk: vk::F14 },
                    gesture: Gesture::TurnClockwise,
                },
                Binding {
                    code: ControlCode::VirtualKey { vk: vk::F15 },
                    gesture: Gesture::Click,
                },
            ],
            relative_axis: false,
        }
    }

    pub fn lookup(&self, code: ControlCode) -> Option<Gesture> {
        self.bindings
            .iter()
            .find(|b| b.code == code)
            .map(|b| b.gesture)
    }
}

/// How to treat a second press of a control that has not been released.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReleaseTracking {
    /// Count every press until the source sends its first release or neutral report,
    /// then switch to edge detection for that source. Safe default when we don't know yet.
    #[default]
    Auto,
    /// The device always sends releases: a press without a release in between is auto-repeat.
    Always,
    /// The device never sends releases: every press is a new gesture.
    Never,
}

/// Counters for the dashboard and diagnostics.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NormalizerStats {
    pub accepted: u64,
    pub injected_dropped: u64,
    pub other_path_dropped: u64,
    pub unbound_dropped: u64,
    pub neutral: u64,
    pub repeats_dropped: u64,
    pub releases: u64,
}

#[derive(Debug, Clone)]
pub struct Normalizer {
    bindings: BindingSet,
    release: ReleaseTracking,
    held: HashSet<(SourceId, ControlCode)>,
    sends_releases: HashSet<SourceId>,
    stats: NormalizerStats,
}

impl Normalizer {
    pub fn new(bindings: BindingSet, release: ReleaseTracking) -> Self {
        Normalizer {
            bindings,
            release,
            held: HashSet::new(),
            sends_releases: HashSet::new(),
            stats: NormalizerStats::default(),
        }
    }

    pub fn stats(&self) -> &NormalizerStats {
        &self.stats
    }

    pub fn bindings(&self) -> &BindingSet {
        &self.bindings
    }

    /// Forget held state for a source, e.g. after it is unplugged.
    pub fn forget_source(&mut self, source: SourceId) {
        self.held.retain(|(s, _)| *s != source);
    }

    /// Returns `Some(input)` only for an event that should reach the engine.
    pub fn feed(&mut self, ev: &RawEvent) -> Option<Input> {
        if ev.injected {
            self.stats.injected_dropped += 1;
            return None;
        }
        if ev.path != self.bindings.path {
            self.stats.other_path_dropped += 1;
            return None;
        }
        match ev.signal {
            RawSignal::Neutral => {
                self.stats.neutral += 1;
                self.sends_releases.insert(ev.source);
                self.forget_source(ev.source);
                None
            }
            RawSignal::Relative { delta: 0 } => {
                self.stats.neutral += 1;
                None
            }
            RawSignal::Relative { delta } => {
                if self.bindings.relative_axis {
                    self.stats.accepted += 1;
                    Some(Input::Turn(delta))
                } else {
                    self.stats.unbound_dropped += 1;
                    None
                }
            }
            RawSignal::Button {
                code,
                pressed: false,
            } => {
                self.stats.releases += 1;
                self.sends_releases.insert(ev.source);
                self.held.remove(&(ev.source, code));
                None
            }
            RawSignal::Button {
                code,
                pressed: true,
            } => {
                let Some(gesture) = self.bindings.lookup(code) else {
                    self.stats.unbound_dropped += 1;
                    return None;
                };
                // `insert` returns false when the key was already in the set.
                let newly_pressed = self.held.insert((ev.source, code));
                let edge_detect = match self.release {
                    ReleaseTracking::Always => true,
                    ReleaseTracking::Never => false,
                    ReleaseTracking::Auto => self.sends_releases.contains(&ev.source),
                };
                if edge_detect && !newly_pressed {
                    self.stats.repeats_dropped += 1;
                    return None;
                }
                self.stats.accepted += 1;
                Some(match gesture {
                    Gesture::TurnClockwise => Input::Turn(1),
                    Gesture::TurnCounterclockwise => Input::Turn(-1),
                    Gesture::Click => Input::Click,
                    Gesture::PressTurnClockwise => Input::PressTurn(1),
                    Gesture::PressTurnCounterclockwise => Input::PressTurn(-1),
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KNOB: SourceId = 7;

    fn press(code: ControlCode) -> RawEvent {
        RawEvent {
            source: KNOB,
            path: InputPath::HidConsumer,
            signal: RawSignal::Button {
                code,
                pressed: true,
            },
            injected: false,
        }
    }
    fn release(code: ControlCode) -> RawEvent {
        RawEvent {
            signal: RawSignal::Button {
                code,
                pressed: false,
            },
            ..press(code)
        }
    }
    fn neutral() -> RawEvent {
        RawEvent {
            source: KNOB,
            path: InputPath::HidConsumer,
            signal: RawSignal::Neutral,
            injected: false,
        }
    }
    const UP: ControlCode = ControlCode::Consumer {
        usage: usage::VOLUME_INCREMENT,
    };
    const DOWN: ControlCode = ControlCode::Consumer {
        usage: usage::VOLUME_DECREMENT,
    };
    const MUTE: ControlCode = ControlCode::Consumer { usage: usage::MUTE };

    fn n() -> Normalizer {
        Normalizer::new(BindingSet::media_keys(), ReleaseTracking::Auto)
    }

    #[test]
    fn maps_media_keys() {
        let mut n = n();
        assert_eq!(n.feed(&press(UP)), Some(Input::Turn(1)));
        assert_eq!(n.feed(&neutral()), None);
        assert_eq!(n.feed(&press(DOWN)), Some(Input::Turn(-1)));
        assert_eq!(n.feed(&neutral()), None);
        assert_eq!(n.feed(&press(MUTE)), Some(Input::Click));
        n.feed(&neutral());
        assert_eq!(
            n.feed(&press(ControlCode::Consumer {
                usage: usage::NEXT_TRACK
            })),
            Some(Input::PressTurn(1))
        );
        n.feed(&neutral());
        assert_eq!(
            n.feed(&press(ControlCode::Consumer {
                usage: usage::PREVIOUS_TRACK
            })),
            Some(Input::PressTurn(-1))
        );
    }

    #[test]
    fn auto_tracking_counts_presses_until_a_release_is_seen() {
        let mut n = n();
        // Device that has not (yet) sent a release: every press counts.
        assert_eq!(n.feed(&press(UP)), Some(Input::Turn(1)));
        assert_eq!(n.feed(&press(UP)), Some(Input::Turn(1)));
        // Now it sends a neutral report → from here on, repeats are dropped.
        n.feed(&neutral());
        assert_eq!(n.feed(&press(MUTE)), Some(Input::Click));
        assert_eq!(
            n.feed(&press(MUTE)),
            None,
            "held auto-repeat must not click again"
        );
        assert_eq!(n.stats().repeats_dropped, 1);
        n.feed(&release(MUTE));
        assert_eq!(n.feed(&press(MUTE)), Some(Input::Click));
    }

    #[test]
    fn never_tracking_counts_every_press() {
        let mut n = Normalizer::new(BindingSet::media_keys(), ReleaseTracking::Never);
        n.feed(&neutral());
        assert_eq!(n.feed(&press(UP)), Some(Input::Turn(1)));
        assert_eq!(n.feed(&press(UP)), Some(Input::Turn(1)));
    }

    #[test]
    fn always_tracking_drops_repeats_immediately() {
        let mut n = Normalizer::new(BindingSet::media_keys(), ReleaseTracking::Always);
        assert_eq!(n.feed(&press(UP)), Some(Input::Turn(1)));
        assert_eq!(n.feed(&press(UP)), None);
    }

    #[test]
    fn injected_events_never_reach_the_engine() {
        let mut n = n();
        let ev = RawEvent {
            injected: true,
            ..press(MUTE)
        };
        assert_eq!(n.feed(&ev), None);
        assert_eq!(n.stats().injected_dropped, 1);
    }

    #[test]
    fn duplicate_path_is_ignored() {
        let mut n = n();
        // The same physical step arriving as a keyboard VK as well as a HID report.
        let kb = RawEvent {
            path: InputPath::Keyboard,
            signal: RawSignal::Button {
                code: ControlCode::VirtualKey { vk: vk::VOLUME_UP },
                pressed: true,
            },
            ..press(UP)
        };
        assert_eq!(n.feed(&press(UP)), Some(Input::Turn(1)));
        assert_eq!(n.feed(&kb), None);
        assert_eq!(n.stats().other_path_dropped, 1);
    }

    #[test]
    fn unbound_codes_and_neutral_deltas_are_ignored() {
        let mut n = n();
        assert_eq!(n.feed(&press(ControlCode::Consumer { usage: 0xCD })), None);
        let rel = RawEvent {
            signal: RawSignal::Relative { delta: 0 },
            ..neutral()
        };
        assert_eq!(n.feed(&rel), None);
    }

    #[test]
    fn relative_axis_when_enabled() {
        let mut b = BindingSet::media_keys();
        b.relative_axis = true;
        let mut n = Normalizer::new(b, ReleaseTracking::Auto);
        let rel = RawEvent {
            signal: RawSignal::Relative { delta: -3 },
            ..neutral()
        };
        assert_eq!(n.feed(&rel), Some(Input::Turn(-3)));
    }

    #[test]
    fn function_key_profile() {
        let mut n = Normalizer::new(BindingSet::function_keys(), ReleaseTracking::Auto);
        let ev = |k, pressed| RawEvent {
            source: 1,
            path: InputPath::Keyboard,
            signal: RawSignal::Button {
                code: ControlCode::VirtualKey { vk: k },
                pressed,
            },
            injected: false,
        };
        assert_eq!(n.feed(&ev(vk::F14, true)), Some(Input::Turn(1)));
        assert_eq!(n.feed(&ev(vk::F14, false)), None);
        assert_eq!(n.feed(&ev(vk::F13, true)), Some(Input::Turn(-1)));
        assert_eq!(n.feed(&ev(vk::F15, true)), Some(Input::Click));
    }
}
