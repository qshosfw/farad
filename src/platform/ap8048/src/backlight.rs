//! Ultrasonic 32-level first-order sigma-delta backlight PWM for TK11 (`PA12` + `TIMER1`).
//!
//! - Uses `11 µs` `TIMER1` ticks (~22.7 kHz ultrasonic carrier — zero audible whine).
//! - Stops `TIMER1` completely at `0%` and `100%` brightness (0% CPU overhead).
//! - Atomic Cortex-M3 bit-band writes to `PA12` (`0x4204_00B0`); preserves default `PA12`
//!   drive strength (do NOT lower `OUTDS` to 8 mA).
//! - Elapsed-time sigma-delta accounting prevents brightness shifts during 40 µs IRQ-masked
//!   BK4829 SPI transactions.

use ap8048_hal::periph::timer::{self, TimerId};
use kern_platform_traits::display::BacklightOutput;

/// Number of sigma-delta brightness steps (`0..=32`).
pub const DUTY_LEVELS: i32 = 32;
/// `TIMER1` tick period in microseconds (ultrasonic ~22.7 kHz).
pub const PWM_TICK_US: u32 = 11;

/// Stateful sigma-delta modulator for `PA12` LCD backlight.
#[derive(Copy, Clone, Debug)]
pub struct Tk11Backlight {
    duty_32: i32,
    owed: i32,
    lit: bool,
}

impl Tk11Backlight {
    pub const fn new() -> Self {
        Self {
            duty_32: 0,
            owed: 0,
            lit: false,
        }
    }

    /// Map Farad's 0..=64 brightness scale to 0..=32 sigma-delta duty.
    #[inline(always)]
    pub const fn scale_64_to_32(level_64: u8) -> i32 {
        let clamped = if level_64 > 64 { 64 } else { level_64 };
        ((clamped as i32) + 1) >> 1
    }

    /// Advance the sigma-delta accumulator by `elapsed_cycles` and return the new LED state.
    #[inline(always)]
    pub fn step_cycles(&mut self, elapsed_cycles: i32) -> bool {
        let delta = elapsed_cycles * self.duty_32
            - if self.lit {
                elapsed_cycles * DUTY_LEVELS
            } else {
                0
            };
        self.owed = (self.owed + delta).clamp(-48_000, 48_000);
        self.lit = self.owed > 0;
        self.lit
    }

    /// Fast ISR entry called from `TIMER1_Handler`.
    #[inline(always)]
    pub fn on_timer1_irq(&mut self, elapsed_cycles: i32) {
        timer::clear_irq(TimerId::Timer1);
        let on = self.step_cycles(elapsed_cycles);
        if on {
            bsp_tk11::LCD_BACKLIGHT.set_high();
        } else {
            bsp_tk11::LCD_BACKLIGHT.set_low();
        }
    }

    /// Apply a new brightness level (`0..=64`) and start/stop `TIMER1` as needed.
    pub fn apply_level(&mut self, level_64: u8, sysclk_hz: u32) {
        let next = Self::scale_64_to_32(level_64);
        if next == self.duty_32 {
            return;
        }
        self.duty_32 = next;
        self.owed = 0;
        if next <= 0 {
            timer::stop(TimerId::Timer1);
            self.lit = false;
            bsp_tk11::LCD_BACKLIGHT.set_low();
        } else if next >= DUTY_LEVELS {
            timer::stop(TimerId::Timer1);
            self.lit = true;
            bsp_tk11::LCD_BACKLIGHT.set_high();
        } else {
            self.lit = true;
            bsp_tk11::LCD_BACKLIGHT.set_high();
            timer::start_periodic(TimerId::Timer1, PWM_TICK_US, sysclk_hz);
        }
    }
}

impl Default for Tk11Backlight {
    fn default() -> Self {
        Self::new()
    }
}

impl BacklightOutput for Tk11Backlight {
    #[inline(always)]
    fn set_pwm(&mut self, level: u8, _rgb: [u16; 3]) {
        self.apply_level(level, crate::platform_api::clk::sysclk_hz());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sigma_delta_tracks_target_duty_accurately() {
        let mut bl = Tk11Backlight::new();
        bl.duty_32 = 8; // 25% duty
        let mut on_count = 0usize;
        for _ in 0..320 {
            if bl.step_cycles(528) {
                on_count += 1;
            }
        }
        // Expect 25% ± 1 step (80 of 320 ticks).
        assert!((78..=82).contains(&on_count), "got {on_count}/320");
    }

    #[test]
    fn scale_64_to_32_endpoints() {
        assert_eq!(Tk11Backlight::scale_64_to_32(0), 0);
        assert_eq!(Tk11Backlight::scale_64_to_32(32), 16);
        assert_eq!(Tk11Backlight::scale_64_to_32(64), 32);
    }
}
