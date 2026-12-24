//! Bidirectional `DMA1` Baseband Audio & Dynamic Analog Control (`TIM6`/`ADC1` RX + `TIM7`/`DAC1` TX).
//!
//! Hardware allocation:
//! - RX: `ADC1` (`PA4` CH4 voice / board-safe external or internal channels) <- `TIM6` `TRGO` @
//!   dynamic `1_000..=96_000 Hz` -> `DMA1_Ch1` circular ping-pong `2 × 64 × u16` (`256 B` `.uninit`).
//! - TX / Waveform: `TIM7` `TRGO` @ dynamic `1..=96_000 Hz` -> `DMA1_Ch7` circular ping-pong
//!   `2 × 32 × u16` (`128 B` `.uninit`) -> `DAC1_DHR12R1` (`PA4`, 12-bit, optional `BOFF1`).
//! - Native hardware DAC: zero-DMA DC level, hardware triangle (`MAMP` `1..4095`, `1..48 kHz`),
//!   hardware LFSR noise (`MAMP` `1..4095`), and immediate `SWTRIG1` sample writes.

use crate::pac::{adc, dac, dma, rcc, tim};

pub const AUDIO_RX_HALF_SAMPLES: usize = 64;
pub const AUDIO_RX_BUF_SAMPLES: usize = AUDIO_RX_HALF_SAMPLES * 2;
pub const AUDIO_TX_HALF_SAMPLES: usize = 32;
pub const AUDIO_TX_BUF_SAMPLES: usize = AUDIO_TX_HALF_SAMPLES * 2;

/// `DAC1` mid-rail code (`VDDA / 2`) used as the quiet park level.
const DAC_MID_RAIL: u16 = 2048;
/// Default triangle base code (`1792 + 511` peaks just under mid-rail headroom).
const DAC_TONE_BASE: u32 = 1792;
/// Basic timer master mode `MMS = 010` (update event drives `TRGO`).
const CR2_MMS_UPDATE: u32 = 0b010 << 4;

const TIM6: tim::TimerInstance = tim::TimerInstance(tim::TIM6_BASE);
const TIM7: tim::TimerInstance = tim::TimerInstance(tim::TIM7_BASE);

/// `DMA1_Ch1` circular RX ping-pong buffer (`2 × 64 × u16 = 256 B`).
#[unsafe(link_section = ".uninit")]
static mut AUDIO_RX_PINGPONG: [u16; AUDIO_RX_BUF_SAMPLES] = [0; AUDIO_RX_BUF_SAMPLES];

/// `DMA1_Ch7` circular TX / wavetable ping-pong buffer (`2 × 32 × u16 = 128 B`).
#[unsafe(link_section = ".uninit")]
static mut AUDIO_TX_PINGPONG: [u16; AUDIO_TX_BUF_SAMPLES] = [0; AUDIO_TX_BUF_SAMPLES];

#[inline(always)]
fn apb1_set(bits: u32) {
    unsafe { rcc::RCC_APB1ENR.write_volatile(rcc::RCC_APB1ENR.read_volatile() | bits) }
}

#[inline(always)]
fn apb1_clear(bits: u32) {
    unsafe { rcc::RCC_APB1ENR.write_volatile(rcc::RCC_APB1ENR.read_volatile() & !bits) }
}

/// Compute exact 16-bit `(PSC, ARR)` for a basic timer TRGO rate `1..=96_000 Hz`
/// using the `PY32F071` hardware 32÷32 divider (`div::udiv`).
///
/// Guarantees `psc <= 0xFFFF` and `arr <= 0xFFFF` for any `sysclk_hz`.
#[inline(always)]
pub fn trgo_pace(sysclk_hz: u32, rate_hz: u32) -> (u32, u32) {
    let hz = rate_hz.clamp(1, 96_000);
    if sysclk_hz == 0 || sysclk_hz <= hz {
        return (0, 1);
    }
    let ticks = crate::div::udiv(sysclk_hz, hz).max(2);
    if ticks <= 65_536 {
        (0, (ticks - 1).clamp(1, 0xFFFF))
    } else {
        let div = crate::div::udiv(ticks, 65_536).saturating_add(1).clamp(2, 65_536);
        let psc = (div - 1).min(0xFFFF);
        let arr = crate::div::udiv(ticks, div)
            .saturating_sub(1)
            .clamp(1, 0xFFFF);
        (psc, arr)
    }
}

/// Run a basic timer as a free-running `TRGO` pacer with explicit `(psc, arr)`.
fn start_trgo_pace(t: tim::TimerInstance, psc: u32, arr: u32) {
    unsafe {
        t.cr1().write_volatile(0);
        t.psc().write_volatile(psc & 0xFFFF);
        t.arr().write_volatile(arr.clamp(1, 0xFFFF));
        t.cr2().write_volatile(CR2_MMS_UPDATE);
        t.egr().write_volatile(tim::EGR_UG);
        t.cr1().write_volatile(tim::CR1_CEN);
    }
}

#[inline(always)]
fn stop_pacer(t: tim::TimerInstance) {
    unsafe { t.cr1().write_volatile(0) }
}

/// Configure `PA4` as analog and enable `TIM7` + `DAC1` + `DMA1` peripheral clocks.
#[inline(always)]
fn enable_dac_clocks() {
    crate::gpio::Pin::new(crate::pac::gpio::GPIOA_BASE, 4).configure_analog();
    apb1_set(rcc::APB1ENR_TIM7 | rcc::APB1ENR_DAC);
    unsafe {
        rcc::RCC_AHBENR.write_volatile(rcc::RCC_AHBENR.read_volatile() | rcc::AHBENR_DMA1);
    }
}

/// Configure one `DMA1` channel as a 16-bit circular ping-pong transfer.
fn arm_circular_dma(ch: u8, periph: u32, mem: u32, len: usize, extra: u32) {
    unsafe {
        dma::ccr(ch).write_volatile(0);
        dma::cndtr(ch).write_volatile(len as u32);
        dma::cpar(ch).write_volatile(periph);
        dma::cmar(ch).write_volatile(mem);
        dma::ccr(ch).write_volatile(
            (1 << dma::CCR_MSIZE_SHIFT)
                | (1 << dma::CCR_PSIZE_SHIFT)
                | dma::CCR_MINC
                | dma::CCR_CIRC
                | dma::CCR_EN
                | extra,
        );
    }
}

// ── ADC1 Dynamic DMA RX Capture ──────────────────────────────────────────────

/// Configure `TIM6` @ dynamic `rate_hz` TRGO + `ADC1` (`channel`, `cycles_code`) + `DMA1_Ch1`
/// circular ping-pong RX capture.
pub fn start_rx_dma_channel(
    sysclk_hz: u32,
    channel: u8,
    rate_hz: u32,
    cycles_code: u8,
) {
    let (psc, arr) = trgo_pace(sysclk_hz, rate_hz.clamp(1_000, 96_000));
    apb1_set(rcc::APB1ENR_TIM6);
    unsafe {
        rcc::RCC_AHBENR.write_volatile(rcc::RCC_AHBENR.read_volatile() | rcc::AHBENR_DMA1);
        let mut cr2 = adc::ADC_CR2.read_volatile();
        if (cr2 & adc::CR2_ADON) == 0 {
            cr2 |= adc::CR2_ADON | adc::CR2_EXTSEL_SWSTART;
            adc::ADC_CR2.write_volatile(cr2);
            crate::delay::delay_us(150);
        }
        adc::ADC_SQR1.write_volatile(0);
        adc::ADC_SQR3.write_volatile(channel as u32 & 0x1F);
        cr2 = adc::ADC_CR2.read_volatile();
        adc::ADC_CR2.write_volatile(cr2 | adc::CR2_DMA | adc::CR2_EXTTRIG);
    }
        crate::adc::Adc::set_sample_time(channel, cycles_code);
    arm_circular_dma(
        1,
        adc::ADC_DR as u32,
        core::ptr::addr_of!(AUDIO_RX_PINGPONG) as u32,
        AUDIO_RX_BUF_SAMPLES,
        dma::CCR_HTIE | dma::CCR_TCIE,
    );
    start_trgo_pace(TIM6, psc, arr);
}

/// Convenience wrapper for default `PA4` (`ADC1_IN4`) balanced-speed DMA capture.
pub fn start_rx_dma(sysclk_hz: u32, rate_hz: u32) {
    start_rx_dma_channel(sysclk_hz, 4, rate_hz, 2);
}

/// Stop `TIM6` + `DMA1_Ch1` RX capture cleanly and restore software trigger (`SWSTART`).
pub fn stop_rx_dma() {
    stop_pacer(TIM6);
    unsafe {
        dma::ccr(1).write_volatile(0);
        if (rcc::RCC_APB2ENR.read_volatile() & rcc::APB2ENR_ADC1) != 0 {
            let cr2 = adc::ADC_CR2.read_volatile() & !(adc::CR2_DMA | adc::CR2_EXTTRIG);
            adc::ADC_CR2.write_volatile(cr2 | adc::CR2_EXTSEL_SWSTART);
        }
    }
}

/// Poll `DMA1_Ch1` half/full transfer flags and return the ready `64`-sample RX slice.
pub fn poll_rx_half() -> Option<&'static [u16; AUDIO_RX_HALF_SAMPLES]> {
    unsafe {
        let isr = dma::DMA_ISR.read_volatile();
        let base = core::ptr::addr_of!(AUDIO_RX_PINGPONG) as *const u16;
        let half = if (isr & dma::htif(1)) != 0 {
            dma::DMA_IFCR.write_volatile(dma::htif(1));
            base
        } else if (isr & dma::tcif(1)) != 0 {
            dma::DMA_IFCR.write_volatile(dma::tcif(1));
            base.add(AUDIO_RX_HALF_SAMPLES)
        } else {
            return None;
        };
        Some(&*(half as *const [u16; AUDIO_RX_HALF_SAMPLES]))
    }
}

// ── DAC1 Full Waveform Synthesis, DMA Streaming & Hardware Analog Control ────

/// Output a constant 12-bit DC level (`0..=4095`) on `DAC1` (`PA4`) with zero DMA and zero timer.
///
/// `buffered = true` drives low-Z speaker/line outputs (`BOFF1 = 0`);
/// `buffered = false` provides a high-Z summing bias (`BOFF1 = 1`).
pub fn start_dac_dc(code12: u16, buffered: bool) {
    stop_pacer(TIM7);
    unsafe { dma::ccr(7).write_volatile(0) }
    enable_dac_clocks();
    let boff = if buffered { 0 } else { dac::CR_BOFF1 };
    unsafe {
        dac::DAC_DHR12R1.write_volatile((code12 & 0x0FFF) as u32);
        dac::DAC_CR.write_volatile(dac::CR_EN1 | boff);
    }
}

/// Software-triggered immediate 12-bit DAC code write (`0..=4095`).
pub fn write_dac_code(code12: u16) {
    enable_dac_clocks();
    unsafe {
        dac::DAC_DHR12R1.write_volatile((code12 & 0x0FFF) as u32);
        let cr = dac::DAC_CR.read_volatile();
        if (cr & dac::CR_EN1) == 0 {
            dac::DAC_CR.write_volatile(dac::CR_EN1);
        }
        if (cr & dac::CR_TEN1) != 0 {
            dac::DAC_SWTRIGR.write_volatile(dac::SWTRIGR_SWTRIG1);
        }
    }
}

/// Engage or disengage high-Z mid-rail DC bias (`PA4`) for `ADC1` audio capture.
pub fn set_dac_bias(code12: u16, enable: bool) {
    if enable {
        start_dac_dc(code12, false);
    } else {
        unsafe { dac::DAC_CR.write_volatile(0) }
        apb1_clear(rcc::APB1ENR_DAC);
        crate::gpio::Pin::new(crate::pac::gpio::GPIOA_BASE, 4).configure_analog();
    }
}

/// Configure and start circular `DMA1_Ch7` -> `DAC1_DHR12R1` playback from `AUDIO_TX_PINGPONG`.
fn arm_tx_dma_playback(sysclk_hz: u32, rate_hz: u32, buf_len: usize, buffered: bool) {
    let (psc, arr) = trgo_pace(sysclk_hz, rate_hz);
    let boff = if buffered { 0 } else { dac::CR_BOFF1 };
    enable_dac_clocks();
    unsafe {
        dma::DMA_IFCR.write_volatile(dma::htif(7) | dma::tcif(7));
        dac::DAC_DHR12R1.write_volatile(DAC_MID_RAIL as u32);
        dac::DAC_CR.write_volatile(
            dac::CR_EN1 | boff | dac::CR_TEN1 | dac::CR_TSEL1_TIM7 | dac::CR_DMAEN1,
        );
    }
    arm_circular_dma(
        7,
        dac::DAC_DHR12R1 as u32,
        core::ptr::addr_of!(AUDIO_TX_PINGPONG) as u32,
        buf_len.clamp(2, AUDIO_TX_BUF_SAMPLES),
        dma::CCR_DIR | dma::CCR_HTIE | dma::CCR_TCIE,
    );
    start_trgo_pace(TIM7, psc, arr);
}

/// Write 12-bit DAC codes directly into `AUDIO_TX_PINGPONG` at `offset`, returning samples written.
pub fn write_tx_dma_samples(offset: usize, src: &[u16]) -> usize {
    if offset >= AUDIO_TX_BUF_SAMPLES {
        return 0;
    }
    let n = src.len().min(AUDIO_TX_BUF_SAMPLES - offset);
    unsafe {
        let dst = &mut *core::ptr::addr_of_mut!(AUDIO_TX_PINGPONG);
        for i in 0..n {
            dst[offset + i] = src[i] & 0x0FFF;
        }
    }
    n
}

/// Copy a caller-provided slice of 12-bit DAC codes into `AUDIO_TX_PINGPONG` and loop via DMA.
pub fn start_wave_dma_slice(
    samples: &[u16],
    sysclk_hz: u32,
    rate_hz: u32,
    buffered: bool,
) {
    let n = samples.len().clamp(2, AUDIO_TX_BUF_SAMPLES);
    unsafe {
        let dst = &mut *core::ptr::addr_of_mut!(AUDIO_TX_PINGPONG);
        for i in 0..n {
            dst[i] = (samples.get(i).copied().unwrap_or(DAC_MID_RAIL)) & 0x0FFF;
        }
    }
    arm_tx_dma_playback(sysclk_hz, rate_hz, n, buffered);
}

/// Configure `TIM7` @ dynamic `rate_hz` TRGO + `DMA1_Ch7` -> `DAC1_DHR12R1` circular PCM streaming.
pub fn start_tx_dma(sysclk_hz: u32, rate_hz: u32, buffered: bool) {
    arm_tx_dma_playback(sysclk_hz, rate_hz, AUDIO_TX_BUF_SAMPLES, buffered);
}

/// Stop `TIM7` + `DMA1_Ch7` TX streaming cleanly.
pub fn stop_tx_dma() {
    stop_pacer(TIM7);
    unsafe { dma::ccr(7).write_volatile(0) }
}

/// Poll `DMA1_Ch7` half/full transfer flags and return the writable `32`-sample TX slice
/// that the DMA engine has just finished sending.
pub fn poll_tx_half() -> Option<&'static mut [u16; AUDIO_TX_HALF_SAMPLES]> {
    unsafe {
        let isr = dma::DMA_ISR.read_volatile();
        let base = core::ptr::addr_of_mut!(AUDIO_TX_PINGPONG) as *mut u16;
        let half = if (isr & dma::htif(7)) != 0 {
            dma::DMA_IFCR.write_volatile(dma::htif(7));
            base
        } else if (isr & dma::tcif(7)) != 0 {
            dma::DMA_IFCR.write_volatile(dma::tcif(7));
            base.add(AUDIO_TX_HALF_SAMPLES)
        } else {
            return None;
        };
        Some(&mut *(half as *mut [u16; AUDIO_TX_HALF_SAMPLES]))
    }
}

/// Start (or retune) a hardware zero-DMA triangle or noise waveform on `DAC1` (`PA4`) + `TIM7` `TRGO`.
///
/// `is_noise = false`: hardware triangle centered at `dc_offset` with nearest hardware `MAMP`
/// (`1..4095`) at `freq_hz` (`1..=48_000 Hz`). `is_noise = true`: hardware LFSR noise at `rate_hz`.
pub fn start_dac_hw_wave(
    is_noise: bool,
    freq_hz: u32,
    sysclk_hz: u32,
    amplitude: u16,
    dc_offset: u16,
    buffered: bool,
) {
    let (mamp_bits, tri_peak) = dac::mamp_for_amplitude(amplitude);
    let base = if is_noise {
        (dc_offset.min(4095) as u32)
    } else {
        let dc = (dc_offset.min(4095)) as u32;
        dc.saturating_sub(tri_peak >> 1).min(4095u32.saturating_sub(tri_peak))
    };
    let (psc, arr) = trgo_pace(sysclk_hz, freq_hz.clamp(1, 96_000));
    let wave_bits = if is_noise {
        dac::CR_WAVE1_NOISE
    } else {
        dac::CR_WAVE1_TRIANGLE
    };
    let boff = if buffered { 0 } else { dac::CR_BOFF1 };
    stop_pacer(TIM7);
    unsafe { dma::ccr(7).write_volatile(0) }
    enable_dac_clocks();
    unsafe {
        dac::DAC_DHR12R1.write_volatile(base);
        dac::DAC_CR.write_volatile(
            dac::CR_EN1 | boff | dac::CR_TEN1 | dac::CR_TSEL1_TIM7 | wave_bits | mamp_bits,
        );
    }
    start_trgo_pace(TIM7, psc, arr);
}

/// Retune active `TIM7` sample / wave rate cleanly without disabling `DAC1` or DMA.
pub fn retune_dac_trgo(sysclk_hz: u32, rate_hz: u32, dc_offset: u16) {
    let (psc, arr) = trgo_pace(sysclk_hz, rate_hz);
    unsafe {
        if (dac::DAC_CR.read_volatile() & dac::CR_EN1) != 0 {
            let _ = dc_offset;
        }
    }
    start_trgo_pace(TIM7, psc, arr);
}

/// Start (or retune) the hardware `DAC1` (`PA4`) triangle-wave tone paced by `TIM7` `TRGO`.
///
/// Amplitude `511` LSB gives one triangle period every `2 × 511 ≈ 1024` `TRGO` ticks, so
/// `ARR = sysclk / (hz << 10)` via the hardware 32÷32 divider.
pub fn start_dac_tone_hz(freq_hz: u16, sysclk_hz: u32) {
    let hz = (freq_hz as u32).clamp(120, 4000);
    let arr = crate::div::udiv(sysclk_hz, hz << 10)
        .saturating_sub(1)
        .clamp(1, 0xFFFF);
    enable_dac_clocks();
    unsafe {
        dac::DAC_DHR12R1.write_volatile(DAC_TONE_BASE);
        dac::DAC_CR.write_volatile(
            dac::CR_EN1
                | dac::CR_TEN1
                | dac::CR_TSEL1_TIM7
                | dac::CR_WAVE1_TRIANGLE
                | dac::CR_MAMP1_511,
        );
    }
    start_trgo_pace(TIM7, 0, arr);
}

/// Silence the `DAC1` output while parking `PA4` at mid-rail DC to avoid speaker PA pops.
pub fn mute_dac_tone() {
    stop_pacer(TIM7);
    unsafe { dma::ccr(7).write_volatile(0) }
    enable_dac_clocks();
    unsafe {
        dac::DAC_DHR12R1.write_volatile(DAC_MID_RAIL as u32);
        dac::DAC_CR.write_volatile(dac::CR_EN1);
    }
}

/// Power down `TIM7`, `DMA1_Ch7`, and `DAC1`, returning `PA4` to high-Z analog (zero load on `AF_OUT`).
pub fn stop_dac_tone() {
    stop_pacer(TIM7);
    unsafe {
        dma::ccr(7).write_volatile(0);
        dac::DAC_CR.write_volatile(0);
    }
    apb1_clear(rcc::APB1ENR_TIM7 | rcc::APB1ENR_DAC);
    crate::gpio::Pin::new(crate::pac::gpio::GPIOA_BASE, 4).configure_analog();
}

/// Live readback of `DAC1` data output register (`DAC_DOR1 & 0x0FFF`).
#[inline]
pub fn read_dac_dor() -> u16 {
    unsafe { (dac::DAC_DOR1.read_volatile() & 0x0FFF) as u16 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trgo_pace_fits_16bit_across_full_audio_and_sweep_range() {
        for sysclk in [48_000_000u32, 72_000_000u32] {
            for rate in [1u32, 20, 440, 1_000, 8_000, 10_500, 24_000, 38_400, 48_000, 96_000] {
                let (psc, arr) = trgo_pace(sysclk, rate);
                assert!(psc <= 0xFFFF, "psc overflow for {sysclk} Hz @ {rate} Hz");
                assert!(arr >= 1 && arr <= 0xFFFF, "arr overflow for {sysclk} Hz @ {rate} Hz");
            }
        }
        assert_eq!(trgo_pace(48_000_000, 48_000), (0, 999));
        assert_eq!(trgo_pace(48_000_000, 38_400), (0, 1249));
        assert_eq!(trgo_pace(48_000_000, 24_000), (0, 1999));
    }
}
