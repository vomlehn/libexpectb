//! Debug output, which is off unless enabled with set_debug()

use std::sync::atomic::{AtomicBool, Ordering};

static DEBUG: AtomicBool = AtomicBool::new(false);

// Turn debug output on or off
pub fn set_debug(enabled: bool) {
    DEBUG.store(enabled, Ordering::Relaxed);
}

pub fn debug_enabled() -> bool {
    DEBUG.load(Ordering::Relaxed)
}

// Print a line to stderr if debug output is enabled. Takes the same arguments
// as println!().
#[macro_export]
macro_rules! debug {
    ($($arg:tt)*)=>{
        if $crate::debug::debug_enabled() {
            eprintln!($($arg)*);
        }
    };
}
