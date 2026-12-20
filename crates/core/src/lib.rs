//! # knobtrac-core
//!
//! Everything in this crate is pure logic: no Windows calls, no threads, no clocks.
//! That is deliberate. The same code runs against the real dial, the simulator and the
//! test suite, so a bug found in a test is a bug in the real app and vice versa.
//!
//! The pipeline is:
//!
//! ```text
//! OS report ──► RawEvent ──► Normalizer ──► Input ──► Engine ──► Output ──► (OS layer acts)
//!               (input.rs)    (input.rs)            (engine.rs)
//! ```
//!
//! * [`input`] turns raw reports (HID consumer usages, virtual keys, relative axes) into
//!   clean `Click` / `Turn(steps)` inputs: it drops neutral reports, auto-repeats, events on
//!   the wrong path and anything we injected ourselves.
//! * [`engine`] is the mode state machine. It decides *what* should happen, never *how*.
//! * [`device`] decides which physical device we listen to and handles unplug/replug.
//! * [`settings`] is the versioned JSON config with validation, atomic save and recovery.

pub mod clicks;
pub mod controller;
pub mod device;
pub mod engine;
pub mod hotkey;
pub mod input;
pub mod mode;
pub mod settings;
pub mod zoomkeys;

pub use engine::{
    Action, Context, Engine, EngineConfig, Foreground, Input, ModeConfig, Notice, Output,
};
pub use mode::Mode;
