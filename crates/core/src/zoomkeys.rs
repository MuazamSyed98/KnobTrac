//! Recognises the shortcuts the knob sends from its built-in zoom layer, so the keyboard hook
//! can block them without blocking the same shortcuts typed on a real keyboard.
//!
//! The problem: a low-level keyboard hook can't see which device a key came from, and Ctrl+=,
//! Ctrl+- and Ctrl+S are ordinary shortcuts people use. The hardware capture (2026-12-20)
//! shows how the knob is different from a person:
//!
//! ```text
//!   28679.0 ms  Ctrl down
//!   28679.3 ms  =    down      <- 0.3 ms after Ctrl: no human is that fast
//!   28679.6 ms  Ctrl up
//!   28679.7 ms  =    up
//! ```
//!
//! So a zoom key is the knob's only when it comes **within a few milliseconds of a fresh Ctrl
//! press** (not an auto-repeat of a Ctrl that is being held), with no other key in between.
//! Ctrl itself always goes through, because it can't be taken back once it's let through: apps
//! see a bare Ctrl tap, which does nothing. The matching key-up is blocked too, so no app ever
//! sees half a key press.
//!
//! Keys knobTrac injected itself are ignored completely (knobTrac sends Ctrl+S for Save).
//!
//! Two clocks are used: the precise time the hook saw the key (microseconds), and the time
//! Windows stamped on it (milliseconds, ticking in ~16 ms steps). Both must agree, so two keys
//! that only *look* simultaneous because the hook thread was briefly busy still don't count.

use crate::controller::ZoomKey;

/// How close the key must follow Ctrl, as seen by the hook. The knob takes under 1 ms.
pub const WINDOW_US: u64 = 8_000;
/// The same, in Windows' own timestamps, which only move in steps of about 16 ms.
pub const WINDOW_TICKS_MS: u32 = 16;

pub mod vk {
    pub const CONTROL: u16 = 0x11;
    pub const LCONTROL: u16 = 0xA2;
    pub const RCONTROL: u16 = 0xA3;
    /// The `=` / `+` key.
    pub const OEM_PLUS: u16 = 0xBB;
    /// The `-` / `_` key.
    pub const OEM_MINUS: u16 = 0xBD;
    pub const S: u16 = 0x53;
}

/// What the hook should do with one key event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    /// Swallow it. `Some` = this is a knob gesture to report.
    Block(Option<ZoomKey>),
}

#[derive(Debug, Clone, Default)]
pub struct Recognizer {
    ctrl_down: bool,
    /// When a fresh Ctrl press happened, if nothing else has been pressed since:
    /// (hook time in µs, Windows time in ms).
    fresh_ctrl: Option<(u64, u32)>,
    /// Zoom keys whose key-down was swallowed and whose key-up must be swallowed too.
    swallowed: Vec<u16>,
}

fn zoom_key(vk: u16) -> Option<ZoomKey> {
    match vk {
        vk::OEM_PLUS => Some(ZoomKey::ZoomIn),
        vk::OEM_MINUS => Some(ZoomKey::ZoomOut),
        vk::S => Some(ZoomKey::Save),
        _ => None,
    }
}

fn is_ctrl(vk: u16) -> bool {
    matches!(vk, vk::CONTROL | vk::LCONTROL | vk::RCONTROL)
}

impl Recognizer {
    pub fn new() -> Self {
        Self::default()
    }

    /// One key event, in the order the hook sees them.
    /// * `armed`: knob control is active. When it isn't, nothing new is blocked (but the
    ///   key-up of an already swallowed key still is).
    /// * `now_us`: a precise clock read by the hook; `tick_ms`: the event's Windows timestamp.
    pub fn key(
        &mut self,
        vk: u16,
        down: bool,
        injected: bool,
        armed: bool,
        now_us: u64,
        tick_ms: u32,
    ) -> Verdict {
        if injected {
            return Verdict::Pass;
        }
        if !down {
            if is_ctrl(vk) {
                self.ctrl_down = false;
                self.fresh_ctrl = None;
            } else if let Some(i) = self.swallowed.iter().position(|&s| s == vk) {
                self.swallowed.swap_remove(i);
                return Verdict::Block(None);
            }
            return Verdict::Pass;
        }
        if is_ctrl(vk) {
            // A held Ctrl auto-repeats; only a new press can start the knob's pattern.
            self.fresh_ctrl = if self.ctrl_down {
                None
            } else {
                Some((now_us, tick_ms))
            };
            self.ctrl_down = true;
            return Verdict::Pass;
        }
        let fresh = self.fresh_ctrl.take();
        if self.swallowed.contains(&vk) {
            return Verdict::Block(None); // a repeat of a key we're already swallowing
        }
        let Some(key) = zoom_key(vk) else {
            return Verdict::Pass;
        };
        let machine_fast = fresh.is_some_and(|(us, ms)| {
            now_us.saturating_sub(us) <= WINDOW_US && tick_ms.wrapping_sub(ms) <= WINDOW_TICKS_MS
        });
        if armed && machine_fast {
            self.swallowed.push(vk);
            Verdict::Block(Some(key))
        } else {
            Verdict::Pass
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rig {
        r: Recognizer,
        armed: bool,
    }

    impl Rig {
        fn new() -> Self {
            Rig {
                r: Recognizer::new(),
                armed: true,
            }
        }
        /// `t_us` drives both clocks (Windows' clock in 15.6 ms steps, like the real one).
        fn ev(&mut self, vk: u16, down: bool, t_us: u64) -> Verdict {
            let tick = ((t_us / 15_625) * 15_625 / 1000) as u32;
            self.r.key(vk, down, false, self.armed, t_us, tick)
        }
        /// The knob's exact pattern from the capture, starting at `t_us`.
        fn knob(&mut self, key: u16, t_us: u64) -> [Verdict; 4] {
            [
                self.ev(vk::LCONTROL, true, t_us),
                self.ev(key, true, t_us + 300),
                self.ev(vk::LCONTROL, false, t_us + 600),
                self.ev(key, false, t_us + 700),
            ]
        }
    }

    const PASS: Verdict = Verdict::Pass;

    #[test]
    fn the_knobs_pattern_is_blocked_and_reported() {
        let mut g = Rig::new();
        assert_eq!(
            g.knob(vk::OEM_PLUS, 1_000_000),
            [
                PASS,
                Verdict::Block(Some(ZoomKey::ZoomIn)),
                PASS,
                Verdict::Block(None)
            ]
        );
        assert_eq!(
            g.knob(vk::OEM_MINUS, 2_000_000)[1],
            Verdict::Block(Some(ZoomKey::ZoomOut))
        );
        assert_eq!(
            g.knob(vk::S, 3_000_000)[1],
            Verdict::Block(Some(ZoomKey::Save))
        );
    }

    #[test]
    fn straddling_a_windows_tick_still_counts() {
        let mut g = Rig::new();
        // Ctrl just before a tick boundary, the key just after: Windows' stamps differ by 15.
        let t = 15_625 * 64 - 100;
        assert_eq!(g.knob(vk::S, t)[1], Verdict::Block(Some(ZoomKey::Save)));
    }

    #[test]
    fn a_person_typing_the_same_shortcuts_is_never_blocked() {
        let mut g = Rig::new();
        // Ctrl, then = 90 ms later (a fast person).
        assert_eq!(g.ev(vk::LCONTROL, true, 0), PASS);
        assert_eq!(g.ev(vk::OEM_PLUS, true, 90_000), PASS);
        assert_eq!(g.ev(vk::OEM_PLUS, false, 150_000), PASS);
        // Still holding Ctrl: auto-repeat Ctrl right before a second = isn't fresh.
        assert_eq!(g.ev(vk::LCONTROL, true, 500_000), PASS);
        assert_eq!(g.ev(vk::S, true, 500_500), PASS, "Ctrl was already held");
        assert_eq!(g.ev(vk::S, false, 560_000), PASS);
        assert_eq!(g.ev(vk::LCONTROL, false, 600_000), PASS);
    }

    #[test]
    fn another_key_in_between_breaks_the_pattern() {
        let mut g = Rig::new();
        g.ev(vk::LCONTROL, true, 0);
        g.ev(0x41, true, 100); // A
        assert_eq!(g.ev(vk::S, true, 200), PASS);
    }

    #[test]
    fn a_stalled_hook_does_not_make_a_person_look_like_the_knob() {
        let mut g = Rig::new();
        // The hook saw them 0.2 ms apart, but Windows stamped them 100 ms apart.
        assert_eq!(g.r.key(vk::LCONTROL, true, false, true, 0, 1000), PASS);
        assert_eq!(g.r.key(vk::S, true, false, true, 200, 1100), PASS);
    }

    #[test]
    fn injected_keys_and_disarmed_hook_pass() {
        let mut g = Rig::new();
        assert_eq!(g.r.key(vk::LCONTROL, true, true, true, 0, 0), PASS);
        assert_eq!(g.r.key(vk::S, true, true, true, 300, 0), PASS);
        g.armed = false;
        assert_eq!(g.knob(vk::OEM_PLUS, 1_000_000), [PASS; 4]);
    }

    #[test]
    fn disarming_mid_press_still_swallows_the_key_up() {
        let mut g = Rig::new();
        g.ev(vk::LCONTROL, true, 0);
        assert_eq!(g.ev(vk::S, true, 300), Verdict::Block(Some(ZoomKey::Save)));
        g.armed = false;
        g.ev(vk::LCONTROL, false, 600);
        assert_eq!(g.ev(vk::S, false, 700), Verdict::Block(None));
        assert_eq!(g.ev(vk::S, false, 800), PASS, "only once");
    }
}
