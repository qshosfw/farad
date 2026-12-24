//! Lightweight Fixed-Point Baseband DSP Primitives (`#![no_std]`, Zero-Alloc).
//!
//! Provides integer Q14 Goertzel tone magnitude detectors and Bell 202 (1200/2200 Hz)
//! AFSK symbol correlators for decoding packet telemetry (AX.25/APRS, telemetry bursts,
//! multi-tone signaling) from `AudioCapture` 16-bit PCM samples on Cortex-M0+.

/// Precomputed Q14 Goertzel coefficient (`round(2 * cos(2*pi*f/fs) * 16384)`)
/// for Bell 202 Mark (1200 Hz) at 8000 Hz sample rate.
pub const COEFF_Q14_1200HZ_AT_8KHZ: i32 = 19261;

/// Precomputed Q14 Goertzel coefficient (`round(2 * cos(2*pi*f/fs) * 16384)`)
/// for Bell 202 Space (2200 Hz) at 8000 Hz sample rate.
pub const COEFF_Q14_2200HZ_AT_8KHZ: i32 = -5126;

/// Pure-integer Bhaskara I sine in Q14 (`[-16384..=16384]`) for phase `0..65535` (`[0, 2*pi)`).
///
/// Zero floats, zero `i64`, ~0.4% peak error, exact at `0, pi/2, pi, 3*pi/2`.
#[inline]
pub const fn sin_q14(phase_u16: u16) -> i32 {
    let p = phase_u16 as u32;
    let quad = p >> 14;
    let rem = p & 0x3FFF;
    let x = if (quad & 1) == 0 {
        rem >> 6
    } else {
        256 - (rem >> 6)
    };
    let s2 = x * (512 - x); // 0..=65536
    let den = (327680 - s2 + 8) >> 4;
    let raw = (s2 * 4096 / den) as i32;
    let mag = if raw > 16384 { 16384 } else { raw };
    if quad >= 2 { -mag } else { mag }
}

/// Compute the Q14 Goertzel coefficient `2 * cos(2 * pi * target_hz / sample_rate_hz) * 16384`
/// using a pure integer parabolic/Bhaskara cosine approximation (`#![no_std]`, `const fn`).
pub const fn goertzel_coeff_q14(target_hz: u32, sample_rate_hz: u32) -> i32 {
    if sample_rate_hz == 0 {
        return 0;
    }
    let phase_u16 =
        (((target_hz % sample_rate_hz) as u64) * 65536 / (sample_rate_hz as u64)) as u16;
    // cos(theta) = sin(theta + pi/2); multiply by 2 in Q14 (16384 = 1.0 -> 32768 = 2.0).
    let cos_q14 = sin_q14(phase_u16.wrapping_add(16384));
    cos_q14.saturating_mul(2).clamp(-32768, 32767)
}

/// Synthesize one cycle of a 12-bit DAC wavetable (`0..=4095`) in pure integer arithmetic.
///
/// `wave` matches `abi::DacWave` (`0=Dc, 1=Triangle, 2=Noise, 3=Sine, 4=Square, 5=Sawtooth, 6=DualTone`).
/// `amplitude` is peak-to-center swing (`0..=4095`, clamped to headroom around `dc_offset`).
/// `duty_pct` (`1..=99`) controls `Square` duty cycle; `seed` drives `Noise` xorshift32.
pub fn fill_wavetable_u12(
    dst: &mut [u16],
    wave: u8,
    amplitude: u16,
    dc_offset: u16,
    duty_pct: u8,
    seed: u32,
) {
    let len = dst.len();
    if len == 0 {
        return;
    }
    let center = (dc_offset.min(4095)) as i32;
    let max_swing = center.min(4095 - center);
    let amp = (amplitude as i32).min(max_swing);
    let half = amp >> 1;
    let duty = duty_pct.clamp(1, 99) as usize;

    if wave == 0 {
        for s in dst.iter_mut() {
            *s = center as u16;
        }
        return;
    }

    let mut rng = if seed == 0 { 0xA5A5_5A5A } else { seed };
    let denom = (len.saturating_sub(1)).max(1) as i32;
    for (i, out) in dst.iter_mut().enumerate() {
        let q14: i32 = match wave {
            1 => {
                // Triangle: -16384 -> +16384 -> -16384
                let p = ((i as i32) * 65536) / (len as i32);
                if p < 32768 {
                    -16384 + (p << 1)
                } else {
                    49152 - (p << 1)
                }
            }
            2 => {
                // Pseudo-random noise in [-16384, 16384]
                rng ^= rng << 13;
                rng ^= rng >> 17;
                rng ^= rng << 5;
                ((rng & 0x7FFF) as i32) - 16384
            }
            3 => {
                // Sine: sin(2*pi * i / len)
                let phase = (((i as u32) << 16) / (len as u32)) as u16;
                sin_q14(phase)
            }
            4 => {
                // Square with configurable duty cycle
                if i * 100 < len * duty {
                    16384
                } else {
                    -16384
                }
            }
            5 => {
                // Linear sawtooth ramp
                -16384 + ((i as i32) * 32768) / denom
            }
            6 => {
                // Harmonic dual-tone: 0.5*sin(w) + 0.5*sin(2*w)
                let phase = (((i as u32) << 16) / (len as u32)) as u16;
                (sin_q14(phase) + sin_q14(phase.wrapping_mul(2))) >> 1
            }
            _ => {
                let phase = (((i as u32) << 16) / (len as u32)) as u16;
                sin_q14(phase)
            }
        };
        let sample = (center + ((q14 * amp) >> 15)).clamp(0, 4095);
        let _ = half;
        *out = sample as u16;
    }
}

/// Synthesize a phase-continuous block of two arbitrary sine tones (`f1_hz`, `f2_hz`) into 12-bit DAC codes.
///
/// Updates 16-bit phase accumulators `phase1` / `phase2` (Q16 turns) for glitch-free streaming.
pub fn fill_dual_tone_block_u12(
    dst: &mut [u16],
    f1_hz: u32,
    f2_hz: u32,
    rate_hz: u32,
    phase1: &mut u32,
    phase2: &mut u32,
    amplitude: u16,
    dc_offset: u16,
) {
    if dst.is_empty() || rate_hz == 0 {
        return;
    }
    let center = (dc_offset.min(4095)) as i32;
    let max_swing = center.min(4095 - center);
    let amp = (amplitude as i32).min(max_swing);
    let inc1 = (((f1_hz as u64) << 32) / (rate_hz as u64)) as u32;
    let inc2 = (((f2_hz as u64) << 32) / (rate_hz as u64)) as u32;
    let mut p1 = *phase1;
    let mut p2 = *phase2;
    for out in dst.iter_mut() {
        let s1 = sin_q14((p1 >> 16) as u16);
        let s2 = sin_q14((p2 >> 16) as u16);
        let sum = (s1 + s2) >> 1;
        *out = (center + ((sum * amp) >> 15)).clamp(0, 4095) as u16;
        p1 = p1.wrapping_add(inc1);
        p2 = p2.wrapping_add(inc2);
    }
    *phase1 = p1;
    *phase2 = p2;
}

/// Convert a raw 12-bit ADC sample (`0..=4095`) to signed 16-bit PCM (`i16`).
///
/// - `hpf_shift == 0`: centered around `2048` (`((raw - 2048) << 4)`).
/// - `hpf_shift in 1..=10`: adaptive IIR DC tracker (`dc_est += (raw - dc_est) >> hpf_shift`).
#[inline(always)]
pub fn adc_raw12_to_pcm16(raw: u16, dc_est: &mut i32, hpf_shift: u8) -> i16 {
    let sample = (raw & 0x0FFF) as i32;
    if hpf_shift == 0 || hpf_shift > 10 {
        ((sample - 2048) << 4).clamp(-32768, 32767) as i16
    } else {
        let est = *dc_est;
        *dc_est = est + ((sample - est) >> (hpf_shift as u32));
        ((sample - est).clamp(-2048, 2047) << 4) as i16
    }
}

/// Convert a raw 12-bit ADC sample (`0..=4095`) to an 8-bit unsigned sample (`0..=255`).
#[inline(always)]
pub const fn adc_raw12_to_u8(raw: u16) -> u8 {
    ((raw & 0x0FFF) >> 4) as u8
}

/// Compute `(peak_dev_from_mid, mean_raw12)` over a slice of raw 12-bit ADC samples in pure integer math.
pub fn adc_block_metrics_u12(samples: &[u16]) -> (u16, u16) {
    if samples.is_empty() {
        return (0, 0);
    }
    let mut sum = 0u32;
    let mut min_v = 4095u16;
    let mut max_v = 0u16;
    for &s in samples {
        let v = s & 0x0FFF;
        sum += v as u32;
        if v < min_v {
            min_v = v;
        }
        if v > max_v {
            max_v = v;
        }
    }
    let count = samples.len() as u32;
    let mean = ((sum + (count >> 1)) / count) as u16;
    let p2p = max_v.saturating_sub(min_v);
    (p2p, mean)
}

/// Fixed-point Q14 Goertzel single-bin tone energy detector.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GoertzelFilter {
    coeff_q14: i32,
    s1: i32,
    s2: i32,
}

impl GoertzelFilter {
    /// Create a Goertzel filter with an explicit Q14 coefficient.
    #[inline(always)]
    pub const fn with_coeff_q14(coeff_q14: i32) -> Self {
        Self {
            coeff_q14,
            s1: 0,
            s2: 0,
        }
    }

    /// Create a Goertzel filter for `target_hz` at `sample_rate_hz`.
    #[inline(always)]
    pub const fn new(target_hz: u32, sample_rate_hz: u32) -> Self {
        Self::with_coeff_q14(goertzel_coeff_q14(target_hz, sample_rate_hz))
    }

    /// Reset internal delay state for a new sample block.
    #[inline(always)]
    pub fn reset(&mut self) {
        self.s1 = 0;
        self.s2 = 0;
    }

    /// Feed a single 16-bit signed PCM audio sample into the recurrence.
    #[inline(always)]
    pub fn push_sample(&mut self, sample: i16) {
        let x = (sample as i32) >> 6;
        let s0 = x + ((self.coeff_q14 * self.s1) >> 14) - self.s2;
        self.s2 = self.s1;
        self.s1 = s0;
    }

    /// Feed a slice of 16-bit PCM samples and return the squared magnitude energy.
    pub fn process_block(&mut self, samples: &[i16]) -> u32 {
        self.reset();
        for &s in samples {
            self.push_sample(s);
        }
        self.magnitude_squared()
    }

    /// Compute the non-negative squared magnitude power of the accumulated block strictly in 32-bit math.
    #[inline]
    pub fn magnitude_squared(&self) -> u32 {
        let mut s1 = self.s1;
        let mut s2 = self.s2;
        let mut shift = 0u32;
        while s1.unsigned_abs().max(s2.unsigned_abs()) >= 16384 {
            s1 >>= 1;
            s2 >>= 1;
            shift += 1;
        }
        let cross = ((self.coeff_q14 * s1) >> 14) * s2;
        let power = s1 * s1 + s2 * s2 - cross;
        if power <= 0 {
            0
        } else {
            let p = power as u32;
            let sh = shift << 1;
            if sh == 0 {
                p
            } else if sh >= 32 || p.leading_zeros() < sh {
                u32::MAX
            } else {
                p << sh
            }
        }
    }
}

/// Bell 202 (1200 Hz Mark / 2200 Hz Space) AFSK symbol correlator and NRZI bit slicer.
#[derive(Debug, Clone, Copy)]
pub struct Bell202Correlator {
    mark: GoertzelFilter,
    space: GoertzelFilter,
    prev_tone_is_mark: bool,
    ones_run: u8,
}

impl Bell202Correlator {
    /// Construct a Bell 202 correlator tuned for an 8000 Hz capture sample rate.
    pub const fn new_8khz() -> Self {
        Self {
            mark: GoertzelFilter::with_coeff_q14(COEFF_Q14_1200HZ_AT_8KHZ),
            space: GoertzelFilter::with_coeff_q14(COEFF_Q14_2200HZ_AT_8KHZ),
            prev_tone_is_mark: true,
            ones_run: 0,
        }
    }

    /// Construct a Bell 202 correlator for a custom sample rate in Hz.
    pub const fn new(sample_rate_hz: u32) -> Self {
        Self {
            mark: GoertzelFilter::new(1200, sample_rate_hz),
            space: GoertzelFilter::new(2200, sample_rate_hz),
            prev_tone_is_mark: true,
            ones_run: 0,
        }
    }

    /// Reset NRZI state.
    pub fn reset(&mut self) {
        self.mark.reset();
        self.space.reset();
        self.prev_tone_is_mark = true;
        self.ones_run = 0;
    }

    /// Evaluate a single symbol window of PCM samples (e.g. 6 or 7 samples at 8 kHz for 1200 baud)
    /// and return `(is_mark, mark_power, space_power)`.
    pub fn classify_symbol(&mut self, symbol_samples: &[i16]) -> (bool, u32, u32) {
        let m_pwr = self.mark.process_block(symbol_samples);
        let s_pwr = self.space.process_block(symbol_samples);
        (m_pwr >= s_pwr, m_pwr, s_pwr)
    }

    /// Decode one NRZI symbol window into an HDLC bit (`None` if this bit was a stuffed `0` after five `1`s).
    ///
    /// In AX.25 / Bell 202 NRZI:
    /// - A tone transition (Mark <-> Space) encodes a logical `0`.
    /// - No tone transition encodes a logical `1`.
    pub fn decode_nrzi_symbol(&mut self, symbol_samples: &[i16]) -> Option<bool> {
        let (is_mark, _, _) = self.classify_symbol(symbol_samples);
        let nrzi_bit = is_mark == self.prev_tone_is_mark;
        self.prev_tone_is_mark = is_mark;

        if nrzi_bit {
            self.ones_run = self.ones_run.saturating_add(1);
            Some(true)
        } else {
            let was_stuffed = self.ones_run == 5;
            self.ones_run = 0;
            if was_stuffed { None } else { Some(false) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_goertzel_discriminates_1200_vs_2200_at_8khz() {
        // 16 samples of 1200 Hz sine wave at 8000 Hz sample rate
        let tone_1200: [i16; 16] = [
            0, 13255, 15582, 5063, -9638, -16384, -9638, 5063, 15582, 13255, 0, -13255, -15582,
            -5063, 9638, 16384,
        ];
        // 16 samples of 2200 Hz sine wave at 8000 Hz sample rate
        let tone_2200: [i16; 16] = [
            0, 16182, -5063, -14598, 9638, 11585, -13255, -7438, 15582, 2563, -16384, 2563, 15582,
            -7438, -13255, 11585,
        ];

        let mut corr = Bell202Correlator::new_8khz();
        let (is_mark_1200, m1, s1) = corr.classify_symbol(&tone_1200);
        assert!(
            is_mark_1200,
            "1200 Hz must classify as Mark (m={}, s={})",
            m1, s1
        );
        assert!(m1 > s1 * 4);

        let (is_mark_2200, m2, s2) = corr.classify_symbol(&tone_2200);
        assert!(
            !is_mark_2200,
            "2200 Hz must classify as Space (m={}, s={})",
            m2, s2
        );
        assert!(s2 > m2 * 4);
    }

    #[test]
    fn test_nrzi_and_bit_unstuffing() {
        let tone_1200: [i16; 8] = [0, 13255, 15582, 5063, -9638, -16384, -9638, 5063];
        let tone_2200: [i16; 8] = [0, 16182, -5063, -14598, 9638, 11585, -13255, -7438];

        let mut corr = Bell202Correlator::new_8khz();
        // Start on Mark; staying on Mark for 5 symbols produces five 1s
        for _ in 0..5 {
            assert_eq!(corr.decode_nrzi_symbol(&tone_1200), Some(true));
        }
        // A transition to Space right after five 1s is a stuffed 0 -> returns None
        assert_eq!(corr.decode_nrzi_symbol(&tone_2200), None);
        // Next transition back to Mark is a real 0 -> returns Some(false)
        assert_eq!(corr.decode_nrzi_symbol(&tone_1200), Some(false));
    }

    #[test]
    fn test_wavetable_synthesis_shapes_and_bounds() {
        let mut buf = [0u16; 32];

        // DC level
        fill_wavetable_u12(&mut buf, 0, 1000, 1500, 50, 1);
        assert!(buf.iter().all(|&s| s == 1500));

        // Sine wave centered at 2048, amplitude 1024
        fill_wavetable_u12(&mut buf, 3, 1024, 2048, 50, 1);
        assert_eq!(buf[0], 2048);
        let (p2p, mean) = adc_block_metrics_u12(&buf);
        assert!(p2p >= 1800 && p2p <= 2200, "sine p2p={p2p}");
        assert!((1900..=2200).contains(&mean), "sine mean={mean}");
        assert!(buf.iter().all(|&s| s <= 4095));

        // Square wave 25% duty
        fill_wavetable_u12(&mut buf, 4, 1000, 2048, 25, 1);
        let highs = buf.iter().filter(|&&s| s > 2500).count();
        let lows = buf.iter().filter(|&&s| s < 1500).count();
        assert_eq!(highs, 8);
        assert_eq!(lows, 24);

        // Sawtooth ramps monotonically up
        fill_wavetable_u12(&mut buf, 5, 1000, 2048, 50, 1);
        assert!(buf[0] < buf[15] && buf[15] < buf[31]);

        // DualTone block phase continuity
        let mut ph1 = 0u32;
        let mut ph2 = 0u32;
        let mut dt = [0u16; 32];
        fill_dual_tone_block_u12(&mut dt, 697, 1209, 8000, &mut ph1, &mut ph2, 1600, 2048);
        assert!(dt.iter().all(|&s| s > 400 && s < 3700));
        assert_ne!(ph1, 0);
        assert_ne!(ph2, 0);
    }

    #[test]
    fn test_adc_pcm16_hpf_and_u8_conversion() {
        let mut dc = 2000i32;
        let mut last = 0i16;
        for _ in 0..256 {
            last = adc_raw12_to_pcm16(2100, &mut dc, 4);
        }
        assert!((dc - 2100).abs() <= 1, "dc tracker converged to {dc}");
        assert!(last.abs() < 64);
        assert_eq!(adc_raw12_to_u8(0), 0);
        assert_eq!(adc_raw12_to_u8(2048), 128);
        assert_eq!(adc_raw12_to_u8(4095), 255);
    }
}
