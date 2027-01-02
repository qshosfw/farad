//! External Hardware Port Security & Debug Lockdown (SWD, UART Memory Dump Guard).
//!
//! Delegates pin-level SWD lockdown to `bsp::swd` (`PA13`/`PA14` on PY32F071,
//! `PC13`/`PC14` on AP8048) with 0 B Flash overhead.

/// Sets SWD debug port lock status.
/// When `enabled` is false, SWD pins are disabled to prevent external memory dumping.
#[inline(always)]
pub fn set_swd_enabled(enabled: bool) {
    bsp::swd::set_enabled(enabled);
}

/// Queries current SWD debug port lock status.
#[inline(always)]
pub fn is_swd_enabled() -> bool {
    bsp::swd::is_enabled()
}
