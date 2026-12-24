//! Layer 2 Audio Driver: Audio Power Amplifier (LN4898), Digital Gain Tables,
//! and Hardware Tone Primitives.
//!
//! # Hardware Architecture Reality Check
//! On the Quansheng UV-K1 / K5:
//! 1. Master acoustic volume is physically controlled by the 10kΩ analog potentiometer (VOLSWA)
//!    acting as a passive voltage divider directly at the input of the LN4898 audio power amplifier.
//!    The MCU (PY32F071) has NO ADC channel connected to the potentiometer wiper.
//! 2. Firmware controls:
//!    - AUDIO_PA (PA8): Direct power gating of the LN4898 audio amplifier (<0.1µA shutdown current).
//!    - BK4829 REG_48: Digital AF Rx Gain (bits 9:4) and AF DAC Gain (bits 3:0). This sets the
//!      preamp/DAC signal amplitude BEFORE it enters the physical potentiometer knob.
//!    - BK4829 REG_70: Tone generator synthesis gain (bits 6:0, 0..=127).
//!    - BK1080 REG_05: Digital volume attenuation for the FM broadcast receiver.

use ::abi::{OWNER_KERNEL_TONE, OWNER_NONE, is_proc_owner};
use kern_platform_traits::audio::{AudioPa, VoiceAdcBackend, pa_owner};
use kern_platform_traits::time::Delay;

/// 11-step digital AF Preamp / DAC Gain curve for BK4829 REG_48.
/// Maps digital level 0..=10 to (rx_gain2: 0..=63, dac_gain: 0..=15).
/// Level 5 matches stock/DeltaFW nominal clean reference (~0 dB) into the physical volume knob;
/// levels 6..=10 provide clean headroom boost up to full-scale `(63, 15)`.
pub const VOLUME_TABLE: [(u8, u8); 11] = [
    (0, 0),   // Level 0: Muted
    (12, 4),  // Level 1: Very Quiet (-18dB)
    (20, 6),  // Level 2: Quiet (-12dB)
    (30, 9),  // Level 3: Soft (-7dB)
    (38, 11), // Level 4: Moderate (-3dB)
    (46, 13), // Level 5: Nominal Stock Reference (0dB)
    (50, 13), // Level 6: Loud (+1.5dB)
    (54, 14), // Level 7: Higher (+3dB)
    (58, 14), // Level 8: Very High (+4dB)
    (61, 15), // Level 9: Max Clean (+5dB)
    (63, 15), // Level 10: Full Boost (+6dB)
];

/// A single musical tone note or silence delay.
pub use kernel::service::ToneNote;

// ── Audio Amplifier Hardware Control ────────────────────────────────────────

/// System-side handle to the LN4898 speaker amplifier plus the digital volume level.
///
/// Power gating is arbitrated by the board-level [`AudioPa`] claim mask: this handle claims
/// and releases on behalf of the external audio path ([`pa_owner::EXT`]) and the system power
/// manager ([`Self::shutdown`]); RF receive and transceiver tones claim through the BK4829 bus
/// and the MCU DAC voice claims through its own backend, so no source can cut another one.
pub struct AudioAmplifier<P> {
    pa: P,
    volume: u8,
}

impl<P: AudioPa> AudioAmplifier<P> {
    pub const fn new(pa: P) -> Self {
        Self { pa, volume: 5 }
    }

    /// Initialize in-place on already-zeroed memory.
    pub unsafe fn init_zeroed(ptr: *mut Self, pa: P) {
        unsafe {
            core::ptr::write(core::ptr::addr_of_mut!((*ptr).pa), pa);
            (*ptr).volume = 5;
        }
    }

    pub fn init(&mut self) {
        self.shutdown();
    }

    /// Route an external audio source (`prop::AUD_PATH`, e.g. BK1080 FM) to the speaker.
    pub fn set_ext_path(&mut self, on: bool) {
        if on {
            self.pa.claim(pa_owner::EXT);
        } else {
            self.pa.release(pa_owner::EXT);
        }
    }

    /// Returns `true` while the external audio path owns the speaker.
    pub fn is_ext_path(&self) -> bool {
        self.pa.is_held_by(pa_owner::EXT)
    }

    /// Drop every owner claim and gate the amplifier off (deep sleep / headless entry).
    pub fn shutdown(&mut self) {
        self.pa.release(pa_owner::ALL);
        self.pa.set_power(false);
    }

    /// Returns `true` while any owner holds the speaker or the enable line is high.
    pub fn is_active(&self) -> bool {
        self.pa.claims() != 0 || self.pa.is_enabled()
    }

    pub fn volume(&self) -> u8 {
        self.volume
    }

    pub fn set_volume(&mut self, level: u8) {
        self.volume = level.min(10);
    }

    pub fn hardware_gain(&self) -> (u8, u8) {
        VOLUME_TABLE[self.volume as usize]
    }
}

impl<P: AudioPa + Default> Default for AudioAmplifier<P> {
    fn default() -> Self {
        Self::new(P::default())
    }
}

// ── Continuous Audio Input & ADC Sampling Driver ───────────────────────────

/// Portable Continuous Audio Input & ADC Sampling Driver.
///
/// Delegates MCU ADC/DAC register access to `VoiceAdcBackend + Delay` while owning:
/// - Baseline 8-sample DC offset pre-calibration
/// - Adaptive 64-sample IIR DC-removal high-pass filter (`dc_bias += (raw - dc_bias) >> 6`)
/// - 12-bit centered to 16-bit PCM scaling and non-blocking abort polling every 64 samples
pub struct AudioCaptureDriver<B> {
    backend: B,
    active: bool,
    owner_pid: u8,
    period_us: u16,
    dc_bias_est: i32,
}

impl<B: VoiceAdcBackend + Delay> AudioCaptureDriver<B> {
    pub const fn new(backend: B) -> Self {
        Self {
            backend,
            active: false,
            owner_pid: OWNER_NONE,
            period_us: 0,
            dc_bias_est: 0,
        }
    }

    /// Start legacy voice capture owned by kernel (`OWNER_KERNEL_TONE`).
    pub fn start_capture(&mut self, rate_hz: u16) -> Result<(), ()> {
        self.start_capture_for_pid(rate_hz, OWNER_KERNEL_TONE)
    }

    /// Start legacy voice capture scoped to caller `pid` (`1..=254` or `OWNER_KERNEL_TONE`).
    /// Fails with `Err(())` if another live process currently holds voice capture.
    pub fn start_capture_for_pid(&mut self, rate_hz: u16, pid: u8) -> Result<(), ()> {
        let norm = if pid == OWNER_NONE {
            OWNER_KERNEL_TONE
        } else {
            pid
        };
        if self.active {
            if self.owner_pid == norm {
                return Ok(());
            }
            return Err(());
        }

        self.backend.begin_voice_bias();

        // Calibrate baseline DC bias: average 8 initial conversions
        let mut sum: i32 = 0;
        for _ in 0..8 {
            sum += self.backend.read_voice_sample();
        }

        let rate = if rate_hz == 0 {
            8000
        } else {
            rate_hz.clamp(1000, 24000)
        };
        self.period_us = (1_000_000 / (rate as u32)).max(10) as u16;
        self.dc_bias_est = sum >> 3;
        self.active = true;
        self.owner_pid = norm;
        Ok(())
    }

    /// Non-blocking single-sample capture with adaptive 64-sample IIR DC-removal filter.
    #[inline(always)]
    pub fn read_sample_nonblocking(&mut self) -> Option<i16> {
        if !self.active {
            return None;
        }
        let raw = self.backend.read_voice_sample();
        self.dc_bias_est += (raw - self.dc_bias_est) >> 6;
        let centered = raw - self.dc_bias_est;
        Some((centered << 4).clamp(-32768, 32767) as i16)
    }

    pub fn read_samples(&mut self, out_samples: &mut [i16]) -> usize {
        if !self.active || out_samples.is_empty() {
            return 0;
        }

        self.backend.select_voice_channel();
        let period_us = self.period_us as u32;

        for (i, sample) in out_samples.iter_mut().enumerate() {
            if (i & 0x0F) == 0 && i > 0 && self.backend.should_abort() {
                return i;
            }

            if let Some(s) = self.read_sample_nonblocking() {
                *sample = s;
            }

            self.backend.delay_us(period_us);
        }

        out_samples.len()
    }

    /// Stop legacy voice capture unconditionally (kernel scope).
    pub fn stop_capture(&mut self) {
        self.stop_capture_forced();
    }

    /// Stop legacy voice capture only if `pid` owns it (`true` if stopped or already idle, `false` if held by another).
    pub fn stop_capture_for_pid(&mut self, pid: u8) -> bool {
        if !self.active {
            return true;
        }
        if self.owner_pid == pid {
            self.stop_capture_forced();
            true
        } else {
            false
        }
    }

    /// Unconditionally stop voice capture and clear owner PID (used by kernel abort & PID reaping).
    pub fn stop_capture_forced(&mut self) {
        if !self.active {
            self.owner_pid = OWNER_NONE;
            return;
        }
        self.backend.end_voice_bias();
        self.active = false;
        self.owner_pid = OWNER_NONE;
    }

    #[inline(always)]
    pub fn is_capturing(&self) -> bool {
        self.active
    }

    #[inline(always)]
    pub fn owner_pid(&self) -> u8 {
        if self.active {
            self.owner_pid
        } else {
            OWNER_NONE
        }
    }

    /// Returns `true` if a userland process (`1..=254`) currently owns voice capture.
    #[inline(always)]
    pub fn is_proc_owned(&self) -> bool {
        self.active && is_proc_owner(self.owner_pid)
    }
}

impl<B: VoiceAdcBackend + Delay + Default> Default for AudioCaptureDriver<B> {
    fn default() -> Self {
        Self::new(B::default())
    }
}

impl<B: VoiceAdcBackend + Delay> kern_platform_traits::audio::AudioCapture
    for AudioCaptureDriver<B>
{
    fn start_capture(&mut self, rate_hz: u16) -> Result<(), ()> {
        Self::start_capture(self, rate_hz)
    }

    fn read_samples(&mut self, out: &mut [i16]) -> usize {
        Self::read_samples(self, out)
    }

    fn stop_capture(&mut self) {
        Self::stop_capture(self);
    }

    fn is_capturing(&self) -> bool {
        Self::is_capturing(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn releasing_one_owner_never_cuts_another() {
        let mut pa = MockPa::default();
        pa.claim(pa_owner::RX);
        pa.claim(pa_owner::DAC);
        pa.release(pa_owner::DAC);
        assert!(pa.on, "RX audio must survive DAC tone release");
        pa.claim(pa_owner::TONE);
        pa.release(pa_owner::TONE);
        assert!(pa.on, "RX audio must survive tone teardown");
        pa.release(pa_owner::RX);
        assert!(!pa.on);
        assert_eq!(pa.claims(), 0);
    }

    #[test]
    fn ext_path_survives_rx_mute_and_shutdown_clears_all() {
        let mut amp = AudioAmplifier::new(MockPa::default());
        amp.set_ext_path(true);
        amp.pa.claim(pa_owner::RX);
        amp.pa.release(pa_owner::RX);
        assert!(amp.is_ext_path() && amp.pa.on);
        amp.shutdown();
        assert!(!amp.is_active());
    }

    #[derive(Default)]
    struct MockVoiceAdc {
        bias_on: bool,
        abort: bool,
    }

    impl VoiceAdcBackend for MockVoiceAdc {
        fn begin_voice_bias(&mut self) {
            self.bias_on = true;
        }
        fn select_voice_channel(&mut self) {}
        fn read_voice_sample(&mut self) -> i32 {
            2048
        }
        fn end_voice_bias(&mut self) {
            self.bias_on = false;
        }
        fn should_abort(&self) -> bool {
            self.abort
        }
    }

    impl Delay for MockVoiceAdc {
        fn delay_us(&mut self, _us: u32) {}
        fn delay_ms(&mut self, _ms: u32) {}
    }

    #[test]
    fn audio_capture_enforces_pid_ownership_and_forced_reap() {
        let mut cap = AudioCaptureDriver::new(MockVoiceAdc::default());
        assert_eq!(cap.owner_pid(), OWNER_NONE);
        assert!(cap.start_capture_for_pid(8000, 4).is_ok());
        assert!(cap.is_capturing());
        assert!(cap.is_proc_owned());
        assert_eq!(cap.owner_pid(), 4);
        assert!(cap.backend.bias_on);

        // Competing PID 7 cannot hijack PID 4's active voice capture.
        assert!(cap.start_capture_for_pid(8000, 7).is_err());
        assert!(!cap.stop_capture_for_pid(7));
        assert!(cap.is_capturing());

        // Owner PID 4 stops cleanly and clears bias.
        assert!(cap.stop_capture_for_pid(4));
        assert!(!cap.is_capturing());
        assert_eq!(cap.owner_pid(), OWNER_NONE);
        assert!(!cap.backend.bias_on);

        // Forced reap clears any active owner.
        assert!(cap.start_capture_for_pid(8000, 9).is_ok());
        cap.stop_capture_forced();
        assert!(!cap.is_capturing());
        assert_eq!(cap.owner_pid(), OWNER_NONE);
    }
}
