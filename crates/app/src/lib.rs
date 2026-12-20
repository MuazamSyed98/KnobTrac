//! knobtrac app library: the overlay renderer (portable) and the Windows runner.

pub mod clipdata;
pub mod render;

#[cfg(any(windows, feature = "wincheck"))]
pub mod win;
