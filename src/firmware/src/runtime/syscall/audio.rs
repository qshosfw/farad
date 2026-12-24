//! Audio, DAC Waveform Synthesis & Dynamic ADC System Call Handlers (`Op::Aud`, `Op::Adc`, `Op::Dac`, domain `0x5`).

use ::abi::{
    AdcChannel, AdcConfig, AdcMode, AdcSampleTime, AdcStatus, Cap, DacConfig, DacStatus, DacWave,
    Status,
    adc_flag,
    sub::{adc, aud, dac},
};
use drivers::analog::{DAC_MAX_CUSTOM_SAMPLES, encode_adc_sample};

#[cfg(not(test))]
#[inline(always)]
fn board_pa() -> bsp::BspAudioPa {
    bsp::BspAudioPa
}

#[cfg(test)]
#[derive(Default)]
struct HostNoopPa {
    on: bool,
    mask: u8,
}

#[cfg(test)]
impl kern_platform_traits::audio::AudioPa for HostNoopPa {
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

#[cfg(test)]
#[inline(always)]
fn board_pa() -> HostNoopPa {
    HostNoopPa::default()
}

#[inline(always)]
fn sync_sysclk() {
    #[cfg(target_arch = "arm")]
    crate::analog_mut().set_sysclk_hz(py32_hal::rcc::sysclk_hz());
}

#[inline(always)]
fn now_ms() -> u32 {
    #[cfg(target_arch = "arm")]
    {
        py32_hal::delay::millis()
    }
    #[cfg(not(target_arch = "arm"))]
    {
        0
    }
}

#[inline(always)]
fn abort_legacy_dac_seq() {
    #[cfg(not(test))]
    crate::radio_state().dac_seq.abort(&mut crate::services::melody::DacVoice {
        dac: bsp::BspDacTone,
        pa: bsp::BspAudioPa,
        led: bsp::set_status_led,
        capture_busy: false,
    });
    #[cfg(test)]
    {
        let seq = &mut crate::radio_state().dac_seq;
        let _ = seq;
    }
}

/// Legacy audio operations (`Op::Aud`, `0x50`). Preserves exact ABI compatibility for existing `.pkg`
/// apps (`fmradio`, `foxhunt`, `clock`, `scripts`, `thermo`, `settings`, `bench`) while enforcing
/// least-privilege capabilities (`Cap::AudioCapture` on `CAP_*`).
pub unsafe fn op_aud(a0: usize, a1: usize, a2: usize) -> usize {
    match a0 as u8 {
        aud::TONE => {
            crate::services::play_tone((a0 >> 8) as u16, a1 as u16);
            0
        }
        aud::DAC_TONE => {
            crate::services::play_dac_tone_for_pid(
                super::active_caller_pid(),
                (a0 >> 8) as u16,
                a1 as u16,
            );
            0
        }
        aud::BEEP => {
            crate::services::play_beep(crate::services::melody::BeepType::from_u8((a0 >> 8) as u8));
            0
        }
        aud::CAP_START => {
            if !super::has_cap(Cap::AudioCapture) {
                return Status::PermissionDenied.to_raw();
            }
            let pid = super::active_caller_pid();
            let mut pa = board_pa();
            let analog = crate::analog_mut();
            if analog.start_legacy_voice_capture(pid, true, &mut pa).is_err() {
                return Status::Busy.to_raw();
            }
            if crate::audio_capture_mut().start_capture(a1 as u16).is_err() {
                analog.stop_legacy_voice_capture(&mut pa);
                Status::Busy.to_raw()
            } else {
                0
            }
        }
        aud::CAP_READ => {
            if !super::has_cap(Cap::AudioCapture) {
                return Status::PermissionDenied.to_raw();
            }
            let max = a2 as u16 as usize;
            if (a1 & 1) == 0
                && let Some(bytes) = unsafe { super::ptr_slice_mut(a1 as *mut u8, max * 2) }
            {
                let slice =
                    unsafe { core::slice::from_raw_parts_mut(bytes.as_mut_ptr() as *mut i16, max) };
                crate::audio_capture_mut().read_samples(slice)
            } else {
                0
            }
        }
        aud::CAP_STOP => {
            if !super::has_cap(Cap::AudioCapture) {
                return Status::PermissionDenied.to_raw();
            }
            let mut pa = board_pa();
            crate::audio_capture_mut().stop_capture();
            crate::analog_mut().stop_legacy_voice_capture(&mut pa);
            0
        }
        _ => Status::Unsupported.to_raw(),
    }
}

/// Dynamic `ADC1` capture, channel/speed selection, watchdog & comparator ABI (`Op::Adc`, `0x51`, `[AudioCapture]`).
#[inline(never)]
pub unsafe fn op_adc(a0: usize, a1: usize, a2: usize) -> usize {
    sync_sysclk();
    let pid = super::active_caller_pid();
    let caps = crate::runtime::native_runner::active_native_caps();
    let mut pa = board_pa();

    match a0 as u8 {
        adc::START => unsafe { adc_start_impl(pid, caps.raw(), a1, &mut pa) },
        adc::READ => unsafe { adc_read_impl(pid, a1, a2, &mut pa) },
        adc::STOP => adc_stop_impl(pid, a1 != 0 && caps.contains(Cap::RawPeripheral), &mut pa),
        adc::SAMPLE => adc_sample_impl(pid, caps.raw(), a0, a1),
        adc::STATUS => unsafe { adc_status_impl(a0, a1) },
        adc::WATCHDOG => adc_watchdog_impl(caps, a0, a1),
        adc::COMP => adc_comp_impl(caps, a0, a1),
        adc::CAPS => adc_caps_impl(),
        _ => Status::Unsupported.to_raw(),
    }
}

#[inline(never)]
unsafe fn adc_start_impl<P: kern_platform_traits::audio::AudioPa>(
    pid: u8,
    caller_caps: u32,
    cfg_ptr: usize,
    pa: &mut P,
) -> usize {
    let Some(cfg) = (unsafe { super::ptr_ref::<AdcConfig>(cfg_ptr as *const AdcConfig) }) else {
        return Status::BadPtr.to_raw();
    };
    if crate::audio_capture_mut().is_capturing() {
        crate::audio_capture_mut().stop_capture();
    }
    match crate::analog_mut().adc_start(pid, caller_caps, cfg, pa) {
        Ok(_) => Status::Ok.to_raw(),
        Err(err) => err.status.to_raw(),
    }
}

#[inline(never)]
unsafe fn adc_read_impl<P: kern_platform_traits::audio::AudioPa>(
    pid: u8,
    dst_ptr: usize,
    dst_len: usize,
    _pa: &mut P,
) -> usize {
    let max = (dst_len as u16) as usize;
    let Some(dst) = (unsafe { super::ptr_slice_mut(dst_ptr as *mut u8, max) }) else {
        return 0;
    };
    if dst.is_empty() {
        return 0;
    }

    let analog = crate::analog_mut();
    let mode = analog.adc_mode();
    if mode == AdcMode::Idle as u8 {
        return 0;
    }
    if analog.adc_owner_pid() != 0 && analog.adc_owner_pid() != pid && pid != 0 {
        return 0;
    }

    let enc = analog.adc_enc();
    let hpf = analog.adc_hpf_shift();
    let mut written = 0usize;

    #[cfg(target_arch = "arm")]
    if mode == AdcMode::DmaStream as u8 {
        while written < dst.len() {
            let Some(half) = py32_hal::audio_dma::poll_rx_half() else {
                break;
            };
            analog.note_rx_block(half);
            let dc_est = analog.adc_dc_est_mut();
            for &raw in half.iter() {
                if written >= dst.len() {
                    break;
                }
                written += encode_adc_sample(raw, enc, dc_est, hpf, &mut dst[written..]);
            }
        }
        return written;
    }

    if mode == AdcMode::Polled as u8 || mode == AdcMode::Watchdog as u8 {
        let hw_ch = analog.adc_hw_channel();
        let st = analog.adc_sample_time();
        let raw = analog.adc.read_channel_raw(hw_ch, st);
        let dc_est = analog.adc_dc_est_mut();
        written = encode_adc_sample(raw, enc, dc_est, hpf, dst);
    }
    written
}

#[inline(never)]
fn adc_stop_impl<P: kern_platform_traits::audio::AudioPa>(pid: u8, force: bool, pa: &mut P) -> usize {
    crate::audio_capture_mut().stop_capture();
    match crate::analog_mut().adc_stop(pid, force, pa) {
        Ok(()) => Status::Ok.to_raw(),
        Err(_) => Status::Busy.to_raw(),
    }
}

#[inline(never)]
fn adc_sample_impl(pid: u8, caller_caps: u32, a0: usize, a1: usize) -> usize {
    let Some(ch) = AdcChannel::from_u8((a0 >> 8) as u8) else {
        return usize::MAX;
    };
    let raw_ch = (a0 >> 16) as u8;
    let Some(st) = AdcSampleTime::from_u8((a1 & 0xFF) as u8) else {
        return usize::MAX;
    };
    let oversample = ((a1 >> 8) & 0xFF) as u8;
    match crate::analog_mut().adc_single_shot(pid, caller_caps, ch, raw_ch, st, oversample) {
        Ok(raw) => raw as usize,
        Err(_) => usize::MAX,
    }
}

#[inline(never)]
unsafe fn adc_status_impl(a0: usize, out_ptr: usize) -> usize {
    let Some(out) = (unsafe { super::ptr_ref_mut::<AdcStatus>(out_ptr as *mut AdcStatus) }) else {
        return Status::BadPtr.to_raw();
    };
    let clear_wd = ((a0 >> 8) & 1) != 0;
    let analog = crate::analog_mut();
    *out = analog.adc_status();
    if clear_wd {
        analog.clear_watchdog_flag();
    }
    Status::Ok.to_raw()
}

#[inline(never)]
fn adc_watchdog_impl(caps: ::abi::CapabilitySet, a0: usize, a1: usize) -> usize {
    if !caps.contains(Cap::RawPeripheral) {
        return Status::PermissionDenied.to_raw();
    }
    let channel = ((a0 >> 8) & 0x1F) as u8;
    let low = (a1 & 0x0FFF) as u16;
    let high = ((a1 >> 16) & 0x0FFF) as u16;
    let enable = ((a1 >> 31) & 1) != 0;
    crate::analog_mut().adc.arm_watchdog(channel, low, high, enable);
    Status::Ok.to_raw()
}

#[inline(never)]
fn adc_comp_impl(caps: ::abi::CapabilitySet, a0: usize, a1: usize) -> usize {
    if !caps.contains(Cap::RawPeripheral) {
        return Status::PermissionDenied.to_raw();
    }
    let comp_id = (a0 >> 8) as u8;
    let enable = (a1 & 1) != 0;
    let hyst = ((a1 >> 8) & 0x03) as u8;
    let vref = ((a1 >> 16) & 0x03) as u8;
    match crate::analog_mut().comparator_ctl(comp_id, enable, hyst, vref) {
        Some(out) => usize::from(out),
        None => usize::MAX,
    }
}

#[inline(never)]
fn adc_caps_impl() -> usize {
    // bit0=DMA, bit1=Polled, bit2=SingleShot, bit3=Watchdog, bit4=Comp, bit5=InternalSensors, bit6=ExtSafePin, bit7=DynamicRate
    0xFFusize
}

/// Full-control `DAC1` waveform synthesis, DC bias & circular DMA streaming ABI (`Op::Dac`, `0x52`, `[AudioOutput]`).
#[inline(never)]
pub unsafe fn op_dac(a0: usize, a1: usize, a2: usize) -> usize {
    sync_sysclk();
    let pid = super::active_caller_pid();
    let caps = crate::runtime::native_runner::active_native_caps();
    let mut pa = board_pa();

    match a0 as u8 {
        dac::PLAY => unsafe { dac_play_impl(pid, a1, a2, &mut pa) },
        dac::WRITE => unsafe { dac_write_impl(pid, a0, a1, a2, &mut pa) },
        dac::RETUNE => dac_retune_impl(pid, a1, a2),
        dac::PARK => match crate::analog_mut().dac_park(pid) {
            Ok(()) => Status::Ok.to_raw(),
            Err(err) => err.status.to_raw(),
        },
        dac::STOP => {
            abort_legacy_dac_seq();
            #[cfg(not(test))]
            bsp::set_status_led(bsp::StatusLed::Off);
            match crate::analog_mut().dac_stop(pid, &mut pa) {
                Ok(()) => Status::Ok.to_raw(),
                Err(err) => err.status.to_raw(),
            }
        }
        dac::STATUS => unsafe { dac_status_impl(a1) },
        dac::CAPS => {
            let _ = caps;
            crate::analog_mut().dac.hw_caps() as usize
        }
        _ => Status::Unsupported.to_raw(),
    }
}

#[inline(never)]
unsafe fn dac_play_impl<P: kern_platform_traits::audio::AudioPa>(
    pid: u8,
    cfg_ptr: usize,
    custom_packed: usize,
    pa: &mut P,
) -> usize {
    let Some(cfg) = (unsafe { super::ptr_ref::<DacConfig>(cfg_ptr as *const DacConfig) }) else {
        return Status::BadPtr.to_raw();
    };
    let mut custom_buf = [0u16; DAC_MAX_CUSTOM_SAMPLES];
    let custom_slice: &[u16] = if cfg.wave == DacWave::Wavetable as u8 && custom_packed != 0 {
        let ptr = (custom_packed & 0xFFFF) as usize;
        let raw_len = ((custom_packed >> 16) & 0xFFFF) as usize;
        let len = raw_len.min(DAC_MAX_CUSTOM_SAMPLES);
        if len == 0 || (ptr & 1) != 0 {
            return Status::InvalidArg.to_raw();
        }
        let Some(bytes) = (unsafe { super::ptr_slice(ptr as *const u8, len * 2) }) else {
            return Status::BadPtr.to_raw();
        };
        for i in 0..len {
            custom_buf[i] = u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]);
        }
        &custom_buf[..len]
    } else {
        &[]
    };

    match crate::analog_mut().dac_play(pid, cfg, custom_slice, pa) {
        Ok(()) => {
            if cfg.duration_ms > 0 {
                let now = now_ms();
                crate::analog_mut().arm_dac_duration_ms(cfg.duration_ms, now);
            }
            Status::Ok.to_raw()
        }
        Err(err) => err.status.to_raw(),
    }
}

#[inline(never)]
unsafe fn dac_write_impl<P: kern_platform_traits::audio::AudioPa>(
    pid: u8,
    a0: usize,
    ptr: usize,
    rate_hz: usize,
    pa: &mut P,
) -> usize {
    let count = ((a0 >> 8) & 0xFF) as usize;
    if count == 0 || count > DAC_MAX_CUSTOM_SAMPLES || (ptr & 1) != 0 {
        return Status::InvalidArg.to_raw();
    }
    let Some(bytes) = (unsafe { super::ptr_slice(ptr as *const u8, count * 2) }) else {
        return Status::BadPtr.to_raw();
    };
    let mut buf = [0u16; DAC_MAX_CUSTOM_SAMPLES];
    for i in 0..count {
        buf[i] = u16::from_le_bytes([bytes[i * 2], bytes[i * 2 + 1]]);
    }
    match crate::analog_mut().dac_write_code(pid, &buf[..count], rate_hz as u32, pa) {
        Ok(written) => written,
        Err(err) => err.status.to_raw(),
    }
}

#[inline(never)]
fn dac_retune_impl(pid: u8, freq_hz: usize, amp_dc: usize) -> usize {
    let amp = (amp_dc & 0xFFFF) as u16;
    let dc = ((amp_dc >> 16) & 0x0FFF) as u16;
    match crate::analog_mut().dac_retune(pid, freq_hz as u32, amp, dc) {
        Ok(()) => Status::Ok.to_raw(),
        Err(err) => err.status.to_raw(),
    }
}

#[inline(never)]
unsafe fn dac_status_impl(out_ptr: usize) -> usize {
    let Some(out) = (unsafe { super::ptr_ref_mut::<DacStatus>(out_ptr as *mut DacStatus) }) else {
        return Status::BadPtr.to_raw();
    };
    *out = crate::analog_mut().dac_status();
    Status::Ok.to_raw()
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::abi::{CapabilitySet, Op};

    #[test]
    fn aud_cap_ops_enforce_audio_capture_capability() {
        crate::runtime::native_runner::init_native_slot();
        let slot = crate::runtime::native_runner::slot_mut();
        slot.is_loaded = true;
        slot.pid = kernel::proc::Pid(4);
        slot.caps = CapabilitySet::empty().with(Cap::AudioOutput);

        let mut buf = [0i16; 8];
        let start_rc = unsafe { op_aud(aud::CAP_START as usize, 10500, 0) };
        let read_rc = unsafe { op_aud(aud::CAP_READ as usize, buf.as_mut_ptr() as usize, buf.len()) };
        let stop_rc = unsafe { op_aud(aud::CAP_STOP as usize, 0, 0) };
        assert_eq!(start_rc, Status::PermissionDenied.to_raw());
        assert_eq!(read_rc, Status::PermissionDenied.to_raw());
        assert_eq!(stop_rc, Status::PermissionDenied.to_raw());

        // Grant AudioCapture -> CAP_START + CAP_STOP succeed cleanly
        slot.caps = CapabilitySet::empty().with(Cap::AudioCapture);
        assert_eq!(unsafe { op_aud(aud::CAP_START as usize, 10500, 0) }, 0);
        assert_eq!(unsafe { op_aud(aud::CAP_STOP as usize, 0, 0) }, 0);
        crate::runtime::native_runner::init_native_slot();
    }

    #[test]
    fn op_dac_and_op_adc_end_to_end_syscall_abi() {
        crate::runtime::native_runner::init_native_slot();
        let slot = crate::runtime::native_runner::slot_mut();
        slot.is_loaded = true;
        slot.pid = kernel::proc::Pid(6);
        slot.caps = CapabilitySet::ALL;
        let api = &super::super::NATIVE_API_TABLE;

        // 1. Play sine wave via Op::Dac::PLAY
        let cfg = DacConfig::tone(DacWave::Sine, 1000, 1200, 200);
        assert_eq!(api.dac_play(&cfg, &[]), 0);
        let mut st = DacStatus {
            size: 0,
            mode: 0,
            wave: 0,
            freq_hz: 0,
            rate_hz: 0,
            owner_pid: 0,
            duty_pct: 0,
            flags: 0,
            pending_conflict: 0,
            dc_offset: 0,
            amplitude: 0,
            hw_caps: 0,
            underruns: 0,
            last_dor: 0,
            reserved: 0,
        };
        assert!(api.dac_status(&mut st));
        assert_eq!(st.owner_pid, 6);
        assert_eq!(st.wave, DacWave::Sine as u8);
        assert_ne!(api.dac_caps(), 0);
        assert_eq!(api.dac_park(), 0);
        assert_eq!(api.dac_stop(), 0);

        // 2. Sample VBAT & read AdcStatus via Op::Adc
        let vbat = api.adc_sample(AdcChannel::Vbat as u8, 0, AdcSampleTime::Slow239_5 as u8, 4);
        assert!((0..=4095).contains(&vbat));
        let mut ast = AdcStatus {
            size: 0,
            active: 0,
            channel: 0,
            rate_hz: 0,
            blocks_done: 0,
            overruns: 0,
            last_raw: 0,
            peak: 0,
            mean_mv: 0,
            owner_pid: 0,
            owner_mode: 0,
            flags: 0,
            last_err: 0,
            vdda_mv: 0,
            temp_deci_c: 0,
            reserved: 0,
        };
        assert!(api.adc_status(&mut ast, false));
        assert_eq!(ast.vdda_mv, 3300);
        assert_ne!(api.adc_caps(), 0);

        // 3. Start Polled ADC capture and read encoded bytes
        let mut acfg = AdcConfig::new(AdcChannel::Vbat);
        acfg.flags = adc_flag::HPF;
        assert_eq!(api.adc_start(&acfg), 0);
        let mut out = [0u8; 8];
        let n = api.adc_read(&mut out);
        assert_eq!(n, 2);
        assert_eq!(api.adc_stop(false), 0);

        // 4. Ext channel denied without RawPeripheral
        slot.caps = CapabilitySet::empty().with(Cap::AudioCapture);
        let mut ext_cfg = AdcConfig::new(AdcChannel::Ext);
        ext_cfg.raw_channel = 9;
        assert_eq!(api.adc_start(&ext_cfg), Status::PermissionDenied.to_raw());
        assert_eq!(
            unsafe { api.invoke(Op::Adc, adc::COMP as usize, 0, 0) },
            Status::PermissionDenied.to_raw()
        );

        crate::runtime::native_runner::init_native_slot();
    }
}
