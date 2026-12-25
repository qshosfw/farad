//! Multi-level RF simulation, baseband DSP, traffic generator, and live audio engine.
//!
//! Provides four explicit simulation fidelity levels ([`SimLevel`]):
//! - [`SimLevel::Fast`]: Register-level RF & squelch only (zero audio DSP overhead for turbo CI).
//! - [`SimLevel::Functional`]: Adds virtual airwaves, IF selectivity, QSB fading, and traffic scheduler.
//! - [`SimLevel::Sampled`]: Runs continuous 12/16/24 kHz baseband DSP (CW Morse, Bell 202 AFSK/FSK,
//!   DTMF, CTCSS, voice formants, squelch hiss/AWGN) feeding `ADC1`/`DAC1` and host audio output.
//! - [`SimLevel::Silicon`]: Full sampled baseband + timer-paced `DMA1_Ch1` (`ADC1` `PB1` `APRS_AF`)
//!   and `DAC1` (`PA4`) ping-pong streaming with TX-over-RX loopback monitoring.

pub mod audio_out;
pub mod dsp;
pub mod traffic;

use std::collections::VecDeque;

pub use audio_out::{AudioSink, AudioSinkMode};
pub use dsp::{AfskModulator, CwKeyer, DtmfGenerator, Nco, NoiseGen};
pub use traffic::{TrafficEvent, TrafficPreset, TrafficScheduler};

/// Emulator simulation fidelity level controlling sampling, DSP, and peripheral timing cost.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum SimLevel {
    /// Turbo register-only model (fastest CI runs, no baseband sample synthesis).
    Fast = 0,
    /// Virtual airwaves + IF selectivity + QSB fading + packet/event traffic scheduler.
    Functional = 1,
    /// Real baseband DSP sample synthesis (12/16/24 kHz) for audio hearing & RX capture.
    Sampled = 2,
    /// Full silicon-twin path: `Sampled` DSP wired into `ADC1` (`CH9`/`PB1`) + `DAC1` (`PA4`) + `DMA1`.
    Silicon = 3,
}

impl SimLevel {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fast" | "turbo" | "0" => Some(Self::Fast),
            "functional" | "func" | "rf" | "1" => Some(Self::Functional),
            "sampled" | "dsp" | "audio" | "2" => Some(Self::Sampled),
            "silicon" | "full" | "twin" | "3" => Some(Self::Silicon),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fast => "fast",
            Self::Functional => "functional",
            Self::Sampled => "sampled",
            Self::Silicon => "silicon",
        }
    }

    #[inline]
    pub fn has_traffic(self) -> bool {
        (self as u8) >= (Self::Functional as u8)
    }

    #[inline]
    pub fn has_dsp(self) -> bool {
        (self as u8) >= (Self::Sampled as u8)
    }

    #[inline]
    #[allow(dead_code)]
    pub fn has_silicon_audio_dma(self) -> bool {
        (self as u8) >= (Self::Silicon as u8)
    }
}

/// Snapshot of live radio parameters supplied by the board/SoC to the DSP engine.
#[derive(Clone, Copy, Debug)]
pub struct RadioSnapshot {
    #[allow(dead_code)]
    pub tuned_hz: u32,
    pub rssi_dbm: i16,
    pub squelch_open: bool,
    pub tx_active: bool,
    pub tx_audio_muted: bool,
    pub audio_pa_on: bool,
    pub volume_pct: u8,
    pub modulation_am: bool,
    pub ctcss_hz: u16,
    pub tone1_hz: u32,
    pub dac_sample_u12: u16,
    pub dac_enabled: bool,
}

/// Live DSP/audio telemetry exposed to JSON-RPC `audio_stats` and Farad Dock.
#[derive(Clone, Debug)]
pub struct AudioStats {
    pub sim_level: &'static str,
    pub sample_rate_hz: u32,
    pub samples_generated: u64,
    pub tx_samples_captured: u64,
    #[allow(dead_code)]
    pub rx_rms: f32,
    pub rx_rms_dbfs: f32,
    pub rx_peak: i16,
    pub last_adc_u12: u16,
    pub active_source: &'static str,
    pub traffic_preset: &'static str,
    pub sink_mode: String,
    pub cw_active: bool,
    pub afsk_active: bool,
    pub dtmf_active: bool,
}

/// Unified RF baseband DSP + traffic + host audio coordinator.
pub struct RfEngine {
    pub level: SimLevel,
    pub sample_rate_hz: u32,
    pub traffic: TrafficScheduler,
    pub sink: AudioSink,
    pub cw: CwKeyer,
    pub afsk: AfskModulator,
    pub dtmf: DtmfGenerator,
    voice_nco: Nco,
    ctcss_nco: Nco,
    tx_tone_nco: Nco,
    noise: NoiseGen,
    /// Recent baseband PCM samples (`i16`) for `rx_audio_capture` RPC / Python tests.
    pub capture_ring: VecDeque<i16>,
    /// Most recent 12-bit unsigned ADC sample (`0..4095`) mirroring `PB1` `APRS_AF`.
    pub latest_adc_u12: u16,
    pub samples_generated: u64,
    pub tx_samples_captured: u64,
    pub last_rms: f32,
    pub last_peak: i16,
    pub active_source: &'static str,
    us_acc: u64,
    last_virtual_us: u64,
    block_buf: Vec<i16>,
}

impl RfEngine {
    pub fn new(level: SimLevel, sample_rate_hz: u32, sink_mode: AudioSinkMode) -> Self {
        let rate = match sample_rate_hz {
            8_000 | 12_000 | 16_000 | 24_000 => sample_rate_hz,
            _ => 12_000,
        };
        let sink = AudioSink::open(sink_mode, rate);
        Self {
            level,
            sample_rate_hz: rate,
            traffic: TrafficScheduler::new(TrafficPreset::Off),
            sink,
            cw: CwKeyer::new(rate),
            afsk: AfskModulator::new(rate),
            dtmf: DtmfGenerator::new(rate),
            voice_nco: Nco::new(rate, 440.0),
            ctcss_nco: Nco::new(rate, 88.5),
            tx_tone_nco: Nco::new(rate, 1000.0),
            noise: NoiseGen::new(0x4B45_524E),
            capture_ring: VecDeque::with_capacity(4096),
            latest_adc_u12: 2048,
            samples_generated: 0,
            tx_samples_captured: 0,
            last_rms: 0.0,
            last_peak: 0,
            active_source: "idle",
            us_acc: 0,
            last_virtual_us: 0,
            block_buf: Vec::with_capacity(512),
        }
    }

    pub fn set_level(&mut self, level: SimLevel) {
        self.level = level;
    }

    pub fn set_traffic_preset(&mut self, preset: TrafficPreset) {
        self.traffic.set_preset(preset);
    }

    /// Queue a CW Morse transmission on the simulated baseband (and optional sidecar label).
    pub fn queue_cw(&mut self, text: &str, wpm: u16, tone_hz: u16) {
        self.cw.enqueue(text, wpm, tone_hz as f32);
    }

    /// Queue a Bell 202 AFSK / FSK frame (1200/2200 Hz tones) onto the simulated baseband.
    pub fn queue_afsk(&mut self, bytes: &[u8], baud: u16) {
        self.afsk.enqueue(bytes, baud);
    }

    /// Queue a DTMF dual-tone sequence onto the simulated baseband.
    pub fn queue_dtmf(&mut self, code: &str) {
        self.dtmf.enqueue(code);
    }

    /// Advance the RF engine to `virtual_us`.
    /// Returns any newly scheduled [`TrafficEvent`]s for `Bk4829Chip` station/FIFO updates,
    /// and returns generated 12-bit ADC samples (`0..4095`) when in `Sampled`/`Silicon` mode.
    pub fn step(&mut self, virtual_us: u64, snap: RadioSnapshot) -> (Vec<TrafficEvent>, Vec<u16>) {
        if virtual_us < self.last_virtual_us {
            self.last_virtual_us = virtual_us;
            self.us_acc = 0;
            return (Vec::new(), Vec::new());
        }
        let dt_us = virtual_us.saturating_sub(self.last_virtual_us);
        self.last_virtual_us = virtual_us;

        let events = if self.level.has_traffic() {
            self.traffic.tick(virtual_us / 1000)
        } else {
            Vec::new()
        };

        // Trigger baseband audio waveforms for active traffic events
        for ev in &events {
            match ev {
                TrafficEvent::CwBurst { text, wpm, tone_hz, .. } => {
                    self.cw.enqueue(text, *wpm, *tone_hz as f32);
                }
                TrafficEvent::AfskPacket { payload, baud, .. } => {
                    self.afsk.enqueue(payload, *baud);
                }
                TrafficEvent::DtmfBurst { code, .. } => {
                    self.dtmf.enqueue(code);
                }
                _ => {}
            }
        }

        if !self.level.has_dsp() || dt_us == 0 {
            return (events, Vec::new());
        }

        // Convert elapsed virtual microseconds into exact sample count
        self.us_acc = self.us_acc.saturating_add(dt_us * (self.sample_rate_hz as u64));
        let n_samples = (self.us_acc / 1_000_000).min(512) as usize;
        self.us_acc %= 1_000_000;
        if n_samples == 0 {
            return (events, Vec::new());
        }

        let mut adc_out = Vec::with_capacity(n_samples);
        self.block_buf.clear();
        let vol_gain = (snap.volume_pct as f32 / 100.0).clamp(0.0, 1.0);
        let mut sum_sq: f64 = 0.0;
        let mut peak: i16 = 0;

        // Determine RX signal SNR from RSSI (-124 noise floor -> -60 strong quieting)
        let snr_norm = ((snap.rssi_dbm + 124) as f32 / 58.0).clamp(0.0, 1.0);

        for i in 0..n_samples {
            let mut sample_f: f32 = 0.0;
            if snap.tx_active {
                // TX baseband capture: prefer DAC1 PA4 sample if enabled, else BK4829 Tone1 DDS
                self.active_source = if snap.tx_audio_muted {
                    "tx_muted"
                } else if snap.dac_enabled {
                    self.tx_samples_captured = self.tx_samples_captured.saturating_add(1);
                    let dac_f = (snap.dac_sample_u12 as f32 - 2048.0) / 2048.0;
                    sample_f = dac_f * 0.65;
                    "tx_dac1"
                } else if snap.tone1_hz > 0 {
                    self.tx_samples_captured = self.tx_samples_captured.saturating_add(1);
                    self.tx_tone_nco.set_freq(snap.tone1_hz as f32);
                    sample_f = self.tx_tone_nco.next_sample() * 0.45;
                    "tx_tone1"
                } else {
                    self.tx_samples_captured = self.tx_samples_captured.saturating_add(1);
                    sample_f = 0.0;
                    "tx_carrier"
                };
                if snap.tx_audio_muted {
                    // Explicit silence on muted TX
                    let s_i16 = 0i16;
                    adc_out.push(2048);
                    self.push_sample(s_i16, &mut sum_sq, &mut peak);
                    continue;
                }
            } else {
                // RX baseband path: mix active signal generators + CTCSS + FM/AM noise
                let cw_s = self.cw.next_sample();
                let afsk_s = self.afsk.next_sample();
                let dtmf_s = self.dtmf.next_sample();
                let mut sig = 0.0f32;
                let mut src = if snap.squelch_open { "rx_carrier" } else { "rx_squelch" };

                if self.cw.is_active() {
                    sig += cw_s * 0.60;
                    src = "rx_cw";
                }
                if self.afsk.is_active() {
                    sig += afsk_s * 0.55;
                    src = "rx_afsk";
                }
                if self.dtmf.is_active() {
                    sig += dtmf_s * 0.55;
                    src = "rx_dtmf";
                }

                // Subtle simulated voice-like formant warble on open voice carrier without digital burst
                if snap.squelch_open && !self.cw.is_active() && !self.afsk.is_active() && !self.dtmf.is_active() {
                    let t_s = ((self.samples_generated + i as u64) as f32) / (self.sample_rate_hz as f32);
                    let f0 = 185.0 + 35.0 * (t_s * 2.7 * std::f32::consts::TAU).sin();
                    self.voice_nco.set_freq(f0);
                    let env = (0.5 + 0.5 * (t_s * 3.1 * std::f32::consts::TAU).sin()).max(0.05);
                    sig += self.voice_nco.next_sample() * 0.14 * env;
                    if snap.modulation_am {
                        src = "rx_am";
                    }
                }

                // Optional subaudible CTCSS tone (realistic ~10% deviation)
                if snap.ctcss_hz > 0 && snap.squelch_open {
                    self.ctcss_nco.set_freq(snap.ctcss_hz as f32 / 10.0);
                    sig += self.ctcss_nco.next_sample() * 0.08;
                }

                // FM discriminator noise quieting (loud hiss when weak/open, silent when strong or squelched)
                let noise_amp = if snap.squelch_open {
                    (1.0 - snr_norm * 0.92) * 0.35
                } else {
                    0.008 // quiet background floor when squelched
                };
                let n = self.noise.next_f32() * noise_amp;
                let pa_gate = if snap.audio_pa_on { 1.0 } else { 0.85 };
                sample_f = (sig * (0.25 + 0.75 * snr_norm) + n) * pa_gate;
                self.active_source = src;
            }

            // Convert normalized [-1.0, 1.0] baseband to 12-bit unsigned ADC (`0..4095`)
            let adc_u12 = ((sample_f * 1800.0) + 2048.0).clamp(0.0, 4095.0) as u16;
            self.latest_adc_u12 = adc_u12;
            adc_out.push(adc_u12);

            // Host speaker PCM scaled by volume knob
            let host_gain = if snap.tx_active { 0.65 } else { vol_gain };
            let s_i16 = (sample_f * host_gain * 24_000.0).clamp(-32_767.0, 32_767.0) as i16;
            self.push_sample(s_i16, &mut sum_sq, &mut peak);
        }

        self.samples_generated = self.samples_generated.saturating_add(n_samples as u64);
        self.last_rms = ((sum_sq / n_samples as f64).sqrt() / 32_768.0) as f32;
        self.last_peak = peak;

        if !self.block_buf.is_empty() {
            self.sink.write_pcm(&self.block_buf);
        }

        (events, adc_out)
    }

    #[inline]
    fn push_sample(&mut self, s: i16, sum_sq: &mut f64, peak: &mut i16) {
        let af = s.unsigned_abs();
        if af > peak.unsigned_abs() {
            *peak = s;
        }
        *sum_sq += (s as f64) * (s as f64);
        if self.capture_ring.len() >= 4096 {
            self.capture_ring.pop_front();
        }
        self.capture_ring.push_back(s);
        self.block_buf.push(s);
    }

    pub fn capture_recent(&self, max_samples: usize) -> Vec<i16> {
        let n = max_samples.min(self.capture_ring.len());
        let start = self.capture_ring.len().saturating_sub(n);
        self.capture_ring.iter().skip(start).copied().collect()
    }

    pub fn stats(&self) -> AudioStats {
        let dbfs = if self.last_rms > 1e-6 {
            20.0 * self.last_rms.log10()
        } else {
            -96.0
        };
        AudioStats {
            sim_level: self.level.as_str(),
            sample_rate_hz: self.sample_rate_hz,
            samples_generated: self.samples_generated,
            tx_samples_captured: self.tx_samples_captured,
            rx_rms: self.last_rms,
            rx_rms_dbfs: dbfs,
            rx_peak: self.last_peak,
            last_adc_u12: self.latest_adc_u12,
            active_source: self.active_source,
            traffic_preset: self.traffic.preset.as_str(),
            sink_mode: self.sink.describe(),
            cw_active: self.cw.is_active(),
            afsk_active: self.afsk.is_active(),
            dtmf_active: self.dtmf.is_active(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cw_and_afsk_generate_nonzero_baseband_energy() {
        let mut engine = RfEngine::new(SimLevel::Sampled, 12_000, AudioSinkMode::None);
        engine.queue_cw("CQ", 20, 700);
        let snap = RadioSnapshot {
            tuned_hz: 145_500_000,
            rssi_dbm: -68,
            squelch_open: true,
            tx_active: false,
            tx_audio_muted: false,
            audio_pa_on: true,
            volume_pct: 80,
            modulation_am: false,
            ctcss_hz: 885,
            tone1_hz: 0,
            dac_sample_u12: 2048,
            dac_enabled: false,
        };
        let (_, adc) = engine.step(20_000, snap);
        assert!(!adc.is_empty());
        assert!(engine.last_rms > 0.01, "CW baseband should have audible RMS energy");
        assert_eq!(engine.active_source, "rx_cw");

        // AFSK 1200 baud packet
        let mut eng2 = RfEngine::new(SimLevel::Silicon, 12_000, AudioSinkMode::None);
        eng2.queue_afsk(b"K1EMU>APRS:TEST", 1200);
        let (_, adc2) = eng2.step(20_000, snap);
        assert!(adc2.len() >= 200);
        assert!(eng2.last_rms > 0.01);
        assert_eq!(eng2.active_source, "rx_afsk");
    }

    #[test]
    fn traffic_scheduler_emits_repeater_events() {
        let mut sched = TrafficScheduler::new(TrafficPreset::Repeater);
        let e0 = sched.tick(100);
        assert!(!e0.is_empty(), "repeater preset should emit initial event");
        let e1 = sched.tick(20_000);
        assert!(!e1.is_empty(), "repeater preset should emit subsequent events");
    }
}
