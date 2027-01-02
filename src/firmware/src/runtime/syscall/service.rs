//! Unified System, Property/Telemetry, Process & IPC System Call Handlers
//! (`Op::Sys*` 0x0, `Op::Proc*` 0x1, `Op::Ipc` 0x2).
//!
//! `op_sys_prop` (`0x00..=0xFE`) serves as the single scalar state/telemetry/control bus
//! shared across KRX packages (`kern_call`) and RigWire (`services::wire`).

mod ipc;
mod prop;

pub use ipc::{op_ipc, restore_ipc_nav, take_ipc_nav_slice};
pub use prop::{live_prop_get, live_prop_set, op_sys_prop, set_flashlight, set_keypad_locked};

#[cfg(feature = "passcode")]
use super::slice_or_empty;
use super::{parse_str, ptr_ref_mut, ptr_slice, ptr_slice_mut};
use kernel::proc::abi::{
    KRX_QS1_INVALID, KRX_QS1_UNVERIFIED, KRX_SYS_INFO_FLAG_CALIB_VALID, KRX_SYS_INFO_FLAG_HAS_CERT,
    KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT, KRX_SYS_INFO_FLAG_RDP_PROTECTED, KrxProcInfo, KrxSysInfo,
};
pub use kernel::proc::service_registry::ServiceRegistry;

pub static mut SERVICE_REGISTRY: ServiceRegistry<6> = ServiceRegistry::new();

static mut PENDING_LAUNCH: utils::format::InlineStr<31> = utils::format::InlineStr::new();
static mut PENDING_LAUNCH_ARG: u32 = 0;

pub fn take_pending_launch() -> Option<(&'static str, u32)> {
    unsafe {
        let p = &mut *core::ptr::addr_of_mut!(PENDING_LAUNCH);
        if p.is_empty() {
            return None;
        }
        let s = core::str::from_utf8_unchecked(core::slice::from_raw_parts(
            p.buf.as_ptr(),
            p.len().min(31),
        ));
        let arg = *core::ptr::addr_of!(PENDING_LAUNCH_ARG);
        p.clear();
        *core::ptr::addr_of_mut!(PENDING_LAUNCH_ARG) = 0;
        Some((s, arg))
    }
}

pub fn service_registry_mut() -> &'static mut ServiceRegistry<6> {
    unsafe { &mut *core::ptr::addr_of_mut!(SERVICE_REGISTRY) }
}

/// Re-entrancy guard preventing recursive `SVC_SWAP` demand-wake while `swap.dmn` is waking.
static mut SWAP_WAKE_ACTIVE: bool = false;
/// Tracks whether any `SWAP_OP_PUT` has stored state this boot (avoids pointless cold-boot
/// demand-wakes of `swap.dmn` for `SWAP_OP_GET` before anything has been hibernated).
static mut SWAP_EVER_PUT: bool = false;

#[inline(always)]
pub(crate) fn is_swap_wake_active() -> bool {
    unsafe { *core::ptr::addr_of!(SWAP_WAKE_ACTIVE) }
}

/// Cold demand-wake path for parked Zone A services (kept out-of-line so `dispatch_kernel_hook`
/// preserves a minimal stack frame on Cortex-M0+).
#[cfg(all(feature = "krx_native", not(test)))]
#[inline(always)]
fn wake_and_peek_hook(hook_id: u16, op: u32) -> Option<(kernel::proc::Pid, usize)> {
    let is_swap = hook_id == ::abi::SVC_SWAP;
    if super::super::loader::is_loader_active()
        || (is_swap
            && (is_swap_wake_active()
                || (op == ::abi::SWAP_OP_GET && !unsafe { *core::ptr::addr_of!(SWAP_EVER_PUT) })))
        || kernel::sys::SystemDiagnostics::stack_margin_bytes() < 960
    {
        return None;
    }
    let ino = super::super::background::BgManager::take_parked_hook(hook_id);
    if ino == 0 {
        return None;
    }
    if is_swap {
        unsafe { *core::ptr::addr_of_mut!(SWAP_WAKE_ACTIVE) = true };
    }
    super::super::loader::wake_parked_ino(ino);
    match service_registry_mut().peek_entry(hook_id) {
        Some(e) => Some(e),
        None => {
            if is_swap {
                unsafe { *core::ptr::addr_of_mut!(SWAP_WAKE_ACTIVE) = false };
            }
            super::super::background::BgManager::park_hook(hook_id, ino);
            None
        }
    }
}

/// Zero-overhead kernel hook dispatch over the unified `ServiceRegistry`, with transparent
/// demand-wake for parked Zone A services whose code was evicted while their state is in `SVC_SWAP`.
/// Returns `None` immediately if no resident or parked driver/module registered `hook_id`.
#[inline(never)]
pub fn dispatch_kernel_hook(hook_id: u16, op: u32, param: *const ()) -> Option<u32> {
    #[cfg(feature = "krx_native")]
    {
        let (pid, cb) = match service_registry_mut().peek_entry(hook_id) {
            Some(e) => e,
            None => {
                #[cfg(not(test))]
                {
                    wake_and_peek_hook(hook_id, op)?
                }
                #[cfg(test)]
                return None;
            }
        };
        let res = super::super::background::BgManager::invoke_hook_pid(pid, cb, op, param);
        if hook_id == ::abi::SVC_SWAP {
            if op == ::abi::SWAP_OP_PUT && res == Some(0) {
                unsafe { *core::ptr::addr_of_mut!(SWAP_EVER_PUT) = true };
            }
            if is_swap_wake_active() {
                if super::super::background::BgManager::has_borrowed_p1()
                    && super::super::native_runner::slot_ref().is_loaded
                {
                    super::super::background::BgManager::release_borrowed_p1();
                }
                unsafe { *core::ptr::addr_of_mut!(SWAP_WAKE_ACTIVE) = false };
            }
        }
        res
    }
    #[cfg(not(feature = "krx_native"))]
    {
        let _ = (hook_id, op, param);
        None
    }
}

pub fn active_caller_pid() -> u8 {
    if let Some(bg) = super::super::background::BgManager::active_bg_slot() {
        return bg.pid.0;
    }
    let slot = super::super::native_runner::slot_ref();
    if slot.is_loaded && slot.pid.0 != 0 {
        slot.pid.0
    } else {
        for p in &crate::orchestrator::proc_table().slots {
            if p.state == kernel::proc::ProcState::Running {
                return p.pid.0;
            }
        }
        1
    }
}

pub(super) fn post_sys_event(target: u8, command: u8, arg: u16) {
    crate::system::enqueue_event(kernel::event::Event::Sys(kernel::ipc::SysEvent {
        target,
        command,
        arg,
    }));
}

#[inline(always)]
pub(crate) fn post_shortcut(sc: crate::apps::Shortcut) {
    let ev: kernel::ipc::SysEvent = sc.into();
    post_sys_event(ev.target, ev.command, ev.arg);
}

pub(super) fn active_slot_scan(target: u8) -> (u8, Option<&'static kernel::proc::Pcb>) {
    let mut count = 0u8;
    for slot in crate::orchestrator::proc_table().slots.iter() {
        if !matches!(
            slot.state,
            kernel::proc::ProcState::Dormant | kernel::proc::ProcState::Dead
        ) {
            if count == target {
                return (count, Some(slot));
            }
            count += 1;
        }
    }
    (count, None)
}

#[inline(never)]
fn copy_cstr(dst: &mut [u8], src: &[u8]) {
    let n = src.len().min(dst.len().saturating_sub(1));
    unsafe { core::ptr::copy_nonoverlapping(src.as_ptr(), dst.as_mut_ptr(), n) };
}

#[inline(never)]
unsafe fn fill_sys_info(out_info: *mut KrxSysInfo) -> usize {
    let Some(out) = (unsafe { ptr_ref_mut(out_info) }) else {
        return 1;
    };
    unsafe { core::ptr::write_bytes(out as *mut KrxSysInfo, 0, 1) };

    out.flash_kb = bsp::sysinfo::SystemInfo::flash_size_kb();
    out.sram_kb = bsp::BOARD_SPEC.sram_kb;
    if bsp::uid::is_mcu_read_protected() {
        out.flags |= KRX_SYS_INFO_FLAG_RDP_PROTECTED;
    }
    if crate::calibration_mut().is_valid() {
        out.flags |= KRX_SYS_INFO_FLAG_CALIB_VALID;
    }
    // Compile-time constant hardware capability flags (zero runtime branching / Flash overhead).
    const HW_CAP_FLAGS: u16 = {
        use kern_platform_traits::caps::{IoCaps, RfCaps};
        let caps = bsp::BOARD_SPEC.hw_caps;
        (if caps.has_io(IoCaps::TORCH) {
            KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT
        } else {
            0
        }) | (if caps.has_io(IoCaps::RGB_BACKLIGHT) {
            kernel::proc::abi::KRX_SYS_INFO_FLAG_HAS_RGB_BL
        } else {
            0
        }) | (if caps.has_io(IoCaps::SOFT_POWER_OFF) {
            kernel::proc::abi::KRX_SYS_INFO_FLAG_HAS_SOFT_PWR
        } else {
            0
        }) | (if caps.has_io(IoCaps::GNSS) {
            kernel::proc::abi::KRX_SYS_INFO_FLAG_HAS_GNSS
        } else {
            0
        }) | (if caps.has_rf(RfCaps::HF_RX) {
            kernel::proc::abi::KRX_SYS_INFO_FLAG_HAS_SI4732
        } else {
            0
        }) | (if caps.has_io(IoCaps::WIRELESS_LINK) {
            kernel::proc::abi::KRX_SYS_INFO_FLAG_HAS_BLUETOOTH
        } else {
            0
        }) | (if caps.has_io(IoCaps::SIDE_KEY_3) {
            kernel::proc::abi::KRX_SYS_INFO_FLAG_HAS_SIDE3
        } else {
            0
        })
    };
    out.flags |= HW_CAP_FLAGS;
    let model = crate::services::config().system.model_str().as_bytes();
    bsp::uid::fill_device_identity(&mut out.mac, &mut out.serial);
    out.mcu_uid = bsp::uid::read_mcu_uid();

    let meta = &crate::build_info::FW_METADATA;
    out.fw_major = meta.version_major;
    out.fw_minor = meta.version_minor;
    out.fw_patch = meta.version_patch;
    out.target_id = meta.target_id;

    copy_cstr(&mut out.model, model);
    copy_cstr(&mut out.mcu, bsp::BOARD_SPEC.mcu_name.as_bytes());
    copy_cstr(
        &mut out.boot_ver,
        bsp::uid::bootloader_version_str().as_bytes(),
    );
    copy_cstr(&mut out.git_hash, crate::build_info::GIT_HASH.as_bytes());
    copy_cstr(
        &mut out.build_date,
        crate::build_info::BUILD_DATE.as_bytes(),
    );

    if let Some(cert) = bsp::sysinfo::SystemInfo::factory_cert_slice() {
        out.flags |= KRX_SYS_INFO_FLAG_HAS_CERT;
        if let Some(qs1) = bsp::uid::extract_qs1_slice(cert) {
            out.qs1_status = KRX_QS1_UNVERIFIED;
            out.qs1_len = qs1.len() as u8;
            copy_cstr(&mut out.qs1, qs1);
        } else {
            out.qs1_status = KRX_QS1_INVALID;
        }
    }
    0
}

fn post_event_id(event_id: u32) -> usize {
    let ev = kernel::ipc::SysEvent {
        target: (event_id >> 16) as u8,
        command: (event_id & 0xFF) as u8,
        arg: ((event_id >> 8) & 0xFF) as u16,
    };
    usize::from(!crate::services::post_event(ev))
}

#[cfg_attr(feature = "passcode", inline(never))]
unsafe fn dispatch_sys_sec(sub: u8, a1: usize, a2: usize) -> usize {
    #[cfg(not(feature = "passcode"))]
    {
        let _ = (sub, a1, a2);
        return if sub == ::abi::sub::sys_sec::STATUS {
            0
        } else {
            1
        };
    }
    #[cfg(feature = "passcode")]
    {
        use crate::security::vault::{
            SecVault, VAULT_FLAG_ARMED, VAULT_FLAG_DIGITS_ONLY, VAULT_FLAG_EXPOSE_LEN,
            VAULT_FLAG_LOCK_BOOT, VAULT_FLAG_STEALTH, commit_next, read_active,
        };
        use ::abi::{SEC_FLAG_AVAILABLE, sub::sys_sec};
        let cur = read_active()
            .map(|(v, _)| v)
            .unwrap_or_else(SecVault::empty);
        match sub {
            sys_sec::STATUS => {
                let is_set = u32::from(cur.is_armed());
                let exp = u32::from((cur.flags & VAULT_FLAG_EXPOSE_LEN) != 0);
                let stl = u32::from((cur.flags & VAULT_FLAG_STEALTH) != 0);
                let dig = u32::from((cur.flags & VAULT_FLAG_DIGITS_ONLY) != 0);
                let plen = (cur.reserved[0] as u32) & 0x1F;
                (SEC_FLAG_AVAILABLE
                    | is_set
                    | (exp << 1)
                    | (stl << 2)
                    | (dig << 3)
                    | (plen << 8)
                    | ((cur.max_tries.max(1) as u32) << 16)
                    | ((cur.failed_attempts as u32) << 24)) as usize
            }
            sys_sec::SET_OPTS => {
                let mut next = cur;
                let opt = (a1 as u8) & 0x0E;
                next.flags = (next.flags & (VAULT_FLAG_ARMED | VAULT_FLAG_LOCK_BOOT))
                    | if (opt & (1 << 1)) != 0 {
                        VAULT_FLAG_EXPOSE_LEN
                    } else {
                        0
                    }
                    | if (opt & (1 << 2)) != 0 {
                        VAULT_FLAG_STEALTH
                    } else {
                        0
                    }
                    | if (opt & (1 << 3)) != 0 {
                        VAULT_FLAG_DIGITS_ONLY
                    } else {
                        0
                    };
                let mt = ((a1 >> 8) as u8).clamp(3, 10);
                next.max_tries = mt;
                usize::from(commit_next(next).is_err())
            }
            sys_sec::VERIFY => {
                let pin = unsafe { slice_or_empty(a1 as *const u8, (a2 as u8) as usize) };
                let uid = bsp::uid::read_mcu_uid();
                if cur.verify_pin(&uid, pin) {
                    if cur.failed_attempts > 0 {
                        let mut next = cur;
                        next.failed_attempts = 0;
                        let _ = commit_next(next);
                    }
                    let ps = unsafe { &mut *core::ptr::addr_of_mut!(crate::PASSCODE_STATE) };
                    ps.unlock();
                    let _ = crate::security::sync_filesystem_security(
                        crate::services::storage_mut(),
                        ps,
                    );
                    0
                } else {
                    let mut next = cur;
                    next.failed_attempts = next.failed_attempts.saturating_add(1);
                    let _ = commit_next(next);
                    if next.failed_attempts >= next.max_tries.max(1) {
                        2
                    } else {
                        1
                    }
                }
            }
            sys_sec::SET => {
                let len = (a2 & 0xFF).min(16);
                let pin = unsafe { slice_or_empty(a1 as *const u8, len) };
                let mut next = cur;
                let opt = ((a2 >> 16) as u8) & 0x0E;
                next.flags = if (opt & (1 << 1)) != 0 {
                    VAULT_FLAG_EXPOSE_LEN
                } else {
                    0
                } | if (opt & (1 << 2)) != 0 {
                    VAULT_FLAG_STEALTH
                } else {
                    0
                } | if (opt & (1 << 3)) != 0 {
                    VAULT_FLAG_DIGITS_ONLY
                } else {
                    0
                };
                next.max_tries = ((a2 >> 24) as u8).clamp(3, 10);
                next.failed_attempts = 0;
                if len >= 3 {
                    let uid = bsp::uid::read_mcu_uid();
                    let Some(mac) = crate::security::vault::compute_fs_mod_mac(
                        crate::services::storage_mut(),
                        &uid,
                    ) else {
                        return 1;
                    };
                    let t = bsp::time::micros().to_le_bytes();
                    for i in 0..16 {
                        next.salt[i] = uid[i % 12] ^ t[i & 3] ^ (next.mono_counter as u8);
                    }
                    next.mod_mac = mac;
                    next.pin_verifier = SecVault::derive_pin_verifier(&uid, &next.salt, pin);
                    next.reserved[0] = len as u8;
                    next.flags |= VAULT_FLAG_ARMED | VAULT_FLAG_LOCK_BOOT;
                } else if len == 0 {
                    next.reserved[0] = 0;
                    next.pin_verifier = [0; 32];
                } else {
                    return 1;
                }
                usize::from(commit_next(next).is_err())
            }
            _ => 1,
        }
    }
}

pub unsafe fn op_sys_query(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::sys_query;
    match a0 as u8 {
        sys_query::INFO => unsafe { fill_sys_info(a1 as *mut KrxSysInfo) },
        sys_query::DEVICE_UID => {
            let Some(dst) = (unsafe { ptr_slice_mut(a1 as *mut u8, 12) }) else {
                return 1;
            };
            dst.copy_from_slice(&bsp::uid::read_mcu_uid());
            0
        }
        sys_query::RTC_GET => crate::services::rtc::now_unix(bsp::time::millis()) as usize,
        sys_query::CRC32 => {
            let Some(s) = (unsafe { ptr_slice(a1 as *const u8, (a2 as u16) as usize) }) else {
                return 0;
            };
            crypto::crc::CrcEngine::crc32(s) as usize
        }
        sys_query::RTC_SET => {
            if !super::has_cap(::abi::Cap::RealTimeClock) {
                return 1;
            }
            let ok = crate::services::rtc::sync_clock(
                a1 as u32,
                bsp::time::millis(),
                kernel::service::rtc::TimeSource::Manual,
            );
            usize::from(!ok)
        }
        sys_query::FLUSH | sys_query::RELOAD | sys_query::RESET => {
            let sub = a0 as u8;
            if sub == sys_query::RESET && !super::has_cap(::abi::Cap::Preferences) {
                return 1;
            }
            let cfg = crate::services::config_mut();
            let st = crate::services::storage_mut();
            match sub {
                sys_query::FLUSH => usize::from(cfg.flush_dirty(st).is_err()),
                sys_query::RELOAD => {
                    cfg.reload_from_storage(st);
                    #[cfg(not(test))]
                    crate::services::lang::reload_os(st, &cfg.system);
                    0
                }
                _ => usize::from(cfg.reset_all_to_defaults(st).is_err()),
            }
        }
        _ => 1,
    }
}

pub unsafe fn op_sys_ctl(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::sys_ctl;
    match a0 as u8 {
        sys_ctl::DELAY_MS => {
            let mut rem = a1 as u32;
            while rem > 0 {
                let step = rem.min(8);
                bsp::Board::wdt_feed();
                crate::kern_hw().backlight.tick(step as u16);
                bsp::time::delay_ms(step);
                rem -= step;
            }
            0
        }
        sys_ctl::DELAY_US => {
            bsp::time::delay_us(a1 as u32);
            0
        }
        sys_ctl::EVENT => {
            if ((a0 >> 8) & 0xFF) == 0 {
                post_event_id(a1 as u32)
            } else {
                let len = (a1 >> 16) as u8;
                let b0 = if len > 0 {
                    unsafe { ptr_slice(a2 as *const u8, 1) }.map_or(0, |s| s[0] as u32)
                } else {
                    0
                };
                let topic = a1 as u16;
                post_event_id(((topic & 0xFF) as u32) | (b0 << 8) | (((topic >> 8) as u32) << 16))
            }
        }
        sys_ctl::REBOOT => {
            if !super::has_cap(::abi::Cap::PowerManage) {
                return ::abi::Status::PermissionDenied.to_raw();
            }
            kernel::power::PowerControl::reboot_with(kernel::power::RebootMode::from_u8(a1 as u8));
        }
        _ => ::abi::Status::Unsupported.to_raw(),
    }
}

pub unsafe fn op_sys_div(a0: usize, a1: usize, a2: usize) -> usize {
    let (q, r) = bsp::div::udivmod(a0 as u32, a1 as u32);
    if let Some(dst) = unsafe { ptr_ref_mut(a2 as *mut u32) } {
        *dst = r;
    }
    q as usize
}

pub unsafe fn op_sys_sec(a0: usize, a1: usize, a2: usize) -> usize {
    unsafe { dispatch_sys_sec(a0 as u8, a1, a2) }
}

// ── Lean Process, Service & Execution Dispatch (`Op::ProcCtl`, `Op::ProcExec`) ──

#[inline(never)]
unsafe fn fill_proc_info(index: u8, out_info: *mut KrxProcInfo) -> usize {
    let Some(info) = (unsafe { ptr_ref_mut(out_info) }) else {
        return 1;
    };
    let (_, Some(slot)) = active_slot_scan(index) else {
        return 1;
    };
    unsafe {
        core::ptr::write_bytes(info as *mut KrxProcInfo, 0, 1);
        info.pid = slot.pid.0;
        info.app_id = slot.app_id;
        info.state = slot.state as u8;
        info.priority = slot.priority as u8;
        info.memory_bytes = slot.mem_bytes;
        let src = slot.name.as_bytes();
        let len = src.len().min(info.name.len());
        core::ptr::copy_nonoverlapping(src.as_ptr(), info.name.as_mut_ptr(), len);
        info.exec_type = slot.exec_type as u8;

        let is_core = crate::orchestrator::is_protected_core_pcb(slot);
        let mut pflags = if is_core {
            kernel::proc::abi::KRX_PROC_FLAG_PERSISTENT
        } else {
            kernel::proc::abi::KRX_PROC_FLAG_KILLABLE
        };
        if slot.state == kernel::proc::ProcState::Suspended {
            pflags |= kernel::proc::abi::KRX_PROC_FLAG_SUSPENDED;
        } else if slot.state == kernel::proc::ProcState::Running {
            pflags |= kernel::proc::abi::KRX_PROC_FLAG_FOREGROUND;
        }
        if crate::orchestrator::lease_manager().has_owner(slot.pid) {
            pflags |= kernel::proc::abi::KRX_PROC_FLAG_HAS_LEASE;
        }
        info.flags = pflags;
        info.stack_watermark = slot.health.stack_watermark_bytes();
        info.page_faults = slot.health.page_faults.min(255) as u8;
        info.fault_count = slot.health.faults;
    }
    0
}

#[inline(never)]
unsafe fn op_proc_kill_or_launch(is_kill: bool, target: u8, a1: usize, start_arg: u32) -> usize {
    if !super::has_cap(::abi::Cap::TaskControl) {
        return 2;
    }
    if is_kill {
        let is_fg = crate::orchestrator::proc_table()
            .find(kernel::proc::Pid(target))
            .is_some_and(|p| p.state == kernel::proc::ProcState::Running);
        if !crate::orchestrator::reap_pid_resources(target) {
            return 1;
        }
        if is_fg {
            post_shortcut(crate::apps::Shortcut::CloseApp);
        }
        return 0;
    }
    let plen = target as usize;
    if plen == 0 {
        crate::orchestrator::sink_modal_keys();
        post_shortcut(crate::apps::Shortcut::CloseApp);
        return 0;
    }
    if plen > 31 {
        return 1;
    }
    let Some(path) = (unsafe { parse_str(a1 as *const u8, plen) }) else {
        return 1;
    };
    if !path.starts_with("/apps/") {
        return 1;
    }
    #[cfg(feature = "krx_native")]
    if !super::super::loader::is_bg_pkg_path(path) {
        let caller = super::super::native_runner::active_pkg_path();
        if !caller.is_empty() && caller != path && caller != "/apps/home.pkg" {
            let nav = take_ipc_nav_slice();
            crate::orchestrator::push_krx_return(caller, nav);
        }
    }
    crate::orchestrator::sink_modal_keys();
    unsafe {
        (*core::ptr::addr_of_mut!(PENDING_LAUNCH)).set(path);
        *core::ptr::addr_of_mut!(PENDING_LAUNCH_ARG) = start_arg;
    }
    post_shortcut(crate::apps::Shortcut::LaunchPendingPkg);
    0
}

pub unsafe fn op_proc_ctl(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::proc_ctl;
    use kernel::proc::Pid;

    let sub = a0 as u8;
    let target = (a0 >> 8) as u8;
    match sub {
        proc_ctl::INFO => unsafe { fill_proc_info(target, a1 as *mut KrxProcInfo) },
        proc_ctl::FIND => {
            if let Some(name_str) = unsafe { parse_str(a1 as *const u8, (target as usize).min(16)) }
                && let Some(pcb) = crate::orchestrator::proc_table_mut().find_by_name(name_str)
            {
                return pcb.pid.0 as usize;
            }
            0
        }
        proc_ctl::SVC_REG | proc_ctl::SVC_RES | proc_ctl::SVC_REL => {
            let iface = (a0 >> 8) as u16;
            let reg = service_registry_mut();
            match sub {
                proc_ctl::SVC_REG => usize::from(!reg.register(
                    iface,
                    a1 as u16,
                    Pid(active_caller_pid()),
                    a2,
                    false,
                )),
                // Call service: invoke provider `iface` with `(op = a1, param = a2)` on the caller's
                // stack under the provider's GOT and caps. `usize::MAX` = no provider registered,
                // so SDK calls into optional services (e.g. `notifyd`) degrade to a no-op.
                proc_ctl::SVC_RES => dispatch_kernel_hook(iface, a1 as u32, a2 as *const ())
                    .map_or(usize::MAX, |r| r as usize),
                _ => usize::from(!reg.release(iface)),
            }
        }
        proc_ctl::KILL | proc_ctl::LAUNCH_PKG => unsafe {
            op_proc_kill_or_launch(sub == proc_ctl::KILL, target, a1, a2 as u32)
        },
        proc_ctl::WAIT_MASK => {
            let pid = Pid(active_caller_pid());
            usize::from(!super::super::background::BgManager::set_wait_mask(
                pid, target, a1 as u16,
            ))
        }
        _ => 1,
    }
}

pub unsafe fn op_proc_exec(a0: usize, a1: usize, a2: usize) -> usize {
    #[cfg(feature = "krx_paged")]
    {
        if a0 as u8 == ::abi::sub::proc_exec::PAGED_FAULT {
            super::super::native_runner::krx_page_fault(a1 as u16, a2 as u16)
        } else {
            0
        }
    }
    #[cfg(not(feature = "krx_paged"))]
    {
        let _ = (a0, a1, a2);
        0
    }
}

/// Dedicated handoff kind for 16 B caller `NavFrame` bookmarks (isolated from `HANDOFF_REQ`/`RES`).
pub const HANDOFF_KIND_NAV: u8 = 0x4E; // 'N'

#[cfg(test)]
mod tests {
    use super::*;
    use ::abi::{Cap, CapabilitySet, Op, sub};

    #[test]
    fn proc_ctl_launch_pkg_bounds_and_prefix() {
        let _ = take_pending_launch();
        crate::runtime::native_runner::init_native_slot();
        let slot = crate::runtime::native_runner::slot_mut();
        slot.is_loaded = true;
        slot.caps = CapabilitySet::empty().with(Cap::TaskControl);

        // Empty path closes the current app gracefully (returns 0 without queuing a pending launch).
        let empty = b"";
        assert_eq!(
            unsafe {
                op_proc_ctl(
                    sub::proc_ctl::LAUNCH_PKG as usize,
                    empty.as_ptr() as usize,
                    0,
                )
            },
            0
        );
        assert!(take_pending_launch().is_none());

        let too_long = b"/apps/abcdefghijklmnopqrstuvwxyz";
        let a0 = (sub::proc_ctl::LAUNCH_PKG as usize) | (too_long.len() << 8);
        assert_eq!(unsafe { op_proc_ctl(a0, too_long.as_ptr() as usize, 0) }, 1);
        assert!(take_pending_launch().is_none());

        let bad_prefix = b"/user/settings.pkg";
        let a0 = (sub::proc_ctl::LAUNCH_PKG as usize) | (bad_prefix.len() << 8);
        assert_eq!(
            unsafe { op_proc_ctl(a0, bad_prefix.as_ptr() as usize, 0) },
            1
        );
        assert!(take_pending_launch().is_none());

        let max_valid = b"/apps/abcdefghijklmnopqrstu.pkg";
        let a0 = (sub::proc_ctl::LAUNCH_PKG as usize) | (max_valid.len() << 8);
        assert_eq!(
            unsafe { op_proc_ctl(a0, max_valid.as_ptr() as usize, 0x8000_0005) },
            0
        );
        assert_eq!(
            take_pending_launch(),
            Some(("/apps/abcdefghijklmnopqrstu.pkg", 0x8000_0005))
        );
        assert!(take_pending_launch().is_none());
        crate::runtime::native_runner::init_native_slot();
    }

    #[test]
    fn sys_query_reset_and_sys_sec_enforce_preferences_cap() {
        crate::runtime::native_runner::init_native_slot();
        let slot = crate::runtime::native_runner::slot_mut();
        slot.is_loaded = true;
        slot.caps = CapabilitySet::empty();

        assert_eq!(
            ::abi::missing_caps(Op::SysSec.id(), slot.caps.raw()),
            Some(1u32 << Cap::Preferences.bit())
        );
        assert_eq!(
            unsafe {
                crate::runtime::syscall::kern_call(
                    Op::SysQuery.u32_id(),
                    sub::sys_query::RESET as usize,
                    0,
                    0,
                )
            },
            1
        );
        slot.caps = CapabilitySet::empty().with(Cap::Preferences);
        assert_eq!(
            ::abi::missing_caps(Op::SysSec.id(), slot.caps.raw()),
            Some(0)
        );
        crate::runtime::native_runner::init_native_slot();
    }

    #[test]
    fn ipc_handoff_fuzz_roundtrip_peek_clear_and_kind_isolation() {
        let mut src = [0u8; 256];
        let mut dst = [0u8; 256];
        for (i, b) in src.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(73).wrapping_add(19);
        }

        // Fuzz lengths across 0..=255 (verifying 96 B clamp, peek, wrong-kind preservation, atomic take)
        for &len in &[0usize, 1, 6, 37, 95, 96, 128, 220, 255] {
            let kind = ((len & 0x7F) as u8).max(1);
            let put_rc = unsafe {
                op_ipc(
                    (sub::ipc::HANDOFF_PUT as usize) | ((kind as usize) << 8),
                    src.as_ptr() as usize,
                    len,
                )
            };
            assert_eq!(put_rc, 0);
            let expected = len.min(96);
            // Wrong kind must NOT consume or return data
            assert_eq!(
                unsafe {
                    op_ipc(
                        (sub::ipc::HANDOFF_TAKE as usize) | (((kind ^ 0xFF) as usize) << 8),
                        dst.as_mut_ptr() as usize,
                        dst.len(),
                    )
                },
                0
            );
            // Null dst performs non-destructive peek
            assert_eq!(
                unsafe {
                    op_ipc(
                        (sub::ipc::HANDOFF_TAKE as usize) | ((kind as usize) << 8),
                        0,
                        0,
                    )
                },
                expected
            );
            // Matching take atomically copies and clears mailbox
            dst.fill(0);
            let got = unsafe {
                op_ipc(
                    (sub::ipc::HANDOFF_TAKE as usize) | ((kind as usize) << 8),
                    dst.as_mut_ptr() as usize,
                    dst.len(),
                )
            };
            assert_eq!(got, expected);
            assert_eq!(&dst[..expected], &src[..expected]);
            // Second take must observe empty mailbox
            assert_eq!(
                unsafe {
                    op_ipc(
                        (sub::ipc::HANDOFF_TAKE as usize) | ((kind as usize) << 8),
                        dst.as_mut_ptr() as usize,
                        dst.len(),
                    )
                },
                0
            );
        }
    }

    #[test]
    fn sunk_modal_keys_absorb_held_and_released_exit_without_leaking() {
        use kernel::event::{Event, KeyCode, KeyState};
        crate::orchestrator::clear_sunk_keys();
        crate::orchestrator::sink_modal_keys();
        // Trailing Held and Released on Exit/Menu must be absorbed
        assert!(crate::orchestrator::filter_sunk_keys(&Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Held,
        }));
        assert!(crate::orchestrator::filter_sunk_keys(&Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Released,
        }));
        // Subsequent fresh Pressed on Exit must pass through cleanly
        assert!(!crate::orchestrator::filter_sunk_keys(&Event::Key {
            code: KeyCode::Exit,
            state: KeyState::Pressed,
        }));
        crate::orchestrator::clear_sunk_keys();
    }

    #[test]
    fn proc_ctl_svc_res_swap_absent_returns_sentinel() {
        let req = ::abi::KrxSwapReq {
            key: 7,
            len: 32,
            ptr: 0,
            reserved: [0; 2],
        };
        let a0 = (sub::proc_ctl::SVC_RES as usize) | ((::abi::SVC_SWAP as usize) << 8);
        assert_eq!(
            unsafe { op_proc_ctl(a0, ::abi::SWAP_OP_PUT as usize, &raw const req as usize) },
            usize::MAX
        );
    }

    #[test]
    fn ipc_nav_and_payload_channels_are_strictly_isolated() {
        let mut nav_in = [0u8; 12];
        for (i, b) in nav_in.iter_mut().enumerate() {
            *b = 0xA0 + i as u8;
        }
        let pay_in = b"/apps/explorer.pkg\0extra";

        // Put NAV bookmark and regular payload simultaneously
        assert_eq!(
            unsafe {
                op_ipc(
                    (sub::ipc::HANDOFF_PUT as usize) | ((HANDOFF_KIND_NAV as usize) << 8),
                    nav_in.as_ptr() as usize,
                    nav_in.len(),
                )
            },
            0
        );
        assert_eq!(
            unsafe {
                op_ipc(
                    (sub::ipc::HANDOFF_PUT as usize) | (7usize << 8),
                    pay_in.as_ptr() as usize,
                    pay_in.len(),
                )
            },
            0
        );

        // Consuming regular payload must NOT touch NAV bookmark
        let mut pay_out = [0u8; 32];
        assert_eq!(
            unsafe {
                op_ipc(
                    (sub::ipc::HANDOFF_TAKE as usize) | (7usize << 8),
                    pay_out.as_mut_ptr() as usize,
                    pay_out.len(),
                )
            },
            pay_in.len()
        );
        assert_eq!(&pay_out[..pay_in.len()], pay_in);

        // Consuming regular payload again (even with wildcard kind=0) must return 0
        assert_eq!(
            unsafe {
                op_ipc(
                    sub::ipc::HANDOFF_TAKE as usize,
                    pay_out.as_mut_ptr() as usize,
                    pay_out.len(),
                )
            },
            0
        );

        // NAV bookmark must still be intact and exact
        let mut nav_out = [0u8; 16];
        assert_eq!(
            unsafe {
                op_ipc(
                    (sub::ipc::HANDOFF_TAKE as usize) | ((HANDOFF_KIND_NAV as usize) << 8),
                    nav_out.as_mut_ptr() as usize,
                    nav_out.len(),
                )
            },
            nav_in.len()
        );
        assert_eq!(&nav_out[..nav_in.len()], &nav_in);
    }

    #[test]
    fn service_registry_kernel_hooks_lifecycle_and_dedup() {
        let reg = service_registry_mut();
        let hooks = [
            ::abi::fold_hook_16(::abi::hook::INPUT_FILTER),
            ::abi::fold_hook_16(::abi::hook::POWER_POLICY),
            ::abi::fold_hook_16(::abi::hook::RF_EXT_TUNER),
            ::abi::fold_hook_16(::abi::hook::WIRE_STREAM),
            ::abi::SVC_NOTIFY,
            crate::orchestrator::compositor::SVC_MODAL,
        ];
        for &h in &hooks {
            let _ = reg.release(h);
            assert!(reg.peek_entry(h).is_none());
            // Register via Op::ProcCtl(SVC_REG)
            let reg_a0 = (sub::proc_ctl::SVC_REG as usize) | ((h as usize) << 8);
            assert_eq!(unsafe { op_proc_ctl(reg_a0, 1, 0x2000_0101) }, 0);
            assert!(reg.peek_entry(h).is_some());
            // Release via Op::ProcCtl(SVC_REL)
            let rel_a0 = (sub::proc_ctl::SVC_REL as usize) | ((h as usize) << 8);
            assert_eq!(unsafe { op_proc_ctl(rel_a0, 0, 0) }, 0);
            assert!(reg.peek_entry(h).is_none());
            // Absent hook returns usize::MAX sentinel
            let res_a0 = (sub::proc_ctl::SVC_RES as usize) | ((h as usize) << 8);
            assert_eq!(unsafe { op_proc_ctl(res_a0, 0, 0) }, usize::MAX);
        }
    }
}
