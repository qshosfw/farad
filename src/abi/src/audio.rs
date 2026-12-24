//! Dynamic DAC, Waveform Synthesis, and ADC Capture ABI Descriptors (`#![no_std]`).
//!
//! All structures are naturally aligned `#[repr(C, align(4))]` and strictly power-of-two
//! (`32 B`) so Thumb-1 Cortex-M0+ accesses never emit `__aeabi_uread4`/`__aeabi_uwrite4`,
//! and C, Rust, Zig, and Luau callers share an identical binary contract.

// ── DAC Waveform Shapes & Flags ──────────────────────────────────────────────

/// Waveform shape or output engine selected for `Op::Dac::PLAY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DacWave {
    /// Constant 12-bit DC voltage level (`0..=4095`), zero timer, zero DMA.
    Dc = 0,
    /// Hardware zero-DMA triangle wave (`MAMP` amplitude, `TIM7` `TRGO`).
    Triangle = 1,
    /// Hardware zero-DMA LFSR white-noise generator (`MAMP` amplitude, `TIM7` `TRGO`).
    Noise = 2,
    /// Smooth 12-bit sine wave synthesized into circular `DMA1_Ch7` wavetable.
    Sine = 3,
    /// Variable-duty square wave (`duty_pct` `1..=99%`) synthesized into circular `DMA1_Ch7`.
    Square = 4,
    /// Linear sawtooth / ramp wave synthesized into circular `DMA1_Ch7`.
    Sawtooth = 5,
    /// Dual-tone sum (`freq_hz` + `freq2_hz`, e.g. DTMF / MT63 / musical intervals).
    DualTone = 6,
    /// Caller-supplied 12-bit waveform table (`samples_ptr` / `samples_len`).
    Wavetable = 7,
    /// Continuous dynamic-rate circular DMA PCM stream (`1_000..=96_000 Hz`).
    PcmStream = 8,
}

impl DacWave {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Dc),
            1 => Some(Self::Triangle),
            2 => Some(Self::Noise),
            3 => Some(Self::Sine),
            4 => Some(Self::Square),
            5 => Some(Self::Sawtooth),
            6 => Some(Self::DualTone),
            7 => Some(Self::Wavetable),
            8 => Some(Self::PcmStream),
            _ => None,
        }
    }
}

/// Active DAC hardware mode reported in [`DacStatus::mode`] (`#[repr(u8)]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DacMode {
    Idle = 0,
    Tone = 1,
    Bias = 2,
    WaveDma = 3,
    TxDma = 4,
    Synth = 5,
}

impl DacMode {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Idle),
            1 => Some(Self::Tone),
            2 => Some(Self::Bias),
            3 => Some(Self::WaveDma),
            4 => Some(Self::TxDma),
            5 => Some(Self::Synth),
            _ => None,
        }
    }
}

/// Logical DAC synthesis shape identifier (`#[repr(u8)]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DacShape {
    Dc = 0,
    Triangle = 1,
    Noise = 2,
    Sine = 3,
    Square = 4,
    Sawtooth = 5,
    DualTone = 6,
    Wavetable = 7,
    PcmStream = 8,
}

impl DacShape {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Dc),
            1 => Some(Self::Triangle),
            2 => Some(Self::Noise),
            3 => Some(Self::Sine),
            4 => Some(Self::Square),
            5 => Some(Self::Sawtooth),
            6 => Some(Self::DualTone),
            7 => Some(Self::Wavetable),
            8 => Some(Self::PcmStream),
            _ => None,
        }
    }
}

/// Flags for [`DacConfig::flags`].
pub mod dac_flag {
    /// Enable low-impedance DAC output buffer (`BOFF1 = 0`). When clear, high-Z bias (`BOFF1 = 1`).
    pub const BUFFERED: u8 = 1 << 0;
    /// Claim speaker PA (`pa_owner::DAC`) while waveform is active.
    pub const USE_PA: u8 = 1 << 1;
    /// Loop custom wavetable indefinitely (`repeat == 0`) rather than playing once.
    pub const LOOP: u8 = 1 << 2;
    /// Prefer DMA engine over CPU-paced synthesis whenever available.
    pub const DMA: u8 = 1 << 3;
    /// Explicitly preempt an existing non-tone holder of `DAC1` / `PA4`.
    pub const PREEMPT: u8 = 1 << 4;
    /// Request native zero-DMA hardware wave generator (`Triangle` / `Noise` / `Dc`).
    pub const HW_NATIVE: u8 = 1 << 5;
}

/// Silicon DAC capability bitmask reported in [`DacStatus::hw_caps`] and `Op::Dac::CAPS`.
pub mod dac_hw_cap {
    pub const DC: u32 = 1 << 0;
    pub const TRIANGLE: u32 = 1 << 1;
    pub const NOISE: u32 = 1 << 2;
    pub const DMA_STREAM: u32 = 1 << 3;
    pub const WAVETABLE: u32 = 1 << 4;
    pub const SW_TRIGGER: u32 = 1 << 5;
    pub const PARK: u32 = 1 << 6;
    pub const BUFFER_BYPASS: u32 = 1 << 7;
    pub const DYNAMIC_RATE: u32 = 1 << 8;
    /// Standard PY32F071 `DAC1` hardware capabilities (`PA4`, 12-bit, `TIM7` `TRGO`, `DMA1_Ch7`).
    pub const PY32F071_DEFAULT: u32 = DC
        | TRIANGLE
        | NOISE
        | DMA_STREAM
        | WAVETABLE
        | SW_TRIGGER
        | PARK
        | BUFFER_BYPASS
        | DYNAMIC_RATE;
}

/// Live status flags reported in [`DacStatus::flags`].
pub mod dac_status_flag {
    pub const BUFFERED: u8 = 1 << 0;
    pub const PA_CLAIMED: u8 = 1 << 1;
    pub const DMA_ACTIVE: u8 = 1 << 2;
    pub const HW_NATIVE: u8 = 1 << 3;
    pub const TIMED: u8 = 1 << 4;
}

// ── ADC Channels, Speed Tiers, Encodings & Flags ─────────────────────────────

/// Logical ADC input channel selector (`#[repr(u8)]`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AdcChannel {
    /// Board-agnostic voice / discriminator `AF_OUT` analog tap (`PA4` / `ADC1_IN4` on UV-K1).
    Voice = 0,
    /// Battery voltage divider (`PB0` / `ADC1_IN8`).
    Vbat = 1,
    /// Internal MCU die temperature sensor (`ADC1_IN16`).
    Temp = 2,
    /// Internal bandgap reference (`ADC1_IN17`; used to compute exact `VDDA_mV`).
    VrefInt = 3,
    /// Explicit hardware ADC channel (`raw_channel`), gated by `Cap::RawPeripheral` + board safety.
    Ext = 4,
}

impl AdcChannel {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Voice),
            1 => Some(Self::Vbat),
            2 => Some(Self::Temp),
            3 => Some(Self::VrefInt),
            4 => Some(Self::Ext),
            _ => None,
        }
    }
}

/// Hardware ADC acquisition speed tier (maps to MCU `SMPR` sample cycles).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AdcSampleTime {
    /// Automatically select optimal cycles for the requested rate and channel.
    Auto = 0,
    /// Ultra-fast (~1.5 ADC cycles, up to ~1 MSPS on PY32F071).
    Fast1_5 = 1,
    /// High-speed dynamic audio / baseband (~7.5 ADC cycles).
    Fast7_5 = 2,
    /// Balanced audio / discriminator DMA default (~13.5 ADC cycles).
    Balanced13_5 = 3,
    /// General-purpose analog sensing (~28.5 ADC cycles).
    Medium28_5 = 4,
    /// Medium-impedance sensors (~55.5 ADC cycles).
    Medium55_5 = 5,
    /// High-impedance DC / battery divider precision (~239.5 ADC cycles).
    Slow239_5 = 6,
}

impl AdcSampleTime {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Auto),
            1 => Some(Self::Fast1_5),
            2 => Some(Self::Fast7_5),
            3 => Some(Self::Balanced13_5),
            4 => Some(Self::Medium28_5),
            5 => Some(Self::Medium55_5),
            6 => Some(Self::Slow239_5),
            _ => None,
        }
    }
}

/// Output sample encoding returned by `Op::Adc::READ`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AdcEncoding {
    /// Signed 16-bit PCM centered around mid-rail / adaptive IIR DC removal (`i16`).
    Pcm16 = 0,
    /// Raw unsigned 12-bit ADC counts (`0..=4095`, `u16`).
    Raw12 = 1,
    /// Unsigned 8-bit samples (`0..=255`, `u8`) for compact USB CDC / flash recording.
    Pcm8 = 2,
}

impl AdcEncoding {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Pcm16),
            1 => Some(Self::Raw12),
            2 => Some(Self::Pcm8),
            _ => None,
        }
    }

    #[inline(always)]
    pub const fn bytes_per_sample(self) -> usize {
        match self {
            Self::Pcm16 | Self::Raw12 => 2,
            Self::Pcm8 => 1,
        }
    }
}

/// Active ADC runtime mode reported in [`AdcStatus::active`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AdcMode {
    Idle = 0,
    Polled = 1,
    DmaStream = 2,
    SingleShot = 3,
    Watchdog = 4,
}

impl AdcMode {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Idle),
            1 => Some(Self::Polled),
            2 => Some(Self::DmaStream),
            3 => Some(Self::SingleShot),
            4 => Some(Self::Watchdog),
            _ => None,
        }
    }
}

/// Flags for [`AdcConfig::flags`].
pub mod adc_flag {
    /// Use hardware timer-paced circular DMA (`TIM6` + `DMA1_Ch1`, zero CPU overhead).
    pub const DMA: u16 = 1 << 0;
    /// Inject high-Z mid-rail DC bias on `PA4` (`DAC1` `BOFF1 = 1`) for AC-coupled voice/AF capture.
    pub const BIAS_INJECT: u16 = 1 << 1;
    /// Enable adaptive IIR DC-removal high-pass filter on `Pcm16` output.
    pub const HPF: u16 = 1 << 2;
    /// Arm hardware ADC analog watchdog (`thr_low`..=`thr_high`) alongside capture.
    pub const WATCHDOG: u16 = 1 << 3;
    /// Clear latched analog watchdog flag when polling.
    pub const CLEAR_WD: u16 = 1 << 4;
    /// Allow unlimited continuous blocks (ignores `target_blocks`).
    pub const FREE_RUN: u16 = 1 << 5;
}

/// Live status flags reported in [`AdcStatus::flags`].
pub mod adc_status_flag {
    pub const DMA_ACTIVE: u8 = 1 << 0;
    pub const BIAS_ACTIVE: u8 = 1 << 1;
    pub const WD_ARMED: u8 = 1 << 2;
    pub const WD_TRIGGERED: u8 = 1 << 3;
    pub const HPF_ACTIVE: u8 = 1 << 4;
}

/// Hardware analog comparator hysteresis setting (`Op::Adc::COMP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CompHyst {
    None = 0,
    Low = 1,
    Medium = 2,
    High = 3,
}

/// Hardware analog comparator inverting reference divider (`Op::Adc::COMP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CompVref {
    Quarter = 0,
    Half = 1,
    ThreeQuarter = 2,
    VrefInt = 3,
}

// ── Self-Sized 32-Byte Binary Descriptors ────────────────────────────────────

/// 32-byte (`2^5`, align 4) DAC & waveform synthesis descriptor (`Op::Dac::PLAY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct DacConfig {
    /// Struct byte size (`32`) for forward/backward ABI sizing.
    pub size: u16,
    /// Optional auto-stop/park duration in milliseconds (`0` = continuous until `PARK`/`STOP`).
    pub duration_ms: u16,
    /// [`DacWave`] shape selector.
    pub wave: u8,
    /// Square wave duty cycle (`1..=99`, `50` = symmetric).
    pub duty_pct: u8,
    /// [`dac_flag`] bitmask.
    pub flags: u8,
    /// DAC output channel (`0` = `DAC1` / `PA4`).
    pub channel: u8,
    /// Primary frequency in Hz (`1..=48000`; ignored for `Dc` where `dc_offset` is used).
    pub freq_hz: u32,
    /// Secondary frequency in Hz (`DualTone`) or explicit DMA sample rate in Hz (`Wavetable`/`PcmStream`).
    pub freq2_hz: u32,
    /// Peak amplitude (`0..=4095`; for `Triangle`/`Noise` hardware wave selects nearest `MAMP`).
    pub amplitude: u16,
    /// DC baseline code (`0..=4095`, default `2048` = `VDDA / 2`).
    pub dc_offset: u16,
    /// Optional userland pointer (`*const u16` 12-bit codes) for `DacWave::Wavetable`.
    pub samples_ptr: u32,
    /// Sample count at `samples_ptr` (`8..=64` for wavetable, `1..=64` for one-shot).
    pub samples_len: u16,
    /// Wavetable repeat count (`0` = infinite loop, `> 0` = finite repeats).
    pub repeat: u16,
    /// Reserved for future stereo / phase / modulation descriptors (`0`).
    pub reserved: u32,
}

const _: () = {
    assert!(core::mem::size_of::<DacConfig>() == 32);
    assert!(core::mem::align_of::<DacConfig>() == 4);
};

impl DacConfig {
    pub const SIZE: u16 = 32;
    pub const DEFAULT_DC: u16 = 2048;

    #[inline(always)]
    pub const fn new(wave: DacWave) -> Self {
        Self {
            size: Self::SIZE,
            duration_ms: 0,
            wave: wave as u8,
            duty_pct: 50,
            flags: dac_flag::BUFFERED,
            channel: 0,
            freq_hz: 1000,
            freq2_hz: 0,
            amplitude: 1024,
            dc_offset: Self::DEFAULT_DC,
            samples_ptr: 0,
            samples_len: 0,
            repeat: 0,
            reserved: 0,
        }
    }

    #[inline(always)]
    pub const fn dc(code12: u16, buffered: bool) -> Self {
        let mut c = Self::new(DacWave::Dc);
        c.dc_offset = code12;
        c.flags = if buffered { dac_flag::BUFFERED } else { 0 };
        c
    }

    #[inline(always)]
    pub const fn tone(wave: DacWave, freq_hz: u32, amplitude: u16, duration_ms: u16) -> Self {
        let mut c = Self::new(wave);
        c.freq_hz = freq_hz;
        c.amplitude = amplitude;
        c.duration_ms = duration_ms;
        c.flags = dac_flag::BUFFERED | dac_flag::USE_PA;
        c
    }

    #[inline(always)]
    pub const fn dual_tone(
        freq1_hz: u32,
        freq2_hz: u32,
        amplitude: u16,
        duration_ms: u16,
    ) -> Self {
        let mut c = Self::new(DacWave::DualTone);
        c.freq_hz = freq1_hz;
        c.freq2_hz = freq2_hz;
        c.amplitude = amplitude;
        c.duration_ms = duration_ms;
        c.flags = dac_flag::BUFFERED | dac_flag::USE_PA;
        c
    }
}

/// 32-byte (`2^5`, align 4) live DAC status & conflict descriptor (`Op::Dac::STATUS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct DacStatus {
    /// Struct byte size (`32`, populated by kernel).
    pub size: u16,
    /// Active hardware mode (`DacMode`: `Idle`/`Tone`/`Bias`/`WaveDma`/`TxDma`/`Synth`).
    pub mode: u8,
    /// Active [`DacWave`] (`0` when idle).
    pub wave: u8,
    /// Active primary frequency in Hz.
    pub freq_hz: u32,
    /// Active `TIM7` / `DMA1_Ch7` sample rate in Hz (`0` when DC / SWTRIG).
    pub rate_hz: u32,
    /// PID currently owning `DAC1` / `PA4` (`0` = none).
    pub owner_pid: u8,
    /// Active square wave duty cycle (`1..=99`).
    pub duty_pct: u8,
    /// [`dac_status_flag`] bitmask.
    pub flags: u8,
    /// Active `DacMode` that rejected the caller's last claim attempt (`0` = none).
    pub pending_conflict: u8,
    /// Active DC center code (`0..=4095`).
    pub dc_offset: u16,
    /// Active peak amplitude (`0..=4095`).
    pub amplitude: u16,
    /// Silicon [`dac_hw_cap`] bitmask supported by this MCU/board.
    pub hw_caps: u32,
    /// TX DMA underrun counter since boot.
    pub underruns: u16,
    /// Live `DAC_DOR1` output code (`0..=4095`).
    pub last_dor: u16,
    /// Reserved (`0`).
    pub reserved: u32,
}

const _: () = {
    assert!(core::mem::size_of::<DacStatus>() == 32);
    assert!(core::mem::align_of::<DacStatus>() == 4);
};

impl DacStatus {
    pub const SIZE: u16 = 32;
}

/// 32-byte (`2^5`, align 4) dynamic ADC & capture configuration (`Op::Adc::START`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct AdcConfig {
    /// Struct byte size (`32`) for forward/backward ABI sizing.
    pub size: u16,
    /// [`adc_flag`] bitmask (`DMA`, `BIAS_INJECT`, `HPF`, `WATCHDOG`, `FREE_RUN`).
    pub flags: u16,
    /// Sample rate in Hz (`1_000..=96_000` for DMA, `100..=96_000` for polled).
    pub rate_hz: u32,
    /// [`AdcChannel`] selector (`Voice`, `Vbat`, `Temp`, `VrefInt`, `Ext`).
    pub channel: u8,
    /// [`AdcSampleTime`] acquisition speed tier (`Auto`..`Slow239_5`).
    pub sample_time: u8,
    /// [`AdcEncoding`] output format (`Pcm16`, `Raw12`, `Pcm8`).
    pub encoding: u8,
    /// Oversampling factor for single-shot / decimation (`1`, `2`, `4`, `8`, `16`).
    pub oversample: u8,
    /// Hardware ADC channel `0..=17` when `channel == AdcChannel::Ext`.
    pub raw_channel: u8,
    /// IIR DC-removal shift (`0` = off, `1..=10`, default `6`) when `adc_flag::HPF` is set.
    pub hpf_shift: u8,
    /// Analog watchdog low threshold (`0..=4095`).
    pub thr_low: u16,
    /// Analog watchdog high threshold (`0..=4095`).
    pub thr_high: u16,
    /// Auto-stop after N DMA half-buffers (`0` = continuous).
    pub target_blocks: u16,
    /// Reserved (`0`).
    pub reserved: [u8; 12],
}

const _: () = {
    assert!(core::mem::size_of::<AdcConfig>() == 32);
    assert!(core::mem::align_of::<AdcConfig>() == 4);
};

impl AdcConfig {
    pub const SIZE: u16 = 32;

    #[inline(always)]
    pub const fn new(channel: AdcChannel) -> Self {
        Self {
            size: Self::SIZE,
            flags: adc_flag::HPF | adc_flag::BIAS_INJECT,
            rate_hz: 24_000,
            channel: channel as u8,
            sample_time: AdcSampleTime::Auto as u8,
            encoding: AdcEncoding::Pcm16 as u8,
            oversample: 1,
            raw_channel: 0,
            hpf_shift: 6,
            thr_low: 0,
            thr_high: 4095,
            target_blocks: 0,
            reserved: [0; 12],
        }
    }

    #[inline(always)]
    pub const fn dma_voice(rate_hz: u32, encoding: AdcEncoding) -> Self {
        Self {
            size: Self::SIZE,
            flags: adc_flag::DMA | adc_flag::BIAS_INJECT | adc_flag::HPF | adc_flag::FREE_RUN,
            rate_hz,
            channel: AdcChannel::Voice as u8,
            sample_time: AdcSampleTime::Balanced13_5 as u8,
            encoding: encoding as u8,
            oversample: 1,
            raw_channel: 0,
            hpf_shift: 6,
            thr_low: 0,
            thr_high: 4095,
            target_blocks: 0,
            reserved: [0; 12],
        }
    }

    #[inline(always)]
    pub const fn polled_voice(rate_hz: u32) -> Self {
        let mut c = Self::new(AdcChannel::Voice);
        c.rate_hz = rate_hz;
        c
    }
}

/// 32-byte (`2^5`, align 4) live ADC status, metering, and rail telemetry (`Op::Adc::STATUS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct AdcStatus {
    /// Struct byte size (`32`, populated by kernel).
    pub size: u16,
    /// Active [`AdcMode`] (`Idle`/`Polled`/`DmaStream`/`SingleShot`/`Watchdog`).
    pub active: u8,
    /// Active [`AdcChannel`].
    pub channel: u8,
    /// Active sample rate in Hz.
    pub rate_hz: u32,
    /// Completed half-buffer blocks since capture start.
    pub blocks_done: u32,
    /// Dropped DMA half-buffers (overrun count).
    pub overruns: u16,
    /// Most recent raw 12-bit ADC sample (`0..=4095`).
    pub last_raw: u16,
    /// Recent block peak amplitude (12-bit counts).
    pub peak: u16,
    /// Calibrated millivolts (e.g. `VBAT` / `VDDA`) or `0` when uncalibrated channel.
    pub mean_mv: u16,
    /// PID currently holding `ADC1` / capture (`0` = idle).
    pub owner_pid: u8,
    /// Active `DacMode` if `PA4` DC bias is currently engaged (`0` = none).
    pub owner_mode: u8,
    /// [`adc_status_flag`] bitmask.
    pub flags: u8,
    /// Last `SampleError` code (`0` = OK).
    pub last_err: u8,
    /// Live measured `VDDA` rail in millivolts.
    pub vdda_mv: u16,
    /// Live MCU die temperature in `0.1 °C`.
    pub temp_deci_c: i16,
    /// Reserved (`0`).
    pub reserved: u32,
}

const _: () = {
    assert!(core::mem::size_of::<AdcStatus>() == 32);
    assert!(core::mem::align_of::<AdcStatus>() == 4);
};

impl AdcStatus {
    pub const SIZE: u16 = 32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_abi_structs_are_power_of_two_and_aligned() {
        assert_eq!(core::mem::size_of::<DacConfig>(), 32);
        assert_eq!(core::mem::align_of::<DacConfig>(), 4);
        assert_eq!(core::mem::size_of::<DacStatus>(), 32);
        assert_eq!(core::mem::align_of::<DacStatus>(), 4);
        assert_eq!(core::mem::size_of::<AdcConfig>(), 32);
        assert_eq!(core::mem::align_of::<AdcConfig>(), 4);
        assert_eq!(core::mem::size_of::<AdcStatus>(), 32);
        assert_eq!(core::mem::align_of::<AdcStatus>(), 4);
    }

    #[test]
    fn audio_enums_roundtrip_from_u8() {
        for v in 0..=8u8 {
            assert_eq!(DacWave::from_u8(v).map(|w| w as u8), Some(v));
        }
        assert_eq!(DacWave::from_u8(9), None);
        for v in 0..=6u8 {
            assert_eq!(AdcSampleTime::from_u8(v).map(|s| s as u8), Some(v));
        }
        assert_eq!(AdcSampleTime::from_u8(7), None);
        for v in 0..=5u8 {
            assert_eq!(DacMode::from_u8(v).map(|m| m as u8), Some(v));
        }
        assert_eq!(DacMode::from_u8(6), None);
        for v in 0..=8u8 {
            assert_eq!(DacShape::from_u8(v).map(|s| s as u8), Some(v));
        }
        assert_eq!(DacShape::from_u8(9), None);
        assert_eq!(AdcEncoding::Pcm16.bytes_per_sample(), 2);
        assert_eq!(AdcEncoding::Raw12.bytes_per_sample(), 2);
        assert_eq!(AdcEncoding::Pcm8.bytes_per_sample(), 1);
    }
}
