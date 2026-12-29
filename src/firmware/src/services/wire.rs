//! Thin Firmware RigWire v2 Adapter.
//!
//! Delegates framing, `WireCursor`, and `CH_DATA` (`KernFS` `Fd` transfers + sector-hash sync)
//! to `kernel::wire`, routing `CH_CORE` (`wire::core`) and `CH_CONTROL` (`wire::control`).

mod control;
mod session;

use crate::hardware::SystemHardware;
use abi::Status;
use kernel::service::SerialPort;
use kernel::wire::*;

pub static mut CURRENT_TRANSFER: ActiveTransfer = ActiveTransfer::empty();
static mut NEXT_TRANSFER_ID: u16 = 0;

#[cfg(all(feature = "krx_native", not(test)))]
const ACT_RELOAD_HOME: u8 = 1 << 0;
#[cfg(all(feature = "krx_native", not(test)))]
const ACT_CLOSE_APP: u8 = 1 << 1;
#[cfg(all(feature = "krx_native", not(test)))]
const ACT_AUTOSTART_DMN: u8 = 1 << 2;
#[cfg(all(feature = "krx_native", not(test)))]
const ACT_REDRAW: u8 = 1 << 3;
#[cfg(all(feature = "krx_native", not(test)))]
static mut PENDING_ACTIONS: u8 = 0;

/// Execute deferred RigWire package reloads/reaps/daemon autostarts at top-level loop stack depth
/// (avoids stacking ~496 B of RigWire dispatch frames underneath `load_krx_into_slot` + KernFS GC).
#[inline(never)]
pub fn service_pending_actions(hw: &mut SystemHardware, dirty_render: &mut bool) {
    #[cfg(all(feature = "krx_native", not(test)))]
    {
        let acts = unsafe {
            let p = core::ptr::addr_of_mut!(PENDING_ACTIONS);
            let v = *p;
            *p = 0;
            v
        };
        if acts == 0 {
            return;
        }
        hw.wire.port.flush();
        if (acts & ACT_RELOAD_HOME) != 0 {
            hw.orchestrator.reload_dynamic_home();
            *dirty_render = true;
        } else if (acts & ACT_CLOSE_APP) != 0 {
            hw.orchestrator.force_close_stale_active_app();
            *dirty_render = true;
        }
        if (acts & ACT_AUTOSTART_DMN) != 0 {
            crate::runtime::autostart_daemons();
            *dirty_render = true;
        }
        if (acts & ACT_REDRAW) != 0 {
            *dirty_render = true;
        }
    }
    #[cfg(not(all(feature = "krx_native", not(test))))]
    let _ = (hw, dirty_render);
}

/// Returns `true` while a RigWire `CH_DATA` write transfer owns `KERNEL_IO_SCRATCH` (`staging_buf()`).
#[inline(always)]
pub fn is_write_transfer_active() -> bool {
    let t = unsafe { &*core::ptr::addr_of!(CURRENT_TRANSFER) };
    t.active && t.mode == TRANSFER_MODE_WRITE
}

#[inline(always)]
pub(super) fn require_write_auth(hw: &SystemHardware<'_>) -> Result<(), Status> {
    let s = &hw.wire.session;
    if s.require_auth_writes && !s.is_authenticated {
        Err(Status::PermissionDenied)
    } else {
        Ok(())
    }
}

struct FirmwareDataHost<'a, 'b> {
    hw: &'a mut SystemHardware<'b>,
}

#[cfg(all(feature = "krx_native", not(test)))]
#[inline(never)]
fn reap_running_pkg(hw: &SystemHardware, path: &str) {
    if hw.orchestrator.active_app_id() < crate::AppRegistry::count()
        || !crate::runtime::native_runner::active_pkg_matches(path)
    {
        return;
    }
    let bit = if path == "/apps/home.pkg" {
        ACT_RELOAD_HOME
    } else {
        ACT_CLOSE_APP
    };
    unsafe {
        *core::ptr::addr_of_mut!(PENDING_ACTIONS) |= bit;
    }
}

impl<'a, 'b> WireDataHost for FirmwareDataHost<'a, 'b> {
    fn is_authenticated(&self) -> bool {
        self.hw.wire.session.is_authenticated
    }

    fn require_write_auth(&self) -> Result<(), Status> {
        require_write_auth(self.hw)
    }

    fn is_staging_busy(&self) -> bool {
        #[cfg(all(feature = "krx_native", feature = "audio_dma"))]
        {
            crate::runtime::syscall::audio::uses_kernel_scratch()
        }
        #[cfg(not(all(feature = "krx_native", feature = "audio_dma")))]
        {
            false
        }
    }

    fn staging_buf(&mut self) -> &mut [u8; 512] {
        crate::data::arena::staging_buf()
    }

    fn commit_calib<D: kernfs::BlockDevice>(
        &mut self,
        fs: &mut kernfs::KernFS<'_, D>,
    ) -> Result<u32, Status> {
        let staging = crate::data::arena::staging_buf();
        let calib = crate::calibration_mut();
        crate::services::calibration::commit_calib_slice(calib, fs, staging)
            .map_err(|_| Status::SafetyBlocked)?;
        let _g = crate::services::AudioIrqGuard::lock();
        crate::hardware::apply_active_calibration(&mut self.hw.radio);
        self.hw.radio.set_xtal_freq_trim(calib.xtal_freq_low());
        Ok(crypto::crc::CrcEngine::crc32(staging))
    }

    fn on_write_open(&mut self, path: &str, _total_size: u32, _existed: bool) {
        #[cfg(all(feature = "krx_native", not(test)))]
        if path.starts_with("/apps/") {
            reap_running_pkg(self.hw, path);
        }
        #[cfg(not(all(feature = "krx_native", not(test))))]
        let _ = path;
    }

    fn on_path_mutated(&mut self, path: &str) {
        if path == "/sys/icons.icn" {
            #[cfg(not(test))]
            crate::runtime::syscall::display::bind_external_icon_pack(crate::kern_fs());
            #[cfg(all(feature = "krx_native", not(test)))]
            unsafe {
                *core::ptr::addr_of_mut!(PENDING_ACTIONS) |= ACT_REDRAW;
            }
            return;
        }
        if path.starts_with("/apps/") {
            #[cfg(all(feature = "krx_native", not(test)))]
            {
                let _ = crate::runtime::background::BgManager::reap_stale_inos(crate::kern_fs());
                if path.ends_with(".dmn") && crate::kern_fs().file_size(path).is_ok() {
                    unsafe {
                        *core::ptr::addr_of_mut!(PENDING_ACTIONS) |= ACT_AUTOSTART_DMN;
                    }
                }
                if self.hw.orchestrator.active_app_id() >= crate::AppRegistry::count()
                    && crate::runtime::native_runner::active_pkg_matches("/apps/home.pkg")
                {
                    unsafe {
                        *core::ptr::addr_of_mut!(PENDING_ACTIONS) |= ACT_RELOAD_HOME;
                    }
                } else {
                    reap_running_pkg(self.hw, path);
                }
            }
            #[cfg(all(not(test), not(feature = "krx_native")))]
            if self.hw.orchestrator.active_app_id() == crate::apps::APP_ID_LAUNCHER {
                crate::apps::launcher::reload_launcher(crate::kern_fs());
            } else {
                crate::apps::launcher::catalog::get_catalog().mark_dirty();
            }
            #[cfg(test)]
            crate::apps::launcher::catalog::get_catalog().mark_dirty();
        }
    }
}

#[inline(never)]
pub(super) fn dispatch_wire_hook(
    hook_id: u16,
    ch_op: u16,
    handle: ResourceHandle,
    c: &mut WireCursor<'_>,
) -> Option<Status> {
    let channel = (ch_op >> 8) as u8;
    let op = (ch_op & 0xFF) as u8;
    let out_cap = c.max_out.saturating_sub(c.pos) as u16;
    let mut args = ::abi::KrxWireHookArgs {
        domain: handle.domain,
        instance: handle.instance,
        facet: handle.facet,
        op,
        channel,
        out_cap,
        inp_ptr: c.inp.as_ptr(),
        inp_len: c.inp.len() as u16,
        out_len: 0,
        out_ptr: unsafe { c.out.as_mut_ptr().add(c.pos) },
    };
    let raw = crate::runtime::syscall::service::dispatch_kernel_hook(
        hook_id,
        op as u32,
        &raw mut args as *const (),
    )?;
    let st = Status::from_raw(raw as usize).err().unwrap_or(Status::Ok);
    if st.is_ok() {
        c.pos += (args.out_len as usize).min(out_cap as usize);
    }
    Some(st)
}

/// Main entry point for all RigWire v2 records routed from `WireEngine`.
///
/// Reuses `hw.wire.rx_buf` for whichever side (request or response) exceeds 48 bytes,
/// saving 248 bytes of Cortex-M0+ call stack across `KernFS` / calibration commits.
#[inline(never)]
pub fn dispatch_wire_record(header: &WireHeader, hw: &mut SystemHardware, now: u32) -> bool {
    const SPLIT_SCRATCH: usize = 48;
    let raw = hw.wire.current_payload(header);
    let plen = raw.len().min(MAX_PAYLOAD_LEN);
    let max_out = (hw.wire.session.negotiated_max_payload as usize).clamp(32, MAX_PAYLOAD_LEN);
    let small_req = plen <= SPLIT_SCRATCH;
    let mut scratch = core::mem::MaybeUninit::<[u8; SPLIT_SCRATCH]>::uninit();
    let scratch_ptr = scratch.as_mut_ptr() as *mut u8;
    let (inp, out, out_cap) = if small_req {
        unsafe {
            core::ptr::copy_nonoverlapping(raw.as_ptr(), scratch_ptr, plen);
        }
        let out_ptr = hw.wire.rx_payload_out_ptr();
        (
            unsafe { core::slice::from_raw_parts(scratch_ptr, plen) },
            unsafe { core::slice::from_raw_parts_mut(out_ptr, MAX_PAYLOAD_LEN) },
            max_out,
        )
    } else {
        (
            unsafe { core::slice::from_raw_parts(raw.as_ptr(), plen) },
            unsafe { core::slice::from_raw_parts_mut(scratch_ptr, SPLIT_SCRATCH) },
            max_out.min(SPLIT_SCRATCH),
        )
    };
    let mut reboot_mode = 0xFFu8;

    let res = {
        let mut c = WireCursor::new(inp, out, out_cap);
        let status_opt = match header.channel {
            CH_CORE => Some(
                session::handle_core_service(header.op, &mut c, hw, now, &mut reboot_mode)
                    .err()
                    .unwrap_or(Status::Ok),
            ),
            CH_CONTROL => {
                let _g = crate::services::AudioIrqGuard::lock();
                control::handle_control_service(header.op, &mut c, hw, now)
            }
            CH_DATA => {
                let t = unsafe { &mut *core::ptr::addr_of_mut!(CURRENT_TRANSFER) };
                let next_tid = unsafe { &mut *core::ptr::addr_of_mut!(NEXT_TRANSFER_ID) };
                #[cfg(not(test))]
                let fs = crate::kern_fs();
                #[cfg(test)]
                let fs = unsafe {
                    &mut *(hw.filesystem
                        as *mut kernfs::KernFS<
                            '_,
                            drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>,
                        >)
                };
                let mut host = FirmwareDataHost { hw };
                dispatch_data_op(header.op, &mut c, fs, t, next_tid, now, &mut host)
            }
            _ => {
                if let Some(st) = dispatch_wire_hook(
                    ::abi::hook::WIRE_CHANNEL,
                    ((header.channel as u16) << 8) | (header.op as u16),
                    ResourceHandle {
                        domain: 0,
                        instance: 0,
                        facet: 0,
                    },
                    &mut c,
                ) {
                    Some(st)
                } else {
                    return false;
                }
            }
        };
        status_opt.map(|st| (st, c.pos))
    };
    let Some((status, resp_len)) = res else {
        return false;
    };
    if !small_req && status.is_ok() {
        let n = resp_len.min(SPLIT_SCRATCH);
        unsafe {
            core::ptr::copy_nonoverlapping(scratch_ptr, hw.wire.rx_payload_out_ptr(), n);
        }
    }
    let _ = hw.wire.send_response_from_rx(header, status, resp_len);
    if reboot_mode != 0xFF {
        hw.wire.port.flush();
        kernel::power::PowerControl::reboot_with(kernel::power::RebootMode::from_u8(reboot_mode));
    }
    true
}
