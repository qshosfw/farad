//! Hardware-agnostic Dynamic Analog Controller (`DAC1` + `ADC1` + `AudioPa`).
//!
//! Owns PID-scoped [`DacLease`] arbitration, arbitrary waveform synthesis & DMA playback,
//! dynamic `ADC1` capture (DMA / polled / single-shot / hardware analog watchdog / comparator),
//! `PA4` contention checks between DAC and ADC, and automatic cleanup on process exit/fault.

use abi::{
    AdcChannel, AdcConfig, AdcEncoding, AdcMode, AdcSampleTime, AdcStatus, Cap, DacConfig,
    DacMode as AbiDacMode, DacStatus, DacWave, Status, adc_flag, adc_status_flag, dac_flag,
    dac_status_flag,
};
use kern_platform_traits::audio::{
    AdcControl, AdcSampleTime as HalSampleTime, AudioPa, DacClaim, DacConflict, DacLease, DacMode,
    DacOutput, DacShape, pa_owner,
};
use utils::div::udiv;
use utils::dsp::{
    adc_block_metrics_u12, adc_raw12_to_pcm16, adc_raw12_to_u8, fill_dual_tone_block_u12,
    fill_wavetable_u12,
};

/// PCM ring buffer capacity in samples (power of two).
pub const ADC_RING_LEN: usize = 256;
/// Wavetable synthesis resolution (fits `AUDIO_TX_PINGPONG` 64 u16s).
pub const DAC_WAVE_LEN: usize = 32;
/// Maximum 12-bit codes accepted in a single `DAC_WRITE_CODE` wavetable/PCM write.
pub const DAC_MAX_CUSTOM_SAMPLES: usize = 64;

/// Report returned when a DAC start request cannot claim `PA4`/`DAC1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DacClaimError {
    pub status: Status,
    pub conflict: DacConflict,
}

/// Report returned when an ADC start request fails validation or contention check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AdcStartError {
    pub status: Status,
    pub conflict: DacConflict,
}

/// Hardware-agnostic analog subsystem controller.
pub struct AnalogController<D, A> {
    pub dac: D,
    pub adc: A,
    sysclk_hz: u32,

    // ── DAC1 state & lease ───────────────────────────────────────────────────
    dac_lease: DacLease,
    dac_shape: DacShape,
    dac_amp: u16,
    dac_dc: u16,
    dac_duty: u8,
    dac_buffered: bool,
    dac_use_pa: bool,
    dac_freq_hz: u32,
    dac_f2_hz: u32,
    dac_rate_hz: u32,
    dac_duration_ms: u16,
    dac_deadline_ms: u32,
    dual_phase1: u32,
    dual_phase2: u32,

    // ── ADC1 state ───────────────────────────────────────────────────────────
    adc_owner_pid: u8,
    adc_mode: u8,
    adc_channel: u8,
    adc_hw_channel: u8,
    adc_sample_time: HalSampleTime,
    adc_rate_hz: u32,
    adc_flags: u16,
    adc_enc: u8,
    adc_hpf_shift: u8,
    adc_wd_low: u16,
    adc_wd_high: u16,
    adc_wd_triggered: bool,
    adc_dc_est: i32,
    adc_last_raw: u16,
    adc_peak: u16,
    adc_blocks_done: u32,
    adc_overruns: u16,
    adc_comp_out: bool,
    adc_vdda_mv: u16,
    adc_temp_deci_c: i16,
}

impl<D: DacOutput, A: AdcControl> AnalogController<D, A> {
    pub const fn new(dac: D, adc: A, sysclk_hz: u32) -> Self {
        Self {
            dac,
            adc,
            sysclk_hz,
            dac_lease: DacLease::new(),
            dac_shape: DacShape::Dc,
            dac_amp: 512,
            dac_dc: 2048,
            dac_duty: 50,
            dac_buffered: true,
            dac_use_pa: false,
            dac_freq_hz: 0,
            dac_f2_hz: 0,
            dac_rate_hz: 8_000,
            dac_duration_ms: 0,
            dac_deadline_ms: 0,
            dual_phase1: 0,
            dual_phase2: 0,
            adc_owner_pid: 0,
            adc_mode: AdcMode::Idle as u8,
            adc_channel: AdcChannel::Voice as u8,
            adc_hw_channel: 4,
            adc_sample_time: HalSampleTime::Balanced13_5,
            adc_rate_hz: 10_500,
            adc_flags: 0,
            adc_enc: AdcEncoding::Pcm16 as u8,
            adc_hpf_shift: 6,
            adc_wd_low: 0,
            adc_wd_high: 4095,
            adc_wd_triggered: false,
            adc_dc_est: 2048,
            adc_last_raw: 2048,
            adc_peak: 0,
            adc_blocks_done: 0,
            adc_overruns: 0,
            adc_comp_out: false,
            adc_vdda_mv: 3300,
            adc_temp_deci_c: 250,
        }
    }

    #[inline(always)]
    pub fn set_sysclk_hz(&mut self, hz: u32) {
        self.sysclk_hz = hz;
    }

    #[inline(always)]
    pub fn dac_mode(&self) -> DacMode {
        self.dac_lease.mode
    }

    #[inline(always)]
    pub fn dac_owner_pid(&self) -> u8 {
        self.dac_lease.owner_pid
    }

    #[inline(always)]
    pub fn dac_is_timed(&self) -> bool {
        self.dac_deadline_ms != 0
    }

    #[inline(always)]
    pub fn adc_is_active(&self) -> bool {
        self.adc_mode != AdcMode::Idle as u8
    }

    #[inline(always)]
    pub fn adc_owner_pid(&self) -> u8 {
        self.adc_owner_pid
    }

    #[inline(always)]
    pub fn adc_mode(&self) -> u8 {
        self.adc_mode
    }

    #[inline(always)]
    pub fn adc_channel(&self) -> u8 {
        self.adc_channel
    }

    #[inline(always)]
    pub fn adc_hw_channel(&self) -> u8 {
        self.adc_hw_channel
    }

    #[inline(always)]
    pub fn adc_enc(&self) -> u8 {
        self.adc_enc
    }

    #[inline(always)]
    pub fn adc_hpf_shift(&self) -> u8 {
        self.adc_hpf_shift
    }

    #[inline(always)]
    pub fn adc_dc_est_mut(&mut self) -> &mut i32 {
        &mut self.adc_dc_est
    }

    #[inline(always)]
    pub fn adc_comp_out(&self) -> bool {
        self.adc_comp_out
    }

    #[inline(always)]
    pub fn adc_sample_time(&self) -> HalSampleTime {
        self.adc_sample_time
    }

    /// Legacy `prop::OWNER_AUDIO` single accessor for classic `TONE` / `CAP_*` compatibility.
    #[inline(always)]
    pub fn legacy_audio_owner(&self) -> u8 {
        if self.dac_lease.mode == DacMode::Tone {
            self.dac_lease.owner_pid
        } else if self.adc_owner_pid != 0 && self.dac_lease.is_idle() {
            self.adc_owner_pid
        } else {
            0
        }
    }

    #[inline(always)]
    fn conflict_with_dac(&self, requester_pid: u8, requested: DacMode) -> DacConflict {
        DacConflict {
            active: self.dac_lease.mode,
            requested,
            owner_pid: self.dac_lease.owner_pid,
            requester_pid,
        }
    }

    // ── DAC1 Unified Ownership & Playback ────────────────────────────────────

    /// Claim `PA4`/`DAC1` according to `allow_preempt` (`dac_flag::PREEMPT`) and `requested`.
    ///
    /// Same `pid` morphs modes seamlessly; `Tone` yields automatically when `allow_preempt`
    /// is true (or from `Idle`). If an ADC `Voice` capture was holding `PA4` DC bias, it is
    /// stopped cleanly first.
    pub fn claim_dac(
        &mut self,
        pid: u8,
        requested: DacMode,
        allow_preempt: bool,
        pa: &mut AudioPa,
    ) -> Result<(), DacClaimError> {
        let (next_lease, claim) = match self.dac_lease.try_claim(requested, pid, allow_preempt) {
            Ok(v) => v,
            Err(conflict) => {
                return Err(DacClaimError {
                    status: Status::Busy,
                    conflict,
                });
            }
        };

        // Tear down displaced hardware cleanly before reconfiguring.
        if let DacClaim::Preempted(prev) = claim {
            if prev == DacMode::Bias
                && self.adc_is_active()
                && self.adc_channel == AdcChannel::Voice as u8
            {
                self.stop_adc_capture(pa);
            }
            self.dac.stop();
            pa.release(pa_owner::DAC);
        } else if self.dac_lease.mode != requested {
            if self.dac_lease.mode == DacMode::Bias
                && self.adc_is_active()
                && self.adc_channel == AdcChannel::Voice as u8
            {
                self.stop_adc_capture(pa);
            }
        }

        self.dac_lease = next_lease;
        Ok(())
    }

    /// Play a classic speaker beep/tone (`DAC_TONE` / `AUD_OP::TONE`) via `DacMode::Tone`.
    pub fn start_legacy_tone(
        &mut self,
        pid: u8,
        freq_hz: u16,
        pa: &mut AudioPa,
    ) -> Result<(), DacClaimError> {
        if freq_hz == 0 {
            if self.dac_lease.is_idle() || self.dac_lease.owner_pid == pid || pid == 0 {
                self.stop_dac_unconditional(pa);
            }
            return Ok(());
        }
        self.claim_dac(pid, DacMode::Tone, true, pa)?;
        pa.claim(pa_owner::DAC);
        self.dac.start_tone(freq_hz);
        self.dac_shape = DacShape::Triangle;
        self.dac_freq_hz = freq_hz as u32;
        self.dac_amp = 511;
        self.dac_dc = 2048;
        self.dac_buffered = true;
        self.dac_use_pa = true;
        self.dac_duration_ms = 0;
        self.dac_deadline_ms = 0;
        Ok(())
    }

    /// Arm an auto-stop deadline (`duration_ms > 0`) for the active DAC session.
    #[inline(always)]
    pub fn arm_dac_duration_ms(&mut self, duration_ms: u16, now_ms: u32) {
        if duration_ms == 0 || self.dac_lease.is_idle() {
            self.dac_duration_ms = 0;
            self.dac_deadline_ms = 0;
        } else {
            self.dac_duration_ms = duration_ms;
            self.dac_deadline_ms = now_ms.wrapping_add(duration_ms as u32) | 1;
        }
    }

    /// Arbitrate `PA4` lease for legacy polled `AudioCaptureDriver::start_capture`.
    pub fn start_legacy_voice_capture(
        &mut self,
        pid: u8,
        allow_preempt: bool,
        pa: &mut AudioPa,
    ) -> Result<(), DacConflict> {
        if self.adc_is_active() && self.adc_owner_pid != pid && pid != 0 {
            return Err(DacConflict {
                active: self.dac_lease.mode,
                requested: DacMode::Bias,
                owner_pid: self.adc_owner_pid,
                requester_pid: pid,
            });
        }
        let (next_lease, claim) = self.dac_lease.try_claim(DacMode::Bias, pid, allow_preempt)?;
        if let DacClaim::Preempted(prev) = claim {
            if prev == DacMode::Tone {
                self.stop_dac_unconditional(pa);
                let (final_lease, _) = self.dac_lease.try_claim(DacMode::Bias, pid, false)?;
                self.dac_lease = final_lease;
            } else {
                self.dac_lease = next_lease;
            }
        } else {
            self.dac_lease = next_lease;
        }
        self.dac.set_dc(2048, false);
        self.adc_owner_pid = pid;
        self.adc_mode = AdcMode::Polled as u8;
        self.adc_channel = AdcChannel::Voice as u8;
        self.adc_hw_channel = self.adc.voice_channel();
        self.adc_sample_time = HalSampleTime::Balanced13_5;
        self.adc_flags = adc_flag::BIAS_INJECT | adc_flag::HPF;
        self.adc_enc = AdcEncoding::Pcm16 as u8;
        self.adc_hpf_shift = 6;
        Ok(())
    }

    /// Release legacy polled voice capture lease cleanly.
    pub fn stop_legacy_voice_capture(&mut self, pa: &mut AudioPa) {
        self.stop_adc_capture(pa);
    }

    /// Start a full-control `DAC1` waveform / DC / DMA stream from a 32-byte [`DacConfig`].
    ///
    /// Optional `custom_samples` supplies 12-bit codes when `cfg.wave == DacWave::Wavetable`.
    pub fn dac_play(
        &mut self,
        pid: u8,
        cfg: &DacConfig,
        custom_samples: &[u16],
        pa: &mut AudioPa,
    ) -> Result<(), DacClaimError> {
        if cfg.size != 0 && cfg.size != DacConfig::SIZE {
            return Err(DacClaimError {
                status: Status::InvalidArg,
                conflict: self.conflict_with_dac(pid, DacMode::Tone),
            });
        }
        if cfg.channel != 0 {
            return Err(DacClaimError {
                status: Status::InvalidArg,
                conflict: self.conflict_with_dac(pid, DacMode::Tone),
            });
        }
        let Some(wave) = DacWave::from_u8(cfg.wave) else {
            return Err(DacClaimError {
                status: Status::InvalidArg,
                conflict: self.conflict_with_dac(pid, DacMode::Tone),
            });
        };

        let buffered = (cfg.flags & dac_flag::BUFFERED) != 0;
        let use_pa = (cfg.flags & dac_flag::USE_PA) != 0 && buffered;
        let allow_preempt = (cfg.flags & dac_flag::PREEMPT) != 0;
        let dc = cfg.dc_offset.min(4095);
        let amp = cfg.amplitude.min(4095);
        let duty = if cfg.duty_pct == 0 { 50 } else { cfg.duty_pct.min(99) };
        let f1 = cfg.freq_hz;
        let f2 = cfg.freq2_hz;

        // Validate frequency & table parameters before touching hardware.
        match wave {
            DacWave::Triangle if !(1..=48_000).contains(&f1) => {
                return Err(DacClaimError {
                    status: Status::InvalidArg,
                    conflict: self.conflict_with_dac(pid, DacMode::Tone),
                });
            }
            DacWave::Noise if f1 > 96_000 => {
                return Err(DacClaimError {
                    status: Status::InvalidArg,
                    conflict: self.conflict_with_dac(pid, DacMode::Tone),
                });
            }
            DacWave::Sine | DacWave::Square | DacWave::Sawtooth if !(1..=48_000).contains(&f1) => {
                return Err(DacClaimError {
                    status: Status::InvalidArg,
                    conflict: self.conflict_with_dac(pid, DacMode::WaveDma),
                });
            }
            DacWave::DualTone if !(1..=24_000).contains(&f1) || !(1..=24_000).contains(&f2) => {
                return Err(DacClaimError {
                    status: Status::InvalidArg,
                    conflict: self.conflict_with_dac(pid, DacMode::WaveDma),
                });
            }
            DacWave::Wavetable
                if custom_samples.len() < 2 || custom_samples.len() > DAC_MAX_CUSTOM_SAMPLES =>
            {
                return Err(DacClaimError {
                    status: Status::InvalidArg,
                    conflict: self.conflict_with_dac(pid, DacMode::WaveDma),
                });
            }
            DacWave::PcmStream if !(100..=96_000).contains(&f1) => {
                return Err(DacClaimError {
                    status: Status::InvalidArg,
                    conflict: self.conflict_with_dac(pid, DacMode::TxDma),
                });
            }
            _ => {}
        }

        let (target_mode, shape) = match wave {
            DacWave::Dc => (DacMode::Bias, DacShape::Dc),
            DacWave::Triangle => (DacMode::Tone, DacShape::Triangle),
            DacWave::Noise => (DacMode::Tone, DacShape::Noise),
            DacWave::Sine
            | DacWave::Square
            | DacWave::Sawtooth
            | DacWave::DualTone
            | DacWave::Wavetable => (DacMode::WaveDma, shape_from_wave(wave)),
            DacWave::PcmStream => (DacMode::TxDma, DacShape::PcmStream),
        };

        // Try non-preempt first so Tone yields naturally while active DMA/Bias reports conflict
        // unless caller explicitly set dac_flag::PREEMPT.
        self.claim_dac(pid, target_mode, allow_preempt, pa)?;

        if use_pa && target_mode != DacMode::Bias {
            pa.claim(pa_owner::DAC);
        } else {
            pa.release(pa_owner::DAC);
        }

        self.dac_shape = shape;
        self.dac_amp = amp;
        self.dac_dc = dc;
        self.dac_duty = duty;
        self.dac_buffered = buffered;
        self.dac_use_pa = use_pa;
        self.dac_freq_hz = f1;
        self.dac_f2_hz = f2;
        self.dac_duration_ms = cfg.duration_ms;

        match wave {
            DacWave::Dc => {
                self.dac_rate_hz = 0;
                self.dac.set_dc(dc, buffered);
            }
            DacWave::Triangle => {
                self.dac_rate_hz = f1;
                self.dac.start_triangle(f1, amp, dc, buffered);
            }
            DacWave::Noise => {
                let noise_rate = if f1 == 0 { 48_000 } else { f1 };
                self.dac_freq_hz = noise_rate;
                self.dac_rate_hz = noise_rate;
                self.dac.start_noise(noise_rate, amp, dc, buffered);
            }
            DacWave::Sine | DacWave::Square | DacWave::Sawtooth => {
                let step_rate = f1.saturating_mul(DAC_WAVE_LEN as u32).clamp(8_000, 96_000);
                self.dac_rate_hz = step_rate;
                self.start_wavetable_dma(shape as u8, step_rate);
            }
            DacWave::DualTone => {
                let step_rate = (f1.max(f2)).saturating_mul(4).clamp(8_000, 96_000);
                self.dac_rate_hz = step_rate;
                self.dual_phase1 = 0;
                self.dual_phase2 = 0;
                let mut init = [0u16; DAC_WAVE_LEN];
                fill_dual_tone_block_u12(
                    &mut init,
                    f1,
                    f2,
                    step_rate,
                    &mut self.dual_phase1,
                    &mut self.dual_phase2,
                    amp,
                    dc,
                );
                self.dac.start_wave_dma_slice(&init, self.sysclk_hz, step_rate, buffered);
            }
            DacWave::Wavetable => {
                let rate = if f2 >= 100 { f2.clamp(100, 96_000) } else { f1.max(100).clamp(100, 96_000) };
                self.dac_rate_hz = rate;
                self.dac
                    .start_wave_dma_slice(custom_samples, self.sysclk_hz, rate, buffered);
            }
            DacWave::PcmStream => {
                let rate = f1.clamp(100, 96_000);
                self.dac_rate_hz = rate;
                self.dac
                    .start_pcm_dma(self.sysclk_hz, rate, buffered);
            }
        }
        Ok(())
    }

    #[inline(never)]
    fn start_wavetable_dma(&mut self, wave: u8, step_rate: u32) {
        let mut table = [0u16; DAC_WAVE_LEN];
        fill_wavetable_u12(
            &mut table,
            wave,
            self.dac_amp,
            self.dac_dc,
            self.dac_duty,
            0x1234_5678,
        );
        self.dac
            .start_wave_dma_slice(&table, self.sysclk_hz, step_rate, self.dac_buffered);
    }

    /// Push 12-bit DAC codes (`Op::Dac::WRITE_CODE`):
    /// - `codes.len() == 1`: immediate DC / SWTRIG code update.
    /// - `codes.len() >= 2`: custom wavetable or PCM streaming update.
    pub fn dac_write_code(
        &mut self,
        pid: u8,
        codes: &[u16],
        rate_hz: u32,
        pa: &mut AudioPa,
    ) -> Result<usize, DacClaimError> {
        if codes.is_empty() {
            return Ok(0);
        }
        if codes.len() == 1 {
            if self.dac_lease.mode != DacMode::Bias || (self.dac_lease.owner_pid != pid && pid != 0) {
                self.claim_dac(pid, DacMode::Bias, true, pa)?;
            }
            let val = codes[0] & 0x0FFF;
            self.dac.write_code(val);
            self.dac_dc = val;
            self.dac_shape = DacShape::Dc;
            return Ok(1);
        }

        let n = codes.len().min(DAC_MAX_CUSTOM_SAMPLES);
        let rate = if rate_hz == 0 {
            self.dac_rate_hz.clamp(100, 96_000)
        } else {
            rate_hz.clamp(100, 96_000)
        };
        let already_streaming = self.dac_lease.owner_pid == pid
            && matches!(self.dac_lease.mode, DacMode::TxDma | DacMode::WaveDma)
            && self.dac_shape == DacShape::PcmStream;

        if already_streaming && (rate_hz == 0 || rate == self.dac_rate_hz) {
            return Ok(self.dac.write_tx_dma_samples(0, &codes[..n]));
        }

        self.claim_dac(pid, DacMode::TxDma, true, pa)?;
        self.dac_shape = DacShape::PcmStream;
        self.dac_rate_hz = rate;
        self.dac
            .start_wave_dma_slice(&codes[..n], self.sysclk_hz, rate, self.dac_buffered);
        Ok(n)
    }

    /// Retune active DAC waveform frequency, amplitude (`0` = keep), and DC baseline (`0` = keep).
    pub fn dac_retune(
        &mut self,
        pid: u8,
        freq_hz: u32,
        amplitude: u16,
        dc_offset: u16,
    ) -> Result<(), DacClaimError> {
        if self.dac_lease.is_idle()
            || (self.dac_lease.owner_pid != pid && pid != 0)
        {
            return Err(DacClaimError {
                status: Status::Busy,
                conflict: self.conflict_with_dac(pid, DacMode::Tone),
            });
        }
        if freq_hz == 0 || freq_hz > 96_000 {
            return Err(DacClaimError {
                status: Status::InvalidArg,
                conflict: self.conflict_with_dac(pid, self.dac_lease.mode),
            });
        }
        let new_amp = if amplitude == 0 {
            self.dac_amp
        } else {
            amplitude.min(4095)
        };
        let new_dc = if dc_offset == 0 {
            self.dac_dc
        } else {
            dc_offset.min(4095)
        };
        self.dac_freq_hz = freq_hz;
        if self.dac_lease.mode == DacMode::WaveDma || self.dac_lease.mode == DacMode::TxDma {
            self.dac_rate_hz = freq_hz;
        }
        self.dac_amp = new_amp;
        self.dac_dc = new_dc;
        self.dac
            .retune_rate(self.sysclk_hz, freq_hz, new_amp, new_dc);
        Ok(())
    }

    /// Park `PA4` at quiet mid-rail DC (`2048`) while retaining the caller's lease.
    pub fn dac_park(&mut self, pid: u8) -> Result<(), DacClaimError> {
        if !self.dac_lease.is_idle() && self.dac_lease.owner_pid != pid && pid != 0 {
            return Err(DacClaimError {
                status: Status::Busy,
                conflict: self.conflict_with_dac(pid, DacMode::Bias),
            });
        }
        self.dac.park();
        self.dac_lease.mode = DacMode::Bias;
        self.dac_lease.owner_pid = pid;
        self.dac_shape = DacShape::Dc;
        self.dac_dc = 2048;
        Ok(())
    }

    /// Stop `DAC1` output completely (`PA4` -> high-Z) and release the DAC lease.
    pub fn dac_stop(&mut self, pid: u8, pa: &mut AudioPa) -> Result<(), DacClaimError> {
        if !self.dac_lease.is_idle() && self.dac_lease.owner_pid != pid && pid != 0 {
            return Err(DacClaimError {
                status: Status::Busy,
                conflict: self.conflict_with_dac(pid, DacMode::Idle),
            });
        }
        self.stop_dac_unconditional(pa);
        Ok(())
    }

    /// Stop `DAC1` unconditionally (used by legacy `TONE 0`, system teardown, or PID reap).
    pub fn stop_dac_unconditional(&mut self, pa: &mut AudioPa) {
        self.dac.stop();
        self.dac_lease = self.dac_lease.release(DacMode::Idle);
        self.dac_shape = DacShape::Dc;
        self.dac_freq_hz = 0;
        self.dac_f2_hz = 0;
        self.dac_duration_ms = 0;
        self.dac_deadline_ms = 0;
        self.dac_use_pa = false;
        pa.release(pa_owner::DAC);
    }

    /// Populate a 32-byte [`DacStatus`] snapshot.
    pub fn dac_status(&self) -> DacStatus {
        let mut sflags = 0u8;
        let mut abi_mode = AbiDacMode::Idle;
        match self.dac_lease.mode {
            DacMode::Idle => {}
            DacMode::Tone => {
                abi_mode = AbiDacMode::Tone;
                sflags |= dac_status_flag::HW_NATIVE;
            }
            DacMode::Bias => {
                abi_mode = AbiDacMode::Bias;
                sflags |= dac_status_flag::HW_NATIVE;
            }
            DacMode::WaveDma => {
                abi_mode = AbiDacMode::WaveDma;
                sflags |= dac_status_flag::DMA_ACTIVE;
            }
            DacMode::TxDma => {
                abi_mode = AbiDacMode::TxDma;
                sflags |= dac_status_flag::DMA_ACTIVE;
            }
            DacMode::Synth => {
                abi_mode = AbiDacMode::Synth;
                sflags |= dac_status_flag::DMA_ACTIVE;
            }
        }
        if self.dac_buffered && !self.dac_lease.is_idle() {
            sflags |= dac_status_flag::BUFFERED;
        }
        if self.dac_use_pa {
            sflags |= dac_status_flag::PA_CLAIMED;
        }
        if self.dac_duration_ms > 0 {
            sflags |= dac_status_flag::TIMED;
        }
        let wave = if self.dac_lease.is_idle() {
            0
        } else {
            self.dac_shape as u8
        };
        DacStatus {
            size: DacStatus::SIZE,
            mode: abi_mode as u8,
            wave,
            freq_hz: self.dac_freq_hz,
            rate_hz: self.dac_rate_hz,
            owner_pid: self.dac_lease.owner_pid,
            duty_pct: self.dac_duty,
            flags: sflags,
            pending_conflict: 0,
            dc_offset: self.dac_dc,
            amplitude: self.dac_amp,
            hw_caps: self.dac.hw_caps(),
            underruns: 0,
            last_dor: self.dac.read_code(),
            reserved: 0,
        }
    }

    // ── ADC1 Dynamic Capture, Watchdog, Comparator & Single-Shot ─────────────

    /// Resolve logical [`AdcChannel`] to physical hardware channel, enforcing PCB pin safety
    /// and capability checks (`Cap::RawPeripheral` required for `AdcChannel::Ext`).
    pub fn resolve_adc_channel(
        &self,
        ch: AdcChannel,
        ext_raw_channel: u8,
        caller_caps: u32,
    ) -> Result<u8, Status> {
        match ch {
            AdcChannel::Voice => Ok(self.adc.voice_channel()),
            AdcChannel::Vbat => Ok(8),
            AdcChannel::Temp => Ok(16),
            AdcChannel::VrefInt => Ok(17),
            AdcChannel::Ext => {
                if (caller_caps & (Cap::RawPeripheral as u32)) == 0 {
                    return Err(Status::PermissionDenied);
                }
                if !self.adc.is_ext_channel_allowed(ext_raw_channel) {
                    return Err(Status::PermissionDenied);
                }
                Ok(ext_raw_channel)
            }
        }
    }

    /// Start an `ADC1` session from a 32-byte [`AdcConfig`] (`DMA`, `Polled`, or `Watchdog`).
    pub fn adc_start(
        &mut self,
        pid: u8,
        caller_caps: u32,
        cfg: &AdcConfig,
        pa: &mut AudioPa,
    ) -> Result<u8, AdcStartError> {
        let invalid = self.conflict_with_dac(pid, DacMode::Bias);
        if cfg.size != 0 && cfg.size != AdcConfig::SIZE {
            return Err(AdcStartError {
                status: Status::InvalidArg,
                conflict: invalid,
            });
        }
        let Some(ch) = AdcChannel::from_u8(cfg.channel) else {
            return Err(AdcStartError {
                status: Status::InvalidArg,
                conflict: invalid,
            });
        };
        let Some(st) = AdcSampleTime::from_u8(cfg.sample_time) else {
            return Err(AdcStartError {
                status: Status::InvalidArg,
                conflict: invalid,
            });
        };
        if AdcEncoding::from_u8(cfg.encoding).is_none() {
            return Err(AdcStartError {
                status: Status::InvalidArg,
                conflict: invalid,
            });
        }
        let Ok(hw_ch) = self.resolve_adc_channel(ch, cfg.raw_channel, caller_caps) else {
            let denied = ch == AdcChannel::Ext;
            return Err(AdcStartError {
                status: if denied { Status::PermissionDenied } else { Status::InvalidArg },
                conflict: invalid,
            });
        };

        if self.adc_is_active() && self.adc_owner_pid != pid && pid != 0 {
            return Err(AdcStartError {
                status: Status::Busy,
                conflict: DacConflict {
                    active: self.dac_lease.mode,
                    requested: DacMode::Bias,
                    owner_pid: self.adc_owner_pid,
                    requester_pid: pid,
                },
            });
        }

        let flags = cfg.flags;
        let use_dma = (flags & adc_flag::DMA) != 0;
        let wants_bias = (flags & adc_flag::BIAS_INJECT) != 0 && ch == AdcChannel::Voice;
        let wants_hpf = (flags & adc_flag::HPF) != 0;
        let wants_wd = (flags & adc_flag::WATCHDOG) != 0;
        let allow_preempt_dac = (flags & adc_flag::DMA) != 0 && ch == AdcChannel::Voice;

        // If Voice + BIAS_INJECT requested, arbitrate PA4 DAC lease cleanly.
        if wants_bias {
            match self.dac_lease.try_claim(DacMode::Bias, pid, false) {
                Ok((next_lease, claim)) => {
                    if let DacClaim::Preempted(prev) = claim {
                        if prev == DacMode::Tone {
                            self.stop_dac_unconditional(pa);
                        }
                    }
                    self.dac_lease = next_lease;
                }
                Err(conflict) => {
                    // Legacy DMA voice capture yields an active short tone automatically.
                    if allow_preempt_dac && conflict.active == DacMode::Tone {
                        self.stop_dac_unconditional(pa);
                        if let Ok((next_lease, _)) = DacLease::new().try_claim(DacMode::Bias, pid, false) {
                            self.dac_lease = next_lease;
                        }
                    } else {
                        return Err(AdcStartError {
                            status: Status::Busy,
                            conflict,
                        });
                    }
                }
            }
            self.dac.set_dc(2048, false);
        }

        if self.adc_is_active() {
            self.stop_adc_hw_only(pa);
        }

        let rate = cfg.rate_hz.clamp(100, 96_000);
        let _ = cfg.oversample;
        let _ = cfg.target_blocks;
        let actual_st = if st == AdcSampleTime::Auto {
            if use_dma {
                HalSampleTime::Balanced13_5
            } else if wants_wd {
                HalSampleTime::Fast1_5
            } else {
                match ch {
                    AdcChannel::Voice => HalSampleTime::Balanced13_5,
                    AdcChannel::Vbat | AdcChannel::Ext => HalSampleTime::Slow239_5,
                    AdcChannel::Temp | AdcChannel::VrefInt => HalSampleTime::Medium55_5,
                }
            }
        } else {
            map_sample_time(st)
        };

        let mode = if wants_wd && !use_dma {
            AdcMode::Watchdog
        } else if use_dma {
            AdcMode::DmaStream
        } else {
            AdcMode::Polled
        };

        self.adc_owner_pid = pid;
        self.adc_mode = mode as u8;
        self.adc_channel = ch as u8;
        self.adc_hw_channel = hw_ch;
        self.adc_sample_time = actual_st;
        self.adc_rate_hz = rate;
        self.adc_flags = flags;
        self.adc_enc = cfg.encoding;
        self.adc_hpf_shift = if wants_hpf {
            if cfg.hpf_shift == 0 { 6 } else { cfg.hpf_shift.min(10) }
        } else {
            0
        };
        self.adc_wd_low = cfg.thr_low.min(4095);
        self.adc_wd_high = cfg.thr_high.min(4095);
        self.adc_wd_triggered = false;
        self.adc_dc_est = 2048;
        self.adc_last_raw = 2048;
        self.adc_peak = 0;
        self.adc_blocks_done = 0;
        self.adc_overruns = 0;

        match mode {
            AdcMode::DmaStream => {
                self.adc.start_dma_capture(self.sysclk_hz, hw_ch, rate, actual_st);
            }
            AdcMode::Polled | AdcMode::Watchdog => {
                self.adc_last_raw = self.adc.read_channel_raw(hw_ch, actual_st);
                if wants_wd {
                    self.adc
                        .arm_watchdog(hw_ch, self.adc_wd_low, self.adc_wd_high, true);
                }
            }
            AdcMode::Idle | AdcMode::SingleShot => {}
        }
        Ok(hw_ch)
    }

    /// Start a single-shot conversion (`ADC_READ` when ADC is idle), averaging `oversample`
    /// (`1, 2, 4, 8, 16`) samples when requested and updating `last_raw`, `vdda_mv`, `temp_deci_c`.
    pub fn adc_single_shot(
        &mut self,
        pid: u8,
        caller_caps: u32,
        ch: AdcChannel,
        raw_ch: u8,
        sample_time: AdcSampleTime,
        oversample: u8,
    ) -> Result<u16, Status> {
        let hw_ch = self.resolve_adc_channel(ch, raw_ch, caller_caps)?;
        let st = if sample_time == AdcSampleTime::Auto {
            match ch {
                AdcChannel::Voice => HalSampleTime::Balanced13_5,
                AdcChannel::Vbat | AdcChannel::Ext => HalSampleTime::Slow239_5,
                AdcChannel::Temp | AdcChannel::VrefInt => HalSampleTime::Medium55_5,
            }
        } else {
            map_sample_time(sample_time)
        };
        let n = match oversample {
            2 => 2u32,
            4 => 4u32,
            8 => 8u32,
            16 => 16u32,
            _ => 1u32,
        };
        let mut sum = 0u32;
        for _ in 0..n {
            sum += (self.adc.read_channel_raw(hw_ch, st) & 0x0FFF) as u32;
        }
        let raw = (sum / n) as u16;
        self.adc_last_raw = raw;
        self.adc_channel = ch as u8;
        self.adc_hw_channel = hw_ch;
        self.adc_sample_time = st;
        if pid != 0 {
            self.adc_owner_pid = pid;
        }
        if matches!(ch, AdcChannel::VrefInt | AdcChannel::Temp | AdcChannel::Vbat) {
            let (vdda, temp) = self.adc.read_rail_and_temp();
            self.adc_vdda_mv = vdda;
            self.adc_temp_deci_c = temp;
        }
        Ok(raw)
    }

    /// Stop an active `ADC1` session owned by `pid` (or force-stop when `force == true`).
    pub fn adc_stop(&mut self, pid: u8, force: bool, pa: &mut AudioPa) -> Result<(), DacConflict> {
        if self.adc_is_active() && !force && self.adc_owner_pid != pid && pid != 0 {
            return Err(DacConflict {
                active: self.dac_lease.mode,
                requested: DacMode::Idle,
                owner_pid: self.adc_owner_pid,
                requester_pid: pid,
            });
        }
        self.stop_adc_capture(pa);
        Ok(())
    }

    /// Stop `ADC1` cleanly and release its `Bias` lease if held.
    pub fn stop_adc_capture(&mut self, pa: &mut AudioPa) {
        if !self.adc_is_active() {
            return;
        }
        self.stop_adc_hw_only(pa);
    }

    #[inline(never)]
    fn stop_adc_hw_only(&mut self, _pa: &mut AudioPa) {
        let mode = self.adc_mode;
        if mode == AdcMode::DmaStream as u8 {
            self.adc.stop_dma_capture();
        }
        if (self.adc_flags & adc_flag::WATCHDOG) != 0 || mode == AdcMode::Watchdog as u8 {
            self.adc.arm_watchdog(self.adc_hw_channel, 0, 4095, false);
        }
        if self.dac_lease.mode == DacMode::Bias
            && self.dac_lease.owner_pid == self.adc_owner_pid
            && self.adc_channel == AdcChannel::Voice as u8
        {
            self.dac.stop();
            self.dac_lease = self.dac_lease.release(DacMode::Idle);
            self.dac_shape = DacShape::Dc;
        }
        self.adc_mode = AdcMode::Idle as u8;
        self.adc_owner_pid = 0;
    }

    /// Periodic tick for timed DAC expiry, DualTone refill, polled ADC sampling, and analog watchdog.
    pub fn tick_at(&mut self, now_ms: u32, pa: &mut AudioPa) {
        if self.dac_deadline_ms != 0 && now_ms.wrapping_sub(self.dac_deadline_ms) < 0x8000_0000 {
            self.dac_deadline_ms = 0;
            self.dac_duration_ms = 0;
            self.dac.park();
            pa.release(pa_owner::DAC);
            self.dac_use_pa = false;
            self.dac_lease.mode = DacMode::Bias;
            self.dac_shape = DacShape::Dc;
        }
        self.tick();
    }

    /// Periodic tick for polled ADC sampling, analog watchdog latching, and DualTone refill.
    pub fn tick(&mut self) {
        if self.dac_lease.mode == DacMode::WaveDma && self.dac_shape == DacShape::DualTone {
            let mut block = [0u16; DAC_WAVE_LEN];
            fill_dual_tone_block_u12(
                &mut block,
                self.dac_freq_hz,
                self.dac_f2_hz,
                self.dac_rate_hz,
                &mut self.dual_phase1,
                &mut self.dual_phase2,
                self.dac_amp,
                self.dac_dc,
            );
            self.dac.write_tx_dma_samples(0, &block);
        }
        if !self.adc_is_active() {
            return;
        }
        let mode = self.adc_mode;
        if mode == AdcMode::Polled as u8 || mode == AdcMode::Watchdog as u8 {
            let raw = self.adc.read_channel_raw(self.adc_hw_channel, self.adc_sample_time);
            self.adc_last_raw = raw;
            if raw > self.adc_peak {
                self.adc_peak = raw;
            }
            if mode == AdcMode::Watchdog as u8 {
                if self.adc.poll_watchdog(true) || raw < self.adc_wd_low || raw > self.adc_wd_high {
                    self.adc_wd_triggered = true;
                }
            } else if (self.adc_flags & adc_flag::WATCHDOG) != 0 && self.adc.poll_watchdog(true) {
                self.adc_wd_triggered = true;
            }
        }
    }

    /// Update live ADC metering statistics when a DMA half-buffer completes.
    #[inline]
    pub fn note_rx_block(&mut self, raw_half: &[u16]) {
        self.adc_blocks_done = self.adc_blocks_done.saturating_add(1);
        if let Some(&last) = raw_half.last() {
            self.adc_last_raw = last & 0x0FFF;
        }
        let (p2p, _mean) = adc_block_metrics_u12(raw_half);
        if p2p > self.adc_peak {
            self.adc_peak = p2p;
        }
    }

    /// Record an RX DMA ring overrun.
    #[inline]
    pub fn note_rx_overrun(&mut self) {
        self.adc_overruns = self.adc_overruns.saturating_add(1);
    }

    /// Live hardware comparator control (`SUB_ADC_COMP`, requires `Cap::RawPeripheral`).
    pub fn comparator_ctl(&mut self, comp_id: u8, enable: bool, hyst: u8, vref: u8) -> Option<bool> {
        let out = self.adc.comparator_ctl(comp_id, enable, hyst, vref)?;
        self.adc_comp_out = out;
        Some(out)
    }

    /// Populate a 32-byte [`AdcStatus`] snapshot.
    pub fn adc_status(&mut self) -> AdcStatus {
        let mut sflags = 0u8;
        if self.adc_mode == AdcMode::DmaStream as u8 {
            sflags |= adc_status_flag::DMA_ACTIVE;
        }
        if self.dac_lease.mode == DacMode::Bias && self.adc_channel == AdcChannel::Voice as u8 {
            sflags |= adc_status_flag::BIAS_ACTIVE;
        }
        if (self.adc_flags & adc_flag::WATCHDOG) != 0 || self.adc_mode == AdcMode::Watchdog as u8 {
            sflags |= adc_status_flag::WD_ARMED;
        }
        if self.adc_wd_triggered {
            sflags |= adc_status_flag::WD_TRIGGERED;
        }
        if self.adc_hpf_shift > 0 {
            sflags |= adc_status_flag::HPF_ACTIVE;
        }
        if matches!(
            self.adc_channel,
            c if c == AdcChannel::Vbat as u8 || c == AdcChannel::Temp as u8 || c == AdcChannel::VrefInt as u8
        ) {
            let (vdda, temp) = self.adc.read_rail_and_temp();
            self.adc_vdda_mv = vdda;
            self.adc_temp_deci_c = temp;
        }
        let mean_mv = match AdcChannel::from_u8(self.adc_channel) {
            Some(AdcChannel::Vbat) => ((self.adc_last_raw as u32 * self.adc_vdda_mv as u32 * 2) / 4095) as u16,
            Some(AdcChannel::VrefInt) => self.adc_vdda_mv,
            _ => 0,
        };
        let last_raw = self.adc_last_raw;
        let peak = self.adc_peak;
        let blocks_done = self.adc_blocks_done;
        let overruns = self.adc_overruns;
        // Peak resets after status read; clear peak smoothly.
        self.adc_peak = 0;
        AdcStatus {
            size: AdcStatus::SIZE,
            active: self.adc_mode,
            channel: self.adc_channel,
            rate_hz: self.adc_rate_hz,
            blocks_done,
            overruns,
            last_raw,
            peak,
            mean_mv,
            owner_pid: self.adc_owner_pid,
            owner_mode: self.dac_lease.mode as u8,
            flags: sflags,
            last_err: 0,
            vdda_mv: self.adc_vdda_mv,
            temp_deci_c: self.adc_temp_deci_c,
            reserved: 0,
        }
    }

    /// Clear latched hardware analog watchdog status (`adc_flag::CLEAR_WD`).
    #[inline]
    pub fn clear_watchdog_flag(&mut self) {
        self.adc_wd_triggered = false;
    }

    /// Release ALL DAC and ADC resources owned by `pid` when the process exits or faults.
    pub fn release_pid(&mut self, pid: u8, pa: &mut AudioPa) {
        if pid == 0 {
            return;
        }
        if self.adc_is_active() && self.adc_owner_pid == pid {
            self.stop_adc_capture(pa);
        }
        let (next, released) = self.dac_lease.release_pid(pid);
        if released {
            self.dac_lease = next;
            self.dac.stop();
            self.dac_shape = DacShape::Dc;
            self.dac_freq_hz = 0;
            self.dac_f2_hz = 0;
            self.dac_duration_ms = 0;
            self.dac_deadline_ms = 0;
            self.dac_use_pa = false;
            pa.release(pa_owner::DAC);
        }
    }
}

#[inline(always)]
const fn shape_from_wave(w: DacWave) -> DacShape {
    match w {
        DacWave::Dc => DacShape::Dc,
        DacWave::Triangle => DacShape::Triangle,
        DacWave::Noise => DacShape::Noise,
        DacWave::Sine => DacShape::Sine,
        DacWave::Square => DacShape::Square,
        DacWave::Sawtooth => DacShape::Sawtooth,
        DacWave::DualTone => DacShape::DualTone,
        DacWave::Wavetable => DacShape::Wavetable,
        DacWave::PcmStream => DacShape::PcmStream,
    }
}

#[inline(always)]
const fn map_sample_time(st: AdcSampleTime) -> HalSampleTime {
    match st {
        AdcSampleTime::Auto => HalSampleTime::Auto,
        AdcSampleTime::Fast1_5 => HalSampleTime::Fast1_5,
        AdcSampleTime::Fast7_5 => HalSampleTime::Fast7_5,
        AdcSampleTime::Balanced13_5 => HalSampleTime::Balanced13_5,
        AdcSampleTime::Medium28_5 => HalSampleTime::Medium28_5,
        AdcSampleTime::Medium55_5 => HalSampleTime::Medium55_5,
        AdcSampleTime::Slow239_5 => HalSampleTime::Slow239_5,
    }
}

/// Encode a raw 12-bit ADC sample according to `AdcEncoding` into `dst` (`1..=2` bytes).
#[inline(always)]
pub fn encode_adc_sample(
    raw: u16,
    encoding: u8,
    dc_est: &mut i32,
    hpf_shift: u8,
    dst: &mut [u8],
) -> usize {
    match encoding {
        x if x == AdcEncoding::Pcm8 as u8 => {
            if !dst.is_empty() {
                dst[0] = adc_raw12_to_u8(raw);
                1
            } else {
                0
            }
        }
        x if x == AdcEncoding::Raw12 as u8 => {
            if dst.len() >= 2 {
                let v = raw & 0x0FFF;
                dst[0] = (v & 0xFF) as u8;
                dst[1] = ((v >> 8) & 0x0F) as u8;
                2
            } else {
                0
            }
        }
        _ => {
            if dst.len() >= 2 {
                let s = adc_raw12_to_pcm16(raw, dc_est, hpf_shift).to_le_bytes();
                dst[0] = s[0];
                dst[1] = s[1];
                2
            } else {
                0
            }
        }
    }
}

/// Encode a raw 12-bit ADC sample as `i16` (used for legacy `CAP_READ` PCM16 streaming).
#[inline(always)]
pub fn adc_sample_to_i16(raw: u16, dc_est: &mut i32, hpf_shift: u8) -> i16 {
    adc_raw12_to_pcm16(raw, dc_est, hpf_shift)
}

/// Exact PCM16 block length (in samples) for a given duration in ms at `rate_hz`.
#[inline(always)]
pub fn samples_for_duration_ms(rate_hz: u32, duration_ms: u32) -> usize {
    if duration_ms == 0 || rate_hz == 0 {
        return 0;
    }
    ((rate_hz as u64 * duration_ms as u64) / 1000).min(ADC_RING_LEN as u64) as usize
}

/// Safe integer average helper using hardware divider.
#[inline(always)]
pub fn udiv_u32(num: u32, den: u32) -> u32 {
    udiv(num, den)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kern_platform_traits::audio::DacToneOut;
    use kern_platform_traits::time::Delay;

    #[derive(Default)]
    struct MockDac {
        dc_calls: usize,
        tri_calls: usize,
        noise_calls: usize,
        slice_calls: usize,
        tx_writes: usize,
        stopped: usize,
        last_code: u16,
    }

    impl Delay for MockDac {
        fn delay_us(&mut self, _us: u32) {}
        fn delay_ms(&mut self, _ms: u32) {}
    }
    impl DacToneOut for MockDac {
        fn start_tone(&mut self, _freq_hz: u16) {
            self.tri_calls += 1;
        }
        fn park(&mut self) {}
        fn stop(&mut self) {
            self.stopped += 1;
        }
    }
    impl DacOutput for MockDac {
        fn set_dc(&mut self, code12: u16, _buffered: bool) {
            self.dc_calls += 1;
            self.last_code = code12;
        }
        fn write_code(&mut self, code12: u16) {
            self.last_code = code12;
        }
        fn start_triangle(&mut self, _freq_hz: u32, _amp: u16, _dc: u16, _buffered: bool) {
            self.tri_calls += 1;
        }
        fn start_noise(&mut self, _rate_hz: u32, _amp: u16, _dc: u16, _buffered: bool) {
            self.noise_calls += 1;
        }
        fn start_wave_dma_slice(&mut self, samples: &[u16], _sysclk_hz: u32, _rate_hz: u32, _buffered: bool) {
            self.slice_calls += 1;
            self.last_code = samples.first().copied().unwrap_or(2048);
        }
        fn write_tx_dma_samples(&mut self, offset: usize, src: &[u16]) -> usize {
            self.tx_writes += 1;
            if offset >= 64 {
                0
            } else {
                src.len().min(64 - offset)
            }
        }
        fn start_pcm_dma(&mut self, _sysclk_hz: u32, _rate_hz: u32, _buffered: bool) {}
        fn retune_rate(&mut self, _sysclk_hz: u32, _freq_hz: u32, _amp: u16, _dc: u16) {}
        fn read_code(&self) -> u16 {
            self.last_code
        }
        fn hw_caps(&self) -> u32 {
            abi::dac_hw_cap::PY32F071_DEFAULT
        }
    }

    #[derive(Default)]
    struct MockAdc {
        dma_started: usize,
        dma_stopped: usize,
        wd_armed: bool,
        wd_hit: bool,
        last_ch: u8,
        ext_allowed_ch: u8,
    }

    impl Delay for MockAdc {
        fn delay_us(&mut self, _us: u32) {}
        fn delay_ms(&mut self, _ms: u32) {}
    }
    impl kern_platform_traits::audio::VoiceAdcBackend for MockAdc {
        fn begin_voice_bias(&mut self) {}
        fn select_voice_channel(&mut self) {}
        fn read_voice_sample(&mut self) -> i32 {
            2100
        }
        fn end_voice_bias(&mut self) {}
        fn should_abort(&self) -> bool {
            false
        }
    }
    impl AdcControl for MockAdc {
        fn read_channel_raw(&mut self, ch: u8, _st: HalSampleTime) -> u16 {
            self.last_ch = ch;
            2048 + (ch as u16)
        }
        fn read_rail_and_temp(&mut self) -> (u16, i16) {
            (3290, 245)
        }
        fn start_dma_capture(&mut self, _sysclk_hz: u32, ch: u8, _rate_hz: u32, _st: HalSampleTime) {
            self.dma_started += 1;
            self.last_ch = ch;
        }
        fn stop_dma_capture(&mut self) {
            self.dma_stopped += 1;
        }
        fn arm_watchdog(&mut self, _ch: u8, _low: u16, _high: u16, enable: bool) {
            self.wd_armed = enable;
        }
        fn poll_watchdog(&mut self, _clear: bool) -> bool {
            self.wd_hit
        }
        fn is_ext_channel_allowed(&self, channel: u8) -> bool {
            channel == self.ext_allowed_ch
        }
        fn voice_channel(&self) -> u8 {
            4
        }
    }

    #[test]
    fn dac_waveforms_lease_arbitration_and_pid_reap() {
        let mut ctrl = AnalogController::new(
            MockDac::default(),
            MockAdc {
                ext_allowed_ch: 9,
                ..Default::default()
            },
            48_000_000,
        );
        let mut pa = AudioPa::new(false);

        // PID 2 starts Sine wave -> WaveDma mode, PA claimed
        let cfg = DacConfig::tone(DacWave::Sine, 1000, 1200, 0);
        ctrl.dac_play(2, &cfg, &[], &mut pa).expect("sine ok");
        assert_eq!(ctrl.dac_mode(), DacMode::WaveDma);
        assert_eq!(ctrl.dac_owner_pid(), 2);
        assert!(pa.is_held_by(pa_owner::DAC));
        assert_eq!(ctrl.dac.slice_calls, 1);

        // PID 3 without PREEMPT fails with exact conflict info
        let cfg_dc = DacConfig::dc(3000, true);
        let err = ctrl.dac_play(3, &cfg_dc, &[], &mut pa).unwrap_err();
        assert_eq!(err.status, Status::Busy);
        assert_eq!(err.conflict.active, DacMode::WaveDma);
        assert_eq!(err.conflict.owner_pid, 2);
        assert_eq!(err.conflict.requester_pid, 3);

        // PID 3 with explicit PREEMPT succeeds and switches to DC 3000
        let mut cfg_preempt = DacConfig::dc(3000, true);
        cfg_preempt.flags |= dac_flag::PREEMPT;
        ctrl.dac_play(3, &cfg_preempt, &[], &mut pa).expect("preempt to dc");
        assert_eq!(ctrl.dac_mode(), DacMode::Bias);
        assert_eq!(ctrl.dac_owner_pid(), 3);
        assert_eq!(ctrl.dac.last_code, 3000);
        assert!(!pa.is_held_by(pa_owner::DAC));

        // PID 3 exits -> lease released & DAC stopped
        ctrl.release_pid(3, &mut pa);
        assert!(ctrl.dac_mode().is_idle());
        assert_eq!(ctrl.dac_owner_pid(), 0);
    }

    #[test]
    fn adc_ext_pin_safety_capability_and_watchdog_reap() {
        let mut ctrl = AnalogController::new(
            MockDac::default(),
            MockAdc {
                ext_allowed_ch: 9,
                ..Default::default()
            },
            48_000_000,
        );
        let mut pa = AudioPa::new(false);

        // Voice DMA capture sets DAC bias and starts DMA
        let cfg = AdcConfig::dma_voice(12_000, AdcEncoding::Pcm16);
        let hw_ch = ctrl.adc_start(5, Cap::AudioCapture as u32, &cfg, &mut pa).unwrap();
        assert_eq!(hw_ch, 4);
        assert_eq!(ctrl.dac_mode(), DacMode::Bias);
        assert_eq!(ctrl.adc.dma_started, 1);

        // Exiting PID 5 cleans up BOTH ADC DMA and DAC bias
        ctrl.release_pid(5, &mut pa);
        assert!(!ctrl.adc_is_active());
        assert!(ctrl.dac_mode().is_idle());
        assert_eq!(ctrl.adc.dma_stopped, 1);

        // Ext channel without RawPeripheral -> PermissionDenied
        let mut ext_cfg = AdcConfig::new(AdcChannel::Ext);
        ext_cfg.raw_channel = 9;
        let err = ctrl
            .adc_start(5, Cap::AudioCapture as u32, &ext_cfg, &mut pa)
            .unwrap_err();
        assert_eq!(err.status, Status::PermissionDenied);

        // Ext channel on SPI flash CH2 even WITH RawPeripheral -> PermissionDenied by board pin safety!
        ext_cfg.raw_channel = 2;
        let err = ctrl
            .adc_start(5, (Cap::AudioCapture as u32) | (Cap::RawPeripheral as u32), &ext_cfg, &mut pa)
            .unwrap_err();
        assert_eq!(err.status, Status::PermissionDenied);

        // Ext channel on safe PB1 (CH9) with RawPeripheral -> Allowed!
        ext_cfg.raw_channel = 9;
        assert_eq!(
            ctrl.adc_start(5, (Cap::AudioCapture as u32) | (Cap::RawPeripheral as u32), &ext_cfg, &mut pa),
            Ok(9)
        );
    }
}
