//! Pure-Rust zero-dependency baseband DSP generators for simulated radio audio.
//!
//! Includes:
//! - Phase-continuous [`Nco`] sine oscillator
//! - [`CwKeyer`] Morse code generator (PARIS timing, raised-cosine click-free envelope)
//! - [`AfskModulator`] Bell 202 (1200/2200 Hz) & FSK 2400 baud continuous-phase modulator
//! - [`DtmfGenerator`] ITU-T dual-tone multi-frequency encoder
//! - [`NoiseGen`] fast xorshift32 white noise / FM discriminator hiss

use std::collections::VecDeque;
use std::f32::consts::TAU;

/// Continuous-phase Numerically Controlled Oscillator (sine).
#[derive(Clone, Debug)]
pub struct Nco {
    sample_rate: f32,
    phase: f32,
    inc: f32,
}

impl Nco {
    pub fn new(sample_rate_hz: u32, freq_hz: f32) -> Self {
        let sr = sample_rate_hz.max(1) as f32;
        Self {
            sample_rate: sr,
            phase: 0.0,
            inc: (freq_hz / sr) * TAU,
        }
    }

    #[inline]
    pub fn set_freq(&mut self, freq_hz: f32) {
        self.inc = (freq_hz / self.sample_rate) * TAU;
    }

    #[inline]
    pub fn next_sample(&mut self) -> f32 {
        let s = self.phase.sin();
        self.phase += self.inc;
        if self.phase >= TAU {
            self.phase -= TAU;
        }
        s
    }
}

/// Fast deterministic white noise generator (xorshift32) for FM squelch hiss & AWGN.
#[derive(Clone, Debug)]
pub struct NoiseGen {
    state: u32,
}

impl NoiseGen {
    pub fn new(seed: u32) -> Self {
        Self {
            state: if seed == 0 { 0x1357_9BDF } else { seed },
        }
    }

    #[inline]
    pub fn next_f32(&mut self) -> f32 {
        let mut x = self.state;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.state = x;
        ((x as i32) as f32) / (i32::MAX as f32)
    }
}

fn morse_pattern(ch: char) -> &'static str {
    match ch.to_ascii_uppercase() {
        'A' => ".-",
        'B' => "-...",
        'C' => "-.-.",
        'D' => "-..",
        'E' => ".",
        'F' => "..-.",
        'G' => "--.",
        'H' => "....",
        'I' => "..",
        'J' => ".---",
        'K' => "-.-",
        'L' => ".-..",
        'M' => "--",
        'N' => "-.",
        'O' => "---",
        'P' => ".--.",
        'Q' => "--.-",
        'R' => ".-.",
        'S' => "...",
        'T' => "-",
        'U' => "..-",
        'V' => "...-",
        'W' => ".--",
        'X' => "-..-",
        'Y' => "-.--",
        'Z' => "--..",
        '0' => "-----",
        '1' => ".----",
        '2' => "..---",
        '3' => "...--",
        '4' => "....-",
        '5' => ".....",
        '6' => "-....",
        '7' => "--...",
        '8' => "---..",
        '9' => "----.",
        '/' => "-..-.",
        '?' => "..--..",
        '.' => ".-.-.-",
        '=' => "-...-",
        '+' => ".-.-.",
        _ => "",
    }
}

/// Click-free CW Morse code baseband generator with raised-cosine keying edges.
#[derive(Clone, Debug)]
pub struct CwKeyer {
    sample_rate_hz: u32,
    nco: Nco,
    /// Queue of `(key_down, duration_samples)`.
    segments: VecDeque<(bool, u32)>,
    env: f32,
    ramp_step: f32,
}

impl CwKeyer {
    pub fn new(sample_rate_hz: u32) -> Self {
        let ramp_samples = (sample_rate_hz / 250).max(4) as f32; // ~4 ms rise/fall
        Self {
            sample_rate_hz,
            nco: Nco::new(sample_rate_hz, 700.0),
            segments: VecDeque::new(),
            env: 0.0,
            ramp_step: 1.0 / ramp_samples,
        }
    }

    pub fn is_active(&self) -> bool {
        !self.segments.is_empty() || self.env > 0.001
    }

    pub fn enqueue(&mut self, text: &str, wpm: u16, tone_hz: f32) {
        self.nco.set_freq(tone_hz.clamp(300.0, 2200.0));
        let wpm = wpm.clamp(5, 50) as u32;
        // PARIS standard: dot_ms = 1200 / wpm
        let dot_samples = ((self.sample_rate_hz as u64 * 1200) / (wpm as u64 * 1000)).max(8) as u32;
        for ch in text.chars() {
            if ch == ' ' {
                self.segments.push_back((false, dot_samples * 4));
                continue;
            }
            let pat = morse_pattern(ch);
            for sym in pat.chars() {
                let dur = if sym == '-' { dot_samples * 3 } else { dot_samples };
                self.segments.push_back((true, dur));
                self.segments.push_back((false, dot_samples));
            }
            self.segments.push_back((false, dot_samples * 2));
        }
    }

    pub fn next_sample(&mut self) -> f32 {
        let target = if let Some((on, rem)) = self.segments.front_mut() {
            let v = if *on { 1.0 } else { 0.0 };
            if *rem <= 1 {
                self.segments.pop_front();
            } else {
                *rem -= 1;
            }
            v
        } else {
            0.0
        };
        if self.env < target {
            self.env = (self.env + self.ramp_step).min(target);
        } else if self.env > target {
            self.env = (self.env - self.ramp_step).max(target);
        }
        if self.env <= 0.0005 {
            0.0
        } else {
            self.nco.next_sample() * self.env
        }
    }
}

/// Continuous-phase Bell 202 AFSK (1200/2200 Hz) & FSK baseband modulator.
#[derive(Clone, Debug)]
pub struct AfskModulator {
    sample_rate_hz: u32,
    nco: Nco,
    bits: VecDeque<bool>,
    samples_per_bit: f32,
    bit_acc: f32,
    cur_bit: bool,
    active: bool,
}

impl AfskModulator {
    pub fn new(sample_rate_hz: u32) -> Self {
        Self {
            sample_rate_hz,
            nco: Nco::new(sample_rate_hz, 1200.0),
            bits: VecDeque::new(),
            samples_per_bit: (sample_rate_hz as f32) / 1200.0,
            bit_acc: 0.0,
            cur_bit: true,
            active: false,
        }
    }

    pub fn is_active(&self) -> bool {
        self.active || !self.bits.is_empty()
    }

    pub fn enqueue(&mut self, bytes: &[u8], baud: u16) {
        let baud_f = (baud.clamp(300, 4800)) as f32;
        self.samples_per_bit = (self.sample_rate_hz as f32 / baud_f).max(2.0);
        // Short HDLC 0x7E preamble flags for authentic APRS/packet sound
        for _ in 0..8 {
            for bit in 0..8 {
                self.bits.push_back(((0x7Eu8 >> bit) & 1) != 0);
            }
        }
        for &b in bytes {
            for bit in 0..8 {
                self.bits.push_back(((b >> bit) & 1) != 0);
            }
        }
        for _ in 0..2 {
            for bit in 0..8 {
                self.bits.push_back(((0x7Eu8 >> bit) & 1) != 0);
            }
        }
        self.active = !self.bits.is_empty();
    }

    pub fn next_sample(&mut self) -> f32 {
        if !self.is_active() {
            return 0.0;
        }
        self.bit_acc += 1.0;
        if self.bit_acc >= self.samples_per_bit {
            self.bit_acc -= self.samples_per_bit;
            if let Some(b) = self.bits.pop_front() {
                self.cur_bit = b;
            } else {
                self.active = false;
                return 0.0;
            }
        }
        let freq = if self.cur_bit { 1200.0 } else { 2200.0 };
        self.nco.set_freq(freq);
        self.nco.next_sample()
    }
}

fn dtmf_pair(ch: char) -> Option<(f32, f32)> {
    match ch.to_ascii_uppercase() {
        '1' => Some((697.0, 1209.0)),
        '2' => Some((697.0, 1336.0)),
        '3' => Some((697.0, 1477.0)),
        'A' => Some((697.0, 1633.0)),
        '4' => Some((770.0, 1209.0)),
        '5' => Some((770.0, 1336.0)),
        '6' => Some((770.0, 1477.0)),
        'B' => Some((770.0, 1633.0)),
        '7' => Some((852.0, 1209.0)),
        '8' => Some((852.0, 1336.0)),
        '9' => Some((852.0, 1477.0)),
        'C' => Some((852.0, 1633.0)),
        '*' => Some((941.0, 1209.0)),
        '0' => Some((941.0, 1336.0)),
        '#' => Some((941.0, 1477.0)),
        'D' => Some((941.0, 1633.0)),
        _ => None,
    }
}

/// Dual-tone multi-frequency (DTMF) baseband generator.
#[derive(Clone, Debug)]
pub struct DtmfGenerator {
    sample_rate_hz: u32,
    lo: Nco,
    hi: Nco,
    queue: VecDeque<(Option<(f32, f32)>, u32)>,
}

impl DtmfGenerator {
    pub fn new(sample_rate_hz: u32) -> Self {
        Self {
            sample_rate_hz,
            lo: Nco::new(sample_rate_hz, 697.0),
            hi: Nco::new(sample_rate_hz, 1209.0),
            queue: VecDeque::new(),
        }
    }

    pub fn is_active(&self) -> bool {
        !self.queue.is_empty()
    }

    pub fn enqueue(&mut self, code: &str) {
        let tone_s = (self.sample_rate_hz * 90) / 1000; // 90 ms mark
        let gap_s = (self.sample_rate_hz * 50) / 1000;  // 50 ms space
        for ch in code.chars() {
            if let Some(pair) = dtmf_pair(ch) {
                self.queue.push_back((Some(pair), tone_s));
                self.queue.push_back((None, gap_s));
            }
        }
    }

    pub fn next_sample(&mut self) -> f32 {
        let pair = if let Some((p, rem)) = self.queue.front_mut() {
            let out = *p;
            if *rem <= 1 {
                self.queue.pop_front();
            } else {
                *rem -= 1;
            }
            out
        } else {
            return 0.0;
        };
        if let Some((f_lo, f_hi)) = pair {
            self.lo.set_freq(f_lo);
            self.hi.set_freq(f_hi);
            0.5 * (self.lo.next_sample() + self.hi.next_sample())
        } else {
            0.0
        }
    }
}

/// Goertzel single-bin DFT tone power estimator used for DSP loopback & signal verification.
#[allow(dead_code)]
pub fn goertzel_power(samples: &[f32], sample_rate_hz: u32, target_hz: f32) -> f32 {
    if samples.is_empty() || sample_rate_hz == 0 {
        return 0.0;
    }
    let omega = (TAU * target_hz) / (sample_rate_hz as f32);
    let coeff = 2.0 * omega.cos();
    let mut s_prev = 0.0f32;
    let mut s_prev2 = 0.0f32;
    for &x in samples {
        let s = x + coeff * s_prev - s_prev2;
        s_prev2 = s_prev;
        s_prev = s;
    }
    let p = s_prev2 * s_prev2 + s_prev * s_prev - coeff * s_prev * s_prev2;
    (p.max(0.0)) / ((samples.len() as f32) * (samples.len() as f32))
}

/// Detect the strongest matching ITU-T DTMF digit in a block of baseband samples.
#[allow(dead_code)]
pub fn detect_dtmf_symbol(samples: &[f32], sample_rate_hz: u32) -> Option<char> {
    const ROWS: [f32; 4] = [697.0, 770.0, 852.0, 941.0];
    const COLS: [f32; 4] = [1209.0, 1336.0, 1477.0, 1633.0];
    const MAP: [[char; 4]; 4] = [
        ['1', '2', '3', 'A'],
        ['4', '5', '6', 'B'],
        ['7', '8', '9', 'C'],
        ['*', '0', '#', 'D'],
    ];
    let (mut best_r, mut best_rp) = (0usize, 0.0f32);
    for (i, &f) in ROWS.iter().enumerate() {
        let p = goertzel_power(samples, sample_rate_hz, f);
        if p > best_rp {
            best_rp = p;
            best_r = i;
        }
    }
    let (mut best_c, mut best_cp) = (0usize, 0.0f32);
    for (i, &f) in COLS.iter().enumerate() {
        let p = goertzel_power(samples, sample_rate_hz, f);
        if p > best_cp {
            best_cp = p;
            best_c = i;
        }
    }
    if best_rp > 0.01 && best_cp > 0.01 {
        Some(MAP[best_r][best_c])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goertzel_verifies_cw_dtmf_and_afsk_tones() {
        let sr = 12_000u32;
        // CW 700 Hz
        let mut cw = CwKeyer::new(sr);
        cw.enqueue("E", 15, 700.0);
        let cw_buf: Vec<f32> = (0..600).map(|_| cw.next_sample()).collect();
        assert!(goertzel_power(&cw_buf, sr, 700.0) > 0.15);
        assert!(goertzel_power(&cw_buf, sr, 1500.0) < 0.01);

        // DTMF round-trip for every key on the 4x4 grid
        for ch in ['1', '2', '3', 'A', '4', '5', '6', 'B', '7', '8', '9', 'C', '*', '0', '#', 'D'] {
            let mut d = DtmfGenerator::new(sr);
            d.enqueue(&ch.to_string());
            let buf: Vec<f32> = (0..960).map(|_| d.next_sample()).collect();
            assert_eq!(detect_dtmf_symbol(&buf, sr), Some(ch), "DTMF mismatch for {ch}");
        }

        // Bell 202 AFSK produces strong 1200 Hz / 2200 Hz energy per bit window
        let mut afsk = AfskModulator::new(sr);
        afsk.enqueue(b"APRS", 1200);
        let buf: Vec<f32> = (0..1200).map(|_| afsk.next_sample()).collect();
        let mut max_tone = 0.0f32;
        for win in buf.chunks(20) {
            let p_mark = goertzel_power(win, sr, 1200.0);
            let p_space = goertzel_power(win, sr, 2200.0);
            max_tone = max_tone.max(p_mark.max(p_space));
        }
        assert!(max_tone > 0.15, "AFSK per-bit tone energy too low: {max_tone}");
    }
}
