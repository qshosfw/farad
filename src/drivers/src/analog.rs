//! Board-Agnostic Analog Audio Controller (`DAC1` Waveforms/PCM + `ADC1` Capture).
//!
//! Owns PID-scoped arbitration between `DAC1` (`PA4`) and `ADC1` (Voice / Ext / VrefInt /
//! Temp / Vbat / Raw) and coordinates cleanly with legacy `Op::Aud` voice capture without
//! importing any MCU PAC or board pin definitions into Layer 2 (`drivers`).

use ::abi::{
    AbiStructHdr, AdcChannel, AdcConfig, AdcFormat, AdcSampleTime, AdcStatus, DacConfig, DacStatus,
    DacWave, OWNER_KERNEL_TONE, OWNER_NONE, Status, adc_flag, adc_status_flag, dac_flag,
    dac_status_flag, is_proc_owner,
};
use kern_platform_traits::audio::{AdcControl, AudioPa, DacOutput, pa_owner};

pub const MAX_ADC_RATE_HZ: u32 = 96_000;
pub const MIN_ADC_RATE_HZ: u32 = 1_000;
pub const MAX_ADC_CHUNK_SAMPLES: usize = 128;
pub const MAX_DAC_SAMPLES: usize = 128;
pub const SYSCLK_DEFAULT_HZ: u32 = 48_000_000;
pub const DAC_MID_RAIL: u16 = 2048;

/// Quarter-wave 12-bit sine lookup table (`0..=π/2`, 65 entries = 130 B `.rodata`).
static SIN_Q12: [u16; 65] = [
    2048, 2098, 2148, 2199, 2249, 2299, 2348, 2398, 2447, 2497, 2545, 2594, 2642, 2690, 2738, 2785,
    2831, 2878, 2923, 2968, 3013, 3057, 3100, 3143, 3185, 3227, 3267, 3307, 3347, 3385, 3423, 3459,
    3495, 3531, 3565, 3598, 3630, 3662, 3692, 3722, 3750, 3777, 3804, 3829, 3853, 3876, 3898, 3919,
    3939, 3958, 3975, 3992, 4007, 4021, 4034, 4045, 4056, 4065, 4073, 4080, 4085, 4089, 4093, 4094,
    4095,
];

/// Shared `128 × u16` (`256 B` `.uninit`) DAC circular wavetable / PCM ping-pong staging buffer.
#[unsafe(link_section = ".uninit")]
static mut DAC_TX_BUF: [u16; MAX_DAC_SAMPLES] = [0; MAX_DAC_SAMPLES];

/// Generate one 12-bit sine sample (`≤ 2 LSB` error) for phase `0..=255` centered at `dc`.
#[inline(always)]
fn sine_sample(phase: u8, dc: u16, half_amp: u16) -> u16 {
    let q = (phase >> 6) & 0x03;
    let r = (phase & 0x3F) as usize;
    let lin = if (q & 1) == 0 {
        SIN_Q12[r] as i32
    } else if r == 0 {
        ((SIN_Q12[63] as i32) + (SIN_Q12[64] as i32)) >> 1
    } else {
        SIN_Q12[64 - r] as i32
    };
    let signed = if q < 2 { lin - 2048 } else { 2048 - lin };
    (((signed * (half_amp as i32)) >> 11) + (dc as i32)).clamp(0, 4095) as u16
}

/// Active DAC waveform state tracked for status readback and live retuning.
#[derive(Clone, Copy)]
struct DacState {
    owner_pid: u8,
    wave: DacWave,
    buffered: bool,
    pa_claimed: bool,
    freq_hz: u32,
    freq2_hz: u32,
    amplitude: u16,
    dc_offset: u16,
    rate_hz: u16,
    started_ms: u32,
    duration_ms: u16,
    has_deadline: bool,
    tx_pos: usize,
    tx_ring_len: usize,
}

impl DacState {
    const fn idle() -> Self {
        Self {
            owner_pid: OWNER_NONE,
            wave: DacWave::Silence,
            buffered: false,
            pa_claimed: false,
            freq_hz: 0,
            freq2_hz: 0,
            amplitude: 0,
            dc_offset: DAC_MID_RAIL,
            rate_hz: 0,
            started_ms: 0,
            duration_ms: 0,
            has_deadline: false,
            tx_pos: 0,
            tx_ring_len: 0,
        }
    }
}

/// Active ADC streaming capture state.
#[derive(Clone, Copy)]
struct AdcState {
    owner_pid: u8,
    active: bool,
    done: bool,
    channel: AdcChannel,
    raw_channel: u8,
    format: AdcFormat,
    sample_time: AdcSampleTime,
    flags: u16,
    actual_rate_hz: u16,
    max_samples: u32,
    total_samples: u32,
    oversample_log2: u8,
    hpf_shift: u8,
    wd_low: u16,
    wd_high: u16,
    wd_enabled: bool,
    wd_tripped: bool,
    dc_prev_x: i32,
    dc_prev_y: i32,
    legacy_voice: bool,
}

impl AdcState {
    const fn idle() -> Self {
        Self {
            owner_pid: OWNER_NONE,
            active: false,
            done: false,
            channel: AdcChannel::Voice,
            raw_channel: 4,
            format: AdcFormat::Pcm16,
            sample_time: AdcSampleTime::Cyc13_5,
            flags: 0,
            actual_rate_hz: 0,
            max_samples: 0,
            total_samples: 0,
            oversample_log2: 0,
            hpf_shift: 4,
            wd_low: 0,
            wd_high: 4095,
            wd_enabled: false,
            wd_tripped: false,
            dc_prev_x: 0,
            dc_prev_y: 0,
            legacy_voice: false,
        }
    }
}

/// Board-agnostic `DAC1` + `ADC1` controller with canonical PID ownership.
pub struct AnalogController<D, A> {
    dac: D,
    adc: A,
    sysclk_hz: u32,
    dac_state: DacState,
    adc_state: AdcState,
}

impl<D: DacOutput, A: AdcControl> AnalogController<D, A> {
    pub const fn new(dac: D, adc: A) -> Self {
        Self {
            dac,
            adc,
            sysclk_hz: SYSCLK_DEFAULT_HZ,
            dac_state: DacState::idle(),
            adc_state: AdcState::idle(),
        }
    }

    #[inline(always)]
    pub fn set_sysclk_hz(&mut self, hz: u32) {
        if hz > 0 {
            self.sysclk_hz = hz;
        }
    }

    #[inline(always)]
    pub fn dac_caps(&self) -> u32 {
        self.dac.hw_caps() as u32
    }

    #[inline(always)]
    pub fn adc_caps(&self) -> u32 {
        self.adc.hw_caps() as u32
    }

    #[inline(always)]
    pub fn dac_owner_pid(&self) -> u8 {
        self.dac_state.owner_pid
    }

    #[inline(always)]
    pub fn adc_owner_pid(&self) -> u8 {
        if self.adc_state.active {
            self.adc_state.owner_pid
        } else {
            OWNER_NONE
        }
    }

    #[inline(always)]
    pub fn adc_format(&self) -> u8 {
        self.adc_state.format as u8
    }

    /// Returns `true` if either `DAC1` or `ADC1` is currently owned by userland `pid`.
    #[inline(always)]
    pub fn owns_pid(&self, pid: u8) -> bool {
        is_proc_owner(pid)
            && (self.dac_state.owner_pid == pid
                || (self.adc_state.active && self.adc_state.owner_pid == pid))
    }

    // ── DAC1 (`Op::Dac`) ─────────────────────────────────────────────────────

    /// Configure and start `DAC1` output for `pid` (`Op::Dac::PLAY`).
    /// `custom_samples` holds optional validated 12-bit codes copied from guest memory for
    /// `DacWave::Custom` or `DacWave::Pcm`.
    pub fn dac_play(
        &mut self,
        cfg: &DacConfig,
        custom_samples: &[u16],
        pid: u8,
        now_ms: u32,
        pa: &mut impl AudioPa,
    ) -> Result<(), Status> {
        if cfg.hdr.size as usize != core::mem::size_of::<DacConfig>() {
            return Err(Status::InvalidArg);
        }
        let wave = DacWave::from_u8(cfg.wave).ok_or(Status::InvalidArg)?;

        let owner = if pid == OWNER_NONE {
            OWNER_KERNEL_TONE
        } else {
            pid
        };
        if self.dac_state.owner_pid != OWNER_NONE && self.dac_state.owner_pid != owner {
            return Err(Status::Busy);
        }

        let buffered = cfg.buffered != 0;
        let repeat = (cfg.hdr.flags & dac_flag::REPEAT) != 0;
        let dc_offset = (cfg.dc_offset.min(4095)) as u16;
        let amplitude = if cfg.amplitude == 0 {
            4095
        } else {
            cfg.amplitude.min(4095)
        };
        let timed = cfg.duration_ms > 0;
        let (has_deadline, started_ms, duration_ms) = if timed {
            (true, now_ms, cfg.duration_ms)
        } else {
            (false, 0, 0)
        };

        let (actual_freq, actual_rate, pa_claimed) = match wave {
            DacWave::Silence => {
                if buffered {
                    pa.claim(pa_owner::DAC);
                    self.dac.set_dc(dc_offset, true);
                    (0, 0, true)
                } else {
                    self.dac.set_dc(dc_offset, false);
                    (0, 0, false)
                }
            }
            DacWave::Triangle => {
                let hz = cfg.freq_hz.clamp(1, 8_000);
                if buffered {
                    pa.claim(pa_owner::DAC);
                }
                self.dac.start_triangle(hz, amplitude, dc_offset, buffered);
                (hz, 0, buffered)
            }
            DacWave::Noise => {
                let rate = cfg.freq_hz.clamp(1, 96_000);
                let noise_amp = if cfg.amplitude == 0 { 1023 } else { amplitude };
                if buffered {
                    pa.claim(pa_owner::DAC);
                }
                self.dac.start_noise(rate, noise_amp, dc_offset, buffered);
                (rate, 0, buffered)
            }
            DacWave::Sine | DacWave::Square | DacWave::Saw => {
                let hz = cfg.freq_hz.clamp(1, 4_000);
                let srate = (hz.saturating_mul(32)).clamp(4_000, 48_000) as u16;
                let n = 64usize;
                let half_amp = amplitude >> 1;
                unsafe {
                    let buf = &mut *core::ptr::addr_of_mut!(DAC_TX_BUF);
                    for i in 0..n {
                        let phase = ((i as u16 * 256) / (n as u16)) as u8;
                        buf[i] = match wave {
                            DacWave::Sine => sine_sample(phase, dc_offset, half_amp),
                            DacWave::Square => {
                                if phase < 128 {
                                    (dc_offset as i32 + half_amp as i32).clamp(0, 4095) as u16
                                } else {
                                    (dc_offset as i32 - half_amp as i32).clamp(0, 4095) as u16
                                }
                            }
                            _ => {
                                let v = ((phase as i32 * amplitude as i32) >> 8)
                                    - (half_amp as i32)
                                    + (dc_offset as i32);
                                v.clamp(0, 4095) as u16
                            }
                        };
                    }
                    if buffered {
                        pa.claim(pa_owner::DAC);
                    }
                    self.dac
                        .start_wave_dma(&buf[..n], self.sysclk_hz, srate as u32, buffered);
                }
                (hz, srate, buffered)
            }
            DacWave::DualTone => {
                let f1 = cfg.freq_hz.clamp(1, 4_000);
                let f2 = cfg.freq2_hz.clamp(1, 4_000);
                let srate = (f1.max(f2).saturating_mul(16)).clamp(8_000, 48_000) as u16;
                let n = 64usize;
                let half_amp = amplitude >> 2;
                unsafe {
                    let buf = &mut *core::ptr::addr_of_mut!(DAC_TX_BUF);
                    for i in 0..n {
                        let t_num = i as u32;
                        let p1 = (((t_num * f1) / n as u32) & 0xFF) as u8;
                        let p2 = (((t_num * f2) / n as u32) & 0xFF) as u8;
                        let s1 = sine_sample(p1, 2048, half_amp) as i32 - 2048;
                        let s2 = sine_sample(p2, 2048, half_amp) as i32 - 2048;
                        buf[i] = (2048 + s1 + s2).clamp(0, 4095) as u16;
                    }
                    if buffered {
                        pa.claim(pa_owner::DAC);
                    }
                    self.dac
                        .start_wave_dma(&buf[..n], self.sysclk_hz, srate as u32, buffered);
                }
                (f1, srate, buffered)
            }
            DacWave::Custom => {
                let n = custom_samples.len();
                if !(2..=MAX_DAC_SAMPLES).contains(&n) {
                    return Err(Status::InvalidArg);
                }
                let srate = (if cfg.freq_hz == 0 {
                    8_000
                } else {
                    cfg.freq_hz
                })
                .clamp(1_000, 96_000) as u16;
                unsafe {
                    let buf = &mut *core::ptr::addr_of_mut!(DAC_TX_BUF);
                    for i in 0..n {
                        buf[i] = custom_samples[i] & 0x0FFF;
                    }
                    if buffered {
                        pa.claim(pa_owner::DAC);
                    }
                    self.dac
                        .start_wave_dma(&buf[..n], self.sysclk_hz, srate as u32, buffered);
                }
                (srate as u32, srate, buffered)
            }
            DacWave::Pcm => {
                let srate = (if cfg.freq_hz == 0 {
                    8_000
                } else {
                    cfg.freq_hz
                })
                .clamp(1_000, 96_000) as u16;
                if !custom_samples.is_empty() {
                    let n = custom_samples.len().min(MAX_DAC_SAMPLES);
                    unsafe {
                        let buf = &mut *core::ptr::addr_of_mut!(DAC_TX_BUF);
                        for i in 0..n {
                            buf[i] = custom_samples[i] & 0x0FFF;
                        }
                        if buffered {
                            pa.claim(pa_owner::DAC);
                        }
                        self.dac
                            .start_wave_dma(&buf[..n], self.sysclk_hz, srate as u32, buffered);
                    }
                    (srate as u32, srate, buffered)
                } else {
                    if buffered {
                        pa.claim(pa_owner::DAC);
                    }
                    unsafe {
                        let buf = &mut *core::ptr::addr_of_mut!(DAC_TX_BUF);
                        for slot in buf.iter_mut() {
                            *slot = dc_offset;
                        }
                    }
                    self.dac
                        .start_pcm_dma(self.sysclk_hz, srate as u32, buffered);
                    (srate as u32, srate, buffered)
                }
            }
        };

        let (started_ms, duration_ms, has_deadline) = if !has_deadline
            && !repeat
            && matches!(wave, DacWave::Pcm)
            && !custom_samples.is_empty()
            && actual_rate > 0
        {
            let dur = ((custom_samples.len() as u32 * 1000) / actual_rate as u32)
                .clamp(1, u16::MAX as u32) as u16;
            (now_ms, dur, true)
        } else {
            (started_ms, duration_ms, has_deadline)
        };

        let ring_len = if !custom_samples.is_empty()
            && matches!(wave, DacWave::Custom | DacWave::Pcm)
        {
            custom_samples.len().clamp(2, MAX_DAC_SAMPLES)
        } else {
            MAX_DAC_SAMPLES
        };

        self.dac_state = DacState {
            owner_pid: owner,
            wave,
            buffered,
            pa_claimed,
            freq_hz: actual_freq,
            freq2_hz: if matches!(wave, DacWave::DualTone) {
                cfg.freq2_hz.clamp(1, 4_000)
            } else {
                0
            },
            amplitude,
            dc_offset,
            rate_hz: actual_rate,
            started_ms,
            duration_ms,
            has_deadline,
            tx_pos: 0,
            tx_ring_len: ring_len,
        };
        Ok(())
    }

    /// Stream 12-bit PCM codes (`1..=128` samples) into active owned DAC (`Op::Dac::WRITE`).
    pub fn dac_write(
        &mut self,
        src: &[u16],
        rate_hz: u32,
        pid: u8,
        pa: &mut impl AudioPa,
    ) -> Result<usize, Status> {
        if src.is_empty() || src.len() > MAX_DAC_SAMPLES {
            return Err(Status::InvalidArg);
        }
        let owner = if pid == OWNER_NONE {
            OWNER_KERNEL_TONE
        } else {
            pid
        };
        if self.dac_state.owner_pid != OWNER_NONE && self.dac_state.owner_pid != owner {
            return Err(Status::Busy);
        }
        let srate = if rate_hz == 0 {
            if self.dac_state.rate_hz > 0 {
                self.dac_state.rate_hz
            } else {
                24_000
            }
        } else {
            rate_hz.clamp(1_000, 96_000)
        } as u16;

        if !matches!(self.dac_state.wave, DacWave::Pcm) || self.dac_state.owner_pid != owner {
            unsafe {
                let buf = &mut *core::ptr::addr_of_mut!(DAC_TX_BUF);
                for (i, slot) in buf.iter_mut().enumerate() {
                    *slot = src[i % src.len()] & 0x0FFF;
                }
            }
            pa.claim(pa_owner::DAC);
            self.dac.start_pcm_dma(self.sysclk_hz, srate as u32, true);
            self.dac_state = DacState {
                owner_pid: owner,
                wave: DacWave::Pcm,
                buffered: true,
                pa_claimed: true,
                freq_hz: srate as u32,
                freq2_hz: 0,
                amplitude: 4095,
                dc_offset: DAC_MID_RAIL,
                rate_hz: srate,
                started_ms: 0,
                duration_ms: 0,
                has_deadline: false,
                tx_pos: 0,
                tx_ring_len: MAX_DAC_SAMPLES,
            };
            return Ok(src.len());
        }

        let n = self.dac.write_tx_dma(self.dac_state.tx_pos, src);
        let ring = self.dac_state.tx_ring_len.max(2);
        self.dac_state.tx_pos = (self.dac_state.tx_pos + n) % ring;
        if rate_hz > 0 && srate != self.dac_state.rate_hz {
            self.dac.tune_live(self.sysclk_hz, srate as u32, 0);
            self.dac_state.rate_hz = srate;
        }
        Ok(n)
    }

    /// Live-retune active owned DAC frequency, DC offset, and amplitude (`Op::Dac::TUNE`).
    pub fn dac_tune(
        &mut self,
        freq_hz: u32,
        dc_offset: u16,
        amplitude: u16,
        pid: u8,
        now_ms: u32,
        pa: &mut impl AudioPa,
    ) -> Result<(), Status> {
        if self.dac_state.owner_pid == OWNER_NONE {
            return Err(Status::InvalidState);
        }
        if pid != OWNER_NONE && self.dac_state.owner_pid != pid {
            return Err(Status::Busy);
        }
        let new_dc = if dc_offset == 0 && amplitude > 0 {
            self.dac_state.dc_offset
        } else {
            dc_offset.min(4095)
        };
        let new_amp = if amplitude == 0 {
            self.dac_state.amplitude
        } else {
            amplitude.min(4095)
        };

        match self.dac_state.wave {
            DacWave::Silence => {
                self.dac.write_code(new_dc);
                self.dac_state.dc_offset = new_dc;
            }
            DacWave::Triangle | DacWave::Noise => {
                let rate = if freq_hz > 0 {
                    freq_hz.clamp(1, 96_000)
                } else {
                    self.dac_state.freq_hz
                };
                let mut cfg = DacConfig::tone(self.dac_state.wave, rate, new_amp, 0);
                cfg.dc_offset = new_dc;
                cfg.buffered = u8::from(self.dac_state.buffered);
                let owner = self.dac_state.owner_pid;
                let (has_dl, st_ms, dur_ms) = (
                    self.dac_state.has_deadline,
                    self.dac_state.started_ms,
                    self.dac_state.duration_ms,
                );
                self.dac_play(&cfg, &[], owner, now_ms, pa)?;
                self.dac_state.has_deadline = has_dl;
                self.dac_state.started_ms = st_ms;
                self.dac_state.duration_ms = dur_ms;
            }
            DacWave::Sine | DacWave::Square | DacWave::Saw | DacWave::DualTone => {
                let mut cfg = DacConfig::tone(
                    self.dac_state.wave,
                    if freq_hz > 0 {
                        freq_hz.clamp(1, 4_000)
                    } else {
                        self.dac_state.freq_hz
                    },
                    new_amp,
                    0,
                );
                cfg.freq2_hz = self.dac_state.freq2_hz;
                cfg.dc_offset = new_dc;
                cfg.buffered = u8::from(self.dac_state.buffered);
                let owner = self.dac_state.owner_pid;
                let (has_dl, st_ms, dur_ms) = (
                    self.dac_state.has_deadline,
                    self.dac_state.started_ms,
                    self.dac_state.duration_ms,
                );
                self.dac_play(&cfg, &[], owner, now_ms, pa)?;
                self.dac_state.has_deadline = has_dl;
                self.dac_state.started_ms = st_ms;
                self.dac_state.duration_ms = dur_ms;
            }
            DacWave::Pcm => {
                let rate = if freq_hz >= 1_000 {
                    freq_hz.min(96_000) as u16
                } else {
                    self.dac_state.rate_hz
                };
                self.dac.tune_live(self.sysclk_hz, rate as u32, new_dc);
                self.dac_state.rate_hz = rate;
                self.dac_state.dc_offset = new_dc;
            }
            DacWave::Custom => {
                let rate = if freq_hz >= 1_000 {
                    freq_hz.min(96_000) as u16
                } else {
                    self.dac_state.rate_hz
                };
                self.dac.tune_live(self.sysclk_hz, rate as u32, new_dc);
                self.dac_state.rate_hz = rate;
                self.dac_state.dc_offset = new_dc;
            }
        }
        Ok(())
    }

    /// Park active owned DAC at mid-rail DC (`2048`) keeping PA warm (`Op::Dac::PARK`).
    pub fn dac_park(&mut self, pid: u8, pa: &mut impl AudioPa) -> Result<(), Status> {
        if self.dac_state.owner_pid == OWNER_NONE {
            return Err(Status::InvalidState);
        }
        if pid != OWNER_NONE && self.dac_state.owner_pid != pid {
            return Err(Status::Busy);
        }
        let keep_pa = self.dac_state.pa_claimed && pa.is_held_by(pa_owner::DAC);
        pa.claim(pa_owner::DAC);
        self.dac.set_dc(DAC_MID_RAIL, true);
        if !keep_pa {
            pa.release(pa_owner::DAC);
        }
        let owner = self.dac_state.owner_pid;
        let pa_claimed = keep_pa;
        self.dac_state = DacState {
            owner_pid: owner,
            wave: DacWave::Silence,
            buffered: true,
            pa_claimed,
            freq_hz: 0,
            freq2_hz: 0,
            amplitude: 0,
            dc_offset: DAC_MID_RAIL,
            rate_hz: 0,
            started_ms: 0,
            duration_ms: 0,
            has_deadline: false,
            tx_pos: 0,
            tx_ring_len: 0,
        };
        Ok(())
    }

    /// Stop active owned DAC and release speaker PA (`Op::Dac::STOP`).
    pub fn dac_stop(&mut self, pid: u8, pa: &mut impl AudioPa) -> Result<(), Status> {
        if self.dac_state.owner_pid == OWNER_NONE {
            return Ok(());
        }
        if pid != OWNER_NONE && self.dac_state.owner_pid != pid {
            return Err(Status::Busy);
        }
        self.dac.park();
        pa.release(pa_owner::DAC);
        self.dac.stop();
        self.dac_state = DacState::idle();
        Ok(())
    }

    /// Populate 16-byte [`DacStatus`] snapshot (`Op::Dac::STATUS`).
    pub fn dac_status(&self, now_ms: u32) -> DacStatus {
        let s = &self.dac_state;
        let active = s.owner_pid != OWNER_NONE;
        let mut flags = 0u16;
        let remaining_ms = if active && s.has_deadline {
            let elapsed = now_ms.wrapping_sub(s.started_ms);
            if elapsed >= s.duration_ms as u32 {
                0
            } else {
                (s.duration_ms as u32 - elapsed) as u16
            }
        } else {
            0
        };
        if active {
            flags |= dac_status_flag::ACTIVE;
            if !matches!(s.wave, DacWave::Silence | DacWave::Triangle | DacWave::Noise) {
                flags |= dac_status_flag::DMA;
            }
            if s.buffered {
                flags |= dac_status_flag::BUFFERED;
            }
            if s.has_deadline {
                flags |= dac_status_flag::TIMED;
            }
            if s.pa_claimed {
                flags |= dac_status_flag::PA_CLAIMED;
            }
        }
        DacStatus {
            hdr: AbiStructHdr {
                size: core::mem::size_of::<DacStatus>() as u16,
                flags,
            },
            wave: if active { s.wave as u8 } else { DacWave::Silence as u8 },
            owner_pid: s.owner_pid,
            current_code: self.dac.read_code(),
            freq_hz: if active { s.freq_hz } else { 0 },
            remaining_ms,
            hw_caps: self.dac.hw_caps() as u16,
        }
    }

    /// Release `DAC1` if owned by `pid`.
    pub fn release_dac_pid(&mut self, pid: u8, pa: &mut impl AudioPa) -> bool {
        if !is_proc_owner(pid) || self.dac_state.owner_pid != pid {
            return false;
        }
        self.dac.park();
        pa.release(pa_owner::DAC);
        self.dac.stop();
        self.dac_state = DacState::idle();
        true
    }

    /// Legacy `Op::Aud::DAC_TONE`: play a kernel-owned transient triangle tone.
    pub fn start_legacy_dac_tone(&mut self, freq_hz: u16, pa: &mut impl AudioPa) -> bool {
        if is_proc_owner(self.dac_state.owner_pid) {
            return false;
        }
        pa.claim(pa_owner::DAC);
        self.dac.start_tone(freq_hz);
        self.dac_state = DacState {
            owner_pid: OWNER_KERNEL_TONE,
            wave: DacWave::Triangle,
            buffered: true,
            pa_claimed: true,
            freq_hz: freq_hz as u32,
            freq2_hz: 0,
            amplitude: 1023,
            dc_offset: DAC_MID_RAIL,
            rate_hz: 0,
            started_ms: 0,
            duration_ms: 0,
            has_deadline: false,
            tx_pos: 0,
            tx_ring_len: 0,
        };
        true
    }

    /// Stop legacy kernel-owned DAC tone without disturbing userland-owned waveforms.
    pub fn stop_legacy_dac_tone(&mut self, pa: &mut impl AudioPa) {
        if self.dac_state.owner_pid != OWNER_KERNEL_TONE {
            return;
        }
        self.dac.park();
        pa.release(pa_owner::DAC);
        self.dac.stop();
        self.dac_state = DacState::idle();
    }

    // ── ADC1 (`Op::Adc`) ─────────────────────────────────────────────────────

    /// Resolve logical [`AdcChannel`] to hardware `PY32F071` ADC1 channel index (`0..=17`).
    pub fn resolve_adc_channel(
        &self,
        ch: u8,
        raw_ch: u8,
        is_raw_peripheral: bool,
    ) -> Result<(AdcChannel, u8), Status> {
        let logical = AdcChannel::from_u8(ch).ok_or(Status::InvalidArg)?;
        let hw_ch = match logical {
            AdcChannel::Voice => self.adc.voice_channel(),
            AdcChannel::Ext => {
                if !is_raw_peripheral {
                    return Err(Status::PermissionDenied);
                }
                let ext = self.adc.ext_channel();
                if !self.adc.is_ext_channel_allowed(ext) {
                    return Err(Status::Unsupported);
                }
                ext
            }
            AdcChannel::VrefInt => 17,
            AdcChannel::Temp => 16,
            AdcChannel::Vbat => self.adc.vbat_channel(),
            AdcChannel::Raw => {
                if !is_raw_peripheral {
                    return Err(Status::PermissionDenied);
                }
                if raw_ch > 17 {
                    return Err(Status::InvalidArg);
                }
                if !self.adc.is_ext_channel_allowed(raw_ch) {
                    return Err(Status::PermissionDenied);
                }
                raw_ch
            }
        };
        Ok((logical, hw_ch))
    }

    /// Start dynamic `ADC1` capture (`Op::Adc::START`).
    /// `legacy_voice_owner`: PID currently holding `AudioCaptureDriver`, or `OWNER_NONE`.
    pub fn adc_start(
        &mut self,
        cfg: &AdcConfig,
        pid: u8,
        is_raw_peripheral: bool,
        legacy_voice_owner: u8,
        pa: &mut impl AudioPa,
    ) -> Result<(), Status> {
        if cfg.hdr.size as usize != core::mem::size_of::<AdcConfig>() {
            return Err(Status::InvalidArg);
        }
        let owner = if pid == OWNER_NONE {
            OWNER_KERNEL_TONE
        } else {
            pid
        };
        if self.adc_state.active && self.adc_state.owner_pid != owner {
            return Err(Status::Busy);
        }

        let (logical, hw_ch) =
            self.resolve_adc_channel(cfg.channel, cfg.raw_ch, is_raw_peripheral)?;
        let format = AdcFormat::from_u8(cfg.format).ok_or(Status::InvalidArg)?;
        let sample_time = AdcSampleTime::from_u8(cfg.sample_time).ok_or(Status::InvalidArg)?;
        let adc_flags = cfg.hdr.flags & (adc_flag::DMA | adc_flag::HPF | adc_flag::WATCHDOG);
        let rate_hz = if (adc_flags & adc_flag::DMA) == 0 || cfg.rate_hz == 0 {
            0
        } else {
            cfg.rate_hz.clamp(MIN_ADC_RATE_HZ, MAX_ADC_RATE_HZ)
        };

        if matches!(logical, AdcChannel::Voice) && self.dac_state.owner_pid != OWNER_NONE {
            if self.dac_state.owner_pid != owner && is_proc_owner(self.dac_state.owner_pid) {
                return Err(Status::Busy);
            }
            pa.claim(pa_owner::DAC);
        }

        let wd_enabled = (adc_flags & adc_flag::WATCHDOG) != 0;
        let (wd_low, wd_high) = if wd_enabled {
            let low = cfg.wd_low.min(4095);
            let high = cfg.wd_high.min(4095);
            self.adc.set_watchdog(hw_ch, low, high, true);
            (low, high)
        } else {
            self.adc.set_watchdog(hw_ch, 0, 4095, false);
            (0, 4095)
        };

        let use_legacy = matches!(logical, AdcChannel::Voice)
            && legacy_voice_owner == owner
            && (adc_flags & adc_flag::DMA) == 0;

        if (adc_flags & adc_flag::DMA) != 0 && !use_legacy {
            let dma_rate = if rate_hz == 0 { 8_000 } else { rate_hz };
            self.adc.start_dma(self.sysclk_hz, hw_ch, dma_rate, sample_time);
        }

        let hpf_shift = if (adc_flags & adc_flag::HPF) != 0 {
            if cfg.hpf_shift == 0 {
                4
            } else {
                cfg.hpf_shift.clamp(1, 15)
            }
        } else {
            0
        };

        self.adc_state = AdcState {
            owner_pid: owner,
            active: true,
            done: false,
            channel: logical,
            raw_channel: hw_ch,
            format,
            sample_time,
            flags: adc_flags,
            actual_rate_hz: rate_hz.min(u16::MAX as u32) as u16,
            max_samples: cfg.max_samples,
            total_samples: 0,
            oversample_log2: cfg.oversample_log2.min(4),
            hpf_shift,
            wd_low,
            wd_high,
            wd_enabled,
            wd_tripped: false,
            dc_prev_x: 0,
            dc_prev_y: 0,
            legacy_voice: use_legacy,
        };
        Ok(())
    }

    /// Read captured ADC samples into `dst` according to active [`AdcFormat`] (`Op::Adc::READ`).
    pub fn adc_read(
        &mut self,
        dst: &mut [u8],
        max_samples: usize,
        pid: u8,
        legacy: &mut impl AdcControl,
    ) -> Result<usize, Status> {
        if !self.adc_state.active {
            return Err(Status::InvalidState);
        }
        if pid != OWNER_NONE && self.adc_state.owner_pid != pid {
            return Err(Status::Busy);
        }
        if dst.is_empty() || max_samples == 0 {
            return Ok(0);
        }

        let fmt = self.adc_state.format;
        let wd_check = self.adc_state.wd_enabled;
        let want_total = if self.adc_state.max_samples > 0 {
            let rem =
                (self.adc_state.max_samples.saturating_sub(self.adc_state.total_samples)) as usize;
            max_samples.min(rem)
        } else {
            max_samples
        };
        let cap_by_dst = dst.len() / fmt.bytes_per_sample();
        let want = want_total.min(cap_by_dst).min(MAX_ADC_CHUNK_SAMPLES);
        if want == 0 {
            self.finish_if_limit_reached();
            return Ok(0);
        }

        let mut raw_buf = [0u16; MAX_ADC_CHUNK_SAMPLES];
        let polled_mode = (self.adc_state.flags & adc_flag::DMA) == 0;
        let got = if self.adc_state.legacy_voice {
            let mut count = 0usize;
            while count < want {
                let s = legacy.read_voice_sample();
                if s < 0 {
                    break;
                }
                raw_buf[count] = (s as u16) & 0x0FFF;
                count += 1;
            }
            count
        } else if polled_mode {
            for slot in &mut raw_buf[..want] {
                *slot = self.sample_one_active_channel();
            }
            want
        } else {
            self.adc.dma_read(&mut raw_buf[..want])
        };

        if wd_check && self.adc.poll_watchdog(true) {
            self.adc_state.wd_tripped = true;
        }

        let mut out_pos = 0usize;
        let hpf_shift = self.adc_state.hpf_shift;
        for &raw12 in &raw_buf[..got] {
            let mut sample12 = (raw12 & 0x0FFF) as i32;
            if wd_check {
                let low = self.adc_state.wd_low as i32;
                let high = self.adc_state.wd_high as i32;
                if sample12 < low || sample12 > high {
                    self.adc_state.wd_tripped = true;
                }
            }
            if hpf_shift > 0 {
                let prev_y = self.adc_state.dc_prev_y;
                let y = sample12
                    - self.adc_state.dc_prev_x
                    + ((prev_y * ((1 << hpf_shift) - 1)) >> hpf_shift);
                self.adc_state.dc_prev_x = sample12;
                self.adc_state.dc_prev_y = y;
                sample12 = (2048 + y).clamp(0, 4095);
            }

            match fmt {
                AdcFormat::Pcm16 => {
                    let pcm = ((sample12 - 2048) << 4).clamp(-32768, 32767) as i16;
                    let le = pcm.to_le_bytes();
                    dst[out_pos] = le[0];
                    dst[out_pos + 1] = le[1];
                    out_pos += 2;
                }
                AdcFormat::Raw12 => {
                    let le = (sample12 as u16).to_le_bytes();
                    dst[out_pos] = le[0];
                    dst[out_pos + 1] = le[1];
                    out_pos += 2;
                }
                AdcFormat::U8 => {
                    dst[out_pos] = (sample12 >> 4) as u8;
                    out_pos += 1;
                }
            }
        }

        if got > 0 {
            self.adc_state.total_samples = self.adc_state.total_samples.saturating_add(got as u32);
        }
        self.finish_if_limit_reached();
        Ok(out_pos)
    }

    #[inline(always)]
    fn sample_one_active_channel(&mut self) -> u16 {
        let hw_ch = self.adc_state.raw_channel;
        let st = self.adc_state.sample_time;
        let shift = self.adc_state.oversample_log2.min(4);
        if shift == 0 {
            return self.adc.read_channel_raw(hw_ch, st) & 0x0FFF;
        }
        let count = 1u32 << shift;
        let mut acc = 0u32;
        for _ in 0..count {
            acc += (self.adc.read_channel_raw(hw_ch, st) & 0x0FFF) as u32;
        }
        ((acc + (count >> 1)) >> shift).min(4095) as u16
    }

    #[inline(always)]
    fn finish_if_limit_reached(&mut self) {
        if self.adc_state.active
            && self.adc_state.max_samples > 0
            && self.adc_state.total_samples >= self.adc_state.max_samples
        {
            let dma_was_active =
                (self.adc_state.flags & adc_flag::DMA) != 0 && !self.adc_state.legacy_voice;
            if dma_was_active {
                self.adc.stop_dma();
            }
            if self.adc_state.wd_enabled {
                self.adc.set_watchdog(self.adc_state.raw_channel, 0, 4095, false);
                self.adc_state.wd_enabled = false;
            }
            self.adc_state.active = false;
            self.adc_state.done = true;
        }
    }

    /// Stop active owned `ADC1` capture (`Op::Adc::STOP`).
    pub fn adc_stop(&mut self, pid: u8, pa: &mut impl AudioPa) -> Result<(), Status> {
        if !self.adc_state.active {
            return Ok(());
        }
        if pid != OWNER_NONE && self.adc_state.owner_pid != pid {
            return Err(Status::Busy);
        }
        self.stop_adc_forced(pa);
        Ok(())
    }

    /// Unconditionally stop `ADC1` capture, disarm watchdog, and release `PA4` bias if unused by DAC.
    pub fn stop_adc_forced(&mut self, pa: &mut impl AudioPa) {
        if !self.adc_state.active && !self.adc_state.done {
            return;
        }
        if self.adc_state.active {
            if (self.adc_state.flags & adc_flag::DMA) != 0 && !self.adc_state.legacy_voice {
                self.adc.stop_dma();
            }
            if self.adc_state.wd_enabled {
                self.adc.set_watchdog(self.adc_state.raw_channel, 0, 4095, false);
            }
            if matches!(self.adc_state.channel, AdcChannel::Voice)
                && self.dac_state.owner_pid == OWNER_NONE
            {
                pa.release(pa_owner::DAC);
            }
        }
        self.adc_state = AdcState::idle();
    }

    /// Perform synchronous single / oversampled 12-bit ADC conversion (`Op::Adc::SAMPLE`).
    pub fn adc_sample(
        &mut self,
        channel: u8,
        raw_ch: u8,
        sample_time: u8,
        oversample_log2: u8,
        pid: u8,
        is_raw_peripheral: bool,
    ) -> Result<u16, Status> {
        let (_, hw_ch) = self.resolve_adc_channel(channel, raw_ch, is_raw_peripheral)?;
        if self.adc_state.active
            && hw_ch == self.adc_state.raw_channel
            && (pid == OWNER_NONE || self.adc_state.owner_pid != pid)
        {
            return Err(Status::Busy);
        }
        let st = AdcSampleTime::from_u8(sample_time).ok_or(Status::InvalidArg)?;
        let shift = oversample_log2.min(4);
        if shift == 0 {
            return Ok(self.adc.read_channel_raw(hw_ch, st) & 0x0FFF);
        }
        let count = 1u32 << shift;
        let mut acc = 0u32;
        for _ in 0..count {
            acc += (self.adc.read_channel_raw(hw_ch, st) & 0x0FFF) as u32;
        }
        Ok(((acc + (count >> 1)) >> shift).min(4095) as u16)
    }

    /// Populate 16-byte [`AdcStatus`] snapshot (`Op::Adc::STATUS`).
    pub fn adc_status(&mut self, clear_wd: bool) -> AdcStatus {
        let s = &self.adc_state;
        let active = s.active;
        let mut flags = 0u16;
        if active {
            flags |= adc_status_flag::ACTIVE;
            if (s.flags & adc_flag::DMA) != 0 && !s.legacy_voice {
                flags |= adc_status_flag::DMA;
            }
            if (s.flags & adc_flag::HPF) != 0 {
                flags |= adc_status_flag::HPF;
            }
        }
        if s.wd_enabled {
            flags |= adc_status_flag::WD_ARMED;
        }
        if s.wd_tripped {
            flags |= adc_status_flag::WD_TRIP;
        }
        if s.done {
            flags |= adc_status_flag::DONE;
        }
        let ready_samples = if active && (s.flags & adc_flag::DMA) != 0 && !s.legacy_voice {
            self.adc.dma_ready().min(u16::MAX as usize) as u16
        } else {
            0
        };
        let status = AdcStatus {
            hdr: AbiStructHdr {
                size: core::mem::size_of::<AdcStatus>() as u16,
                flags,
            },
            channel: s.channel as u8,
            owner_pid: if active || s.done {
                s.owner_pid
            } else {
                OWNER_NONE
            },
            hw_channel: s.raw_channel,
            format: s.format as u8,
            actual_rate_hz: if active { s.actual_rate_hz } else { 0 },
            ready_samples,
            total_samples: s.total_samples,
        };
        if clear_wd {
            self.adc_state.wd_tripped = false;
            if self.adc_state.wd_enabled && self.adc.poll_watchdog(true) {
                self.adc_state.wd_tripped = true;
            }
        }
        status
    }

    /// Control on-chip analog comparator `id` (`1` or `2`, requires `RawPeripheral`) (`Op::Adc::COMP`).
    pub fn adc_comp(
        &mut self,
        id: u8,
        enable: bool,
        hyst: u8,
        vref: u8,
        is_raw_peripheral: bool,
    ) -> Result<bool, Status> {
        if !is_raw_peripheral {
            return Err(Status::PermissionDenied);
        }
        if !(1..=2).contains(&id) {
            return Err(Status::InvalidArg);
        }
        self.adc
            .comparator_ctl(id, enable, hyst, vref)
            .ok_or(Status::Unsupported)
    }

    /// Bind legacy `Op::Aud::CAP_START` voice capture to `pid`.
    pub fn bind_legacy_voice_pid(&mut self, pid: u8, rate_hz: u16) -> Result<(), Status> {
        let owner = if pid == OWNER_NONE {
            OWNER_KERNEL_TONE
        } else {
            pid
        };
        if self.adc_state.active && self.adc_state.owner_pid != owner {
            return Err(Status::Busy);
        }
        self.adc_state = AdcState {
            owner_pid: owner,
            active: true,
            done: false,
            channel: AdcChannel::Voice,
            raw_channel: self.adc.voice_channel(),
            format: AdcFormat::Pcm16,
            sample_time: AdcSampleTime::Cyc13_5,
            flags: adc_flag::HPF,
            actual_rate_hz: rate_hz,
            max_samples: 0,
            total_samples: 0,
            oversample_log2: 0,
            hpf_shift: 6,
            wd_low: 0,
            wd_high: 4095,
            wd_enabled: false,
            wd_tripped: false,
            dc_prev_x: 0,
            dc_prev_y: 0,
            legacy_voice: true,
        };
        Ok(())
    }

    /// Unbind legacy `Op::Aud::CAP_STOP` voice capture owned by `pid`.
    pub fn unbind_legacy_voice_pid(&mut self, pid: u8) -> bool {
        if !self.adc_state.active || !self.adc_state.legacy_voice {
            return true;
        }
        if pid == OWNER_NONE || self.adc_state.owner_pid == pid {
            self.adc_state = AdcState::idle();
            true
        } else {
            false
        }
    }

    /// Release EVERY analog resource (`DAC1` and `ADC1`) owned by `pid`.
    pub fn release_pid(&mut self, pid: u8, pa: &mut impl AudioPa) -> bool {
        if !is_proc_owner(pid) {
            return false;
        }
        let dac_hit = self.release_dac_pid(pid, pa);
        let adc_hit = if (self.adc_state.active || self.adc_state.done)
            && self.adc_state.owner_pid == pid
        {
            self.stop_adc_forced(pa);
            true
        } else {
            false
        };
        dac_hit || adc_hit
    }

    /// Periodic tick: completes timed DAC waveforms and polls watchdog flags.
    pub fn tick(&mut self, now_ms: u32, pa: &mut impl AudioPa) {
        if self.dac_state.has_deadline
            && now_ms.wrapping_sub(self.dac_state.started_ms) >= self.dac_state.duration_ms as u32
        {
            self.dac.park();
            pa.release(pa_owner::DAC);
            self.dac.stop();
            self.dac_state = DacState::idle();
        }
        if self.adc_state.active && self.adc_state.wd_enabled && self.adc.poll_watchdog(true) {
            self.adc_state.wd_tripped = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::abi::{adc_cap, dac_cap};

    #[derive(Default)]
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

    #[derive(Default)]
    struct MockDac {
        code: u16,
        active: bool,
        tri_hz: u32,
        noise_hz: u32,
        wave_len: usize,
    }

    impl kern_platform_traits::audio::DacToneOut for MockDac {
        fn start_tone(&mut self, freq_hz: u16) {
            self.tri_hz = freq_hz as u32;
            self.active = true;
        }
        fn park(&mut self) {
            self.code = 2048;
        }
        fn stop(&mut self) {
            self.active = false;
        }
    }

    impl DacOutput for MockDac {
        fn hw_caps(&self) -> u32 {
            dac_cap::PY32F071_DEFAULT as u32
        }
        fn set_dc(&mut self, code12: u16, _buffered: bool) {
            self.code = code12;
            self.active = true;
        }
        fn write_code(&mut self, code12: u16) {
            self.code = code12;
        }
        fn start_triangle(&mut self, freq_hz: u32, _amp: u16, dc: u16, _buf: bool) {
            self.tri_hz = freq_hz;
            self.code = dc;
            self.active = true;
        }
        fn start_noise(&mut self, rate_hz: u32, _amp: u16, dc: u16, _buf: bool) {
            self.noise_hz = rate_hz;
            self.code = dc;
            self.active = true;
        }
        fn start_wave_dma(&mut self, samples: &[u16], _sys: u32, _rate: u32, _buf: bool) {
            self.wave_len = samples.len();
            self.active = true;
        }
        fn write_tx_dma(&mut self, _offset: usize, src: &[u16]) -> usize {
            src.len()
        }
        fn start_pcm_dma(&mut self, _sys: u32, _rate: u32, _buf: bool) {
            self.active = true;
        }
        fn tune_live(&mut self, _sys: u32, _rate: u32, dc: u16) {
            if dc > 0 {
                self.code = dc;
            }
        }
        fn read_code(&self) -> u16 {
            self.code
        }
    }

    #[derive(Default)]
    struct MockAdc {
        dma_active: bool,
        wd_on: bool,
        dma_val: u16,
        dma_rem: usize,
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
        fn hw_caps(&self) -> u32 {
            adc_cap::PY32F071_DEFAULT as u32
        }
        fn read_channel_raw(&mut self, _ch: u8, _st: AdcSampleTime) -> u16 {
            1234
        }
        fn start_dma(&mut self, _sys: u32, _ch: u8, _rate: u32, _st: AdcSampleTime) {
            self.dma_active = true;
            self.dma_rem = 8;
        }
        fn stop_dma(&mut self) {
            self.dma_active = false;
        }
        fn dma_ready(&self) -> usize {
            self.dma_rem
        }
        fn dma_read(&mut self, dst: &mut [u16]) -> usize {
            let n = dst.len().min(self.dma_rem);
            for slot in &mut dst[..n] {
                *slot = self.dma_val;
            }
            self.dma_rem -= n;
            n
        }
        fn set_watchdog(&mut self, _ch: u8, _low: u16, _high: u16, enable: bool) {
            self.wd_on = enable;
        }
        fn poll_watchdog(&mut self, _clear: bool) -> bool {
            false
        }
        fn comparator_ctl(&mut self, id: u8, enable: bool, _hyst: u8, _vref: u8) -> Option<bool> {
            if id == 1 || id == 2 {
                Some(enable)
            } else {
                None
            }
        }
        fn is_ext_channel_allowed(&self, ch: u8) -> bool {
            ch == 9
        }
        fn voice_channel(&self) -> u8 {
            4
        }
    }

    #[test]
    fn dac_pid_ownership_arbitration_timed_stop_and_pa_isolation() {
        let mut pa = MockPa::default();
        pa.claim(pa_owner::RX);
        let mut ctl = AnalogController::new(MockDac::default(), MockAdc::default());

        let cfg = DacConfig::triangle_timed(500, 1200, 20);
        assert!(ctl.dac_play(&cfg, &[], 4, 100, &mut pa).is_ok());
        assert_eq!(ctl.dac_owner_pid(), 4);
        assert!(pa.is_held_by(pa_owner::DAC));
        assert!(pa.is_held_by(pa_owner::RX));
        assert_eq!(ctl.dac_status(110).remaining_ms, 10);

        // Competing PID 7 is refused with Status::Busy.
        assert_eq!(ctl.dac_play(&cfg, &[], 7, 105, &mut pa), Err(Status::Busy));

        // Owner PID 4 retunes live to 1000 Hz.
        assert!(ctl.dac_tune(1000, 2048, 1500, 4, 105, &mut pa).is_ok());
        assert_eq!(ctl.dac_status(105).freq_hz, 1000);

        // Timed tick completes at t=120ms without cutting RX audio!
        ctl.tick(120, &mut pa);
        assert_eq!(ctl.dac_owner_pid(), OWNER_NONE);
        assert!(!pa.is_held_by(pa_owner::DAC));
        assert!(pa.is_held_by(pa_owner::RX));
        assert!(pa.on);
        assert_eq!(ctl.dac.code, 2048);
    }

    #[test]
    fn adc_safety_gate_hpf_encoding_and_pid_reap() {
        let mut pa = MockPa::default();
        let mut ctl = AnalogController::new(MockDac::default(), MockAdc::default());

        // Ext requires RawPeripheral cap.
        let ext_cfg = AdcConfig::ext(8_000, AdcFormat::U8);
        assert_eq!(
            ctl.adc_start(&ext_cfg, 3, false, OWNER_NONE, &mut pa),
            Err(Status::PermissionDenied)
        );

        // Raw ch 0 (PA0 SPI2 Flash) is denied even with RawPeripheral.
        let mut raw_cfg = AdcConfig::polled(AdcChannel::Raw, 0, AdcSampleTime::Cyc239_5);
        raw_cfg.hdr.flags |= adc_flag::DMA;
        raw_cfg.rate_hz = 8_000;
        assert_eq!(
            ctl.adc_start(&raw_cfg, 3, true, OWNER_NONE, &mut pa),
            Err(Status::PermissionDenied)
        );

        // Safe Ext (PB1 / ch 9) with RawPeripheral starts and enforces PID ownership.
        let mut ext_ok = AdcConfig::ext(8_000, AdcFormat::U8);
        ext_ok.hdr.flags |= adc_flag::HPF;
        assert!(ctl.adc_start(&ext_ok, 3, true, OWNER_NONE, &mut pa).is_ok());
        assert_eq!(ctl.adc_owner_pid(), 3);
        assert_eq!(ctl.adc_start(&ext_ok, 5, true, OWNER_NONE, &mut pa), Err(Status::Busy));

        ctl.adc.dma_val = 3072;
        let mut out = [0u8; 16];
        let n = ctl
            .adc_read(&mut out, 8, 3, &mut MockAdc::default())
            .unwrap();
        assert_eq!(n, 8);
        assert!(out[0] > 128);

        // Reaping PID 3 releases ADC cleanly.
        assert!(ctl.release_pid(3, &mut pa));
        assert_eq!(ctl.adc_owner_pid(), OWNER_NONE);
        assert!(!ctl.adc.dma_active);
    }
}
