//! Zero-cost `#[inline(always)]` MCU-agnostic platform facade for `PY32F071xB`.
//!
//! `src/firmware` calls `bsp::{time, wdt, swd, vault, rtc, div, irq}` rather than
//! importing `py32_hal` / `py32_pac` directly. Every function inlines to the exact
//! same instruction sequence (`0 B` Flash overhead) while allowing `src/platform/ap8048`
//! (and future MCU platforms) to provide symmetric drop-in implementations.

/// Monotonic millisecond/microsecond clock and blocking delays.
pub mod time {
    #[inline(always)]
    pub fn millis() -> u32 {
        py32_hal::delay::millis()
    }

    #[inline(always)]
    pub fn micros() -> u32 {
        py32_hal::delay::micros()
    }

    #[inline(always)]
    pub fn delay_ms(ms: u32) {
        py32_hal::delay::delay_ms(ms);
    }

    #[inline(always)]
    pub fn delay_us(us: u32) {
        py32_hal::delay::delay_us(us);
    }
}

/// Hardware watchdog and reset-cause introspection.
pub mod wdt {
    pub use py32_hal::wdt::{ResetCause, Watchdog};

    #[inline(always)]
    pub fn is_power_on_flag(raw_csr: u32) -> bool {
        (raw_csr & py32_pac::rcc::CSR_PWRRSTF) != 0
    }
}

/// Hardware 32÷32 divider (uses PY32F071 `DIV` peripheral; native `UDIV` on Cortex-M3).
pub mod div {
    #[inline(always)]
    pub fn udivmod(num: u32, den: u32) -> (u32, u32) {
        py32_hal::div::udivmod(num, den)
    }
}

/// SWD debug-port lockdown (`PA13`/`PA14` on PY32F071; `PC13`/`PC14` on AP8048).
pub mod swd {
    use py32_hal::gpio::Pin;
    use py32_hal::pac::gpio::{AF0, GPIOA_BASE, MODE_AF, MODE_INPUT, MODER_OFFSET};

    const SWDIO_PIN: u8 = 13;
    const SWCLK_PIN: u8 = 14;
    const SWD_MODER_MASK: u32 = (0b11 << (SWDIO_PIN * 2)) | (0b11 << (SWCLK_PIN * 2));
    const SWD_MODER_AF: u32 = (MODE_AF << (SWDIO_PIN * 2)) | (MODE_AF << (SWCLK_PIN * 2));

    #[inline(always)]
    pub fn set_enabled(enabled: bool) {
        if enabled {
            Pin::new(GPIOA_BASE, SWDIO_PIN).set_af(AF0);
            Pin::new(GPIOA_BASE, SWCLK_PIN).set_af(AF0);
        }
        let moder_reg = (GPIOA_BASE + MODER_OFFSET) as *mut u32;
        cortex_m::interrupt::free(|_| unsafe {
            let moder = moder_reg.read_volatile();
            let next = if enabled {
                (moder & !SWD_MODER_MASK) | SWD_MODER_AF
            } else {
                (moder & !SWD_MODER_MASK)
                    | ((MODE_INPUT << (SWDIO_PIN * 2)) | (MODE_INPUT << (SWCLK_PIN * 2)))
            };
            moder_reg.write_volatile(next);
        });
    }

    #[inline(always)]
    pub fn is_enabled() -> bool {
        let moder_reg = (GPIOA_BASE + MODER_OFFSET) as *const u32;
        unsafe { (moder_reg.read_volatile() & SWD_MODER_MASK) == SWD_MODER_AF }
    }
}

/// Security vault A/B flash backing store (`SECVAULT_PAGE_A`/`B` on PY32F071).
pub mod vault {
    #[inline(always)]
    pub fn read_slots() -> (&'static [u8; 128], &'static [u8; 128]) {
        unsafe {
            (
                &*(py32_hal::flash::SECVAULT_PAGE_A as *const [u8; 128]),
                &*(py32_hal::flash::SECVAULT_PAGE_B as *const [u8; 128]),
            )
        }
    }

    #[inline(always)]
    pub fn program_slot(slot: u8, payload: &[u8; 128]) -> Result<(), ()> {
        let mut page = [0xFFu8; py32_hal::flash::FLASH_PAGE_SIZE];
        page[..128].copy_from_slice(payload);
        let addr = if slot == 0 {
            py32_hal::flash::SECVAULT_PAGE_A
        } else {
            py32_hal::flash::SECVAULT_PAGE_B
        };
        py32_hal::flash::InternalFlash::program_page(addr, &page).map_err(|_| ())
    }
}

/// Hardware real-time clock facade (`32.768 kHz` LSE / LSI on PY32F071).
pub mod rtc {
    pub use py32_hal::rtc::{RealTimeClock, RtcClockSource};
}

/// Telemetry ADC type alias for platform-neutral service signatures.
pub mod telemetry {
    pub type SystemAdc = py32_hal::adc::Adc;
}

/// System clock tree facade.
pub mod clk {
    #[inline(always)]
    pub fn sysclk_hz() -> u32 {
        py32_hal::rcc::sysclk_hz()
    }

    #[inline(always)]
    pub fn set_sysclk_index(idx: u8) {
        py32_hal::rcc::set_sysclk_index(idx);
    }

    #[inline(always)]
    pub fn set_sysclk_16mhz() {
        py32_hal::rcc::set_sysclk_16mhz();
    }

    #[inline(always)]
    pub fn set_sysclk_48mhz() {
        py32_hal::rcc::set_sysclk_48mhz();
    }
}

/// Primary host/console UART facade.
pub mod uart {
    pub use py32_hal::uart::{
        clear_errors, is_active, is_readable, set_baud, wait_tx_complete, write_bytes,
    };
}

/// Silicon identity & factory flash-size info facade.
pub mod sysinfo {
    pub use py32_hal::uid::SystemInfo;
}

/// Baseband audio DMA ring facade.
pub mod audio_dma {
    pub use py32_hal::audio_dma::*;
}

/// Cortex-M core interrupt helpers.
pub mod irq {
    #[inline(always)]
    pub fn trigger_pendsv() {
        unsafe { (py32_pac::SCB_ICSR as *mut u32).write_volatile(1 << 28) };
    }
}
