//! Audio hardware abstraction traits.

/// Owner bits for the shared speaker power amplifier claim mask ([`AudioPa::claim`]).
pub mod pa_owner {
    /// Demodulated RF receive audio (squelch open).
    pub const RX: u8 = 1 << 0;
    /// Transceiver-synthesized UI / roger tones.
    pub const TONE: u8 = 1 << 1;
    /// MCU `DAC` baseband tone voice ([`super::DacToneOut`]).
    pub const DAC: u8 = 1 << 2;
    /// External audio source routed by userland (`prop::AUD_PATH`, e.g. broadcast FM receiver).
    pub const EXT: u8 = 1 << 3;
    pub const ALL: u8 = RX | TONE | DAC | EXT;
}

/// Shared speaker Power Amplifier (PA) with per-owner claim arbitration.
///
/// The board owns one claim register per physical amplifier; every handle to that amplifier
/// (transceiver bus, system amplifier driver) observes the same mask. The amplifier is powered
/// while any owner holds a claim and is gated off only when the last owner releases it, so no
/// audio source can cut another one.
pub trait AudioPa {
    /// Drive the amplifier enable line.
    fn set_power(&mut self, on: bool);
    /// Current amplifier enable line state.
    fn is_enabled(&self) -> bool;
    /// Current owner claim mask ([`pa_owner`]).
    fn claims(&self) -> u8;
    /// Store a new owner claim mask.
    fn set_claims(&mut self, mask: u8);

    /// Acquire the amplifier for `owner`; powers it on.
    fn claim(&mut self, owner: u8) {
        let mask = self.claims() | owner;
        self.set_claims(mask);
        self.set_power(true);
    }

    /// Release `owners`; powers the amplifier off once no claim remains.
    fn release(&mut self, owners: u8) {
        let mask = self.claims() & !owners;
        self.set_claims(mask);
        if mask == 0 {
            self.set_power(false);
        }
    }

    /// Returns `true` while any of `owners` holds a claim.
    fn is_held_by(&self, owners: u8) -> bool {
        (self.claims() & owners) != 0
    }
}

/// Square-wave / triangle baseband tone generator on an MCU `DAC` output.
pub trait DacToneOut {
    /// Start (or retune) a continuous tone at `freq_hz`.
    fn start_tone(&mut self, freq_hz: u16);
    /// Silence the tone while holding the output at mid-rail DC (pop-free between notes).
    fn park(&mut self);
    /// Power down the generator and return the output pin to high-Z analog.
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
    /// Power up DC bias DAC + ADC and select the microphone input channel.
    fn begin_voice_bias(&mut self);
    /// Re-select the voice ADC channel (guards against battery telemetry sharing the ADC).
    fn select_voice_channel(&mut self);
    /// Perform one 12-bit ADC conversion on the active voice channel.
    fn read_voice_sample(&mut self) -> i32;
    /// Power down DC bias DAC and restore default ADC channel.
    fn end_voice_bias(&mut self);
    /// Non-blocking abort probe (e.g. keypad press during capture batch).
    fn should_abort(&self) -> bool;
}

/// Baseband / audio sample encoding (Audit §2 & Blueprint Rev 2 §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SampleEncoding {
    Pcm16Mono = 0,
    Iq16 = 1,
}

/// Stream format descriptor for DMA-backed audio or IQ capture/playback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct SampleFormat {
    pub rate_hz: u32,
    pub block_samples: u16,
    pub encoding: SampleEncoding,
    pub _reserved: u8,
}

/// Timestamped DMA ring-buffer stream event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleEvent {
    HalfReady { timestamp_us: u32 },
    FullReady { timestamp_us: u32 },
    Overrun { dropped_blocks: u16 },
}

/// Typed audio/baseband streaming error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum SampleError {
    Busy = 1,
    UnsupportedRate = 2,
    DmaFault = 3,
}

/// Active mode of the shared `PA4` / `TIM7` / `DAC1` analog baseband resource.
///
/// Hardware-agnostic DAC waveform shape / synthesis engine selector.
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

/// Hardware-agnostic ADC acquisition speed tier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AdcSampleTime {
    Auto = 0,
    Fast1_5 = 1,
    Fast7_5 = 2,
    Balanced13_5 = 3,
    Medium28_5 = 4,
    Medium55_5 = 5,
    Slow239_5 = 6,
}

pub enum DacMode {
    Idle = 0,
    Tone = 1,
    Bias = 2,
    WaveDma = 3,
    TxDma = 4,
    Synth = 5,
}

/// Descriptive conflict returned when a caller tries to claim `PA4` / `TIM7` / `DAC1`
/// while a higher-priority mode holds it (`2 B`, zero heap, zero formatting overhead).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct DacConflict {
    pub active: DacMode,
    pub requested: DacMode,
    pub owner_pid: u8,
    pub requester_pid: u8,
}

/// Result of a dynamic priority-based mode transition on `PA4` / `TIM7` / `DAC1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DacClaim {
    /// Resource was `Idle` or already held by the same requester (no teardown needed).
    Ok,
    /// Previous holder yielded or was explicitly preempted; tear down `previous` before starting.
    Preempted(DacMode),
}

/// Compact 2-byte PID-scoped DAC lease state (`const`-constructible, zero heap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct DacLease {
    pub mode: DacMode,
    pub owner_pid: u8,
}

impl Default for DacMode {
    #[inline(always)]
    fn default() -> Self {
        Self::Idle
    }
}

impl DacMode {
    /// Attempt to transition from `self` to `requested` without preemption.
    /// Succeeds when `Idle` or already in `requested`; otherwise returns a
    /// descriptive [`DacConflict`] identifying both the holder and the requester.
    #[inline(always)]
    pub const fn try_acquire(self, requested: DacMode) -> Result<DacMode, DacConflict> {
        if matches!(self, DacMode::Idle) || self as u8 == requested as u8 {
            Ok(requested)
        } else {
            Err(DacConflict {
                active: self,
                requested,
                owner_pid: 0,
                requester_pid: 0,
            })
        }
    }

    /// Resolve mode ownership dynamically using ascending priority (`Idle < Tone < Bias < TxDma`).
    #[inline(always)]
    pub const fn resolve(self, requested: DacMode) -> Result<DacClaim, DacConflict> {
        if matches!(self, DacMode::Idle) || self as u8 == requested as u8 {
            Ok(DacClaim::Ok)
        } else if (requested as u8) > (self as u8) {
            Ok(DacClaim::Preempted(self))
        } else {
            Err(DacConflict {
                active: self,
                requested,
                owner_pid: 0,
                requester_pid: 0,
            })
        }
    }

    /// Release ownership if currently held by `holder`.
    #[inline(always)]
    pub const fn release(self, holder: DacMode) -> DacMode {
        if self as u8 == holder as u8 {
            DacMode::Idle
        } else {
            self
        }
    }
}

impl DacLease {
    pub const fn new() -> Self {
        Self {
            mode: DacMode::Idle,
            owner_pid: 0,
        }
    }

    #[inline(always)]
    pub const fn is_idle(self) -> bool {
        matches!(self.mode, DacMode::Idle)
    }

    /// Dynamically arbitrate `DAC1` / `PA4` ownership for `requester_pid`.
    ///
    /// Rules (zero overhead, deterministic):
    /// 1. `Idle` -> immediate [`DacClaim::Ok`].
    /// 2. Same owner (`owner_pid == requester_pid` or kernel `pid == 0`) -> seamless mode morph [`DacClaim::Ok`].
    /// 3. Active `Tone` (short UI/roger/DAC beep) -> yields cleanly ([`DacClaim::Preempted(DacMode::Tone)`]).
    /// 4. Competing non-tone owner -> refused with descriptive [`DacConflict`] (`active`, `requested`,
    ///    `owner_pid`, `requester_pid`) unless `allow_preempt` is explicitly requested.
    #[inline(always)]
    pub const fn try_claim(
        self,
        requested: DacMode,
        requester_pid: u8,
        allow_preempt: bool,
    ) -> Result<(Self, DacClaim), DacConflict> {
        if matches!(self.mode, DacMode::Idle) {
            return Ok((
                Self {
                    mode: requested,
                    owner_pid: requester_pid,
                },
                DacClaim::Ok,
            ));
        }
        if self.owner_pid == requester_pid || requester_pid == 0 {
            return Ok((
                Self {
                    mode: requested,
                    owner_pid: requester_pid,
                },
                DacClaim::Ok,
            ));
        }
        if matches!(self.mode, DacMode::Tone) {
            return Ok((
                Self {
                    mode: requested,
                    owner_pid: requester_pid,
                },
                DacClaim::Preempted(DacMode::Tone),
            ));
        }
        if allow_preempt {
            return Ok((
                Self {
                    mode: requested,
                    owner_pid: requester_pid,
                },
                DacClaim::Preempted(self.mode),
            ));
        }
        Err(DacConflict {
            active: self.mode,
            requested,
            owner_pid: self.owner_pid,
            requester_pid,
        })
    }

    /// Release the lease if held by `holder_mode` (or any mode if `holder_mode == Idle`).
    #[inline(always)]
    pub const fn release(self, holder_mode: DacMode) -> Self {
        if matches!(holder_mode, DacMode::Idle) || self.mode as u8 == holder_mode as u8 {
            Self::new()
        } else {
            self
        }
    }

    /// Release all DAC resources owned by `pid` (called automatically on process exit or fault).
    #[inline(always)]
    pub const fn release_pid(self, pid: u8) -> (Self, bool) {
        if pid != 0 && self.owner_pid == pid {
            (Self::new(), true)
        } else {
            (self, false)
        }
    }
}

/// Full-capability MCU DAC waveform & analog output backend (hardware-agnostic).
pub trait DacOutput: DacToneOut {
    /// Output a constant 12-bit DC level (`0..=4095`).
    /// `buffered = true` enables the low-Z output buffer; `false` sets high-Z bias (`BOFF1 = 1`).
    fn set_dc(&mut self, code12: u16, buffered: bool);
    /// Immediate software-triggered 12-bit DAC code write (`0..=4095`).
    fn write_code(&mut self, code12: u16);
    /// Start a hardware zero-DMA triangle wave with explicit `(freq_hz, amplitude, dc_offset, buffered)`.
    fn start_triangle(&mut self, freq_hz: u32, amplitude: u16, dc_offset: u16, buffered: bool);
    /// Start a hardware zero-DMA LFSR noise generator with explicit `(rate_hz, amplitude, dc_offset, buffered)`.
    fn start_noise(&mut self, rate_hz: u32, amplitude: u16, dc_offset: u16, buffered: bool);
    /// Copy a caller-supplied slice of 12-bit DAC codes into circular DMA playback at `rate_hz`.
    fn start_wave_dma_slice(
        &mut self,
        samples: &[u16],
        sysclk_hz: u32,
        rate_hz: u32,
        buffered: bool,
    );
    /// Write 12-bit DAC codes directly into the TX DMA ping-pong buffer at `offset`.
    fn write_tx_dma_samples(&mut self, offset: usize, src: &[u16]) -> usize;
    /// Start continuous circular DMA PCM streaming at dynamic `rate_hz` (`1_000..=96_000 Hz`).
    fn start_pcm_dma(&mut self, sysclk_hz: u32, rate_hz: u32, buffered: bool);
    /// Retune active timer / waveform frequency & offset cleanly without stopping DMA.
    fn retune_rate(&mut self, sysclk_hz: u32, freq_hz: u32, amplitude: u16, dc_offset: u16);
    /// Live readback of the DAC data output register (`0..=4095`).
    fn read_code(&self) -> u16;
    /// Bitmask of hardware DAC capabilities (`abi::dac_hw_cap` layout).
    fn hw_caps(&self) -> u32;
}

/// Full-capability MCU ADC sampling, channel, speed, watchdog & DMA control (hardware-agnostic).
pub trait AdcControl: VoiceAdcBackend {
    /// Perform one 12-bit conversion (`0..=4095`) on hardware `channel` (`0..=17`).
    fn read_channel_raw(&mut self, channel: u8, sample_time: AdcSampleTime) -> u16;
    /// Return live `(vdda_mv, temp_deci_c)` from internal `VREFINT` / `TEMP`.
    fn read_rail_and_temp(&mut self) -> (u16, i16);
    /// Start dynamic `TIM6` + `ADC1` + `DMA1_Ch1` circular RX capture on `channel`.
    fn start_dma_capture(
        &mut self,
        sysclk_hz: u32,
        channel: u8,
        rate_hz: u32,
        sample_time: AdcSampleTime,
    );
    /// Stop dynamic DMA RX capture cleanly.
    fn stop_dma_capture(&mut self);
    /// Arm or disarm hardware ADC analog watchdog `(channel, low, high)`.
    fn arm_watchdog(&mut self, channel: u8, low: u16, high: u16, enable: bool);
    /// Poll hardware analog watchdog threshold latch (clearing if `clear == true`).
    fn poll_watchdog(&mut self, clear: bool) -> bool;
    /// Configure and read optional hardware analog comparator (`id` 1 or 2).
    fn comparator_ctl(&mut self, id: u8, enable: bool, hyst: u8, vref_idx: u8) -> Option<bool> {
        let _ = (id, enable, hyst, vref_idx);
        None
    }
    /// Board-level pin safety gate: returns `true` if raw hardware ADC `channel` is safe for userland.
    fn is_ext_channel_allowed(&self, channel: u8) -> bool {
        let _ = channel;
        false
    }
    /// Board voice / discriminator ADC hardware channel (e.g. `4` on UV-K1, `9` on UV-K10Pro).
    fn voice_channel(&self) -> u8 {
        4
    }
}

/// Timestamped, DMA-friendly baseband/audio stream contract.
pub trait SampleStream {
    fn format(&self) -> SampleFormat;
    fn start(&mut self) -> Result<(), SampleError>;
    fn poll_event(&mut self) -> Result<Option<SampleEvent>, SampleError>;
    fn stop(&mut self);
}

/// Canonical audio/voice codec identifiers for built-in or loadable `.mod` codecs.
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

/// Capability flags for [`CodecDescriptor::flags`].
pub mod codec_flag {
    pub const CAN_ENCODE: u8 = 1 << 0;
    pub const CAN_DECODE: u8 = 1 << 1;
    pub const FIXED_FRAME: u8 = 1 << 2;
    pub const REQUIRES_FPU: u8 = 1 << 3;
}

/// 16-byte ($2^4$) universal audio codec descriptor.
///
/// Costs 0 bytes of Flash when unused; allows constrained Cortex-M0+ targets to load
/// codecs on demand as `.mod` kernel modules while larger targets (M3/M4F/RISC-V/Linux)
/// can link them directly behind the exact same [`AudioCodec`] contract.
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

/// Typed error returned by [`AudioCodec`] encode/decode operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CodecError {
    Unsupported = 1,
    BadFrameLen = 2,
    OutputTooSmall = 3,
    CorruptStream = 4,
}

/// Zero-heap, target-agnostic audio/voice codec contract for kernel modules & DSP pipelines.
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
    fn dac_lease_arbitrates_tone_yield_conflict_same_pid_and_reap() {
        let lease = DacLease::new();

        // Tone (pid 1) claims cleanly from Idle.
        let (lease, claim) = lease.try_claim(DacMode::Tone, 1, false).unwrap();
        assert_eq!(claim, DacClaim::Ok);
        assert_eq!(lease.mode, DacMode::Tone);
        assert_eq!(lease.owner_pid, 1);

        // Another app (pid 4, DMA stream) cleanly preempts a short Tone.
        let (lease, claim) = lease.try_claim(DacMode::TxDma, 4, false).unwrap();
        assert_eq!(claim, DacClaim::Preempted(DacMode::Tone));
        assert_eq!(lease.mode, DacMode::TxDma);
        assert_eq!(lease.owner_pid, 4);

        // Same app (pid 4) dynamically morphs TxDma -> Synth without conflict.
        let (lease, claim) = lease.try_claim(DacMode::Synth, 4, false).unwrap();
        assert_eq!(claim, DacClaim::Ok);
        assert_eq!(lease.mode, DacMode::Synth);

        // Competing app (pid 7) without preempt gets descriptive DacConflict.
        let err = lease.try_claim(DacMode::WaveDma, 7, false).unwrap_err();
        assert_eq!(
            err,
            DacConflict {
                active: DacMode::Synth,
                requested: DacMode::WaveDma,
                owner_pid: 4,
                requester_pid: 7,
            }
        );

        // Explicit preempt succeeds cleanly.
        let (lease, claim) = lease.try_claim(DacMode::WaveDma, 7, true).unwrap();
        assert_eq!(claim, DacClaim::Preempted(DacMode::Synth));
        assert_eq!(lease.owner_pid, 7);

        // Process crash/exit reaps PID 7 cleanly.
        let (lease, released) = lease.release_pid(7);
        assert!(released);
        assert!(lease.is_idle());
    }
}
