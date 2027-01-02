//! KRX Application Package Loader & Binder (KRX-ABI 2.5.0 Appendix C).
//!
//! Provides end-to-end binary package verification, capability token checks,
//! `CapImports` GOT binding, `BlockMap` paged configuration, process table
//! registration, and execution class dispatch for installable packages.

#[cfg(test)]
mod tests;
mod validate;

use crate::apps::registry::{AppRegistry, DynamicAppRecord};
use kernel::app::AppMetadata;
use utils::format::InlineStr;
use validate::validate_and_reclaim;

pub use kernel::runtime::KrxLaunchError;

static mut DYNAMIC_APP_NAME: InlineStr<19> = InlineStr::new();

pub(crate) fn dynamic_app_name() -> &'static str {
    unsafe { (&*core::ptr::addr_of!(DYNAMIC_APP_NAME)).as_str() }
}

fn store_dynamic_app_name(name: &str) -> &'static str {
    unsafe {
        let slot = &mut *core::ptr::addr_of_mut!(DYNAMIC_APP_NAME);
        slot.set(name);
        slot.as_str()
    }
}

enum LoadedSlot {
    Foreground(Option<(u16, u16)>),
    BackgroundAlreadyActive(usize),
    BackgroundReady(usize),
}

#[cfg(feature = "krx_paged")]
#[inline(never)]
fn resolve_initial_paged_entry(pending: Option<(u16, u16)>) -> Result<(), KrxLaunchError> {
    if let Some((init_page, init_off)) = pending {
        let resolved = super::native_runner::krx_page_fault(init_page, init_off);
        if resolved == 0 {
            let pid = super::native_runner::slot_ref().pid;
            super::native_runner::slot_mut().is_loaded = false;
            return Err(reap_err(pid, KrxLaunchError::InvalidEntryPoint));
        }
        super::native_runner::slot_mut().entry_point = resolved;
    }
    Ok(())
}

fn reap_err(pid: kernel::proc::Pid, err: KrxLaunchError) -> KrxLaunchError {
    crate::orchestrator::reap_pid_only(pid);
    err
}

#[inline(never)]
fn start_bg_slot(bg_slot_idx: usize, start_arg: u32) -> Result<usize, KrxLaunchError> {
    use super::background::BgManager;
    BgManager::restore_slot_tail(bg_slot_idx);
    let rc = BgManager::invoke_slot_op(
        bg_slot_idx,
        kernel::proc::abi::KRX_OP_START,
        start_arg as usize as *const (),
    );
    if rc == 0xFFFF_FFFF || rc == kernel::runtime::fault::KRX_FAULT_SENTINEL {
        if let Some(pid) = BgManager::slot_pid(bg_slot_idx) {
            return Err(reap_err(pid, KrxLaunchError::ExecutionFailed));
        }
        return Err(KrxLaunchError::ExecutionFailed);
    }
    Ok(0xE0 + bg_slot_idx)
}

#[cfg(feature = "krx_paged")]
#[inline(never)]
fn capture_inline_bmap(summary: &kernel::runtime::KrxSummary<'_>, hdr_base: usize) -> (u32, u16) {
    let slot = super::native_runner::slot_mut();
    summary.aux.block_map.map_or((0, 0), |map| {
        let cnt = map.len() / kernel::runtime::BlockEntry::SIZE;
        let cached = cnt.min(super::native_runner::INLINE_BMAP_CAP);
        for i in 0..cached {
            if let Some(e) =
                kernel::runtime::BlockEntry::parse(&map[i * kernel::runtime::BlockEntry::SIZE..])
            {
                slot.inline_bmap[i] = e;
            }
        }
        slot.inline_bmap_len = cached as u8;
        (
            (map.as_ptr() as usize).saturating_sub(hdr_base) as u32,
            cnt as u16,
        )
    })
}

#[cfg(feature = "krx_paged")]
#[inline(never)]
fn setup_paged_slot(
    bmap_off: u32,
    bmap_cnt: u16,
    exec: &kernel::runtime::SectionExecution,
    header_len: usize,
    payload_read: usize,
    zone_a_off: usize,
) -> Result<Option<(u16, u16)>, KrxLaunchError> {
    let slot = super::native_runner::slot_mut();
    let pay_size = if exec.payload_size > 0 {
        exec.payload_size
    } else {
        payload_read as u32
    };
    let root_len = if exec.got_offset > 0 {
        (exec.got_offset + 7) & !7
    } else {
        0
    };
    let avail_cache = (slot.arena_off as usize)
        .saturating_sub(zone_a_off)
        .min(super::native_runner::PAGED_CACHE_MAX_BYTES);
    let win = &mut slot.window;
    win.shadow_stack.clear();
    win.cache.configure(
        exec.page_size,
        exec.cache_blocks,
        avail_cache,
        0,
        exec.rt_pin_mask,
        header_len as u32 + root_len as u32,
        pay_size.saturating_sub(root_len as u32),
        bmap_off,
        bmap_cnt,
    );
    if win.cache.active_slots == 0 {
        return Err(KrxLaunchError::InsufficientRam);
    }
    let page_size = win.cache.page_size();
    let cache_bytes = (win.cache.active_slots as usize) << (win.cache.page_shift as usize);
    let cache_arena_off = (slot.arena_off as usize).saturating_sub(cache_bytes) & !7;
    win.cache.cache_base_off = cache_arena_off as u16;
    super::native_runner::reset_way_tags(
        crate::data::arena::arena_base_ptr() as usize + cache_arena_off,
        page_size,
    );
    let pending = if win.cache.page_count > 0 && (exec.entry_point & !1) >= root_len as u32 {
        let rel_ep = (exec.entry_point & !1) - root_len as u32;
        let init_page = (rel_ep >> win.cache.page_shift) as u16;
        let init_off = (rel_ep & ((1u32 << win.cache.page_shift) - 1)) as u16;
        Some((init_page, init_off))
    } else {
        None
    };
    Ok(pending)
}

#[inline(never)]
pub(crate) fn is_bg_pkg_path(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 4 && b[b.len() - 4] == b'.' && matches!(&b[b.len() - 3..], b"dmn" | b"svc" | b"drv")
}

static mut LOADER_ACTIVE: bool = false;

#[cfg(all(feature = "krx_native", not(test)))]
#[inline(always)]
pub(crate) fn is_loader_active() -> bool {
    unsafe { *core::ptr::addr_of!(LOADER_ACTIVE) }
}

struct LoadPlan<'a> {
    path: &'a str,
    hdr_ptr: usize,
    summary: &'a kernel::runtime::KrxSummary<'a>,
    exec: &'a kernel::runtime::SectionExecution,
    profile: kernel::runtime::KrxProfile,
    required_caps: ::abi::CapabilitySet,
    pid: kernel::proc::Pid,
    cached_ino: u16,
    cached_fsz: u32,
    zone_a_off: usize,
    bg_slot_idx: u8,
    bg_off: u16,
    bg_cap: u16,
    is_bg: bool,
}

/// Allocate a Zone A slot for a background package, compacting fragmented slots once if needed.
/// Kept out of `bind_loaded_slot` so its large frame never sits on the `compact_zone_a` stack chain.
#[inline(never)]
fn alloc_bg_slot_compact(
    pid: kernel::proc::Pid,
    exec_type: kernel::runtime::KrxExecType,
    prio: kernel::sched::Priority,
    caps: ::abi::CapabilitySet,
    exec: &kernel::runtime::SectionExecution,
    cached_ino: u16,
) -> Result<(u8, u16, u16), KrxLaunchError> {
    use super::background::BgManager;
    let slot_bytes = (exec.payload_size as usize)
        .max((exec.got_offset as usize).saturating_add(16))
        .saturating_add(exec.min_heap_bytes as usize);
    let mut alloc = Err(super::background::BgError::OutOfArena);
    for attempt in 0..2u8 {
        alloc = BgManager::alloc_slot(pid, exec_type, prio, caps, slot_bytes, 100);
        if attempt == 0
            && alloc == Err(super::background::BgError::OutOfArena)
            && BgManager::is_fragmented()
        {
            compact_zone_a();
            continue;
        }
        break;
    }
    let Ok((idx, off)) = alloc else {
        return Err(KrxLaunchError::InsufficientRam);
    };
    BgManager::set_slot_ino(idx, cached_ino);
    Ok((idx as u8, off as u16, ((slot_bytes + 7) & !7) as u16))
}

/// Stage 2 of KRX loading: allocate Zone B arena (Zone A is pre-allocated), read payload from
/// flash, relocate/bind, and populate slot metadata.
#[inline(never)]
fn bind_loaded_slot(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    plan: &LoadPlan<'_>,
) -> Result<LoadedSlot, KrxLaunchError> {
    use super::background::BgManager;
    const HDR_RESERVE: usize = kernel::runtime::KrxPreamble::MAX_HEADER_SIZE;
    const SUMMARY_RESERVE: usize =
        (core::mem::size_of::<kernel::runtime::KrxSummary<'static>>() + 7) & !7;

    let is_bg = plan.is_bg;
    let is_paged = plan.profile == kernel::runtime::KrxProfile::P1TransparentPaged;
    let exec_copy = *plan.exec;
    let pay_sz = exec_copy.payload_size as usize;
    let header_len = plan.summary.preamble.header_len as usize;
    let payload_crc32 = plan.summary.preamble.payload_crc32;
    let link_base = plan.summary.preamble.link_base;
    let has_svc_exports = plan
        .summary
        .aux
        .service_exports
        .is_some_and(|s| !s.is_empty());
    let arena_start = crate::data::arena::arena_base_ptr() as usize;
    let hdr_in_arena = plan.hdr_ptr >= arena_start
        && plan.hdr_ptr < arena_start + crate::data::arena::TRANSIENT_ARENA_BYTES;

    let bg_slot_idx = plan.bg_slot_idx as usize;
    let scratch_guard = if !is_bg && hdr_in_arena && !is_paged && has_svc_exports {
        crate::data::arena::TRANSIENT_ARENA_BYTES - HDR_RESERVE - SUMMARY_RESERVE
    } else {
        crate::data::arena::TRANSIENT_ARENA_BYTES
    };
    let (dst_off, dst_cap) = if is_bg {
        (plan.bg_off as usize, plan.bg_cap as usize)
    } else {
        // Unified dual-ended arena: Zone A grows UP from 0, while ALL Zone B foreground roots
        // (both resident and P1 v2 paged) anchor at the TOP of `TRANSIENT_ARENA`. For P1 v2,
        // the ephemeral page cache sits immediately below the root, leaving `[0..cache_base_off)`
        // as ONE contiguous Zone A region (zero split-arena fragmentation).
        let root_end = if is_paged {
            ((exec_copy.got_offset as usize) + 7) & !7
        } else {
            (pay_sz.max((exec_copy.got_offset as usize).saturating_add(16)) + 7) & !7
        };
        let fg_need = if is_paged {
            root_end
        } else {
            root_end.saturating_add(exec_copy.min_heap_bytes as usize)
        };
        let cand_off = (crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(fg_need) & !7)
            .max(plan.zone_a_off);
        let fg_off = if is_paged || cand_off.saturating_add(pay_sz) <= scratch_guard {
            cand_off
        } else {
            plan.zone_a_off
        };
        let cap_end = if !is_paged && hdr_in_arena && has_svc_exports {
            scratch_guard
        } else {
            crate::data::arena::TRANSIENT_ARENA_BYTES
        };
        (fg_off, cap_end.saturating_sub(fg_off))
    };

    if !is_paged && pay_sz > dst_cap {
        return Err(KrxLaunchError::PayloadTooLarge);
    }

    if !is_bg {
        super::native_runner::init_native_slot();
    }
    #[cfg(feature = "krx_paged")]
    let (bmap_off, bmap_cnt) = if !is_bg && is_paged {
        capture_inline_bmap(plan.summary, plan.hdr_ptr)
    } else {
        (0, 0)
    };
    let svc_exports: Option<&[u8]> = if has_svc_exports {
        plan.summary.aux.service_exports
    } else {
        None
    };

    let to_read = if is_paged {
        (((exec_copy.got_offset as usize) + 7) & !7).min(dst_cap)
    } else if pay_sz > 0 {
        pay_sz.min(dst_cap)
    } else {
        dst_cap
    };
    let arena_buf = super::native_runner::transient_arena_bytes_mut();
    let Ok(payload_read) = storage.read_ino_at(
        plan.cached_ino,
        header_len,
        &mut arena_buf[dst_off..dst_off + to_read],
    ) else {
        return Err(KrxLaunchError::ReadFailed);
    };
    let zero_end = (dst_off + dst_cap).min(scratch_guard);
    if dst_off + payload_read < zero_end {
        arena_buf[dst_off + payload_read..zero_end].fill(0);
    }
    if !is_bg {
        crate::hardware::busy_step(36);
    }
    let (entry_thumb, got_base) = super::native_runner::bind_krx_payload_at(
        &super::native_runner::KrxBindArgs {
            base_off: dst_off,
            max_bytes: if is_bg {
                dst_cap
            } else {
                crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(dst_off)
            },
            payload_len: payload_read,
            // Trailing flash-resident `SEC_BLOCK_MAP` resources (e.g. `modald.dmn` `MSTR`
            // string tables) are included in `preamble.payload_crc32` on disk but not copied
            // into Zone A SRAM; only verify in-RAM CRC when the full file payload is resident.
            payload_crc32: if (plan.cached_fsz as usize) > header_len + payload_read {
                0
            } else {
                payload_crc32
            },
            link_base,
            service_exports: svc_exports,
            pid: plan.pid,
            is_paged: !is_bg && is_paged,
        },
        &exec_copy,
    )?;

    if is_bg {
        BgManager::activate(bg_slot_idx, entry_thumb, got_base);
        if let Some(pcb) = crate::orchestrator::proc_table_mut().find_mut(plan.pid) {
            pcb.mem_bytes = dst_cap as u16;
            pcb.set_state(kernel::proc::ProcState::ServiceIdle);
        }
        return Ok(LoadedSlot::BackgroundReady(bg_slot_idx));
    }

    let slot = super::native_runner::slot_mut();
    slot.pid = plan.pid;
    slot.is_paged = is_paged;
    slot.profile = plan.profile;
    slot.got_base = got_base;
    slot.caps = plan.required_caps;
    slot.inline_bmap_len = 0;
    slot.pkg_ino = plan.cached_ino;
    slot.arena_off = dst_off as u16;
    slot.file_size = plan.cached_fsz;

    let fg_avail = crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(dst_off);
    #[cfg(feature = "krx_paged")]
    let pending_entry_fault = if is_paged {
        setup_paged_slot(
            bmap_off,
            bmap_cnt,
            &exec_copy,
            header_len,
            payload_read,
            plan.zone_a_off,
        )?
    } else {
        None
    };
    #[cfg(not(feature = "krx_paged"))]
    let pending_entry_fault: Option<(u16, u16)> = None;

    let code_size = if exec_copy.got_offset > 0 {
        exec_copy.got_offset as u32
    } else {
        payload_read as u32
    };
    slot.code_size = code_size.min(fg_avail as u32) as u16;
    slot.entry_point = entry_thumb;
    super::native_runner::set_live_api_caps(plan.required_caps.raw());
    slot.is_loaded = true;
    super::fault::note_loaded_pkg(plan.pid, plan.path);
    crate::hardware::busy_step(54);

    Ok(LoadedSlot::Foreground(pending_entry_fault))
}

/// Shared header validation, capability/RAM check, and 3-Zone package loader.
#[inline(never)]
fn load_krx_into_slot(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    path: &str,
    enforce_caps: bool,
    spawn: bool,
) -> Result<LoadedSlot, KrxLaunchError> {
    use super::background::BgManager;
    let is_bg_path = is_bg_pkg_path(path);
    unsafe { *core::ptr::addr_of_mut!(LOADER_ACTIVE) = true };
    let res = (|| {
        let (hdr_buf, summary) = super::read_krx_summary_in_scratch(storage, path)?;
        if spawn && !is_bg_path {
            crate::hardware::busy_step(16);
        }
        // Capture inode + file size right after summary read (0 extra path walks on flash).
        let (cached_ino, cached_fsz) = storage
            .cur_inode_extents(&mut [])
            .map_or((0, 0), |e| (e.0, e.2));
        let is_bg = spawn && summary.exec_type.is_service_or_daemon();
        if is_bg && let Some(existing_idx) = BgManager::find_slot_by_ino(cached_ino) {
            return Ok(LoadedSlot::BackgroundAlreadyActive(existing_idx));
        }
        let (exec, profile, mut zone_a_off, required_caps) =
            validate_and_reclaim(storage, path, summary, enforce_caps, is_bg)?;

        let raw_name = summary.title.unwrap_or("App");
        let (app_name, app_id, prio) = if is_bg {
            (
                raw_name,
                0xE0 + BgManager::active_count(),
                summary.exec_type.default_priority(),
            )
        } else {
            (
                store_dynamic_app_name(raw_name),
                AppRegistry::count(),
                kernel::sched::Priority::Ui,
            )
        };

        let pid = if spawn {
            let mut res = Err(());
            for attempt in 0..2u8 {
                if let Ok(p) = crate::orchestrator::proc_table_mut().spawn_or_recycle(
                    app_name,
                    app_id,
                    prio,
                    kernel::proc::ExecType::RelocatableNative,
                    required_caps,
                ) {
                    res = Ok(p);
                    break;
                }
                if attempt == 0 && !is_bg && BgManager::reclaim_one_slot() {
                    zone_a_off = crate::data::arena::zone_a_used_bytes();
                } else {
                    break;
                }
            }
            res.map_err(|_| KrxLaunchError::InsufficientRam)?
        } else {
            kernel::proc::Pid(0)
        };

        let (bg_slot_idx, bg_off, bg_cap) = if is_bg {
            match alloc_bg_slot_compact(
                pid,
                summary.exec_type,
                prio,
                required_caps,
                exec,
                cached_ino,
            ) {
                Ok(v) => v,
                Err(e) => return Err(reap_err(pid, e)),
            }
        } else {
            (0, 0, 0)
        };

        let plan = LoadPlan {
            path,
            hdr_ptr: hdr_buf.as_ptr() as usize,
            summary,
            exec,
            profile,
            required_caps,
            pid,
            cached_ino,
            cached_fsz,
            zone_a_off,
            bg_slot_idx,
            bg_off,
            bg_cap,
            is_bg,
        };
        bind_loaded_slot(storage, &plan).map_err(|e| reap_err(pid, e))
    })();
    unsafe { *core::ptr::addr_of_mut!(LOADER_ACTIVE) = false };
    res
}

/// Load a verified KRX package into Zone A (background daemon/service) or Zone B (foreground app).
///
/// `start_arg` reaches the package's `on_start` (shortcut action ID; `0` for a plain launch).
pub fn launch_krx_package(path: &str, start_arg: u32) -> Result<usize, KrxLaunchError> {
    let storage = crate::services::storage_mut();
    if !is_bg_pkg_path(path) {
        if super::background::BgManager::has_borrowed_p1() {
            super::background::BgManager::release_borrowed_p1();
        }
        if storage.file_size(path).is_err() {
            return Err(KrxLaunchError::FileNotFound);
        }
        crate::hardware::busy_begin();
        if super::native_runner::slot_ref().is_loaded {
            let old_pid = super::native_runner::slot_ref().pid;
            unsafe { super::native_runner::native_on_exit_inner(false) };
            if old_pid.0 != 0 {
                crate::orchestrator::reap_pid_only(old_pid);
            }
        }
    }
    match load_krx_into_slot(storage, path, true, true)? {
        LoadedSlot::BackgroundAlreadyActive(slot_idx) => Ok(0xE0 + slot_idx),
        LoadedSlot::BackgroundReady(slot_idx) => start_bg_slot(slot_idx, start_arg),
        LoadedSlot::Foreground(pending_entry) => {
            #[cfg(feature = "krx_paged")]
            resolve_initial_paged_entry(pending_entry)?;
            #[cfg(not(feature = "krx_paged"))]
            let _ = pending_entry;
            crate::services::lang::bind_app(crate::services::storage_mut(), path);
            super::native_runner::set_pending_start_arg(start_arg);
            let dyn_id = AppRegistry::register_dynamic(DynamicAppRecord {
                metadata: AppMetadata {
                    name: dynamic_app_name(),
                },
                required_capabilities: super::native_runner::slot_ref().caps,
            });
            let _ =
                crate::services::post_event(crate::apps::Shortcut::LaunchApp(dyn_id as u8).into());
            Ok(dyn_id)
        }
    }
}

/// Load and execute a standalone KRX module directly during early boot.
pub fn try_launch_boot_module(
    _lcd: &mut drivers::st7565::St7565<bsp::LcdBus>,
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    path: &str,
    param: usize,
) -> Result<u32, KrxLaunchError> {
    if let LoadedSlot::Foreground(pending_entry) = load_krx_into_slot(storage, path, false, false)?
    {
        #[cfg(feature = "krx_paged")]
        resolve_initial_paged_entry(pending_entry)?;
        #[cfg(not(feature = "krx_paged"))]
        let _ = pending_entry;
    }

    let res = unsafe {
        let rc = super::native_runner::invoke_boot_start(param);
        super::native_runner::slot_mut().is_loaded = false;
        rc
    };
    Ok(res)
}

fn spawn_apps_matching(targets: &[u16]) {
    for &target_ino in targets {
        if target_ino == 0 {
            continue;
        }
        let mut path_buf = *b"/apps/\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0";
        let mut plen = 0usize;
        let _ = crate::services::storage_mut().list_dir(
            "/apps",
            target_ino,
            &mut |name, _, _, is_dir, ino| {
                let b = name.as_bytes();
                if ino == target_ino && !is_dir && b.len() <= 16 {
                    path_buf[6..6 + b.len()].copy_from_slice(b);
                    plen = 6 + b.len();
                    return false;
                }
                ino <= target_ino
            },
        );
        if plen > 6
            && let Some(path) = utils::format::ascii_str(&path_buf[..plen])
            && let Ok(LoadedSlot::BackgroundReady(slot_idx)) =
                load_krx_into_slot(crate::services::storage_mut(), path, true, true)
        {
            let _ = start_bg_slot(slot_idx, 0);
        }
    }
}

/// Compact fragmented Zone A slots down to offset `0` in descending priority order (`Safety`,
/// `Radio`, `Ui`, `Idle`) by cleanly reloading KernFS-backed packages with fresh relocations.
/// Zero-cost no-op when Zone A is contiguous, a foreground app is loaded, or a BG callback runs.
pub fn compact_zone_a() {
    #[cfg(not(test))]
    {
        let (inos, count) = super::background::BgManager::prepare_compact_inos();
        if count > 0 {
            spawn_apps_matching(&inos[..count]);
        }
    }
    #[cfg(test)]
    {
        super::background::BgManager::compact_in_place_for_test();
    }
}

/// Boot-start every installed `/apps/*.dmn` daemon into Zone A (`notifyd`, BLE, codecs, …).
///
/// Daemons are opt-in by installation: no registry, no config, `0 B` resident cost when none are
/// installed. Names are collected first (the walk borrows KernFS), then each is launched; a daemon
/// that fails to load (caps, arena) is skipped so one bad image never blocks boot.
pub fn autostart_daemons() {
    let mut targets = [0u16; super::background::MAX_BG_SLOTS];
    let mut n = 0usize;
    let _ = crate::services::storage_mut().list_dir(
        "/apps",
        0,
        &mut |name, size, _, is_dir, ino| {
            let b = name.as_bytes();
            if !is_dir && size != 0 && ino != 0 && b.len() <= 16 && b.ends_with(b".dmn") {
                targets[n] = ino;
                n += 1;
            }
            n < targets.len()
        },
    );
    if n > 0 {
        spawn_apps_matching(&targets[..n]);
    }
}

/// Demand-wake a single parked Zone A service/driver inode into SRAM (restoring its hibernated
/// mutable state via `SVC_SWAP` inside `activate_bg_slot`).
pub fn wake_parked_ino(target_ino: u16) {
    spawn_apps_matching(&[target_ino]);
}

static mut RESUME_DAEMONS_PENDING: bool = false;

/// Defer `resume_suspended_daemons()` to top-level loop stack depth (safe after guest faults).
pub fn request_resume_daemons() {
    unsafe { *core::ptr::addr_of_mut!(RESUME_DAEMONS_PENDING) = true };
}

/// Service any deferred daemon resume requested during fault containment.
#[inline(always)]
pub fn service_deferred_resume() {
    if unsafe { *core::ptr::addr_of!(RESUME_DAEMONS_PENDING) } {
        unsafe { *core::ptr::addr_of_mut!(RESUME_DAEMONS_PENDING) = false };
        resume_suspended_daemons();
    }
}

/// Automatically respawn Zone A daemons that were temporarily suspended to satisfy a heavy
/// foreground app's RAM demand once Zone B returns to idle (single `/apps` directory walk).
pub fn resume_suspended_daemons() {
    let fg = super::native_runner::slot_ref();
    let fg_floor = if fg.is_loaded {
        #[cfg(feature = "krx_paged")]
        if fg.is_paged {
            fg.window.cache.cache_base_off as usize
        } else {
            fg.arena_off as usize
        }
        #[cfg(not(feature = "krx_paged"))]
        {
            fg.arena_off as usize
        }
    } else {
        crate::data::arena::TRANSIENT_ARENA_BYTES
    };
    if !super::background::BgManager::has_suspended() || fg_floor < 512 {
        return;
    }
    let inos = super::background::BgManager::take_suspended_inos();
    spawn_apps_matching(&inos);
}

/// Display a concise, actionable error popup for KRX package launch failures.
/// On `krx_native`, passes compact raw code `L<hex>` (barebones fallback) which `modald.dmn`
/// expands into human-language Farad error copy without keeping error prose in resident ROM.
pub fn show_launch_error_dialog(path: &str, err: KrxLaunchError) {
    #[cfg(all(feature = "krx_native", not(test)))]
    let code_buf = [b'L', utils::format::HEX_CHARS[(err.index() & 0xF) as usize]];
    #[cfg(all(feature = "krx_native", not(test)))]
    let msg = unsafe { core::str::from_utf8_unchecked(&code_buf) };
    #[cfg(any(test, not(feature = "krx_native")))]
    let msg = err.describe();

    crate::services::show_confirm(
        crate::orchestrator::compositor::TAG_SYSTEM_ALERT,
        crate::apps::launcher::catalog::extract_filename(path),
        msg,
        "OK",
        "",
    );
}
