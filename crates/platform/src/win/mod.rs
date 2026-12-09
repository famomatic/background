//! Windows desktop embedding (PLAN §8.1).
//!
//! UNVERIFIED: written without access to Windows. It compiles for the Windows
//! target, but nobody has seen it run. `embed-spike --dump` prints the window
//! tree so the structure on a real machine (including 24H2) can be checked.

pub mod embed;
pub mod system;
pub mod tray;
