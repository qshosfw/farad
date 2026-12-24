//! Platform Abstraction Traits for Audio PA, DAC1 Waveform/Streaming, and ADC1 Control.

/// Owner bits for the shared speaker power amplifier claim mask ([`AudioPa::claim`]).
pub mod pa_owner {
    pub const NONE: u8 = 0;
    /// Demodulated RF receive audio path (BK4829 AF DAC).
    pub const RX: u8 = 1 << 0;
    /// External audio source (e.g. BK1080 broadcast FM or Si4732 HF).
    pub const EXT: u8 = 1 << 1;
    /// On-chip `DAC1` (`PA4`) tone, bias, or waveform output.
    pub const DAC: u8 = 1 << 2;
    /// RF transceiver internal tone generator (`ToneSequencer`).
    pub const TONE: u8 = 1 << 3;
    /// Every speaker amplifier owner claim bit.
    pub const ALL: u8 = RX | EXT | DAC | TONE;
}

/// Shared speaker power amplifier (`LN4898` on `PA8`) with bitmask claim arbitration.
pub trait AudioPa {
    fn set_power(&mut self, on: bool);
    fn is_enabled(&self) -> bool;
    fn claims(&self) -> u8;
    fn set_claims(&mut self, mask: u8);

    fn claim(&mut self, owner: u8) {
        let mask = self.claims() | owner;
        self.set_claims(mask);
        self.set_power(true);
    }

    fn release(&mut self, owners: u8) {
        let mask = self.claims() & !owners;
        self.set_claims(mask);
        if mask == 0 {
            self.set_power(false);
        }
    }

    fn is_held_by(&self, owners: u8) -> bool {
        (self.claims() & owners) != 0
    }
}

/// Square/triangle baseband tone generator on an MCU `DAC` output.
pub trait DacToneOut {
    fn start_tone(&mut self, freq_hz: u16);
    fn park(&mut self);
    fn stop(&mut self);
}

/// Continuous Audio Input & ADC Sampling Hardware Control.
pub trait AudioCapture {
    fn start_capture(&mut self, rate_hz: u16) -> Result<(), ()>;
    fn read_samples(&mut self, out: &mut [i16]) -> usize;
    fn stop_capture(&mut self);
    fn is_capturing(&self) -> bool;
}

/// Low-level MCU ADC/DAC analog voice frontend backing `AudioCaptureDriver`.
pub trait VoiceAdcBackend {
    fn begin_voice_bias(&mut self);
    fn select_voice_channel(&mut self);
    fn read_voice_sample(&mut self) -> i32;
    fn end_voice_bias(&mut self);
    fn should_abort(&self) -> bool;
}

/// Hardware-agnostic ADC1 acquisition aperture (`SMPR` tiers).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum AdcSampleTime {
    Cyc1_5 = 0,
    Cyc7_5 = 1,
    #[default]
    Cyc13_5 = 2,
    Cyc28_5 = 3,
    Cyc41_5 = 4,
    Cyc239_5 = 5,
}

impl AdcSampleTime {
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

/// Full-capability MCU DAC1 waveform synthesis & DMA streaming backend.
pub trait DacOutput: DacToneOut {
    /// Static bitmask of hardware DAC capabilities (`abi::dac_cap::*`).
    fn hw_caps(&self) -> u32;
    /// Hold `PA4` at constant 12-bit `code12` (`0..=4095`).
    fn set_dc(&mut self, code12: u16, buffered: bool);
    /// Update 12-bit output register (`DHR12R1`) without re-enabling peripheral.
    fn write_code(&mut self, code12: u16);
    /// Start hardware zero-DMA triangle wave (`MAMP1` amplitude, `TIM7` `TRGO`).
    fn start_triangle(&mut self, freq_hz: u32, amplitude: u16, dc_offset: u16, buffered: bool);
    /// Start hardware zero-DMA LFSR noise generator (`MAMP1` amplitude, `TIM7` `TRGO`).
    fn start_noise(&mut self, rate_hz: u32, amplitude: u16, dc_offset: u16, buffered: bool);
    /// Copy `samples` (`2..=128` 12-bit codes) into the circular DMA wave buffer and loop at `rate_hz`.
    fn start_wave_dma(&mut self, samples: &[u16], sysclk_hz: u32, rate_hz: u32, buffered: bool);
    /// Copy PCM chunk into TX DMA ping-pong buffer at `offset`; returns samples written.
    fn write_tx_dma(&mut self, offset: usize, src: &[u16]) -> usize;
    /// Start circular `DMA1_Ch7` PCM streaming at `rate_hz`.
    fn start_pcm_dma(&mut self, sysclk_hz: u32, rate_hz: u32, buffered: bool);
    /// Live-retune active `TIM7` rate and/or `DHR12R1` DC level without stopping DMA.
    fn tune_live(&mut self, sysclk_hz: u32, rate_hz: u32, dc_offset: u16);
    /// Read current 12-bit `DAC1_DOR` output register (`0..=4095`).
    fn read_code(&self) -> u16;
}

/// Full-capability MCU ADC1 sampling, DMA capture, watchdog & comparator backend.
pub trait AdcControl: VoiceAdcBackend {
    /// Static bitmask of hardware ADC capabilities (`abi::adc_cap::*`).
    fn hw_caps(&self) -> u32;
    /// Perform one blocking 12-bit conversion (`0..=4095`) on hardware `channel` (`0..=17`).
    fn read_channel_raw(&mut self, channel: u8, sample_time: AdcSampleTime) -> u16;
    /// Start `TIM6` + `ADC1` + `DMA1_Ch1` circular RX capture on `channel`.
    fn start_dma(&mut self, sysclk_hz: u32, channel: u8, rate_hz: u32, sample_time: AdcSampleTime);
    /// Stop `TIM6` + `DMA1_Ch1` RX capture cleanly.
    fn stop_dma(&mut self);
    /// Number of unread 12-bit samples currently ready in active DMA ping-pong half.
    fn dma_ready(&self) -> usize;
    /// Drain up to `dst.len()` unread 12-bit samples from active DMA ping-pong half.
    fn dma_read(&mut self, dst: &mut [u16]) -> usize;
    /// Arm or disarm hardware ADC1 analog watchdog on `(channel, low, high)`.
    fn set_watchdog(&mut self, channel: u8, low: u16, high: u16, enable: bool);
    /// Poll and optionally clear the hardware ADC1 analog watchdog trip flag.
    fn poll_watchdog(&mut self, clear: bool) -> bool;
    /// Configure and read on-chip analog comparator (`id` 1 or 2), returning output state.
    fn comparator_ctl(&mut self, id: u8, enable: bool, hyst: u8, vref: u8) -> Option<bool>;
    /// Board pin-safety gate: returns `true` if raw hardware ADC `channel` is safe to sample.
    fn is_ext_channel_allowed(&self, channel: u8) -> bool;
    /// Hardware ADC1 channel index for `AdcChannel::Voice` (`4` = `PA4`).
    fn voice_channel(&self) -> u8;
    /// Hardware ADC1 channel index for `AdcChannel::Ext` (`9` = `PB1`).
    fn ext_channel(&self) -> u8 {
        9
    }
    /// Hardware ADC1 channel index for `AdcChannel::Vbat` (`8` = `PB0`).
    fn vbat_channel(&self) -> u8 {
        8
    }
}

// ── Baseband Sample Stream & Pluggable Audio/Voice Codec Contracts ───────────

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SampleEncoding {
    Pcm16Mono = 0,
    Iq16 = 1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct SampleFormat {
    pub rate_hz: u32,
    pub block_samples: u16,
    pub encoding: SampleEncoding,
    pub _reserved: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleEvent {
    HalfReady { timestamp_us: u32 },
    FullReady { timestamp_us: u32 },
    Overrun { dropped_blocks: u16 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SampleError {
    Busy = 1,
    UnsupportedRate = 2,
    DmaFault = 3,
}

pub trait SampleStream {
    fn format(&self) -> SampleFormat;
    fn start(&mut self) -> Result<(), SampleError>;
    fn poll_event(&mut self) -> Result<Option<SampleEvent>, SampleError>;
    fn stop(&mut self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub enum CodecKind {
    Pcm16 = 0,
    ImaAdpcm = 1,
    Codec2 = 2,
    M17 = 3,
    Opus = 4,
    G729 = 5,
    Ambe = 6,
}

pub mod codec_flag {
    pub const CAN_ENCODE: u8 = 1 << 0;
    pub const CAN_DECODE: u8 = 1 << 1;
    pub const FIXED_FRAME: u8 = 1 << 2;
    pub const REQUIRES_FPU: u8 = 1 << 3;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C, align(4))]
pub struct CodecDescriptor {
    pub kind: u16,
    pub frame_samples: u16,
    pub encoded_bytes: u16,
    pub flags: u8,
    pub channels: u8,
    pub rate_hz: u32,
    pub bitrate_bps: u32,
}

const _: () = {
    assert!(core::mem::size_of::<CodecDescriptor>() == 16);
    assert!(core::mem::align_of::<CodecDescriptor>() == 4);
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CodecError {
    Unsupported = 1,
    BadFrameLen = 2,
    OutputTooSmall = 3,
    CorruptStream = 4,
}

pub trait AudioCodec {
    fn descriptor(&self) -> CodecDescriptor;
    fn reset(&mut self);
    fn encode(&mut self, pcm_in: &[i16], out: &mut [u8]) -> Result<usize, CodecError>;
    fn decode(&mut self, encoded_in: &[u8], pcm_out: &mut [i16]) -> Result<usize, CodecError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pa_claim_mask_survives_independent_owner_release() {
        struct MockPa {
            on: bool,
            mask: u8,
        }
        impl AudioPa for MockPa {
            fn set_power(&mut self, on: bool) {
                self.on = on;
            }
            fn is_enabled(&self) -> bool {
                self.on
            }
            fn claims(&self) -> u8 {
                self.mask
            }
            fn set_claims(&mut self, mask: u8) {
                self.mask = mask;
            }
        }
        let mut pa = MockPa { on: false, mask: 0 };
        pa.claim(pa_owner::RX);
        pa.claim(pa_owner::DAC);
        pa.release(pa_owner::DAC);
        assert!(pa.on);
        assert!(pa.is_held_by(pa_owner::RX));
        pa.release(pa_owner::RX);
        assert!(!pa.on);
        assert_eq!(pa.claims(), 0);
    }
}
