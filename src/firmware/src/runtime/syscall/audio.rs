//! Audio Subsystem System Call Handler (`Op::Aud`, domain `0x5`).
//!
//! Provides orthogonal, zero-overhead hardware primitives so external `.mod` / `.pkg`
//! codecs, modems (AFSK/SSTV/Codec2/FreeDV/FT8), voice recorders, synths, and analyzers
//! run in userland with `0 B` kernel codec Flash overhead:
//! - Transceiver / DAC tone & beep cues (`TONE`, `DAC_TONE`, `BEEP`)
//! - Unified hardware-paced circular ping-pong DMA streams (`RX_DMA_*` via `TIM15/ADC1/DMA1_Ch1`,
//!   `TX_DMA_*` via `TIM7/DAC1/DMA1_Ch7`, `100 Hz..=100 kHz`, raw `u16` or signed `i16` PCM)
//! - Backwards-compatible `CAP_START`/`CAP_READ`/`CAP_STOP` routed directly onto the `TIM15/ADC1`
//!   DMA engine when `audio_dma` is enabled (eliminating duplicate polled ADC code and timing jitter).
//!
//! All capture and DMA streams are arbitrated per owning `Pid` so background daemons
//! survive foreground app exits and are cleanly reaped if the owning daemon terminates.

use ::abi::Status;
#[cfg(all(feature = "audio_dma", target_arch = "arm"))]
use kern_platform_traits::audio::{AudioPa as _, pa_owner};

#[repr(C)]
struct AudOwners {
    rx_dma: u8,
    tx_dma: u8,
    rx_pa4: bool,
    uses_scratch: bool,
}

static mut OWNERS: AudOwners = AudOwners {
    rx_dma: 0,
    tx_dma: 0,
    rx_pa4: false,
    uses_scratch: false,
};

#[inline(always)]
pub(crate) fn uses_kernel_scratch() -> bool {
    let o = owners();
    o.uses_scratch && (o.rx_dma != 0 || o.tx_dma != 0)
}

#[inline(always)]
fn owners() -> &'static mut AudOwners {
    unsafe { &mut *core::ptr::addr_of_mut!(OWNERS) }
}

#[cfg(all(feature = "krx_native", feature = "audio_dma"))]
#[inline(never)]
pub(crate) fn poll_dma_wakes() {
    let rdy = py32_hal::audio_dma::ready_mask();
    if rdy == 0 {
        return;
    }
    let o = owners();
    for (bit, pid) in [(1u8, o.rx_dma), (2u8, o.tx_dma)] {
        if (rdy & bit) != 0 {
            crate::runtime::background::BgManager::notify_pid(pid, ::abi::sub::wake::AUD_DMA);
        }
    }
}

#[inline(always)]
fn conflict(owner: u8, pid: u8) -> bool {
    owner != 0 && owner != pid
}

/// Stop the channels selected by `mask` (`1 = RX/CAP`, `2 = TX_DMA`).
#[inline(never)]
fn stop_channels(mask: u8) {
    let o = owners();
    if (mask & 1) != 0 {
        o.rx_dma = 0;
        o.rx_pa4 = false;
        #[cfg(all(feature = "audio_dma", target_arch = "arm"))]
        py32_hal::audio_dma::stop_rx_dma();
        #[cfg(not(feature = "audio_dma"))]
        crate::audio_capture_mut().stop_capture();
    }
    if (mask & 2) != 0 {
        o.tx_dma = 0;
        #[cfg(all(feature = "audio_dma", target_arch = "arm"))]
        {
            py32_hal::audio_dma::stop_tx_dma();
            bsp::BspAudioPa.release(pa_owner::DAC);
        }
    }
    if o.rx_dma == 0 && o.tx_dma == 0 {
        o.uses_scratch = false;
    }
}

/// Release any capture or audio DMA streams owned by `pid`.
#[inline(never)]
pub(crate) fn release_for_pid(pid: u8) {
    if pid == 0 {
        return;
    }
    let o = owners();
    let mask = u8::from(o.rx_dma == pid) | (u8::from(o.tx_dma == pid) << 1);
    if mask != 0 {
        stop_channels(mask);
    }
}

#[cfg(feature = "audio_dma")]
fn check_dma_rate(a1: usize, default: u32) -> Result<u32, usize> {
    let rate = if a1 == 0 { default } else { a1 as u32 };
    if (py32_hal::audio_dma::AUDIO_MIN_RATE_HZ..=py32_hal::audio_dma::AUDIO_MAX_RATE_HZ)
        .contains(&rate)
    {
        Ok(rate)
    } else {
        Err(Status::InvalidArg.to_raw())
    }
}

#[inline(never)]
fn check_u16_buf(ptr: usize, count: usize, writable: bool) -> Result<usize, usize> {
    if count == 0 {
        return Ok(0);
    }
    if (ptr & 1) != 0 || !super::guest_range_valid(ptr, count * 2, writable) {
        return Err(Status::BadPtr.to_raw());
    }
    Ok(count)
}

#[cfg(all(feature = "audio_dma", target_arch = "arm"))]
fn copy_rx_samples(dst: &mut [u16], src: &[u16], signed: bool) {
    for (d, &s) in dst.iter_mut().zip(src.iter()) {
        *d = if signed {
            (((s as i32) - 2048) << 4) as i16 as u16
        } else {
            s
        };
    }
}

#[cfg(feature = "audio_dma")]
fn resolve_dma_ring(buf_ptr: usize, samples: usize) -> Result<*mut u16, usize> {
    if buf_ptr != 0 {
        check_u16_buf(buf_ptr, samples, true)?;
        Ok(buf_ptr as *mut u16)
    } else if let Some(scratch) = crate::data::arena::try_staging_buf() {
        Ok(scratch.as_mut_ptr() as *mut u16)
    } else {
        Err(Status::Busy.to_raw())
    }
}

#[cfg(all(feature = "audio_dma", target_arch = "arm"))]
#[inline(never)]
fn read_rx_dma(a1: usize, max_raw: usize, signed: bool, blocking: bool) -> usize {
    let max = match check_u16_buf(a1, max_raw, true) {
        Ok(0) => return 0,
        Ok(n) => n,
        Err(e) => return e,
    };
    let dst = unsafe { core::slice::from_raw_parts_mut(a1 as *mut u16, max) };
    let mut filled = 0usize;
    loop {
        if let Some(half) = py32_hal::audio_dma::poll_rx_half() {
            if blocking {
                bsp::Board::wdt_feed();
            }
            let take = (max - filled).min(half.len());
            copy_rx_samples(&mut dst[filled..filled + take], &half[..take], signed);
            filled += take;
            if !blocking || filled >= max {
                return filled;
            }
        } else if !blocking || bsp::BspKeyMatrix::scan_raw_mask() != 0 {
            return filled;
        }
    }
}

#[cfg(feature = "audio_dma")]
#[inline(never)]
fn start_dma_stream(a0: usize, a1: usize, a2: usize, pid: u8) -> usize {
    use ::abi::sub::aud;
    let sub = a0 as u8;
    let is_tx = sub == aud::TX_DMA_START;
    let is_cap = sub == aud::CAP_START;
    let arg = if is_cap { 4 } else { (a0 >> 8) as u8 };
    let rate_req = if is_cap { a1 as u16 as usize } else { a1 };
    let default_rate = if is_cap {
        8_000
    } else if is_tx {
        12_000
    } else {
        24_000
    };
    let buf_ptr = if is_cap { 0 } else { a2 };
    if !is_tx && arg > 17 {
        return Status::InvalidArg.to_raw();
    }
    let rate = match check_dma_rate(rate_req, default_rate) {
        Ok(r) => r,
        Err(e) => return e,
    };
    let samples = if is_tx {
        py32_hal::audio_dma::AUDIO_TX_BUF_SAMPLES
    } else {
        py32_hal::audio_dma::AUDIO_RX_BUF_SAMPLES
    };
    let ring = match resolve_dma_ring(buf_ptr, samples) {
        Ok(p) => p,
        Err(e) => return e,
    };
    let o = owners();
    let uses_pa4 = is_tx || arg == 0 || arg == 4;
    if (is_tx && (conflict(o.tx_dma, pid) || (o.rx_pa4 && conflict(o.rx_dma, pid))))
        || (!is_tx && (conflict(o.rx_dma, pid) || (uses_pa4 && conflict(o.tx_dma, pid))))
    {
        return Status::Busy.to_raw();
    }
    if uses_pa4 {
        crate::services::abort_dac_tone();
    }
    if buf_ptr == 0 {
        o.uses_scratch = true;
    }
    if is_tx {
        o.tx_dma = pid;
        #[cfg(target_arch = "arm")]
        {
            if (arg & 1) != 0 {
                bsp::BspAudioPa.claim(pa_owner::DAC);
            }
            py32_hal::audio_dma::start_tx_dma_at(
                py32_hal::rcc::sysclk_hz(),
                rate,
                (arg & 2) == 0,
                ring,
            );
        }
        #[cfg(not(target_arch = "arm"))]
        let _ = (rate, ring);
    } else {
        o.rx_dma = pid;
        o.rx_pa4 = uses_pa4;
        #[cfg(target_arch = "arm")]
        py32_hal::audio_dma::start_rx_dma_at(py32_hal::rcc::sysclk_hz(), rate, arg, ring);
        #[cfg(not(target_arch = "arm"))]
        let _ = (rate, ring);
    }
    0
}

pub unsafe fn op_aud(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::aud;
    let sub = a0 as u8;
    let pid = super::service::active_caller_pid();
    let o = owners();
    let is_rx_ctl = matches!(
        sub,
        aud::CAP_READ | aud::CAP_STOP | aud::RX_DMA_READ | aud::RX_DMA_STOP
    );
    let is_tx_ctl = matches!(sub, aud::TX_DMA_WRITE | aud::TX_DMA_STOP);
    if (is_rx_ctl && conflict(o.rx_dma, pid)) || (is_tx_ctl && conflict(o.tx_dma, pid)) {
        return Status::PermissionDenied.to_raw();
    }

    match sub {
        aud::TONE => {
            crate::services::play_tone((a0 >> 8) as u16, a1 as u16);
            0
        }
        aud::DAC_TONE => {
            crate::services::play_dac_tone((a0 >> 8) as u16, a1 as u16);
            0
        }
        aud::BEEP => {
            crate::services::play_beep(crate::services::melody::BeepType::from_u8((a0 >> 8) as u8));
            0
        }
        #[cfg(feature = "audio_dma")]
        aud::CAP_START | aud::RX_DMA_START | aud::TX_DMA_START => start_dma_stream(a0, a1, a2, pid),
        #[cfg(not(feature = "audio_dma"))]
        aud::CAP_START => {
            if conflict(o.rx_dma, pid) {
                return Status::Busy.to_raw();
            }
            crate::services::abort_dac_tone();
            if crate::audio_capture_mut().start_capture(a1 as u16).is_err() {
                return Status::IoError.to_raw();
            }
            o.rx_dma = pid;
            o.rx_pa4 = true;
            0
        }
        #[cfg(feature = "audio_dma")]
        aud::CAP_READ | aud::RX_DMA_READ => {
            let is_cap = sub == aud::CAP_READ;
            let raw = a2 as u16 as usize;
            let max_raw = if is_cap {
                raw
            } else {
                raw.min(py32_hal::audio_dma::AUDIO_RX_HALF_SAMPLES)
            };
            #[cfg(target_arch = "arm")]
            {
                read_rx_dma(a1, max_raw, is_cap || ((a0 >> 8) & 1) != 0, is_cap)
            }
            #[cfg(not(target_arch = "arm"))]
            {
                check_u16_buf(a1, max_raw, true).map_or_else(|e| e, |_| 0)
            }
        }
        #[cfg(not(feature = "audio_dma"))]
        aud::CAP_READ => {
            let max = match check_u16_buf(a1, a2 as u16 as usize, true) {
                Ok(0) => return 0,
                Ok(n) => n,
                Err(e) => return e,
            };
            let slice = unsafe { core::slice::from_raw_parts_mut(a1 as *mut i16, max) };
            crate::audio_capture_mut().read_samples(slice)
        }
        #[cfg(feature = "audio_dma")]
        aud::CAP_STOP | aud::RX_DMA_STOP | aud::TX_DMA_STOP => {
            stop_channels(if sub == aud::TX_DMA_STOP { 2 } else { 1 });
            0
        }
        #[cfg(not(feature = "audio_dma"))]
        aud::CAP_STOP => {
            stop_channels(1);
            0
        }
        #[cfg(feature = "audio_dma")]
        aud::TX_DMA_WRITE => {
            let count = match check_u16_buf(
                a1,
                (a2 as u16 as usize).min(py32_hal::audio_dma::AUDIO_TX_HALF_SAMPLES),
                false,
            ) {
                Ok(0) => return 0,
                Ok(n) => n,
                Err(e) => return e,
            };
            #[cfg(target_arch = "arm")]
            if let Some(half) = py32_hal::audio_dma::poll_tx_half() {
                let signed = ((a0 >> 8) & 1) != 0;
                let src = unsafe { core::slice::from_raw_parts(a1 as *const u16, count) };
                for (slot, &v) in half[..count].iter_mut().zip(src.iter()) {
                    *slot = if signed {
                        (((v as i16 as i32) >> 4) + 2048).clamp(0, 4095) as u16
                    } else {
                        v & 0x0FFF
                    };
                }
                half[count..].fill(py32_hal::audio_dma::DAC_MID_RAIL);
                return count;
            }
            let _ = count;
            0
        }
        _ => Status::Unsupported.to_raw(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::abi::sub::aud;

    fn reset_owners() {
        let o = owners();
        o.rx_dma = 0;
        o.tx_dma = 0;
        o.rx_pa4 = false;
        o.uses_scratch = false;
    }

    #[test]
    fn audio_dma_arbitration_and_descriptive_errors() {
        let _bg_guard = crate::runtime::background::tests::BgTestGuard::lock();
        reset_owners();

        assert_eq!(
            unsafe { op_aud((aud::RX_DMA_START as usize) | (20 << 8), 24_000, 0) },
            Status::InvalidArg.to_raw()
        );
        assert_eq!(
            unsafe { op_aud(aud::RX_DMA_START as usize, 500_000, 0) },
            Status::InvalidArg.to_raw()
        );
        assert_eq!(
            unsafe { op_aud(aud::TX_DMA_START as usize, 50, 0) },
            Status::InvalidArg.to_raw()
        );
        assert_eq!(unsafe { op_aud(0xFE, 0, 0) }, Status::Unsupported.to_raw());
        assert_eq!(
            unsafe { op_aud(aud::RX_DMA_READ as usize, 0x2000_0001, 16) },
            Status::BadPtr.to_raw()
        );

        {
            let o = owners();
            o.rx_dma = 7;
            o.rx_pa4 = true;
        }
        let slot = crate::runtime::native_runner::slot_mut();
        slot.is_loaded = true;
        slot.pid = kernel::proc::Pid(9);

        assert_eq!(
            unsafe { op_aud(aud::RX_DMA_START as usize, 24_000, 0) },
            Status::Busy.to_raw()
        );
        assert_eq!(
            unsafe { op_aud(aud::TX_DMA_START as usize, 12_000, 0) },
            Status::Busy.to_raw()
        );
        assert_eq!(
            unsafe { op_aud(aud::RX_DMA_STOP as usize, 0, 0) },
            Status::PermissionDenied.to_raw()
        );

        release_for_pid(9);
        assert_eq!(owners().rx_dma, 7);

        owners().rx_pa4 = false;
        assert_eq!(unsafe { op_aud(aud::TX_DMA_START as usize, 12_000, 0) }, 0);
        assert_eq!(owners().tx_dma, 9);

        release_for_pid(9);
        assert_eq!(owners().tx_dma, 0);
        assert_eq!(owners().rx_dma, 7);

        release_for_pid(7);
        assert_eq!(owners().rx_dma, 0);
        crate::runtime::native_runner::init_native_slot();
    }

    #[test]
    fn scratch_contention_between_audio_dma_and_wire_writes() {
        let _bg_guard = crate::runtime::background::tests::BgTestGuard::lock();
        reset_owners();
        unsafe {
            crate::services::wire::CURRENT_TRANSFER = kernel::wire::ActiveTransfer::empty();
        }
        let slot = crate::runtime::native_runner::slot_mut();
        slot.is_loaded = true;
        slot.pid = kernel::proc::Pid(4);

        // 1) Default-scratch `RX_DMA_START` claims `KERNEL_IO_SCRATCH` and blocks `try_staging_buf`.
        assert!(!uses_kernel_scratch());
        assert!(crate::data::arena::try_staging_buf().is_some());
        assert_eq!(unsafe { op_aud(aud::RX_DMA_START as usize, 12_000, 0) }, 0);
        assert!(uses_kernel_scratch());
        assert!(crate::data::arena::try_staging_buf().is_none());

        // 2) Releasing the owning PID frees `KERNEL_IO_SCRATCH` immediately.
        release_for_pid(4);
        assert!(!uses_kernel_scratch());
        assert!(crate::data::arena::try_staging_buf().is_some());

        // 3) Active RigWire `CH_DATA` write transfer blocks default-scratch `audio_dma` with `Busy`.
        unsafe {
            crate::services::wire::CURRENT_TRANSFER.active = true;
            crate::services::wire::CURRENT_TRANSFER.mode = kernel::wire::TRANSFER_MODE_WRITE;
        }
        assert_eq!(
            unsafe { op_aud(aud::RX_DMA_START as usize, 12_000, 0) },
            Status::Busy.to_raw()
        );
        assert!(!uses_kernel_scratch());

        unsafe {
            crate::services::wire::CURRENT_TRANSFER = kernel::wire::ActiveTransfer::empty();
        }
        crate::runtime::native_runner::init_native_slot();
    }
}
