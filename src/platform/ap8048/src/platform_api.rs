//! Zero-cost `#[inline(always)]` MCU-agnostic platform facade for `AP8048CNF2`.
//!
//! Mirrors `py32-platform`'s `bsp::{time, wdt, clk, swd, uart, div, irq}` surface
//! so portable `src/firmware` code compiles identically with 0 B Flash overhead.

use core::sync::atomic::{AtomicU32, Ordering};

/// Monotonic 1 ms tick counter incremented from `SysTick_Handler`.
static MS_TICKS: AtomicU32 = AtomicU32::new(0);
/// Active core clock frequency in Hz (`48_000_000` on RC48M, `96_000_000` on DPLL).
static SYSCLK_HZ: AtomicU32 = AtomicU32::new(48_000_000);

/// Monotonic millisecond/microsecond clock and cycle-accurate delays.
pub mod time {
    use super::*;

    /// Called once per millisecond from `SysTick_Handler`.
    #[inline(always)]
    pub fn on_systick_1ms() {
        MS_TICKS.fetch_add(1, Ordering::Relaxed);
    }

    /// Reset monotonic tick counter at cold boot.
    #[inline(always)]
    pub fn reset_ticks() {
        MS_TICKS.store(0, Ordering::Relaxed);
    }

    #[inline(always)]
    pub fn millis() -> u32 {
        MS_TICKS.load(Ordering::Relaxed)
    }

    #[inline(always)]
    pub fn micros() -> u32 {
        MS_TICKS.load(Ordering::Relaxed).wrapping_mul(1_000)
    }

    #[inline(always)]
    pub fn delay_us(us: u32) {
        let mhz = (SYSCLK_HZ.load(Ordering::Relaxed) / 1_000_000).max(1);
        cortex_m::asm::delay(us.saturating_mul(mhz));
    }

    #[inline(always)]
    pub fn delay_ms(ms: u32) {
        let start = millis();
        while millis().wrapping_sub(start) < ms {
            cortex_m::asm::nop();
        }
    }
}

/// Hardware watchdog facade (`0x4002_010C..20`).
pub mod wdt {
    pub use ap8048_hal::sys::wdg::{WdgStep, disable, enable, feed};

    pub struct Watchdog;

    impl Watchdog {
        #[inline(always)]
        pub fn feed() {
            ap8048_hal::sys::wdg::feed();
        }

        #[inline(always)]
        pub fn disable() {
            ap8048_hal::sys::wdg::disable();
        }
    }
}

/// System clock tree facade (`RC48M` default for zero DPLL RF spurs; 96 MHz DPLL on demand).
pub mod clk {
    use super::*;
    pub use ap8048_hal::sys::clk::{
        close_dpll, enable_gates, enable_modules, gate, get_sys_div, module, set_sys_div,
        switch_dpll_to_rc48m,
    };

    #[inline(always)]
    pub fn sysclk_hz() -> u32 {
        SYSCLK_HZ.load(Ordering::Relaxed)
    }

    #[inline(always)]
    pub fn set_measured_sysclk_hz(hz: u32) {
        SYSCLK_HZ.store(hz, Ordering::Relaxed);
    }
}

/// Hardware 32÷32 divider — uses native ARMv7-M `UDIV` instruction on Cortex-M3!
pub mod div {
    #[inline(always)]
    pub fn udivmod(num: u32, den: u32) -> (u32, u32) {
        if den == 0 {
            return (u32::MAX, num);
        }
        let q = num / den;
        let r = num - q.wrapping_mul(den);
        (q, r)
    }
}

/// SWD debug-port control (`PC13` SWCLK / `PC14` SWDIO on AP8048).
pub mod swd {
    const CFG3_SEL: u32 = ap8048_pac::GPIO_BASE + 0xB8;

    #[inline(always)]
    pub fn set_enabled(enabled: bool) {
        cortex_m::interrupt::free(|_| unsafe {
            let ptr = CFG3_SEL as *mut u32;
            let v = ptr.read_volatile();
            if enabled {
                ptr.write_volatile(v | (1 << 16));
            } else {
                ptr.write_volatile(v & !(1 << 16));
            }
        });
    }

    #[inline(always)]
    pub fn is_enabled() -> bool {
        unsafe { ((CFG3_SEL as *const u32).read_volatile() & (1 << 16)) != 0 }
    }
}

/// Primary host / RigWire `BUART` facade (`PA25` TX / `PA24` RX).
pub mod uart {
    pub use ap8048_hal::periph::buart::{init_8n1, try_read_byte, write_bytes};
}

/// Cortex-M3 core interrupt helpers.
pub mod irq {
    const SCB_ICSR: u32 = 0xE000_ED04;

    #[inline(always)]
    pub fn trigger_pendsv() {
        unsafe { (SCB_ICSR as *mut u32).write_volatile(1 << 28) };
    }
}
