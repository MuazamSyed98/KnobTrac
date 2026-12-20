//! knobtrac-diag — prove what the knob actually sends (Milestone 1).
//!
//! `events` and `analysis` are plain Rust and compile everywhere (so their tests run on any
//! machine). `win` and `cli` talk to Windows and only build on Windows, or on another OS with
//! `--features wincheck` for a type check.

// On other OSes only the tests use these modules.
#![cfg_attr(not(any(windows, feature = "wincheck")), allow(dead_code))]

mod analysis;
mod events;

#[cfg(any(windows, feature = "wincheck"))]
mod cli;
#[cfg(any(windows, feature = "wincheck"))]
mod win;

#[cfg(any(windows, feature = "wincheck"))]
fn main() {
    std::process::exit(cli::run());
}

#[cfg(not(any(windows, feature = "wincheck")))]
fn main() {
    eprintln!("knobtrac-diag reads Windows Raw Input and only runs on Windows. Try `cargo run -p knobtrac-sim` instead.");
    std::process::exit(2);
}
