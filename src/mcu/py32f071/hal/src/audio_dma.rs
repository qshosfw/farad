//! Bidirectional `DMA1` Baseband Audio Streaming (`TIM15`/`ADC1` RX + `TIM7`/`DAC1` TX)
//! and the hardware `DAC1` triangle-wave tone voice.
//!
//! Hardware allocation (silicon-verified against `PY32F071xB`):
//! - RX: `TIM15` `TRGO` (`EXTSEL = 0b101`) -> `ADC1` -> `DMA1_Ch1` (`SYSCFG` req `0x00`)
//!   circular ping-pong `2 × 128 × u16` (`512 B` in `.uninit`, dynamic `100 Hz..=100 kHz`).
//! - TX: `TIM7` `TRGO` (`TSEL1 = 0b010`) -> `DAC1` (`CR_DMAEN1`) <- `DMA1_Ch7` (`SYSCFG` req `0x01`)
//!   circular ping-pong `2 × 64 × u16` (`256 B` in `.uninit`, dynamic `100 Hz..=100 kHz`).
//! - Tone: `TIM7` `TRGO` -> `DAC1` hardware triangle generator (zero DMA, zero CPU).
//!
//! Dynamic `SYSCLK` transitions (`16..=72 MHz`) call [`resync_clock`] to keep active stream
//! sample rates and DAC tone pitches exact.

use crate::pac::{adc, dac, dma, rcc, tim};

pub const AUDIO_RX_HALF_SAMPLES: usize = 128;
pub const AUDIO_RX_BUF_SAMPLES: usize = AUDIO_RX_HALF_SAMPLES * 2;
pub const AUDIO_TX_HALF_SAMPLES: usize = 64;
pub const AUDIO_TX_BUF_SAMPLES: usize = AUDIO_TX_HALF_SAMPLES * 2;
pub const AUDIO_MIN_RATE_HZ: u32 = 100;
pub const AUDIO_MAX_RATE_HZ: u32 = 100_000;

/// `DAC1` mid-rail code (`VDDA / 2`) used as the quiet park level.
pub const DAC_MID_RAIL: u16 = 2048;
/// Triangle base code: `1792 + 511` peaks just under mid-rail headroom (~410 mVpp swing).
const DAC_TONE_BASE: u32 = 1792;
/// Timer master mode `MMS = 010` (update event drives `TRGO`).
const CR2_MMS_UPDATE: u32 = 0b010 << 4;

const TIM15: tim::TimerInstance = tim::TimerInstance(tim::TIM15_BASE);
const TIM7: tim::TimerInstance = tim::TimerInstance(tim::TIM7_BASE);

/// Consolidated audio DMA state (single Thumb-1 literal-pool base, 24 B `.bss`, `0 B` `.uninit`).
/// Callers supply a guest-owned ring buffer (or lease `KERNEL_IO_SCRATCH` when `buf_ptr == 0`)
/// so audio DMA consumes `0 B` of permanent static SRAM and preserves full hardware call stack.
#[repr(C)]
struct AudioDmaState {
    rx_rate_hz: u32,
    tx_rate_hz: u32,
    rx_buf: *mut u16,
    tx_buf: *mut u16,
    dac_tone_hz: u16,
    rx_overruns: u16,
    tx_underruns: u16,
    rx_pa4_bias: bool,
}

static mut STATE: AudioDmaState = AudioDmaState {
    rx_rate_hz: 0,
    tx_rate_hz: 0,
    rx_buf: core::ptr::null_mut(),
    tx_buf: core::ptr::null_mut(),
    dac_tone_hz: 0,
    rx_overruns: 0,
    tx_underruns: 0,
    rx_pa4_bias: false,
};

#[inline(always)]
fn st() -> &'static mut AudioDmaState {
    unsafe { &mut *core::ptr::addr_of_mut!(STATE) }
}

#[inline(always)]
pub fn is_rx_active() -> bool {
    st().rx_rate_hz != 0
}

#[inline(always)]
pub fn is_tx_active() -> bool {
    st().tx_rate_hz != 0
}

#[inline(always)]
pub fn is_dac_busy() -> bool {
    let s = st();
    s.tx_rate_hz != 0 || s.rx_pa4_bias
}

#[inline(always)]
pub fn is_any_active() -> bool {
    let s = st();
    s.rx_rate_hz != 0 || s.tx_rate_hz != 0
}

#[inline(always)]
pub fn rx_overruns() -> u16 {
    st().rx_overruns
}

#[inline(always)]
pub fn tx_underruns() -> u16 {
    st().tx_underruns
}

#[inline(never)]
fn pa4_analog() {
    crate::gpio::Pin::new(crate::pac::gpio::GPIOA_BASE, 4).configure_analog();
}

#[inline(never)]
fn dac_tone_arr(sysclk_hz: u32, freq_hz: u16) -> u16 {
    crate::div::udiv(sysclk_hz, (freq_hz as u32) << 10)
        .saturating_sub(1)
        .clamp(1, 0xFFFF) as u16
}

/// Bitmask of ready DMA half-buffers (`bit 0 = RX ready`, `bit 1 = TX ready`).
#[inline(never)]
pub fn ready_mask() -> u8 {
    let s = st();
    let isr = unsafe { dma::DMA_ISR.read_volatile() };
    let rx = u8::from(
        s.rx_rate_hz != 0
            && (isr & (dma::htif(crate::dma::CH_ADC1) | dma::tcif(crate::dma::CH_ADC1))) != 0,
    );
    let tx = u8::from(
        s.tx_rate_hz != 0
            && (isr & (dma::htif(crate::dma::CH_DAC1) | dma::tcif(crate::dma::CH_DAC1))) != 0,
    );
    rx | (tx << 1)
}

#[inline(always)]
fn apb1_mod(set: u32, clear: u32) {
    unsafe {
        let v = rcc::RCC_APB1ENR.read_volatile();
        rcc::RCC_APB1ENR.write_volatile((v & !clear) | set);
    }
}

#[inline(always)]
fn apb2_mod(set: u32, clear: u32) {
    unsafe {
        let v = rcc::RCC_APB2ENR.read_volatile();
        rcc::RCC_APB2ENR.write_volatile((v & !clear) | set);
    }
}

/// Compute exact 16-bit `(PSC, ARR)` for `rate_hz` (`100 Hz..=100 kHz`) at any `sysclk_hz`
/// (`16..=72 MHz`) using the hardware 32÷32 divider so low rates never overflow 16-bit `ARR`.
#[inline(never)]
pub fn timer_psc_arr_for_rate(sysclk_hz: u32, rate_hz: u32) -> (u16, u16) {
    let rate = rate_hz.clamp(AUDIO_MIN_RATE_HZ, AUDIO_MAX_RATE_HZ);
    let ticks = crate::div::udiv(sysclk_hz, rate).max(2);
    let psc = (ticks - 1) >> 16;
    let arr = crate::div::udiv(ticks, psc + 1)
        .saturating_sub(1)
        .clamp(1, 0xFFFF);
    (psc as u16, arr as u16)
}

/// Run (or resync) a timer as a free-running `TRGO` pacer with `(psc, arr)`.
#[inline(never)]
fn config_trgo_pacer(t: tim::TimerInstance, psc: u16, arr: u16, restart: bool) {
    unsafe {
        if restart {
            t.cr1().write_volatile(0);
            t.cr2().write_volatile(CR2_MMS_UPDATE);
        }
        t.psc().write_volatile(psc as u32);
        t.arr().write_volatile(arr as u32);
        t.egr().write_volatile(tim::EGR_UG);
        if restart {
            t.cr1().write_volatile(tim::CR1_CEN);
        }
    }
}

/// Configure (or resync) `t` as a free-running `TRGO` pacer at `rate_hz` (`100 Hz..=100 kHz`).
#[inline(never)]
fn arm_pacer(t: tim::TimerInstance, sysclk_hz: u32, rate_hz: u32, restart: bool) {
    let (psc, arr) = timer_psc_arr_for_rate(sysclk_hz, rate_hz);
    config_trgo_pacer(t, psc, arr, restart);
}

/// Resynchronize any active audio DMA or DAC tone timers after a dynamic `SYSCLK` transition
/// (`16 / 24 / 32 / 44.24 / 48 / 72 MHz`) so sample rates and tone pitches stay exact.
#[inline(never)]
pub fn resync_clock(sysclk_hz: u32) {
    let s = st();
    for (t, rate) in [(TIM15, s.rx_rate_hz), (TIM7, s.tx_rate_hz)] {
        if rate != 0 {
            arm_pacer(t, sysclk_hz, rate, false);
        }
    }
    if s.tx_rate_hz == 0 && s.dac_tone_hz != 0 {
        config_trgo_pacer(TIM7, 0, dac_tone_arr(sysclk_hz, s.dac_tone_hz), false);
    }
}

#[inline(always)]
fn stop_pacer(t: tim::TimerInstance) {
    unsafe { t.cr1().write_volatile(0) }
}

/// Configure one `DMA1` channel as a 16-bit circular ping-pong transfer with `SYSCFG` remap.
fn arm_circular_dma(ch: u8, req_id: u8, periph: u32, mem: u32, len: usize, extra: u32) {
    crate::dma::DmaChannel::new(ch).remap(req_id);
    unsafe {
        dma::ccr(ch).write_volatile(0);
        dma::DMA_IFCR.write_volatile(dma::gif(ch));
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

/// Poll `DMA1` half/full transfer flags for `ch`; returns `Some(false)` for half 0,
/// `Some(true)` for half 1, and saturatingly increments `overruns` if both latched together.
#[inline(never)]
fn poll_dma_half(ch: u8, overruns: &mut u16) -> Option<bool> {
    unsafe {
        let isr = dma::DMA_ISR.read_volatile();
        let ht = (isr & dma::htif(ch)) != 0;
        let tc = (isr & dma::tcif(ch)) != 0;
        if ht && tc {
            *overruns = overruns.saturating_add(1);
        }
        if ht {
            dma::DMA_IFCR.write_volatile(dma::htif(ch));
            Some(false)
        } else if tc {
            dma::DMA_IFCR.write_volatile(dma::tcif(ch));
            Some(true)
        } else {
            None
        }
    }
}

#[inline(never)]
fn arm_dac_mid_rail(apb1_bits: u32, cr: u32) {
    pa4_analog();
    apb1_mod(apb1_bits, 0);
    unsafe {
        dac::DAC_DHR12R1.write_volatile(DAC_MID_RAIL as u32);
        dac::DAC_CR.write_volatile(cr);
    }
}

/// Configure `TIM15` `TRGO` @ `rate_hz` + `ADC1` (`ch`, default `4` = `PA4`) + `DMA1_Ch1` ping-pong RX.
/// `buf_ptr` must be a valid, 2-byte-aligned `2 × 128 × u16` (`512 B`) ring buffer.
pub fn start_rx_dma_at(sysclk_hz: u32, rate_hz: u32, channel: u8, buf_ptr: *mut u16) {
    let ch = if channel == 0 { 4 } else { channel.min(17) };
    apb2_mod(rcc::APB2ENR_TIM15, 0);
    crate::rcc::enable_dma1();
    let s = st();
    s.rx_pa4_bias = ch == 4;
    s.rx_buf = buf_ptr;
    if ch == 4 {
        // Provide high-Z mid-rail DC bias on PA4 for AC-coupled AF/mic capture.
        arm_dac_mid_rail(rcc::APB1ENR_DAC, dac::CR_EN1 | dac::CR_BOFF1);
    }
    arm_circular_dma(
        crate::dma::CH_ADC1,
        crate::dma::req::ADC1,
        adc::ADC_DR as u32,
        buf_ptr as u32,
        AUDIO_RX_BUF_SAMPLES,
        0,
    );
    unsafe {
        adc::ADC_SQR1.write_volatile(0);
        adc::ADC_SQR3.write_volatile(ch as u32);
        // Use fast 13.5-cycle sample time (0b010) on the streaming channel (up to ~460 ksps @ 12 MHz
        // ADC clock) instead of the 239.5-cycle telemetry default that caps out at ~47 kHz.
        if ch < 10 {
            let shift = (ch as u32) * 3;
            let v = adc::ADC_SMPR3.read_volatile();
            adc::ADC_SMPR3.write_volatile((v & !(0b111 << shift)) | (0b010 << shift));
        }
        let prev_cr2 = adc::ADC_CR2.read_volatile();
        if (prev_cr2 & adc::CR2_ADON) == 0 {
            adc::ADC_CR2.write_volatile(prev_cr2 | adc::CR2_ADON);
            crate::delay::delay_us(150); // tSTAB after Adc::power_down()
        }
        let cr2 = (adc::ADC_CR2.read_volatile() & !adc::CR2_EXTSEL_MASK)
            | adc::CR2_ADON
            | adc::CR2_DMA
            | adc::CR2_EXTTRIG
            | adc::CR2_EXTSEL_TIM15_TRGO;
        adc::ADC_CR2.write_volatile(cr2);
    }
    s.rx_overruns = 0;
    s.rx_rate_hz = rate_hz;
    arm_pacer(TIM15, sysclk_hz, rate_hz, true);
}

/// Stop `TIM15` + `DMA1_Ch1` RX audio capture and restore `ADC1` to software-triggered telemetry mode.
pub fn stop_rx_dma() {
    let s = st();
    s.rx_rate_hz = 0;
    s.rx_pa4_bias = false;
    stop_pacer(TIM15);
    apb2_mod(0, rcc::APB2ENR_TIM15);
    unsafe {
        dma::ccr(crate::dma::CH_ADC1).write_volatile(0);
        let cr2 = (adc::ADC_CR2.read_volatile()
            & !(adc::CR2_DMA | adc::CR2_EXTTRIG | adc::CR2_EXTSEL_MASK))
            | adc::CR2_EXTSEL_SWSTART;
        adc::ADC_CR2.write_volatile(cr2);
        adc::ADC_SMPR3.write_volatile(0x3FFF_FFFF); // Restore 239.5-cycle high-Z telemetry sample time
        adc::ADC_SQR3.write_volatile(8); // Restore battery telemetry channel
        if (dac::DAC_CR.read_volatile() & (dac::CR_DMAEN1 | dac::CR_TEN1)) == 0 {
            dac::DAC_CR.write_volatile(0);
            apb1_mod(0, rcc::APB1ENR_DAC);
        }
    }
}

/// Poll `DMA1` half/full transfer flags and return a pointer to the ready half-buffer.
#[inline(never)]
fn poll_ring_half(
    ch: u8,
    overruns: &mut u16,
    base: *mut u16,
    half_samples: usize,
) -> Option<*mut u16> {
    let second = poll_dma_half(ch, overruns)?;
    Some(unsafe {
        if second {
            base.add(half_samples)
        } else {
            base
        }
    })
}

/// Poll `DMA1_Ch1` half/full transfer flags and return the ready `128`-sample RX slice.
pub fn poll_rx_half() -> Option<&'static [u16; AUDIO_RX_HALF_SAMPLES]> {
    let s = st();
    let ptr = poll_ring_half(
        crate::dma::CH_ADC1,
        &mut s.rx_overruns,
        s.rx_buf,
        AUDIO_RX_HALF_SAMPLES,
    )?;
    Some(unsafe { &*(ptr as *const [u16; AUDIO_RX_HALF_SAMPLES]) })
}

/// Configure `TIM7` `TRGO` @ `rate_hz` + `DMA1_Ch7` -> `DAC1_DHR12R1` circular ping-pong TX.
/// `buf_ptr` must be a valid, 2-byte-aligned `2 × 64 × u16` (`256 B`) ring buffer.
pub fn start_tx_dma_at(sysclk_hz: u32, rate_hz: u32, buffered: bool, buf_ptr: *mut u16) {
    let s = st();
    s.dac_tone_hz = 0;
    s.tx_buf = buf_ptr;
    let boff = if buffered { 0 } else { dac::CR_BOFF1 };
    arm_dac_mid_rail(rcc::APB1ENR_TIM7 | rcc::APB1ENR_DAC, dac::CR_EN1 | boff);
    crate::rcc::enable_dma1();
    unsafe {
        core::slice::from_raw_parts_mut(buf_ptr, AUDIO_TX_BUF_SAMPLES).fill(DAC_MID_RAIL);
        // Settle DAC1 tWAKEUP (15 us) at mid-rail before arming TIM7/DMA (zero click/pop).
        crate::delay::delay_us(15);
        dac::DAC_CR.write_volatile(
            dac::CR_EN1 | boff | dac::CR_TEN1 | dac::CR_TSEL1_TIM7 | dac::CR_DMAEN1,
        );
    }
    arm_circular_dma(
        crate::dma::CH_DAC1,
        crate::dma::req::DAC1,
        dac::DAC_DHR12R1 as u32,
        buf_ptr as u32,
        AUDIO_TX_BUF_SAMPLES,
        dma::CCR_DIR,
    );
    s.tx_underruns = 0;
    s.tx_rate_hz = rate_hz;
    arm_pacer(TIM7, sysclk_hz, rate_hz, true);
}

/// Poll `DMA1_Ch7` half/full transfer flags and return the next free `64`-sample TX half-buffer.
pub fn poll_tx_half() -> Option<&'static mut [u16; AUDIO_TX_HALF_SAMPLES]> {
    let s = st();
    let ptr = poll_ring_half(
        crate::dma::CH_DAC1,
        &mut s.tx_underruns,
        s.tx_buf,
        AUDIO_TX_HALF_SAMPLES,
    )?;
    Some(unsafe { &mut *(ptr as *mut [u16; AUDIO_TX_HALF_SAMPLES]) })
}

#[inline(never)]
fn shutdown_tim7_dac(stop_dma: bool) {
    stop_pacer(TIM7);
    unsafe {
        if stop_dma {
            dma::ccr(crate::dma::CH_DAC1).write_volatile(0);
        }
        dac::DAC_CR.write_volatile(0);
    }
    apb1_mod(0, rcc::APB1ENR_TIM7 | rcc::APB1ENR_DAC);
    pa4_analog();
}

/// Stop `TIM7` + `DMA1_Ch7` + `DAC1` TX stream cleanly, returning `PA4` to high-Z analog.
pub fn stop_tx_dma() {
    st().tx_rate_hz = 0;
    shutdown_tim7_dac(true);
}

/// Start (or retune) the hardware `DAC1` (`PA4`) triangle-wave tone paced by `TIM7` `TRGO`.
pub fn start_dac_tone_hz(freq_hz: u16, sysclk_hz: u32) {
    let hz = freq_hz.clamp(120, 4000);
    st().dac_tone_hz = hz;
    pa4_analog();
    apb1_mod(rcc::APB1ENR_TIM7 | rcc::APB1ENR_DAC, 0);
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
    config_trgo_pacer(TIM7, 0, dac_tone_arr(sysclk_hz, hz), true);
}

/// Silence the `DAC1` tone while parking `PA4` at mid-rail DC to avoid speaker PA pops.
pub fn mute_dac_tone() {
    st().dac_tone_hz = 0;
    stop_pacer(TIM7);
    unsafe {
        dac::DAC_DHR12R1.write_volatile(DAC_MID_RAIL as u32);
        dac::DAC_CR.write_volatile(dac::CR_EN1);
    }
}

/// Power down `TIM7` and `DAC1`, returning `PA4` to high-Z analog (zero load on `AF_OUT`).
pub fn stop_dac_tone() {
    st().dac_tone_hz = 0;
    shutdown_tim7_dac(false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_psc_arr_stays_accurate_across_all_dynamic_clocks() {
        for &clk in &[
            16_000_000u32,
            24_000_000,
            32_000_000,
            44_240_000,
            48_000_000,
            72_000_000,
        ] {
            for &rate in &[
                100u32, 1_000, 8_000, 12_000, 16_000, 24_000, 38_400, 48_000, 96_000,
            ] {
                let (psc, arr) = timer_psc_arr_for_rate(clk, rate);
                let actual = clk / ((psc as u32 + 1) * (arr as u32 + 1));
                let err_ppm = (actual.abs_diff(rate) as u64 * 1_000_000) / (rate as u64);
                assert!(
                    err_ppm < 5_000,
                    "clk={clk} rate={rate} psc={psc} arr={arr} actual={actual} err_ppm={err_ppm}"
                );
            }
        }
    }
}
