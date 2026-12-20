//! Windows glue. Each file owns one OS concern; the decisions live in knobtrac-core.

// Window, icon and menu handles (HWND, HICON…) are typed as raw pointers but are opaque ids
// that only Windows reads; this code never dereferences them, so the lint doesn't apply.
#![allow(clippy::not_unsafe_ptr_arg_deref)]

pub mod brightness;
pub mod clipboard;
pub mod foreground;
pub mod hook;
pub mod inject;
pub mod launcher;
pub mod overlay;
pub mod rawinput;
pub mod run;
pub mod system;
pub mod tray;

/// Tag stamped on every event knobTrac injects (dwExtraInfo), so the hook never blocks our own
/// keys and they can be recognised anywhere else. "KNOB" in ASCII.
pub const INJECT_TAG: usize = 0x4B4E_4F42;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}
