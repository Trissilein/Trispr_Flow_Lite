//! Everything OS-specific sits behind this module so macOS can follow later
//! with a sibling file and the same function names.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;
