//! KRX package layout, capability-grant, and device-seal validation.

use super::super::background::{BgManager, ZONE_A_MAX_BYTES};
use super::super::native_runner;
use kernel::runtime::{KrxClass, KrxLaunchError, KrxProfile, KrxSummary, SectionExecution};

#[inline(never)]
pub(super) fn validate_krx_layout<'a>(
    summary: &'a KrxSummary<'_>,
    flags: u8, // bit 0 = enforce_caps, bit 1 = is_bg, bit 2 = user_priv_granted
    zone_a_off: usize,
    device_seal_key: Option<&[u8; 16]>,
) -> Result<(&'a SectionExecution, KrxProfile), KrxLaunchError> {
    let enforce_caps = (flags & 1) != 0;
    let is_bg = (flags & 2) != 0;
    let user_priv_granted = (flags & 4) != 0;
    let exec_class = summary
        .preamble
        .execution_class()
        .ok_or(KrxLaunchError::UnsupportedProfile)?;
    if summary.abi != ::abi::VERSION {
        return Err(KrxLaunchError::ImportBindingFailed);
    }
    let required_caps = summary.caps;
    let granted = crate::services::system_caps();
    if enforce_caps && !granted.contains_all(required_caps) {
        return Err(KrxLaunchError::CapabilityDenied(None));
    }
    let exec = summary.exec().ok_or(KrxLaunchError::MissingExecution)?;
    let priv_needed = required_caps.raw() & kernel::runtime::PRIVILEGED_CAP_MASK;
    if enforce_caps
        && !user_priv_granted
        && priv_needed != 0
        && !device_seal_key
            .is_some_and(|k| kernel::runtime::KrxSeal::verify_summary_with_key(summary, exec, k))
    {
        return Err(KrxLaunchError::CapabilityDenied(None));
    }
    if enforce_caps
        && kernel::sys::SystemDiagnostics::stack_margin_bytes()
            < (exec.min_stack_bytes as usize).min(96).saturating_add(32)
    {
        return Err(KrxLaunchError::InsufficientStack);
    }
    let profile = summary.profile(exec);
    let is_paged = matches!(exec_class, KrxClass::Paged);
    let is_p1 = profile == KrxProfile::P1TransparentPaged;
    #[cfg(not(feature = "krx_paged"))]
    if is_p1 {
        return Err(KrxLaunchError::UnsupportedProfile);
    }
    if is_bg && is_paged {
        return Err(KrxLaunchError::UnsupportedProfile);
    }
    let avail = if is_bg {
        ZONE_A_MAX_BYTES
    } else {
        crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(zone_a_off)
    };
    let load_base = (unsafe { native_runner::arena_base_ptr().add(zone_a_off) }) as u32;
    if profile == KrxProfile::N0NativeFixed && summary.preamble.link_base != load_base {
        return Err(KrxLaunchError::RelocationFailed);
    }
    if !is_bg && !exec.can_execute(avail, 64) {
        return Err(KrxLaunchError::InsufficientRam);
    }
    if is_p1 {
        let cache_base = if exec.got_offset > 0 {
            ((exec.got_offset as usize) + 7) & !7
        } else {
            0
        };
        let min_way = if exec.page_size > 0 {
            exec.page_size as usize
        } else {
            512
        };
        let fg_min = cache_base.saturating_add(min_way);
        if fg_min > avail
            || (zone_a_off > 0
                && zone_a_off < 2_048
                && avail < fg_min + 2_048
                && BgManager::pick_victim(0, false, false).is_some())
        {
            return Err(KrxLaunchError::InsufficientRam);
        }
    }
    let pay_sz = exec.payload_size as usize;
    let max_pay = if is_p1 {
        kernel::runtime::MAX_STREAMED_IMAGE_BYTES as usize
    } else {
        avail
    };
    if pay_sz > max_pay {
        return Err(KrxLaunchError::PayloadTooLarge);
    }
    if (exec.got_offset & 3) != 0 || (!is_p1 && (exec.got_offset as usize) >= avail) {
        return Err(KrxLaunchError::ImportBindingFailed);
    }
    let entry_limit = if is_p1 {
        exec.payload_size.max(2)
    } else if exec.got_offset > 0 {
        (exec.got_offset as u32).min(avail as u32)
    } else {
        exec.payload_size.min(avail as u32)
    };
    if (is_p1 || exec.payload_size > 0) && (exec.entry_point & !1) >= entry_limit {
        return Err(KrxLaunchError::InvalidEntryPoint);
    }
    Ok((exec, profile))
}

#[inline(never)]
fn read_app_cap_grant(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    path: &str,
) -> Option<u32> {
    let mut cpath = [0u8; 32];
    let cstr = crate::runtime::syscall::storage::app_pref_path_into(
        crate::apps::launcher::catalog::extract_filename(path),
        b".cap",
        &mut cpath,
    );
    let mut mbuf = [0u8; 4];
    if storage.read_file_at(cstr, 0, &mut mbuf) == Ok(4) {
        Some(u32::from_le_bytes(mbuf))
    } else {
        None
    }
}

fn reserve_parked_zone_a(zone_a_off: usize, needed: usize, is_paged: bool) -> usize {
    if !is_paged && BgManager::has_parked_hooks() {
        let spare = crate::data::arena::TRANSIENT_ARENA_BYTES
            .saturating_sub(needed)
            .min(crate::data::arena::ZONE_A_MAX_BYTES)
            & !7;
        if spare > zone_a_off && (zone_a_off > 0 || spare >= 512) {
            return spare;
        }
    }
    zone_a_off
}

#[inline(never)]
fn validate_with_seal<'a>(
    summary: &'a KrxSummary<'a>,
    vflags: u8,
    zone_a_off: usize,
    need_seal: bool,
) -> Result<(&'a SectionExecution, KrxProfile), KrxLaunchError> {
    let device_seal_key = if need_seal {
        crate::security::cached_device_seal_key()
    } else {
        None
    };
    validate_krx_layout(summary, vflags, zone_a_off, device_seal_key.as_ref())
}

#[inline(never)]
pub(super) fn validate_and_reclaim<'a>(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    path: &str,
    summary: &'a KrxSummary<'a>,
    enforce_caps: bool,
    is_bg: bool,
) -> Result<
    (
        &'a SectionExecution,
        KrxProfile,
        usize,
        ::abi::CapabilitySet,
    ),
    KrxLaunchError,
> {
    let mut zone_a_off = crate::data::arena::zone_a_used_bytes();
    let (user_grant, cap_mask) = if enforce_caps && let Some(g) = read_app_cap_grant(storage, path)
    {
        (g, g)
    } else {
        (0u32, u32::MAX)
    };
    let priv_missing = (summary.caps.raw() & kernel::runtime::PRIVILEGED_CAP_MASK) & !user_grant;
    let vflags =
        u8::from(enforce_caps) | (u8::from(is_bg) << 1) | (u8::from(priv_missing == 0) << 2);
    let need_seal = enforce_caps && priv_missing != 0;
    let (exec, profile) = match validate_with_seal(summary, vflags, zone_a_off, need_seal) {
        Ok(ok) => ok,
        Err(KrxLaunchError::InsufficientRam | KrxLaunchError::PayloadTooLarge)
            if !is_bg && zone_a_off > 0 =>
        {
            // Dynamically reclaim evictable Zone A daemons/caches to satisfy foreground RAM demand.
            let needed = summary
                .exec()
                .map_or(crate::data::arena::TRANSIENT_ARENA_BYTES, |e| {
                    let base = if e.page_size > 0 {
                        (((e.got_offset as usize) + 7) & !7).saturating_add(e.page_size as usize)
                    } else {
                        e.payload_size as usize
                    };
                    base.max(
                        (e.min_stack_bytes as usize)
                            .saturating_add(e.min_heap_bytes as usize)
                            .saturating_add(64),
                    )
                });
            let is_paged = summary.exec().is_some_and(|e| e.page_size > 0);
            zone_a_off =
                reserve_parked_zone_a(BgManager::reclaim_for_foreground(needed), needed, is_paged);
            validate_with_seal(summary, vflags, zone_a_off, need_seal)?
        }
        Err(e) => return Err(e),
    };
    if !is_bg && zone_a_off == 0 {
        zone_a_off = reserve_parked_zone_a(0, exec.payload_size as usize, exec.page_size != 0);
    }
    let required_caps = ::abi::CapabilitySet::from_raw(summary.caps.raw() & cap_mask);
    Ok((exec, profile, zone_a_off, required_caps))
}
