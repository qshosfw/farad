//! KRX Audio (`Op::Aud`), ADC (`Op::Adc`), and DAC (`Op::Dac`) System Call Handlers.
//!
//! Thin declarative dispatch layer: validates guest buffers via `GuestBounds`, extracts the
//! active caller PID via `active_caller_pid()`, and delegates to `AudioCaptureDriver` and
//! `AnalogController`.

use ::abi::{AdcConfig, AdcStatus, Cap, DacConfig, DacStatus, OWNER_NONE, Status, adc, aud, dac};
use kern_platform_traits::audio::AudioPa;

use super::{active_caller_pid, guest_range_valid, has_cap, ptr_ref, ptr_ref_mut, ptr_slice_mut};

/// Zero-cost speaker PA handle bridging hardware `BspAudioPa` on target and a mock in host tests.
struct SysAudioPa;

impl AudioPa for SysAudioPa {
    #[inline(always)]
    fn set_power(&mut self, on: bool) {
        #[cfg(not(test))]
        bsp::BspAudioPa.set_power(on);
        #[cfg(test)]
        let _ = on;
    }

    #[inline(always)]
    fn is_enabled(&self) -> bool {
        #[cfg(not(test))]
        {
            bsp::BspAudioPa.is_enabled()
        }
        #[cfg(test)]
        false
    }

    #[inline(always)]
    fn claims(&self) -> u8 {
        #[cfg(not(test))]
        {
            bsp::BspAudioPa.claims()
        }
        #[cfg(test)]
        0
    }

    #[inline(always)]
    fn set_claims(&mut self, mask: u8) {
        #[cfg(not(test))]
        bsp::BspAudioPa.set_claims(mask);
        #[cfg(test)]
        let _ = mask;
    }
}

#[inline(always)]
fn now_ms() -> u32 {
    #[cfg(not(test))]
    {
        py32_hal::delay::millis()
    }
    #[cfg(test)]
    0
}

// ── Legacy Audio Operations (`Op::Aud = 0x50`) ──────────────────────────────

pub unsafe fn op_aud(a0: usize, a1: usize, a2: usize) -> usize {
    let sub = a0 as u8;
    let pid = active_caller_pid();
    match sub {
        aud::TONE => {
            let freq = (a0 >> 8) as u16;
            let dur = a1 as u16;
            crate::services::play_tone(freq, dur);
            0
        }
        aud::CAP_START => {
            let rate = if a1 == 0 { 8000 } else { a1 as u16 };
            let norm_pid = if pid == OWNER_NONE { ::abi::OWNER_KERNEL_TONE } else { pid };
            if crate::analog_ref().adc_owner_pid() != OWNER_NONE
                && crate::analog_ref().adc_owner_pid() != norm_pid
            {
                return Status::Busy.to_raw();
            }
            if crate::analog_ref().dac_owner_pid() != OWNER_NONE
                && crate::analog_ref().dac_owner_pid() != norm_pid
            {
                return Status::Busy.to_raw();
            }
            let mut pa = SysAudioPa;
            match crate::audio_capture_mut().start_capture_for_pid(rate, norm_pid) {
                Ok(()) => {
                    let _ = crate::analog_mut().bind_legacy_voice_pid(norm_pid, rate);
                    pa.claim(kern_platform_traits::audio::pa_owner::DAC);
                    0
                }
                Err(()) => Status::Busy.to_raw(),
            }
        }
        aud::CAP_READ => {
            let max_samples = a2.min(128);
            if max_samples == 0 {
                return 0;
            }
            let byte_len = max_samples * 2;
            if (a1 & 1) != 0 {
                return Status::InvalidArg.to_raw();
            }
            let Some(_dst_bytes) = (unsafe { ptr_slice_mut(a1 as *mut u8, byte_len) }) else {
                return Status::InvalidArg.to_raw();
            };
            let mut tmp = [0i16; 128];
            let n = crate::audio_capture_mut().read_samples(&mut tmp[..max_samples]);
            unsafe {
                core::ptr::copy_nonoverlapping(tmp.as_ptr(), a1 as *mut i16, n);
            }
            n
        }
        aud::CAP_STOP => {
            let mut pa = SysAudioPa;
            let norm_pid = if pid == OWNER_NONE { ::abi::OWNER_KERNEL_TONE } else { pid };
            if !crate::audio_capture_mut().stop_capture_for_pid(norm_pid) {
                return Status::Busy.to_raw();
            }
            let _ = crate::analog_mut().unbind_legacy_voice_pid(norm_pid);
            if crate::analog_ref().dac_owner_pid() == OWNER_NONE {
                pa.release(kern_platform_traits::audio::pa_owner::DAC);
            }
            0
        }
        aud::DAC_TONE => {
            let freq = (a0 >> 8) as u16;
            let dur = a1 as u16;
            crate::services::play_dac_tone_for_pid(pid, freq, dur);
            0
        }
        aud::BEEP => {
            let beep_type = (a0 >> 8) as u8;
            crate::services::play_beep(crate::services::melody::BeepType::from_u8(beep_type));
            0
        }
        _ => Status::Unsupported.to_raw(),
    }
}

// ── Orthogonal ADC Operations (`Op::Adc = 0x51`, `[AudioCapture]`) ──────────

pub unsafe fn op_adc(a0: usize, a1: usize, a2: usize) -> usize {
    let sub = a0 as u8;
    let pid = active_caller_pid();
    let raw_periph = has_cap(Cap::RawPeripheral);
    let mut pa = SysAudioPa;

    match sub {
        adc::START => {
            let Some(cfg) = (unsafe { ptr_ref::<AdcConfig>(a1 as *const AdcConfig) }) else {
                return Status::InvalidArg.to_raw();
            };
            let legacy_owner = crate::audio_capture_ref().owner_pid();
            match crate::analog_mut().adc_start(cfg, pid, raw_periph, legacy_owner, &mut pa) {
                Ok(()) => 0,
                Err(st) => st.to_raw(),
            }
        }
        adc::READ => {
            let max_samples = a2.min(crate::analog::MAX_ADC_CHUNK_SAMPLES);
            if max_samples == 0 {
                return 0;
            }
            let fmt_bytes = ::abi::AdcFormat::from_u8(crate::analog_ref().adc_format())
                .map_or(2, |f| f.bytes_per_sample());
            let byte_len = max_samples.saturating_mul(fmt_bytes);
            if !guest_range_valid(a1, byte_len, true) {
                return Status::InvalidArg.to_raw();
            }
            let dst = unsafe { core::slice::from_raw_parts_mut(a1 as *mut u8, byte_len) };
            let mut legacy = bsp::BspVoiceAdc;
            match crate::analog_mut().adc_read(dst, max_samples, pid, &mut legacy) {
                Ok(n) => n,
                Err(st) => st.to_raw(),
            }
        }
        adc::SAMPLE => {
            let ch = (a1 & 0xFF) as u8;
            let raw_ch = ((a1 >> 8) & 0xFF) as u8;
            let st_code = ((a1 >> 16) & 0xFF) as u8;
            let oversample = ((a1 >> 24) & 0x07) as u8;
            match crate::analog_mut().adc_sample(ch, raw_ch, st_code, oversample, pid, raw_periph) {
                Ok(val) => val as usize,
                Err(st) => st.to_raw(),
            }
        }
        adc::STOP => {
            let force = (a1 & 1) != 0;
            if force && !raw_periph {
                return Status::PermissionDenied.to_raw();
            }
            let owner = if force { OWNER_NONE } else { pid };
            match crate::analog_mut().adc_stop(owner, &mut pa) {
                Ok(()) => 0,
                Err(st) => st.to_raw(),
            }
        }
        adc::STATUS => {
            let clear_wd = (a0 & 0x100) != 0;
            let Some(out) = (unsafe { ptr_ref_mut::<AdcStatus>(a1 as *mut AdcStatus) }) else {
                return Status::InvalidArg.to_raw();
            };
            *out = crate::analog_mut().adc_status(clear_wd);
            0
        }
        adc::COMP => {
            let id = ((a0 >> 8) & 0xFF) as u8;
            let enable = ((a0 >> 16) & 1) != 0;
            let hyst = (a1 & 0x03) as u8;
            let vref = ((a1 >> 8) & 0x03) as u8;
            match crate::analog_mut().adc_comp(id, enable, hyst, vref, raw_periph) {
                Ok(out) => usize::from(out),
                Err(st) => st.to_raw(),
            }
        }
        _ => Status::Unsupported.to_raw(),
    }
}

// ── Orthogonal DAC Operations (`Op::Dac = 0x52`, `[AudioOutput]`) ───────────

pub unsafe fn op_dac(a0: usize, a1: usize, a2: usize) -> usize {
    let sub = a0 as u8;
    let pid = active_caller_pid();
    let now = now_ms();
    let mut pa = SysAudioPa;

    match sub {
        dac::PLAY => {
            let Some(cfg) = (unsafe { ptr_ref::<DacConfig>(a1 as *const DacConfig) }) else {
                return Status::InvalidArg.to_raw();
            };
            let mut custom_buf = [0u16; crate::analog::MAX_DAC_SAMPLES];
            let mut custom_len = 0usize;
            if cfg.samples_ptr != 0 && cfg.samples_len >= 2 {
                let n = (cfg.samples_len as usize).min(crate::analog::MAX_DAC_SAMPLES);
                let byte_len = n * 2;
                if (cfg.samples_ptr & 1) != 0
                    || !guest_range_valid(cfg.samples_ptr as usize, byte_len, false)
                {
                    return Status::InvalidArg.to_raw();
                }
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        cfg.samples_ptr as usize as *const u16,
                        custom_buf.as_mut_ptr(),
                        n,
                    );
                }
                custom_len = n;
            }
            match crate::analog_mut().dac_play(cfg, &custom_buf[..custom_len], pid, now, &mut pa) {
                Ok(()) => 0,
                Err(st) => st.to_raw(),
            }
        }
        dac::WRITE => {
            let count = (((a0 >> 8) & 0xFF) as usize).min(crate::analog::MAX_DAC_SAMPLES);
            if count == 0 {
                return Status::InvalidArg.to_raw();
            }
            let byte_len = count * 2;
            if (a1 & 1) != 0 || !guest_range_valid(a1, byte_len, false) {
                return Status::InvalidArg.to_raw();
            }
            let mut buf = [0u16; crate::analog::MAX_DAC_SAMPLES];
            unsafe {
                core::ptr::copy_nonoverlapping(a1 as *const u16, buf.as_mut_ptr(), count);
            }
            match crate::analog_mut().dac_write(&buf[..count], a2 as u32, pid, &mut pa) {
                Ok(n) => n,
                Err(st) => st.to_raw(),
            }
        }
        dac::TUNE => {
            let freq_hz = a1 as u32;
            let dc_offset = (a2 & 0xFFFF) as u16;
            let amplitude = ((a2 >> 16) & 0xFFFF) as u16;
            match crate::analog_mut().dac_tune(freq_hz, dc_offset, amplitude, pid, now, &mut pa) {
                Ok(()) => 0,
                Err(st) => st.to_raw(),
            }
        }
        dac::PARK => {
            if a1 != 0 {
                let _ =
                    crate::analog_mut().dac_tune(0, (a1 & 0xFFFF) as u16, 0, pid, now, &mut pa);
            }
            match crate::analog_mut().dac_park(pid, &mut pa) {
                Ok(()) => 0,
                Err(st) => st.to_raw(),
            }
        }
        dac::STOP => match crate::analog_mut().dac_stop(pid, &mut pa) {
            Ok(()) => 0,
            Err(st) => st.to_raw(),
        },
        dac::STATUS => {
            let Some(out) = (unsafe { ptr_ref_mut::<DacStatus>(a1 as *mut DacStatus) }) else {
                return Status::InvalidArg.to_raw();
            };
            *out = crate::analog_ref().dac_status(now);
            0
        }
        dac::CAPS => crate::analog_ref().dac_caps() as usize,
        _ => Status::Unsupported.to_raw(),
    }
}
