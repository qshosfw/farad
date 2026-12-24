//! Orthogonal DAC/ADC & Audio ABI Descriptors (`#![no_std]`).
//!
//! All structures are naturally aligned `#[repr(C, align(4))]` and strictly power-of-two
//! (`32 B` config, `16 B` status) so Cortex-M0+ Thumb-1 accesses never emit unaligned
//! helpers and C, Rust, Zig, and Luau callers share one byte-exact contract.

use crate::platform::AbiStructHdr;

// ── Canonical Analog Peripheral Ownership (PID-based) ───────────────────────

/// Unowned / idle analog peripheral (`owner_pid == 0`).
pub const OWNER_NONE: u8 = 0;

/// Reserved owner PID for the kernel's internal non-blocking `ToneSequencer`.
pub const OWNER_KERNEL_TONE: u8 = 0xFF;

/// True when `pid` identifies a real userland/system Farad process (`1..=254`).
#[inline(always)]
pub const fn is_proc_owner(pid: u8) -> bool {
    pid != OWNER_NONE && pid != OWNER_KERNEL_TONE
}

// ── DAC Primitives (`Op::Dac = 0x52`, `[AudioOutput]`) ──────────────────────

/// Waveform primitive for `Op::Dac::PLAY`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum DacWave {
    /// Constant 12-bit DC voltage level (`dc_offset`, zero timer, zero DMA).
    Silence = 0,
    /// Smooth 12-bit sine wave synthesized into circular `DMA1_Ch7`.
    Sine = 1,
    /// Hardware zero-DMA triangle wave (`MAMP1` amplitude, `TIM7` `TRGO`).
    Triangle = 2,
    /// 12-bit 50%-duty square wave synthesized into circular `DMA1_Ch7`.
    Square = 3,
    /// 12-bit linear sawtooth wave synthesized into circular `DMA1_Ch7`.
    Saw = 4,
    /// Hardware zero-DMA LFSR white-noise generator (`MAMP1` amplitude, `TIM7` `TRGO`).
    Noise = 5,
    /// Dual-tone sum (`freq_hz` + `freq2_hz`: DTMF, Quik-Call I, musical intervals).
    DualTone = 6,
    /// Arbitrary caller-supplied 12-bit periodic waveform table (`samples_ptr`, `samples_len`).
    Custom = 7,
    /// Streamed 12-bit unsigned PCM sample buffer (`samples_ptr`, `samples_len`).
    Pcm = 8,
}

impl DacWave {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Silence),
            1 => Some(Self::Sine),
            2 => Some(Self::Triangle),
            3 => Some(Self::Square),
            4 => Some(Self::Saw),
            5 => Some(Self::Noise),
            6 => Some(Self::DualTone),
            7 => Some(Self::Custom),
            8 => Some(Self::Pcm),
            _ => None,
        }
    }
}

/// Option flags in `DacConfig::hdr.flags`.
pub mod dac_flag {
    /// Loop playback continuously (`Pcm` / `Custom`); when clear on `Pcm`, plays once and stops.
    pub const REPEAT: u16 = 1 << 0;
}

/// Live state flags in `DacStatus::hdr.flags`.
pub mod dac_status_flag {
    pub const ACTIVE: u16 = 1 << 0;
    pub const DMA: u16 = 1 << 1;
    pub const BUFFERED: u16 = 1 << 2;
    pub const TIMED: u16 = 1 << 3;
    pub const PA_CLAIMED: u16 = 1 << 4;
}

/// Hardware DAC capability bits reported in `DacStatus::hw_caps` and `Op::Dac::CAPS`.
pub mod dac_cap {
    pub const DC: u16 = 1 << 0;
    pub const HW_TRIANGLE: u16 = 1 << 1;
    pub const HW_NOISE: u16 = 1 << 2;
    pub const DMA_WAVE: u16 = 1 << 3;
    pub const DMA_PCM: u16 = 1 << 4;
    pub const BUFFERED: u16 = 1 << 5;
    pub const TIMED: u16 = 1 << 6;
    pub const PY32F071_DEFAULT: u16 =
        DC | HW_TRIANGLE | HW_NOISE | DMA_WAVE | DMA_PCM | BUFFERED | TIMED;
}

/// Declarative 32-byte DAC output descriptor (`Op::Dac::PLAY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct DacConfig {
    /// Self-sized ABI header (`size = 32`, `flags = dac_flag::*`).
    pub hdr: AbiStructHdr,
    /// Waveform primitive (`DacWave::*`).
    pub wave: u8,
    /// `1` = buffered drive + speaker PA claim, `0` = line / high-Z electrical output only.
    pub buffered: u8,
    /// Peak-to-peak amplitude (`0..=4095`; `0` defaults to full scale `4095`).
    pub amplitude: u16,
    /// Primary frequency in Hz (`Sine`/`Triangle`/`Square`/`Saw`/`DualTone`), or sample rate in Hz (`Noise`/`Custom`/`Pcm`).
    pub freq_hz: u32,
    /// Secondary frequency in Hz (`DualTone`).
    pub freq2_hz: u32,
    /// DC bias code (`0..=4095`; `2048` = mid-rail).
    pub dc_offset: u16,
    /// Optional auto-stop duration in ms (`0` = continuous until `STOP` or owner exit).
    pub duration_ms: u16,
    /// Guest pointer to `u16` 12-bit samples (`Custom`/`Pcm`), `0` for built-in waves.
    pub samples_ptr: u32,
    /// Sample count at `samples_ptr` (`2..=128` for `Custom`/`Pcm`).
    pub samples_len: u16,
    pub reserved: u16,
    pub _pad: u32,
}

const _: () = {
    assert!(core::mem::size_of::<DacConfig>() == 32);
    assert!(core::mem::align_of::<DacConfig>() == 4);
};

impl DacConfig {
    /// Declarative sine/square/saw/triangle/noise tone builder.
    pub const fn tone(wave: DacWave, freq_hz: u32, amplitude: u16, duration_ms: u16) -> Self {
        Self {
            hdr: AbiStructHdr {
                size: 32,
                flags: 0,
            },
            wave: wave as u8,
            buffered: 1,
            amplitude,
            freq_hz,
            freq2_hz: 0,
            dc_offset: 2048,
            duration_ms,
            samples_ptr: 0,
            samples_len: 0,
            reserved: 0,
            _pad: 0,
        }
    }

    /// Declarative dual-tone builder (`f1 + f2`, e.g. DTMF or musical chord).
    pub const fn dual_tone(f1_hz: u32, f2_hz: u32, amplitude: u16, duration_ms: u16) -> Self {
        let mut c = Self::tone(DacWave::DualTone, f1_hz, amplitude, duration_ms);
        c.freq2_hz = f2_hz;
        c
    }

    /// Declarative constant 12-bit DC output builder.
    pub const fn dc(code12: u16, buffered: bool) -> Self {
        let mut c = Self::tone(DacWave::Silence, 0, 0, 0);
        c.dc_offset = code12;
        c.buffered = if buffered { 1 } else { 0 };
        c
    }

    /// Declarative hardware triangle wave builder with optional timed auto-stop.
    pub const fn triangle_timed(freq_hz: u32, amplitude: u16, duration_ms: u16) -> Self {
        Self::tone(DacWave::Triangle, freq_hz, amplitude, duration_ms)
    }
}

/// Compact 16-byte live DAC1 status descriptor (`Op::Dac::STATUS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct DacStatus {
    /// Self-sized ABI header (`size = 16`, `flags = dac_status_flag::*`).
    pub hdr: AbiStructHdr,
    /// Active waveform (`DacWave`, `0` = idle).
    pub wave: u8,
    /// Owning process PID (`0` = idle, `1..=254` = owner PID, `0xFF` = kernel tone sequencer).
    pub owner_pid: u8,
    /// Current 12-bit `DAC1` output register (`0..=4095`).
    pub current_code: u16,
    /// Active primary frequency / sample rate in Hz.
    pub freq_hz: u32,
    /// Remaining timed duration in ms (`0` = untimed or idle).
    pub remaining_ms: u16,
    /// Hardware capability bitmask (`dac_cap::*`).
    pub hw_caps: u16,
}

const _: () = {
    assert!(core::mem::size_of::<DacStatus>() == 16);
    assert!(core::mem::align_of::<DacStatus>() == 4);
};

// ── ADC Primitives (`Op::Adc = 0x51`, `[AudioCapture]`) ─────────────────────

/// Input source for `ADC1` operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AdcChannel {
    /// On-board `PA4` / `ADC1_IN4` (RX AF discriminator or mic bias with DC bias).
    Voice = 0,
    /// Board-validated external analog pin (UV-K1/K10Pro: `PB1` / `ADC1_IN9`; requires `RawPeripheral`).
    Ext = 1,
    /// Internal 1.2 V bandgap reference (`ADC1_IN17`).
    VrefInt = 2,
    /// Internal MCU die temperature sensor (`ADC1_IN16`).
    Temp = 3,
    /// Board battery divider (`PB0` / `ADC1_IN8` on UV-K1).
    Vbat = 4,
    /// Explicit hardware `ADC1_IN<raw_ch>` channel (`0..=17`; requires `RawPeripheral` + board pin allowlist).
    Raw = 5,
}

impl AdcChannel {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Voice),
            1 => Some(Self::Ext),
            2 => Some(Self::VrefInt),
            3 => Some(Self::Temp),
            4 => Some(Self::Vbat),
            5 => Some(Self::Raw),
            _ => None,
        }
    }
}

/// Output sample encoding for `Op::Adc::READ`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AdcFormat {
    /// Signed 16-bit DC-centered PCM (default: `(raw12 - dc_est) << 4`).
    Pcm16 = 0,
    /// Raw unsigned 12-bit ADC codes (`0..=4095`) packed as little-endian `u16`.
    Raw12 = 1,
    /// Unsigned 8-bit offset-binary (`0..=255`) for low-memory DSP/envelopes.
    U8 = 2,
}

impl AdcFormat {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Pcm16),
            1 => Some(Self::Raw12),
            2 => Some(Self::U8),
            _ => None,
        }
    }

    /// Bytes written per sample.
    #[inline(always)]
    pub const fn bytes_per_sample(self) -> usize {
        match self {
            Self::U8 => 1,
            Self::Pcm16 | Self::Raw12 => 2,
        }
    }
}

/// Hardware `ADC1` sampling aperture (`SMPR` register tiers).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AdcSampleTime {
    Cyc1_5 = 0,
    Cyc7_5 = 1,
    Cyc13_5 = 2,
    Cyc28_5 = 3,
    Cyc41_5 = 4,
    Cyc239_5 = 5,
}

impl AdcSampleTime {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Cyc1_5),
            1 => Some(Self::Cyc7_5),
            2 => Some(Self::Cyc13_5),
            3 => Some(Self::Cyc28_5),
            4 => Some(Self::Cyc41_5),
            5 => Some(Self::Cyc239_5),
            _ => None,
        }
    }

    /// PY32F071 `ADC_SMPR` 3-bit acquisition code (`0, 1, 2, 3, 4, 7`).
    #[inline(always)]
    pub const fn smpr_code(self) -> u8 {
        match self {
            Self::Cyc1_5 => 0,
            Self::Cyc7_5 => 1,
            Self::Cyc13_5 => 2,
            Self::Cyc28_5 => 3,
            Self::Cyc41_5 => 4,
            Self::Cyc239_5 => 7,
        }
    }
}

/// Option flags in `AdcConfig::hdr.flags`.
pub mod adc_flag {
    /// Pace conversions via `TIM6` `TRGO` + `DMA1_Ch1` circular ping-pong.
    pub const DMA: u16 = 1 << 0;
    /// Enable adaptive IIR DC-blocking high-pass filter (`hpf_shift` `1..=15`, default `4`).
    pub const HPF: u16 = 1 << 1;
    /// Arm hardware `ADC1` analog watchdog for `[wd_low, wd_high]`.
    pub const WATCHDOG: u16 = 1 << 2;
}

/// Live state flags in `AdcStatus::hdr.flags`.
pub mod adc_status_flag {
    pub const ACTIVE: u16 = 1 << 0;
    pub const DMA: u16 = 1 << 1;
    pub const WD_ARMED: u16 = 1 << 2;
    pub const WD_TRIP: u16 = 1 << 3;
    pub const DONE: u16 = 1 << 4;
    pub const HPF: u16 = 1 << 5;
}

/// Hardware ADC capability bits reported in `AdcControl::hw_caps`.
pub mod adc_cap {
    pub const SINGLE: u16 = 1 << 0;
    pub const DMA: u16 = 1 << 1;
    pub const WATCHDOG: u16 = 1 << 2;
    pub const OVERSAMPLE: u16 = 1 << 3;
    pub const COMP: u16 = 1 << 4;
    pub const HPF: u16 = 1 << 5;
    pub const EXT_PIN: u16 = 1 << 6;
    pub const INTERNAL: u16 = 1 << 7;
    pub const PY32F071_DEFAULT: u16 =
        SINGLE | DMA | WATCHDOG | OVERSAMPLE | COMP | HPF | EXT_PIN | INTERNAL;
}

/// Declarative 32-byte ADC1 capture configuration (`Op::Adc::START`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct AdcConfig {
    /// Self-sized ABI header (`size = 32`, `flags = adc_flag::*`).
    pub hdr: AbiStructHdr,
    /// Input source (`AdcChannel`).
    pub channel: u8,
    /// Hardware channel index (`0..=17`) when `channel == AdcChannel::Raw`.
    pub raw_ch: u8,
    /// Output sample format (`AdcFormat`).
    pub format: u8,
    /// Sampling aperture (`AdcSampleTime`).
    pub sample_time: u8,
    /// Requested sample rate in Hz (`0` = on-demand polled capture).
    pub rate_hz: u32,
    /// Maximum samples to acquire before auto-stop (`0` = continuous until `STOP`).
    pub max_samples: u32,
    /// Hardware analog watchdog low threshold (`0..=4095`).
    pub wd_low: u16,
    /// Hardware analog watchdog high threshold (`0..=4095`).
    pub wd_high: u16,
    /// DC-blocking IIR shift (`1..=15`; `0` with `ADC_FLAG_HPF` defaults to `4`).
    pub hpf_shift: u8,
    /// Oversampling log2 (`0..=4` -> `1x..16x` averaging in polled mode).
    pub oversample_log2: u8,
    pub reserved: [u8; 10],
}

const _: () = {
    assert!(core::mem::size_of::<AdcConfig>() == 32);
    assert!(core::mem::align_of::<AdcConfig>() == 4);
};

impl AdcConfig {
    /// Declarative voice/AF audio capture builder (`PA4`, DMA + DC-blocker by default).
    pub const fn voice(rate_hz: u32) -> Self {
        Self {
            hdr: AbiStructHdr {
                size: 32,
                flags: adc_flag::DMA | adc_flag::HPF,
            },
            channel: AdcChannel::Voice as u8,
            raw_ch: 0,
            format: AdcFormat::Pcm16 as u8,
            sample_time: AdcSampleTime::Cyc13_5 as u8,
            rate_hz,
            max_samples: 0,
            wd_low: 0,
            wd_high: 4095,
            hpf_shift: 4,
            oversample_log2: 0,
            reserved: [0; 10],
        }
    }

    /// Declarative external analog pin capture builder (`Ext`, DMA + raw12 by default).
    pub const fn ext(rate_hz: u32, format: AdcFormat) -> Self {
        Self {
            hdr: AbiStructHdr {
                size: 32,
                flags: adc_flag::DMA,
            },
            channel: AdcChannel::Ext as u8,
            raw_ch: 0,
            format: format as u8,
            sample_time: AdcSampleTime::Cyc239_5 as u8,
            rate_hz,
            max_samples: 0,
            wd_low: 0,
            wd_high: 4095,
            hpf_shift: 0,
            oversample_log2: 0,
            reserved: [0; 10],
        }
    }

    /// Declarative on-demand polled capture builder (any channel).
    pub const fn polled(channel: AdcChannel, raw_ch: u8, sample_time: AdcSampleTime) -> Self {
        Self {
            hdr: AbiStructHdr {
                size: 32,
                flags: 0,
            },
            channel: channel as u8,
            raw_ch,
            format: AdcFormat::Raw12 as u8,
            sample_time: sample_time as u8,
            rate_hz: 0,
            max_samples: 0,
            wd_low: 0,
            wd_high: 4095,
            hpf_shift: 0,
            oversample_log2: 2,
            reserved: [0; 10],
        }
    }
}

/// Compact 16-byte live ADC1 status descriptor (`Op::Adc::STATUS`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct AdcStatus {
    /// Self-sized ABI header (`size = 16`, `flags = adc_status_flag::*`).
    pub hdr: AbiStructHdr,
    /// Active logical input source (`AdcChannel`).
    pub channel: u8,
    /// Owning process PID (`0` = idle, `1..=254` = owner PID).
    pub owner_pid: u8,
    /// Active hardware `ADC1` channel index (`0..=17`).
    pub hw_channel: u8,
    /// Active output format (`AdcFormat`).
    pub format: u8,
    /// Actual paced sample rate in Hz (`0` = polled).
    pub actual_rate_hz: u16,
    /// Samples currently ready in DMA ring.
    pub ready_samples: u16,
    /// Total samples acquired in current session.
    pub total_samples: u32,
}

const _: () = {
    assert!(core::mem::size_of::<AdcStatus>() == 16);
    assert!(core::mem::align_of::<AdcStatus>() == 4);
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_abi_structs_are_naturally_aligned_power_of_two() {
        assert_eq!(core::mem::size_of::<DacConfig>(), 32);
        assert_eq!(core::mem::align_of::<DacConfig>(), 4);
        assert_eq!(core::mem::size_of::<DacStatus>(), 16);
        assert_eq!(core::mem::align_of::<DacStatus>(), 4);
        assert_eq!(core::mem::size_of::<AdcConfig>(), 32);
        assert_eq!(core::mem::align_of::<AdcConfig>(), 4);
        assert_eq!(core::mem::size_of::<AdcStatus>(), 16);
        assert_eq!(core::mem::align_of::<AdcStatus>(), 4);
        assert!(is_proc_owner(1));
        assert!(is_proc_owner(254));
        assert!(!is_proc_owner(OWNER_NONE));
        assert!(!is_proc_owner(OWNER_KERNEL_TONE));
    }

    #[test]
    fn audio_config_builders_are_declarative_and_sized() {
        let tone = DacConfig::tone(DacWave::Sine, 1000, 3072, 200);
        assert_eq!(tone.hdr.size, 32);
        assert_eq!(tone.wave, DacWave::Sine as u8);
        assert_eq!(tone.freq_hz, 1000);
        assert_eq!(tone.dc_offset, 2048);
        let dual = DacConfig::dual_tone(697, 1209, 2048, 100);
        assert_eq!(dual.freq2_hz, 1209);
        let voice = AdcConfig::voice(10_500);
        assert_eq!(voice.hdr.size, 32);
        assert_eq!(voice.channel, AdcChannel::Voice as u8);
        assert_eq!(voice.format, AdcFormat::Pcm16 as u8);
        assert_eq!(AdcSampleTime::Cyc239_5.smpr_code(), 7);
    }
}
