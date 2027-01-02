//! Cooperative Multi-Slot Background Task Runtime (Zone A: Daemons, Services, Drivers, Modules).
//!
//! Hosts up to [`MAX_BG_SLOTS`] concurrent resident background packages in the elastic
//! [`ZONE_A_MAX_BYTES`] (`4,096 B`) partition of `TRANSIENT_ARENA`, while foreground
//! applications and P1 demand-paged windows execute cleanly in Zone B above `zone_a_used_bytes()`.

mod dispatch;
#[cfg(test)]
pub(crate) mod tests;

use ::abi::CapabilitySet;
use kernel::proc::Pid;
use kernel::runtime::KrxExecType;
use kernel::sched::Priority;

/// Maximum concurrent resident background packages / driver modules in Zone A (matches `ServiceRegistry<6>`).
pub const MAX_BG_SLOTS: usize = 6;

/// Maximum SRAM reservation for Zone A background daemons, services, drivers, and modules.
pub use crate::data::arena::ZONE_A_MAX_BYTES;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BgError {
    SlotsFull,
    OutOfArena,
    InvalidSize,
}

/// Compact resident background task slot (`32 B` on 32-bit Cortex-M0+).
#[derive(Debug, Clone, Copy)]
#[repr(C, align(4))]
pub struct BgSlot {
    pub pid: Pid,
    pub exec_type: u8,
    pub priority: Priority,
    pub active: bool,
    pub arena_off: u16,
    pub arena_len: u16,
    pub period_ms: u16,
    /// KernFS inode of the backing `.dmn`/`.svc`/`.drv` package (`0` if synthetic/test).
    pub pkg_ino: u16,
    /// Bitmask of `abi::sub::wake::*` sources that wake this slot.
    pub wake_mask: u8,
    /// Latched wake bits awaiting next dispatch.
    pub wake_pending: u8,
    pub entry_point: usize,
    pub got_base: u32,
    pub caps: CapabilitySet,
    pub last_tick_ms: u32,
}

#[cfg(target_pointer_width = "32")]
const _: () = assert!(core::mem::size_of::<BgSlot>() <= 32);

impl BgSlot {
    pub const fn empty() -> Self {
        Self {
            pid: Pid(0),
            exec_type: 0,
            priority: Priority::Idle,
            active: false,
            arena_off: 0,
            arena_len: 0,
            period_ms: 0,
            pkg_ino: 0,
            wake_mask: 0,
            wake_pending: 0,
            entry_point: 0,
            got_base: 0,
            caps: CapabilitySet::NONE,
            last_tick_ms: 0,
        }
    }

    #[inline(always)]
    pub const fn end_off(&self) -> usize {
        (self.arena_off as usize) + (self.arena_len as usize)
    }

    /// Returns the non-zero wake reason bitmask (`abi::sub::wake::*`) if this slot is due to run.
    #[inline(always)]
    pub const fn due_reason(&self, now_ms: u32) -> u8 {
        if !self.active || self.entry_point == 0 {
            return 0;
        }
        let mut reason = self.wake_pending & self.wake_mask;
        if (self.wake_mask & ::abi::sub::wake::TICK) != 0
            && self.period_ms > 0
            && now_ms.wrapping_sub(self.last_tick_ms) >= self.period_ms as u32
        {
            reason |= ::abi::sub::wake::TICK;
        }
        reason
    }

    #[inline(always)]
    pub const fn is_due(&self, now_ms: u32) -> bool {
        self.due_reason(now_ms) != 0
    }
}

static mut BG_SLOTS: [BgSlot; MAX_BG_SLOTS] = [const { BgSlot::empty() }; MAX_BG_SLOTS];
static mut ACTIVE_BG_IDX: u8 = 0xFF;
/// Slot index currently borrowing the foreground P1 v2 ephemeral page-cache tail while a
/// blocking modal/sheet is active (`0xFF` = none).
static mut BORROWED_P1_SLOT: u8 = 0xFF;
/// Fast 1-byte latch set whenever any Zone A slot receives a hardware/IPC wake bit
/// (`AUD_DMA`, `RF_RX`, `USB_EP`, `SERIAL_PROTO`, `IPC`), enabling O(1) sub-1ms dispatch.
static mut ANY_WAKE_PENDING: bool = false;
/// KernFS inodes of Zone A daemons temporarily suspended to satisfy foreground RAM demand
/// (`12 B` SRAM). Automatically respawned when the foreground app exits back to idle.
static mut SUSPENDED_INOS: [u16; MAX_BG_SLOTS] = [0; MAX_BG_SLOTS];
#[derive(Clone, Copy)]
#[repr(C, align(4))]
struct ParkedHook {
    hook_id: u16,
    ino: u16,
}

impl ParkedHook {
    const EMPTY: Self = Self { hook_id: 0, ino: 0 };
}

/// Demand-wake index of `(hook_id, pkg_ino)` pairs whose code was evicted to `0 B` SRAM while
/// their mutable state is hibernated in `SVC_SWAP` (`24 B` SRAM). Calling `dispatch_kernel_hook`
/// on a parked `hook_id` transparently reloads `pkg_ino`, restores its state, and invokes it.
static mut PARKED_HOOKS: [ParkedHook; MAX_BG_SLOTS] = [ParkedHook::EMPTY; MAX_BG_SLOTS];

#[inline(always)]
fn slots_ref() -> &'static [BgSlot; MAX_BG_SLOTS] {
    slots_mut()
}

fn slots_mut() -> &'static mut [BgSlot; MAX_BG_SLOTS] {
    unsafe { &mut *core::ptr::addr_of_mut!(BG_SLOTS) }
}

fn suspended_mut() -> &'static mut [u16; MAX_BG_SLOTS] {
    unsafe { &mut *core::ptr::addr_of_mut!(SUSPENDED_INOS) }
}

fn parked_hooks_mut() -> &'static mut [ParkedHook; MAX_BG_SLOTS] {
    unsafe { &mut *core::ptr::addr_of_mut!(PARKED_HOOKS) }
}

/// Cooperative multi-slot Zone A background manager for daemons, services, drivers, and modules.
pub struct BgManager;

impl BgManager {
    pub fn reset() {
        unsafe {
            *core::ptr::addr_of_mut!(ACTIVE_BG_IDX) = 0xFF;
            *core::ptr::addr_of_mut!(BORROWED_P1_SLOT) = 0xFF;
            *core::ptr::addr_of_mut!(ANY_WAKE_PENDING) = false;
        }
        for s in slots_mut().iter_mut() {
            s.active = false;
            s.pid = Pid(0);
            s.pkg_ino = 0;
            s.entry_point = 0;
        }
        *suspended_mut() = [0; MAX_BG_SLOTS];
        *parked_hooks_mut() = [ParkedHook::EMPTY; MAX_BG_SLOTS];
        crate::services::lang::reset_arena_cache();
    }

    /// Fast check: true if any evicted daemon/service has a demand-wakeable hook in `PARKED_HOOKS`.
    #[inline(always)]
    pub fn has_parked_hooks() -> bool {
        parked_hooks_mut()
            .iter()
            .any(|e| e.hook_id != 0 && e.ino != 0)
    }

    /// Record a suspended Zone A package inode for automatic respawn once Zone B clears.
    pub fn record_suspended_ino(ino: u16) {
        if ino == 0 {
            return;
        }
        let list = suspended_mut();
        if list.contains(&ino) {
            return;
        }
        if let Some(slot) = list.iter_mut().find(|v| **v == 0) {
            *slot = ino;
        }
    }

    /// Remove `ino` from the suspended respawn list and parked-hook index (e.g. on reload).
    pub fn clear_suspended_ino(ino: u16) {
        if ino == 0 {
            return;
        }
        for v in suspended_mut().iter_mut() {
            if *v == ino {
                *v = 0;
            }
        }
        let _ = Self::parked_hook_op(0, ino);
    }

    /// Unified parked-hook table op:
    /// - `hook_id == 0, ino != 0`: clear all parked hooks for `ino`.
    /// - `hook_id != 0, ino != 0`: park `(hook_id, ino)` for demand-wake.
    /// - `hook_id != 0, ino == 0`: look up and consume the backing `pkg_ino` for `hook_id`.
    #[inline(never)]
    fn parked_hook_op(hook_id: u16, ino: u16) -> u16 {
        for entry in parked_hooks_mut().iter_mut() {
            if hook_id == 0 {
                if entry.ino == ino {
                    *entry = ParkedHook::EMPTY;
                }
            } else if ino != 0 {
                if entry.hook_id == hook_id || entry.hook_id == 0 {
                    *entry = ParkedHook { hook_id, ino };
                    return ino;
                }
            } else if entry.hook_id == hook_id {
                let found = entry.ino;
                *entry = ParkedHook::EMPTY;
                return found;
            }
        }
        0
    }

    #[inline(always)]
    pub fn park_hook(hook_id: u16, ino: u16) {
        if ino != 0 {
            let _ = Self::parked_hook_op(hook_id, ino);
        }
    }

    #[inline(always)]
    pub fn take_parked_hook(hook_id: u16) -> u16 {
        Self::parked_hook_op(hook_id, 0)
    }

    /// Returns `true` if at least one Zone A daemon is queued for automatic respawn.
    #[inline(always)]
    pub fn has_suspended() -> bool {
        Self::suspended_count() > 0
    }

    /// Number of Zone A daemons currently suspended awaiting Zone B return to idle.
    #[inline(always)]
    pub fn suspended_count() -> usize {
        let mut n = 0usize;
        for &v in suspended_mut().iter() {
            n += usize::from(v != 0);
        }
        n
    }

    /// Atomically take and clear all suspended daemon inodes.
    pub fn take_suspended_inos() -> [u16; MAX_BG_SLOTS] {
        let list = suspended_mut();
        let copy = *list;
        *list = [0; MAX_BG_SLOTS];
        copy
    }

    /// Locate an already-running Zone A slot backed by KernFS inode `ino` (idempotent launch).
    pub fn find_slot_by_ino(ino: u16) -> Option<usize> {
        if ino == 0 {
            return None;
        }
        slots_ref()
            .iter()
            .position(|s| s.active && s.pkg_ino == ino && s.entry_point != 0)
    }

    /// Bind the backing KernFS inode `ino` to an allocated Zone A slot.
    pub fn set_slot_ino(slot_idx: usize, ino: u16) {
        if let Some(s) = slots_mut().get_mut(slot_idx) {
            s.pkg_ino = ino;
        }
        Self::clear_suspended_ino(ino);
    }

    /// Returns the currently executing Zone A background slot during its start or tick callback.
    #[inline(never)]
    pub fn active_bg_slot() -> Option<&'static BgSlot> {
        let idx = unsafe { *core::ptr::addr_of!(ACTIVE_BG_IDX) } as usize;
        slots_ref().get(idx).filter(|s| s.active)
    }

    /// Number of currently active resident background tasks.
    pub fn active_count() -> usize {
        let mut n = 0usize;
        for s in slots_ref() {
            n += usize::from(s.active);
        }
        n
    }

    /// Fast check: true if a Zone A overlay daemon (e.g. `modald.dmn`) is currently borrowing
    /// the foreground P1 v2 app's ephemeral page-cache tail during a blocking modal.
    #[inline(always)]
    pub fn has_borrowed_p1() -> bool {
        unsafe { *core::ptr::addr_of!(BORROWED_P1_SLOT) != 0xFF }
    }

    /// Release any daemon borrowing the foreground P1 v2 page-cache tail, cleanly parking its
    /// hooks back into `PARKED_HOOKS` so the foreground app regains its full page cache.
    #[inline(never)]
    pub fn release_borrowed_p1() {
        let idx = unsafe {
            let cur = *core::ptr::addr_of!(BORROWED_P1_SLOT);
            *core::ptr::addr_of_mut!(BORROWED_P1_SLOT) = 0xFF;
            cur
        };
        if (idx as usize) < MAX_BG_SLOTS {
            Self::evict_slot(idx as usize, 1);
        }
    }

    /// Byte watermark of Zone A currently reserved by active background tasks (`0` when idle,
    /// Compute `(used_end, live_sum)` in a single scan over active Zone A slots (excluding any
    /// P1-tail borrowed slot), both 8-byte aligned.
    #[inline(never)]
    fn zone_a_stats() -> (usize, usize) {
        let borrowed = unsafe { *core::ptr::addr_of!(BORROWED_P1_SLOT) } as usize;
        let mut max_end = 0usize;
        let mut sum = 0usize;
        for (i, s) in slots_ref().iter().enumerate() {
            if s.active && i != borrowed {
                max_end = max_end.max(s.end_off());
                sum += s.arena_len as usize;
            }
        }
        ((max_end + 7) & !7, (sum + 7) & !7)
    }

    /// always 8-byte aligned and `<= ZONE_A_MAX_BYTES`). Excludes any P1-tail borrowed slot.
    pub fn zone_a_used_bytes() -> usize {
        Self::zone_a_stats().0
    }

    /// Total live bytes actually occupied by active Zone A slots (excluding fragmented holes
    /// and any P1-tail borrowed slot).
    pub fn live_bytes() -> usize {
        Self::zone_a_stats().1
    }

    /// Returns `true` when Zone A contains reclaimable hole bytes below a live slot and at least
    /// one active slot is backed by a KernFS inode (`pkg_ino != 0`) so compaction can reload it.
    pub fn is_fragmented() -> bool {
        let (used, live) = Self::zone_a_stats();
        used > live && slots_ref().iter().any(|s| s.active && s.pkg_ino != 0)
    }

    #[cfg(test)]
    pub(crate) fn compact_in_place_for_test() {
        let mut cursor = 0usize;
        for idx in Self::prio_order() {
            let s = &mut slots_mut()[idx as usize];
            if s.active && s.pkg_ino != 0 {
                s.arena_off = cursor as u16;
                cursor = (cursor + s.arena_len as usize + 7) & !7;
            }
        }
    }
    /// cleanly unloads all KernFS-backed active slots and returns their `pkg_ino`s in descending
    /// priority order (`Safety > Capture > Radio > Ui > Idle`) so reloading packs high-priority
    /// services at `[0..]` and eliminates every fragmented hole.
    #[inline(never)]
    pub fn prepare_compact_inos() -> ([u16; MAX_BG_SLOTS], usize) {
        let mut out = [0u16; MAX_BG_SLOTS];
        if super::native_runner::slot_ref().is_loaded
            || Self::active_bg_slot().is_some()
            || !Self::is_fragmented()
        {
            return (out, 0);
        }
        crate::services::lang::reset_arena_cache();

        let mut n = 0usize;
        for &idx in &Self::prio_order() {
            let idx = idx as usize;
            let s = &slots_ref()[idx];
            if s.active && s.pkg_ino != 0 {
                out[n] = s.pkg_ino;
                n += 1;
                Self::swap_slot_tail(s, false);
                Self::evict_slot(idx, 0);
            }
        }
        (out, n)
    }

    #[inline(always)]
    fn zone_a_limit() -> usize {
        let fg = super::native_runner::slot_ref();
        if fg.is_loaded {
            (fg.arena_off as usize).min(ZONE_A_MAX_BYTES)
        } else {
            ZONE_A_MAX_BYTES
        }
    }

    /// Find the lowest 8-byte-aligned disjoint Zone A offset of length `aligned_len` (first-fit,
    /// reusing gaps left by unloaded driver modules without heap fragmentation).
    fn find_zone_a_gap(aligned_len: usize) -> Option<usize> {
        Self::find_zone_a_gap_within(aligned_len, Self::zone_a_limit(), 0, false)
    }

    /// Check whether evicting strictly lower-priority non-`Safety` slots (or dormant same-priority
    /// slots when `evict_dormant_eq` is set) would yield a contiguous gap of `aligned_len`.
    fn can_fit_after_evicting(
        aligned_len: usize,
        priority: Priority,
        evict_dormant_eq: bool,
    ) -> bool {
        Self::find_zone_a_gap_within(
            aligned_len,
            Self::zone_a_limit(),
            priority as u8,
            evict_dormant_eq,
        )
        .is_some()
    }

    #[inline(never)]
    fn find_zone_a_gap_within(
        aligned_len: usize,
        zone_a_limit: usize,
        min_prio: u8,
        evict_dormant_eq: bool,
    ) -> Option<usize> {
        const LANG_CACHE_MAX_BYTES: usize = 272;
        if aligned_len > zone_a_limit {
            return None;
        }
        let slots = slots_ref();
        let ignore_lang = min_prio != 0 || evict_dormant_eq;
        let lang_end = if ignore_lang {
            0
        } else {
            (crate::services::lang::zone_a_end_bytes() + 7) & !7
        };
        let lang_start = lang_end.saturating_sub(LANG_CACHE_MAX_BYTES) & !7;

        let keep = |s: &BgSlot| {
            if !s.active {
                return false;
            }
            if s.priority == Priority::Safety {
                return true;
            }
            let p = s.priority as u8;
            if evict_dormant_eq && p == min_prio && s.wake_mask == 0 {
                return false;
            }
            min_prio == 0 || p >= min_prio
        };

        let mut best: Option<usize> = None;
        for k in 0..=(MAX_BG_SLOTS + 1) {
            let cand = if k == 0 {
                0
            } else if k == MAX_BG_SLOTS + 1 {
                if lang_end == 0 {
                    continue;
                }
                lang_end
            } else {
                let s = &slots[k - 1];
                if !keep(s) {
                    continue;
                }
                (s.end_off() + 7) & !7
            };
            let cand_end = cand + aligned_len;
            if cand_end > zone_a_limit {
                continue;
            }
            if lang_end > 0 && cand < lang_end && cand_end > lang_start {
                continue;
            }
            let mut overlaps = false;
            for other in slots {
                if keep(other) && cand < other.end_off() && cand_end > other.arena_off as usize {
                    overlaps = true;
                    break;
                }
            }
            if !overlaps && best.is_none_or(|b| cand < b) {
                best = Some(cand);
            }
        }
        best
    }

    /// Cleanly evict Zone A slot `idx` (`park_mode`: `0` = reap only, `1` = hibernate + park hooks
    /// without `SUSPENDED_INOS` ping-pong, `2` = hibernate + `SUSPENDED_INOS` + park hooks).
    #[inline(never)]
    fn evict_slot(idx: usize, park_mode: u8) {
        let Some(s) = slots_ref().get(idx).copied().filter(|s| s.active) else {
            return;
        };
        let (pid, pkg_ino, has_entry) = (s.pid, s.pkg_ino, s.entry_point != 0);
        if park_mode != 0 && pkg_ino != 0 {
            Self::swap_slot_tail(&s, false);
            if park_mode >= 2 {
                Self::record_suspended_ino(pkg_ino);
            }
            for entry in super::syscall::service::service_registry_mut()
                .entries
                .iter()
            {
                if entry.is_active() && entry.provider_pid == pid {
                    Self::park_hook(entry.interface_id, pkg_ino);
                }
            }
        }
        if has_entry {
            let _ = Self::invoke_slot_op(idx, kernel::proc::abi::KRX_OP_EXIT, core::ptr::null());
        }
        Self::stop_pid(pid);
        if pid.0 != 0 {
            crate::orchestrator::reap_pid_only(pid);
        }
    }

    #[inline(never)]
    fn swap_slot_tail(s: &BgSlot, is_in: bool) {
        if !s.active || s.pkg_ino == 0 || super::syscall::service::is_swap_wake_active() {
            return;
        }
        let arena_base = crate::data::arena::arena_base_ptr() as usize;
        let slot_start = arena_base + s.arena_off as usize;
        let slot_end = arena_base + s.end_off();
        let got = s.got_base as usize;
        if got > slot_start && got < slot_end {
            let len = slot_end - got;
            if len <= 480 {
                let req = ::abi::KrxSwapReq {
                    key: 0x80 | (s.pkg_ino & 0x7F),
                    len: len as u16,
                    ptr: got as u32,
                    reserved: [0; 2],
                };
                let op = if is_in {
                    ::abi::SWAP_OP_GET
                } else {
                    ::abi::SWAP_OP_PUT
                };
                let _ = super::syscall::service::dispatch_kernel_hook(
                    ::abi::SVC_SWAP,
                    op,
                    &raw const req as *const (),
                );
            }
        }
    }

    #[inline(always)]
    pub fn slot_pid(slot_idx: usize) -> Option<Pid> {
        slots_ref()
            .get(slot_idx)
            .filter(|s| s.active && s.pid.0 != 0)
            .map(|s| s.pid)
    }

    /// Restore a previously hibernated Zone A daemon's mutable tail (zero-cost no-op if none).
    #[inline(always)]
    pub fn restore_slot_tail(slot_idx: usize) {
        if let Some(s) = slots_ref().get(slot_idx).copied() {
            Self::swap_slot_tail(&s, true);
        }
    }

    /// Pick the best evictable non-`Safety` Zone A slot whose priority is `< max_prio`
    /// (or `== max_prio` with `wake_mask == 0` when `allow_dormant_eq` is true).
    #[inline(never)]
    pub(crate) fn pick_victim(max_prio: u8, prefer_high_end: bool, allow_dormant_eq: bool) -> Option<usize> {
        let slots = slots_ref();
        let mut victim: Option<usize> = None;
        for (idx, s) in slots.iter().enumerate() {
            let p = s.priority as u8;
            if !s.active
                || s.priority == Priority::Safety
                || p > max_prio
                || (p == max_prio && (!allow_dormant_eq || s.wake_mask != 0))
            {
                continue;
            }
            let replace = match victim {
                None => true,
                Some(v) => {
                    let cur = &slots[v];
                    let cp = cur.priority as u8;
                    if prefer_high_end {
                        s.end_off() > cur.end_off() || (s.end_off() == cur.end_off() && p < cp)
                    } else {
                        p < cp || (p == cp && s.end_off() > cur.end_off())
                    }
                }
            };
            if replace {
                victim = Some(idx);
            }
        }
        victim
    }

    /// Suspend and reap a single lowest-priority non-`Safety` Zone A slot (used to recover
    /// when `PROC_TABLE` is full so foreground launches never fail with `Out of RAM.`).
    #[inline(never)]
    pub fn reclaim_one_slot() -> bool {
        if let Some(idx) = Self::pick_victim(u8::MAX, false, false) {
            Self::evict_slot(idx, 2);
            true
        } else {
            false
        }
    }

    #[cfg(feature = "krx_paged")]
    #[inline(never)]
    fn try_p1_tail_alloc(idx: usize, aligned_len: usize, def_wake: u8) -> u32 {
        let fg = super::native_runner::slot_ref();
        let fg_p1_base = if fg.is_loaded && fg.is_paged && fg.window.cache.cache_base_off > 0 {
            (fg.arena_off as usize) + (fg.window.cache.cache_base_off as usize)
        } else {
            0
        };
        let modal = crate::orchestrator::compositor::active_modal_mut();
        let swap = super::syscall::service::is_swap_wake_active();
        let can_borrow = !Self::has_borrowed_p1()
            && (modal.is_blocking_active() || modal.lock_overlay_active || swap);
        let (raw_off, wake, is_borrow) =
            if can_borrow && (fg_p1_base > 0 || (!fg.is_loaded && swap)) {
                (
                    if fg_p1_base > 0 {
                        fg_p1_base
                    } else {
                        crate::data::arena::zone_a_used_bytes()
                    },
                    0,
                    true,
                )
            } else if fg_p1_base > 0 && fg.window.cache.active_slots > 0 {
                (
                    fg_p1_base
                        + (fg.window.cache.active_slots as usize)
                            * (fg.window.cache.page_size() as usize),
                    def_wake,
                    false,
                )
            } else {
                return u32::MAX;
            };
        let cand_off = (raw_off + 7) & !7;
        let cand_end = cand_off.saturating_add(aligned_len);
        if cand_end <= crate::data::arena::TRANSIENT_ARENA_BYTES
            && !slots_ref()
                .iter()
                .any(|s| s.active && cand_off < s.end_off() && cand_end > s.arena_off as usize)
        {
            if is_borrow {
                if fg.is_loaded {
                    super::native_runner::invalidate_paged_cache();
                }
                unsafe { *core::ptr::addr_of_mut!(BORROWED_P1_SLOT) = idx as u8 };
            }
            (cand_off as u32) | ((wake as u32) << 16)
        } else {
            u32::MAX
        }
    }

    /// Reserve a disjoint 8-byte-aligned Zone A sub-slice for a resident background task or driver module.
    /// Automatically reclaims the rebuildable `.lng` cache or strictly lower-priority non-`Safety`
    /// slots if needed to prevent OOM. Returns `(slot_idx, arena_offset)` on success.
    pub fn alloc_slot(
        pid: Pid,
        exec_type: KrxExecType,
        priority: Priority,
        caps: CapabilitySet,
        size_bytes: usize,
        period_ms: u16,
    ) -> Result<(usize, usize), BgError> {
        if size_bytes == 0 || size_bytes > ZONE_A_MAX_BYTES {
            return Err(BgError::InvalidSize);
        }
        let aligned_len = (size_bytes + 7) & !7;
        let def_wake = if period_ms > 0 {
            ::abi::sub::wake::TICK | ::abi::sub::wake::IPC
        } else {
            ::abi::sub::wake::IPC
        };
        let mut chosen: Option<(usize, usize, u8)> = None;
        let mut err = BgError::OutOfArena;
        for _ in 0..=MAX_BG_SLOTS {
            let free_idx = slots_ref().iter().position(|s| !s.active);
            if let (Some(idx), Some(base_off)) = (free_idx, free_idx.and_then(|_| Self::find_zone_a_gap(aligned_len))) {
                chosen = Some((idx, base_off, def_wake));
                break;
            }
            // Step 1: evict rebuildable `.lng` arena cache before touching any live service.
            if free_idx.is_some() && crate::services::lang::zone_a_end_bytes() > 0 {
                crate::services::lang::reset_arena_cache();
                continue;
            }
            // Step 2: evict strictly lower-priority non-Safety slots if eviction can succeed.
            if Self::can_fit_after_evicting(aligned_len, priority, false)
                && let Some(v) = Self::pick_victim(priority as u8, false, false)
            {
                Self::evict_slot(v, 2);
                continue;
            }
            // Step 3: park dormant (`wake_mask == 0`) same-priority daemons (e.g. `notifyd` <-> `modald`)
            // into `PARKED_HOOKS` without adding to `SUSPENDED_INOS` (zero ping-pong, zero active eviction).
            if Self::can_fit_after_evicting(aligned_len, priority, true)
                && let Some(v) = Self::pick_victim(priority as u8, false, true)
            {
                Self::evict_slot(v, 1);
                continue;
            }
            // Step 4 & 5: transient P1 tail borrow (`modald`/`swap.dmn`) or unclaimed upper-tail
            // allocation above a P1 v2 foreground app's active page cache (e.g. `fmradio` + `bk1080`).
            #[cfg(feature = "krx_paged")]
            if let Some(idx) = free_idx {
                let packed = Self::try_p1_tail_alloc(idx, aligned_len, def_wake);
                if packed != u32::MAX {
                    chosen = Some((idx, (packed & 0xFFFF) as usize, (packed >> 16) as u8));
                    break;
                }
            }
            if free_idx.is_none() {
                err = BgError::SlotsFull;
            }
            break;
        }
        let Some((idx, base_off, wake)) = chosen else {
            return Err(err);
        };
        let slot = &mut slots_mut()[idx];
        slot.pid = pid;
        slot.exec_type = exec_type as u8;
        slot.priority = priority;
        slot.active = true;
        slot.arena_off = base_off as u16;
        slot.arena_len = aligned_len as u16;
        slot.period_ms = period_ms;
        slot.pkg_ino = 0;
        slot.wake_mask = wake;
        slot.wake_pending = 0;
        slot.entry_point = 0;
        slot.got_base = 0;
        slot.caps = caps;
        slot.last_tick_ms = 0;
        Ok((idx, base_off))
    }

    fn slot_by_pid_mut(pid: u8) -> Option<&'static mut BgSlot> {
        if pid == 0 {
            return None;
        }
        slots_mut().iter_mut().find(|s| s.active && s.pid.0 == pid)
    }

    /// Update a resident Zone A slot's event wake bitmask and timer period (`period_ms = 0` = pure event-driven, 0% idle CPU).
    pub fn set_wait_mask(pid: Pid, wake_mask: u8, period_ms: u16) -> bool {
        let Some(slot) = Self::slot_by_pid_mut(pid.0) else {
            return false;
        };
        slot.wake_mask = wake_mask;
        slot.period_ms = period_ms;
        true
    }

    /// Fast 2-cycle check: true if any Zone A daemon has a latched hardware/IPC wake pending.
    #[inline(always)]
    pub fn has_pending_wakes() -> bool {
        unsafe { *core::ptr::addr_of!(ANY_WAKE_PENDING) }
    }

    /// Latch `wake_bit` (`abi::sub::wake::*`) on `pid` (`pid != 0`), or broadcast to every
    /// active Zone A slot subscribed to `wake_bit` (`pid == 0`).
    #[inline(never)]
    fn notify_inner(pid: u8, wake_bit: u8) -> usize {
        if wake_bit == 0 {
            return 0;
        }
        let mut count = 0usize;
        for s in slots_mut().iter_mut() {
            if !s.active {
                continue;
            }
            if (pid != 0 && s.pid.0 == pid) || (pid == 0 && (s.wake_mask & wake_bit) != 0) {
                s.wake_pending |= wake_bit;
                if (s.wake_mask & wake_bit) != 0 {
                    unsafe { *core::ptr::addr_of_mut!(ANY_WAKE_PENDING) = true };
                }
                count += 1;
            }
        }
        count
    }

    /// Latch a wake event bit (`abi::sub::wake::*`) on the Zone A slot owned by `pid`.
    #[inline(always)]
    pub fn notify_pid(pid: u8, wake_bit: u8) -> bool {
        pid != 0 && Self::notify_inner(pid, wake_bit) != 0
    }

    /// Latch `wake_bit` (`abi::sub::wake::*`) on every active Zone A slot subscribed to it.
    #[inline(always)]
    pub fn notify_mask(wake_bit: u8) -> usize {
        Self::notify_inner(0, wake_bit)
    }

    /// Locate the Zone A slot index owned by `pid` (if active and ready).
    pub fn find_slot_by_pid(pid: u8) -> Option<usize> {
        if pid == 0 {
            return None;
        }
        slots_ref()
            .iter()
            .position(|s| s.active && s.pid.0 == pid && s.entry_point != 0)
    }

    /// Bind the relocated Thumb-1 entry point and GOT base for an allocated Zone A slot.
    pub fn activate(slot_idx: usize, entry_point: usize, got_base: u32) -> bool {
        let Some(slot) = slots_mut().get_mut(slot_idx) else {
            return false;
        };
        if !slot.active {
            return false;
        }
        slot.entry_point = entry_point;
        slot.got_base = got_base;
        true
    }

    /// Stop and release the Zone A slot owned by `pid`.
    pub fn stop_pid(pid: Pid) -> bool {
        if pid.0 == 0 {
            return false;
        }
        let Some(idx) = slots_ref()
            .iter()
            .position(|s| s.active && s.pid.0 == pid.0)
        else {
            return false;
        };
        let slot = &mut slots_mut()[idx];
        slot.active = false;
        slot.pid = Pid(0);
        slot.pkg_ino = 0;
        slot.entry_point = 0;
        unsafe {
            if *core::ptr::addr_of!(BORROWED_P1_SLOT) as usize == idx {
                *core::ptr::addr_of_mut!(BORROWED_P1_SLOT) = 0xFF;
            }
        }
        true
    }

    /// Reap any active Zone A background slot whose backing KernFS inode was deleted or replaced
    /// (e.g. live RigWire overwrite or uninstall of `/apps/notifyd.dmn` or `/apps/bk1080.drv`).
    pub fn reap_stale_inos<D: kernfs::BlockDevice>(storage: &mut kernfs::KernFS<'_, D>) -> usize {
        let mut reaped = 0usize;
        for i in 0..MAX_BG_SLOTS {
            let (active, pid, ino) = {
                let s = &slots_ref()[i];
                (s.active, s.pid, s.pkg_ino)
            };
            if active && ino != 0 && storage.read_ino_at(ino, 0, &mut [0u8; 1]).is_err() {
                let _ = Self::invoke_slot_op(i, kernel::proc::abi::KRX_OP_EXIT, core::ptr::null());
                crate::orchestrator::reap_pid_only(pid);
                reaped += 1;
            }
        }
        reaped
    }

    /// Reclaim Zone A RAM until at least `needed_zone_b` bytes are available for a foreground app
    /// (never evicting `Priority::Safety`):
    /// 1. Evicts rebuildable `.lng` cache first (zero service disruption).
    /// 2. If Zone A is fragmented and compacting holes alone satisfies `needed_zone_b`, compacts
    ///    without suspending ANY service.
    /// 3. Suspends lowest-priority non-`Safety` slots first (`Idle` before `Ui` before `Radio`,
    ///    ties broken by highest `end_off`), recording their inodes for auto-respawn, and compacts
    ///    any surviving higher-priority slots down to `[0..]` so e.g. `bk1080.drv` (`Radio`)
    ///    coexists with `fmradio.pkg` even if it originally loaded above `notifyd.dmn` (`Idle`).
    #[inline(never)]
    pub fn reclaim_for_foreground(needed_zone_b: usize) -> usize {
        // 1. Always evict the rebuildable `.lng` cache before touching any live service.
        if crate::data::arena::TRANSIENT_ARENA_BYTES
            .saturating_sub(crate::data::arena::zone_a_used_bytes())
            < needed_zone_b
            && crate::services::lang::zone_a_end_bytes() > 0
        {
            crate::services::lang::reset_arena_cache();
        }
        // 2. Suspend lowest-priority non-Safety slots until live bytes fit, compacting holes when sufficient.
        loop {
            let used = crate::data::arena::zone_a_used_bytes();
            let free_b = crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(used);
            let split_trap = used > 0 && used < 2_048 && free_b < needed_zone_b + 2_048;
            if free_b >= needed_zone_b && !split_trap {
                return used;
            }
            // If surviving live bytes ALREADY fit once holes are compacted, compact now!
            if crate::data::arena::TRANSIENT_ARENA_BYTES.saturating_sub(Self::live_bytes())
                >= needed_zone_b
                && Self::is_fragmented()
            {
                super::loader::compact_zone_a();
                let compacted = crate::data::arena::zone_a_used_bytes();
                if compacted < used {
                    continue;
                }
            }
            // Pick the lowest-priority active non-Safety slot (ties broken by highest end_off).
            // When `pkg_ino == 0` (synthetic test slots that cannot reload), prefer highest end_off
            // so evicting directly lowers the watermark.
            let can_compact = slots_ref().iter().any(|s| s.active && s.pkg_ino != 0);
            let max_p = if free_b >= needed_zone_b { 0 } else { u8::MAX };
            if let Some(idx) = Self::pick_victim(max_p, !can_compact, false) {
                Self::evict_slot(idx, 2);
            } else {
                return used;
            }
            let after = crate::data::arena::zone_a_used_bytes();
            if after >= used && !Self::is_fragmented() {
                return after;
            }
        }
    }
}
