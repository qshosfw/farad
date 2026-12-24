//! 12-bit Analog-to-Digital Converter (ADC1) driver for PY32F071.
//!
//! Provides battery voltage (VBAT on Channel 8 / PB0), VDDA reference, and MCU temperature.

use crate::rcc;
use pac::adc;

/// Factory temperature sensor calibration values (measured at VDDA = 3.30 V on PY32F071).
/// Verified on physical UV-K1 / UV-K5v3 PY32F071 silicon (`TS_CAL1` = 25 °C, `TS_CAL2` = 85 °C).
const TS_CAL1: *const u16 = 0x1FFF_3228 as *const u16; // 25°C @ 3.30V
const TS_CAL2: *const u16 = 0x1FFF_3230 as *const u16; // 85°C @ 3.30V
const TS_CAL1_DECI_C: i16 = 250;
const TS_CAL_SPAN_DECI_C: u32 = 600; // 85.0°C - 25.0°C
const TS_CAL_VDDA_MV: u32 = 3300;
const VREFINT_MV: u16 = 1200; // Typical 1.2V

/// 12-bit ADC handle for single-ended analog measurements.
pub struct Adc;

impl Adc {
    /// Initialize ADC1 peripheral clock and basic configuration.
    pub fn init() -> Self {
        rcc::enable_gpio_clocks();
        crate::gpio::set_pins_analog(pac::gpio::GPIOB_BASE, pac::gpio::PIN_0 | pac::gpio::PIN_1);
        rcc::enable_adc1();

        unsafe {
            // Wait for ADC clock to stabilize
            crate::delay::delay_us(100);

            // 1. Reset control registers: 12-bit, single-conversion, scan disabled
            adc::ADC_CR1.write_volatile(0);
            adc::ADC_SQR1.write_volatile(0);

            // 2. Set 239.5 cycle sampling time across all channels by default (SMPR1, SMPR2, SMPR3)
            adc::ADC_SMPR1.write_volatile(0x00FF_FFFF);
            adc::ADC_SMPR2.write_volatile(0x3FFF_FFFF);
            adc::ADC_SMPR3.write_volatile(0x3FFF_FFFF);

            // 3. Configure Trigger Source as SWSTART (EXTSEL = 0b111)
            adc::ADC_CR2.write_volatile(adc::CR2_EXTSEL_SWSTART);

            // 4. Start ADC Calibration (ADC must be disabled / ADON=0)
            adc::ADC_CR2.write_volatile(adc::CR2_CAL | adc::CR2_EXTSEL_SWSTART);
            let mut cal_timeout = 100_000;
            while (adc::ADC_CR2.read_volatile() & adc::CR2_CAL) != 0 && cal_timeout > 0 {
                cal_timeout -= 1;
            }

            // 5. Enable ADC (ADON = 1) and wait tSTAB (~150us)
            adc::ADC_CR2.write_volatile(adc::CR2_ADON | adc::CR2_EXTSEL_SWSTART);
            crate::delay::delay_us(150);
        }

        Self
    }

    /// Power down ADC1 analog bias (`ADON = 0`, `TSVREFE = 0`) to eliminate ~150-300 uA
    /// standby leakage during STOP or idle periods. `sample_injected_telemetry()` powers it back on lazily.
    pub fn power_down() {
        unsafe {
            if (pac::rcc::RCC_APB2ENR.read_volatile() & pac::rcc::APB2ENR_ADC1) != 0 {
                let cr2 = adc::ADC_CR2.read_volatile();
                adc::ADC_CR2.write_volatile(cr2 & !(adc::CR2_ADON | adc::CR2_TSVREFE));
            }
        }
    }

    /// Configure single-channel analog watchdog thresholds (12-bit counts).
    pub fn configure_watchdog(&self, channel: u8, low: u16, high: u16, enable_irq: bool) {
        unsafe {
            adc::ADC_LTR.write_volatile((low & 0x0FFF) as u32);
            adc::ADC_HTR.write_volatile((high & 0x0FFF) as u32);
            let mut cr1 = adc::ADC_CR1.read_volatile() & !(0x1F | adc::CR1_AWDIE);
            cr1 |= (channel as u32 & 0x1F) | adc::CR1_AWDSGL | adc::CR1_AWDEN;
            if enable_irq {
                cr1 |= adc::CR1_AWDIE;
            }
            adc::ADC_CR1.write_volatile(cr1);
            adc::ADC_SR.write_volatile(!adc::SR_AWD);
        }
    }

    /// Returns true if the analog watchdog threshold flag is latched.
    #[inline]
    pub fn watchdog_triggered(&self) -> bool {
        unsafe { (adc::ADC_SR.read_volatile() & adc::SR_AWD) != 0 }
    }

    /// Clear analog watchdog threshold flag.
    #[inline]
    pub fn clear_watchdog(&self) {
        unsafe {
            adc::ADC_SR.write_volatile(!adc::SR_AWD);
        }
    }

    /// Configure per-channel acquisition time (`cycles_code`: `0`=1.5, `1`=7.5, `2`=13.5,
    /// `3`=28.5, `5`=55.5, `7`=239.5 cycles) in `ADC_SMPR1`/`SMPR2`/`SMPR3`.
    pub fn set_sample_time(channel: u8, cycles_code: u8) {
        let ch = channel as u32;
        let val = (cycles_code as u32) & 0x07;
        unsafe {
            let (reg, shift) = if ch < 10 {
                (adc::ADC_SMPR2, ch * 3)
            } else if ch < 18 {
                (adc::ADC_SMPR1, (ch - 10) * 3)
            } else {
                (adc::ADC_SMPR3, (ch - 18) * 3)
            };
            let cur = reg.read_volatile();
            reg.write_volatile((cur & !(0x07 << shift)) | (val << shift));
        }
    }

    /// Perform one blocking 12-bit ADC conversion (`0..=4095`) on hardware `channel` (`0..=17`).
    ///
    /// Caller must ensure regular-group DMA capture is stopped before invoking this method.
    pub fn read_channel_raw(channel: u8, cycles_code: u8) -> u16 {
        Self::set_sample_time(channel, cycles_code);
        unsafe {
            let mut cr2 = adc::ADC_CR2.read_volatile();
            if (cr2 & adc::CR2_ADON) == 0 {
                cr2 |= adc::CR2_ADON | adc::CR2_EXTSEL_SWSTART;
                adc::ADC_CR2.write_volatile(cr2);
                crate::delay::delay_us(150);
            }
            if (channel == 16 || channel == 17) && (cr2 & adc::CR2_TSVREFE) == 0 {
                cr2 |= adc::CR2_TSVREFE;
                adc::ADC_CR2.write_volatile(cr2);
                crate::delay::delay_us(20);
            }
            adc::ADC_SQR1.write_volatile(0);
            adc::ADC_SQR3.write_volatile(channel as u32 & 0x1F);
            adc::ADC_SR.write_volatile(!adc::SR_EOC);
            adc::ADC_CR2.write_volatile(cr2 | adc::CR2_EXTTRIG | adc::CR2_SWSTART);
            let mut timeout = 50_000u32;
            while (adc::ADC_SR.read_volatile() & adc::SR_EOC) == 0 && timeout > 0 {
                timeout -= 1;
            }
            if timeout == 0 {
                0
            } else {
                (adc::ADC_DR.read_volatile() & 0x0FFF) as u16
            }
        }
    }

    /// Arm or disarm hardware analog watchdog (`ADC_LTR` / `ADC_HTR` / `ADC_CR1_AWDEN`).
    pub fn arm_watchdog(channel: u8, low: u16, high: u16, enable: bool) {
        unsafe {
            adc::ADC_LTR.write_volatile((low & 0x0FFF) as u32);
            adc::ADC_HTR.write_volatile((high & 0x0FFF) as u32);
            let mut cr1 = adc::ADC_CR1.read_volatile()
                & !(adc::CR1_AWDCH_MASK | adc::CR1_AWDEN | adc::CR1_AWDSGL);
            if enable {
                cr1 |= (channel as u32 & 0x1F) | adc::CR1_AWDSGL | adc::CR1_AWDEN;
            }
            adc::ADC_CR1.write_volatile(cr1);
            adc::ADC_SR.write_volatile(!adc::SR_AWD);
        }
    }

    /// Poll hardware analog watchdog latch (`SR_AWD`); optionally clear the flag.
    #[inline]
    pub fn poll_watchdog(clear: bool) -> bool {
        unsafe {
            let hit = (adc::ADC_SR.read_volatile() & adc::SR_AWD) != 0;
            if hit && clear {
                adc::ADC_SR.write_volatile(!adc::SR_AWD);
            }
            hit
        }
    }

    /// Read latest 12-bit injected channel result from JDR1.
    #[inline]
    pub fn read_jdr1_raw(&self) -> u16 {
        unsafe { (adc::ADC_JDR1.read_volatile() & 0x0FFF) as u16 }
    }

    fn vref_raw_to_mv(v_raw: u16) -> u16 {
        if v_raw == 0 {
            3300
        } else {
            crate::div::udiv(VREFINT_MV as u32 * 4095, v_raw as u32) as u16
        }
    }

    /// Convert raw 12-bit temperature ADC reading to deci-°C using PY32F071 25 °C / 85 °C
    /// factory calibration points normalized to `3.30 V`.
    pub fn calc_temp_deci_c(ts_raw: u16, vdda_mv: u16, c1: u16, c2: u16) -> i16 {
        let vdda = if !(1800..=3800).contains(&vdda_mv) {
            TS_CAL_VDDA_MV
        } else {
            vdda_mv as u32
        };
        let ts_data = ts_raw as u32;
        let ts_norm = crate::div::udiv(ts_data * vdda + (TS_CAL_VDDA_MV >> 1), TS_CAL_VDDA_MV);
        let c1 = c1 as u32;
        let c2 = c2 as u32;

        let deci_c = if (200..=3800).contains(&c1) && c2 <= 4000 && c2 >= c1 + 50 {
            let cal_span = c2 - c1;
            let delta = crate::div::udiv(
                ts_norm.abs_diff(c1) * TS_CAL_SPAN_DECI_C + (cal_span >> 1),
                cal_span,
            ) as i16;
            if ts_norm >= c1 {
                TS_CAL1_DECI_C + delta
            } else {
                TS_CAL1_DECI_C - delta
            }
        } else {
            // Uncalibrated fallback (~2.5 mV/°C, ~760 mV @ 25 °C)
            let mv = crate::div::udiv(ts_data * vdda + 2047, 4095) as i32;
            TS_CAL1_DECI_C + ((mv - 760) * 4) as i16
        };
        deci_c.clamp(-400, 1250)
    }

    fn temp_raw_to_deci_c(ts_raw: u16, vdda_mv: u16) -> i16 {
        unsafe {
            let c1 = TS_CAL1.read_volatile();
            let c2 = TS_CAL2.read_volatile();
            Self::calc_temp_deci_c(ts_raw, vdda_mv, c1, c2)
        }
    }

    /// Sample `(vbat_raw, vdda_mv, mcu_temp_deci_c)` via the hardware Injected Group (`JSQR` -> `JDR1..3`),
    /// leaving `ADC_SQR1..3` and `ADC_DR` completely untouched so `DMA1_Ch1` regular audio never stalls.
    pub fn sample_injected_telemetry(&self) -> (u16, u16, i16) {
        // JL = 2 (3 conversions, left-aligned in JSQR: JSQ2=CH8 VBAT, JSQ3=CH17 VREFINT, JSQ4=CH16 TEMP)
        const JSQR_TELEMETRY: u32 = (2 << 20) | (8 << 5) | (17 << 10) | (16 << 15);
        unsafe {
            let mut cr2 = adc::ADC_CR2.read_volatile();
            if (cr2 & adc::CR2_ADON) == 0 {
                cr2 |= adc::CR2_ADON | adc::CR2_EXTSEL_SWSTART;
                adc::ADC_CR2.write_volatile(cr2);
                crate::delay::delay_us(150);
            }
            if (cr2 & adc::CR2_TSVREFE) == 0 {
                cr2 |= adc::CR2_TSVREFE;
                adc::ADC_CR2.write_volatile(cr2);
                crate::delay::delay_us(20);
            }
            let prev_cr1 = adc::ADC_CR1.read_volatile();
            adc::ADC_CR1.write_volatile(prev_cr1 | adc::CR1_SCAN);
            adc::ADC_JSQR.write_volatile(JSQR_TELEMETRY);

            let mut vbat_sum = 0u32;
            let mut vref_sum = 0u32;
            let mut temp_sum = 0u32;
            let mut samples = 0u32;
            for _ in 0..4u8 {
                adc::ADC_SR.write_volatile(!adc::SR_JEOC);
                adc::ADC_CR2.write_volatile(
                    cr2 | adc::CR2_JEXTSEL_JSWSTART | adc::CR2_JEXTTRIG | adc::CR2_JSWSTART,
                );
                let mut timeout = 50_000u32;
                while (adc::ADC_SR.read_volatile() & adc::SR_JEOC) == 0 && timeout > 0 {
                    timeout -= 1;
                }
                if timeout == 0 {
                    break;
                }
                vbat_sum += adc::ADC_JDR1.read_volatile() & 0x0FFF;
                vref_sum += adc::ADC_JDR2.read_volatile() & 0x0FFF;
                temp_sum += adc::ADC_JDR3.read_volatile() & 0x0FFF;
                samples += 1;
            }
            adc::ADC_SR.write_volatile(!adc::SR_JEOC);
            adc::ADC_CR1.write_volatile(prev_cr1);

            let (vbat_raw, vref_raw, temp_raw) = if samples == 4 {
                (
                    (vbat_sum >> 2) as u16,
                    (vref_sum >> 2) as u16,
                    (temp_sum >> 2) as u16,
                )
            } else if samples > 0 {
                (
                    crate::div::udiv(vbat_sum, samples) as u16,
                    crate::div::udiv(vref_sum, samples) as u16,
                    crate::div::udiv(temp_sum, samples) as u16,
                )
            } else {
                (0, 0, 0)
            };
            let vdda_mv = Self::vref_raw_to_mv(vref_raw);
            let temp_deci_c = Self::temp_raw_to_deci_c(temp_raw, vdda_mv);
            (vbat_raw, vdda_mv, temp_deci_c)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn py32f071_temp_calibration_25c_to_85c() {
        // Real PY32F071 calibration pair (e.g. c1 = 940 @ 25°C, c2 = 1126 @ 85°C @ 3.30V)
        assert_eq!(Adc::calc_temp_deci_c(940, 3300, 940, 1126), 250);
        assert_eq!(Adc::calc_temp_deci_c(1126, 3300, 940, 1126), 850);
        // Midpoint = 55.0 °C
        assert_eq!(Adc::calc_temp_deci_c(1033, 3300, 940, 1126), 550);
        // Sub-25 °C (below c1): 940 - 62 = 878 -> 25.0 - 20.0 = 5.0 °C
        assert_eq!(Adc::calc_temp_deci_c(878, 3300, 940, 1126), 50);
        // VDDA compensation: at 3.00 V, 25 °C reads 940 * 3300 / 3000 = 1034 raw counts
        assert_eq!(Adc::calc_temp_deci_c(1034, 3000, 940, 1126), 250);
    }
}
