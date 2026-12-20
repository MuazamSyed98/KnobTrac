//! knobTrac — a tray app that turns a USB volume knob into a multi-mode controller.
//!
//!
//!   cargo run -p knobtrac                    development build, with a console for the log
//!   cargo build --release -p knobtrac        target\release\knobtrac.exe, no console
//!
//! Emergency keys (always registered before anything is intercepted):
//!   Ctrl+Alt+Shift+P  pause / resume       Ctrl+Alt+Shift+Q  quit
//! Windows removes the keyboard hook with the process, however it ends.

// Release builds are a normal Windows app with no console window. Debug builds (cargo run)
// keep the console so the log is visible while developing.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(windows, feature = "wincheck"))]
fn main() {
    std::process::exit(knobtrac::win::run::run());
}

#[cfg(not(any(windows, feature = "wincheck")))]
fn main() {
    eprintln!("knobtrac needs Windows. Try `cargo run -p knobtrac-sim` instead.");
    std::process::exit(2);
}
