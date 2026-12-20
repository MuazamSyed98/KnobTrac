//! Carries out engine actions with SendInput. Every injected event is stamped with INJECT_TAG.
//!
//! Focus: Ctrl+Tab, undo/redo, arrows and clicks go to the window that already has focus, and
//! the wheel goes to the window under the mouse pointer. Only the window switcher changes focus,
//! because that's its job.
//!
//! The window switcher holds Alt down (like keeping your thumb on Alt during Alt+Tab). Alt is
//! released on a click, before any other action, after 1.5 s without turning, and on pause,
//! picker, unplug or quit, so it can never stay stuck.

use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};

use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_KEYUP,
    MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_WHEEL, MOUSEINPUT, MOUSE_EVENT_FLAGS,
    VIRTUAL_KEY, VK_CONTROL, VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_LWIN, VK_MEDIA_PLAY_PAUSE,
    VK_MENU, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP, VK_VOLUME_DOWN, VK_VOLUME_MUTE,
    VK_VOLUME_UP,
};

use super::INJECT_TAG;
use knobtrac_core::engine::{Action, ArrowKey, ClickAction, TabDirection};

const WHEEL_DELTA: i32 = 120;

/// True while the window switcher is holding Alt down.
static ALT_HELD: AtomicBool = AtomicBool::new(false);

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { 0 },
                time: 0,
                dwExtraInfo: INJECT_TAG,
            },
        },
    }
}

fn mouse(flags: MOUSE_EVENT_FLAGS, data: i32) -> INPUT {
    INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx: 0,
                dy: 0,
                mouseData: data as _,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: INJECT_TAG,
            },
        },
    }
}

/// Press and release a key, with optional modifiers held around it.
fn chord(mods: &[VIRTUAL_KEY], k: VIRTUAL_KEY) -> Vec<INPUT> {
    let mut seq: Vec<INPUT> = mods.iter().map(|&m| key(m, false)).collect();
    seq.push(key(k, false));
    seq.push(key(k, true));
    seq.extend(mods.iter().rev().map(|&m| key(m, true)));
    seq
}

fn send(inputs: &[INPUT]) -> Result<(), String> {
    // SAFETY: the slice is valid for its length and cbSize is the size of one INPUT.
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    };
    if sent as usize == inputs.len() {
        Ok(())
    } else {
        Err(format!(
            "SendInput delivered {sent} of {} events (blocked by a higher-privilege window?)",
            inputs.len()
        ))
    }
}

fn repeat(seq: Vec<INPUT>, count: u32) -> Result<(), String> {
    for _ in 0..count.clamp(1, 64) {
        send(&seq)?;
    }
    Ok(())
}

pub fn alt_held() -> bool {
    ALT_HELD.load(Ordering::SeqCst)
}

/// Let go of Alt if the window switcher is holding it. Safe to call from any thread, any time.
pub fn release_alt() {
    if ALT_HELD.swap(false, Ordering::SeqCst) {
        let _ = send(&[key(VK_MENU, true)]);
    }
}

/// Ctrl+V into the focused window.
pub fn paste() -> Result<(), String> {
    release_alt();
    send(&chord(&[VK_CONTROL], b'V' as VIRTUAL_KEY))
}

fn switch_window(steps: i32) -> Result<(), String> {
    if !ALT_HELD.swap(true, Ordering::SeqCst) {
        send(&[key(VK_MENU, false)])?;
    }
    let seq = if steps > 0 {
        chord(&[], VK_TAB)
    } else {
        chord(&[VK_SHIFT], VK_TAB)
    };
    repeat(seq, steps.unsigned_abs())
}

/// Perform everything except brightness, which has its own worker (see `brightness`).
pub fn perform(action: Action) -> Result<(), String> {
    if !matches!(
        action,
        Action::SwitchWindow(_) | Action::Click(ClickAction::SelectWindow)
    ) {
        release_alt();
    }
    match action {
        Action::SwitchTab { direction, count } => {
            let mods: &[VIRTUAL_KEY] = if direction == TabDirection::Previous {
                &[VK_CONTROL, VK_SHIFT]
            } else {
                &[VK_CONTROL]
            };
            repeat(chord(mods, VK_TAB), count)
        }
        // Positive notches scroll down; the wheel uses negative values for down.
        Action::Scroll(notches) => send(&[mouse(MOUSEEVENTF_WHEEL, -notches * WHEEL_DELTA)]),
        Action::SwitchWindow(steps) => switch_window(steps),
        // Only sent when the knob is in its zoom layer, where its own volume keys don't exist.
        Action::AdjustVolume(n) => {
            let vk = if n > 0 { VK_VOLUME_UP } else { VK_VOLUME_DOWN };
            repeat(chord(&[], vk), n.unsigned_abs())
        }
        Action::History(n) if n > 0 => {
            repeat(chord(&[VK_CONTROL], b'Y' as VIRTUAL_KEY), n.unsigned_abs())
        }
        Action::History(n) => repeat(chord(&[VK_CONTROL], b'Z' as VIRTUAL_KEY), n.unsigned_abs()),
        Action::Arrow { key: k, count } => {
            let vk = match k {
                ArrowKey::Up => VK_UP,
                ArrowKey::Down => VK_DOWN,
                ArrowKey::Left => VK_LEFT,
                ArrowKey::Right => VK_RIGHT,
            };
            repeat(chord(&[], vk), count)
        }
        Action::Click(c) => match c {
            ClickAction::Mute => send(&chord(&[], VK_VOLUME_MUTE)),
            ClickAction::PlayPause => send(&chord(&[], VK_MEDIA_PLAY_PAUSE)),
            ClickAction::NewTab => send(&chord(&[VK_CONTROL], b'T' as VIRTUAL_KEY)),
            ClickAction::ReopenTab => send(&chord(&[VK_CONTROL, VK_SHIFT], b'T' as VIRTUAL_KEY)),
            ClickAction::JumpTop => send(&chord(&[], VK_HOME)),
            ClickAction::JumpBottom => send(&chord(&[], VK_END)),
            ClickAction::MiddleClick => send(&[
                mouse(MOUSEEVENTF_MIDDLEDOWN, 0),
                mouse(MOUSEEVENTF_MIDDLEUP, 0),
            ]),
            ClickAction::Save => send(&chord(&[VK_CONTROL], b'S' as VIRTUAL_KEY)),
            ClickAction::Enter => send(&chord(&[], VK_RETURN)),
            ClickAction::SelectWindow => {
                if alt_held() {
                    release_alt(); // letting go of Alt picks the highlighted window
                    Ok(())
                } else {
                    send(&chord(&[VK_LWIN], VK_TAB)) // Task View
                }
            }
            // Handled by the engine or the brightness worker; never sent here.
            ClickAction::Nothing
            | ClickAction::NextMode
            | ClickAction::ToggleArrowAxis
            | ClickAction::ToggleDim => Ok(()),
        },
        // Brightness goes to its worker; clipboard and launcher choices are handled on the UI
        // thread, which owns that data.
        Action::Brightness(_) | Action::ClipboardPaste | Action::LaunchSelected => Ok(()),
    }
}
