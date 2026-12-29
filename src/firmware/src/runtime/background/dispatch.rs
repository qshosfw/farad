//! Cooperative Zone A Priority Scheduler, Fault Containment, and Hook/Overlay Dispatch.

#[cfg(test)]
use super::BgSlot;
use super::{ACTIVE_BG_IDX, ANY_WAKE_PENDING, BgManager, MAX_BG_SLOTS, slots_mut, slots_ref};
use kernel::proc::Pid;
use kernel::sched::Priority;

impl BgManager {
    /// Return slot indices ordered from highest to lowest priority.
    pub(super) fn prio_order() -> [u8; MAX_BG_SLOTS] {
        let s = slots_ref();
        let mut ord = [0u8, 1, 2, 3, 4, 5];
        let mut i = 1usize;
        while i < MAX_BG_SLOTS {
            let mut j = i;
            while j > 0
                && (s[ord[j] as usize].priority as u8) > (s[ord[j - 1] as usize].priority as u8)
            {
                ord.swap(j, j - 1);
                j -= 1;
            }
            i += 1;
        }
        ord
    }

    /// Cooperatively dispatch all due background tasks in strict priority order
    /// (`Safety > Capture > Radio > Ui > Idle`), returning the number of tasks ticked.
    #[cfg(test)]
    pub fn tick_due<F: FnMut(&BgSlot)>(now_ms: u32, mut run: F) -> usize {
        let mut ran = 0usize;
        for idx in Self::prio_order() {
            let slot = &mut slots_mut()[idx as usize];
            if slot.is_due(now_ms) {
                slot.last_tick_ms = now_ms;
                run(slot);
                ran += 1;
            }
        }
        ran
    }

    #[inline(never)]
    fn contain_bg_fault(pid: Pid) {
        if let Some(pcb) = crate::orchestrator::proc_table_mut().find_mut(pid) {
            pcb.health.record_fault();
        }
        super::super::fault::consume_bg_fault(pid);
        crate::orchestrator::reap_pid_only(pid);
    }

    #[inline(never)]
    fn invoke_slot_fn(slot_idx: usize, fn_ptr: usize, op: u32, param: *const ()) -> u32 {
        let Some(s) = slots_ref().get(slot_idx) else {
            return 0xFFFF_FFFF;
        };
        if !s.active || fn_ptr == 0 {
            return 0xFFFF_FFFF;
        }
        let pid = s.pid;
        let api = kernel::proc::abi::KrxApiTable::with_call(
            s.caps.raw(),
            super::super::syscall::kern_call,
        );
        let res = unsafe {
            let prev = *core::ptr::addr_of!(ACTIVE_BG_IDX);
            *core::ptr::addr_of_mut!(ACTIVE_BG_IDX) = slot_idx as u8;
            let r = super::super::native_runner::invoke_krx_native(
                fn_ptr,
                s.got_base,
                op,
                &raw const api,
                param,
            );
            *core::ptr::addr_of_mut!(ACTIVE_BG_IDX) = prev;
            r
        };
        if res == kernel::runtime::fault::KRX_FAULT_SENTINEL {
            Self::contain_bg_fault(pid);
        }
        res
    }

    /// Invoke an op (`KRX_OP_START` or `KRX_OP_EVENT`) on a resident Zone A slot with its
    /// own `Pid` and `CapabilitySet` bound for `kern_call`.
    pub fn invoke_slot_op(slot_idx: usize, op: u32, param: *const ()) -> u32 {
        let Some(s) = slots_ref().get(slot_idx) else {
            return 0xFFFF_FFFF;
        };
        Self::invoke_slot_fn(slot_idx, s.entry_point, op, param)
    }

    /// Invoke an arbitrary Thumb-1 hook function owned by resident Zone A driver `pid` directly
    /// on the caller's stack with the driver's `got_base` (`r9`) and `CapabilitySet` bound.
    pub fn invoke_hook_pid(pid: Pid, fn_ptr: usize, op: u32, param: *const ()) -> Option<u32> {
        let idx = Self::find_slot_by_pid(pid.0)?;
        if fn_ptr == 0 {
            return None;
        }
        let res = Self::invoke_slot_fn(idx, fn_ptr, op, param);
        if res == kernel::runtime::fault::KRX_FAULT_SENTINEL {
            None
        } else {
            Some(res)
        }
    }

    /// Generic Zone A overlay dispatcher (`0 B` SRAM):
    /// - `op == KRX_OP_RENDER`: render all active slots with `wake::OVERLAY`.
    /// - `op == KRX_OP_EVENT`: offer `(key, state)` to slots with `wake::OVERLAY_KEY`, returning `true` if consumed.
    #[inline(never)]
    pub fn overlay_dispatch(op: u32, key: u8, state: u8) -> bool {
        let is_ev = op == kernel::proc::abi::KRX_OP_EVENT;
        let mask = if is_ev {
            ::abi::sub::wake::OVERLAY_KEY
        } else {
            ::abi::sub::wake::OVERLAY
        };
        let kev = kernel::proc::abi::KrxEvent {
            kind: kernel::proc::abi::KRX_EV_KEY,
            key,
            flags: 0,
            reserved: 0,
            payload: state as u32,
        };
        let param = if is_ev {
            &raw const kev as *const ()
        } else {
            core::ptr::null()
        };
        let mut i = 0usize;
        while i < MAX_BG_SLOTS {
            let s = &slots_ref()[i];
            if s.active && (s.wake_mask & mask) != 0 {
                let rc = Self::invoke_slot_op(i, op, param);
                if is_ev
                    && rc != 0
                    && rc != 0xFFFF_FFFF
                    && rc != kernel::runtime::fault::KRX_FAULT_SENTINEL
                {
                    return true;
                }
            }
            i += 1;
        }
        false
    }

    /// Enforce `daemon_budget_ms` & `max_strikes` on a non-`Safety` Zone A slot:
    /// demotes priority by one tier on budget overrun and quarantines/reaps after `max_strikes`.
    pub(crate) fn enforce_budget(idx: usize, elapsed_ms: u32, budget_ms: u8, max_strikes: u8) {
        if elapsed_ms <= budget_ms as u32 {
            return;
        }
        let (pid, is_safety) = {
            let s = &mut slots_mut()[idx];
            if !s.active || s.priority == Priority::Safety {
                return;
            }
            s.priority = match s.priority {
                Priority::Capture => Priority::Radio,
                Priority::Radio => Priority::Ui,
                _ => Priority::Idle,
            };
            (s.pid, false)
        };
        let _ = is_safety;
        let faults = if let Some(pcb) = crate::orchestrator::proc_table_mut().find_mut(pid) {
            pcb.health.record_fault();
            pcb.health.faults
        } else {
            1
        };
        if max_strikes > 0 && faults >= max_strikes {
            crate::orchestrator::reap_pid_only(pid);
        }
    }

    /// Unified cooperative Zone A dispatcher:
    /// - `events_only = true`: sub-1ms fast path for latched hardware/IPC wakes (`AUD_DMA`,
    ///   `USB_EP`, `RF_RX`, `SERIAL_PROTO`, `IPC`), skipping periodic `TICK` timers.
    /// - `events_only = false`: full periodic + event sweep from the orchestrator tick.
    /// Returns `true` if any active Zone A service has `wake::OVERLAY` armed.
    #[inline(never)]
    fn dispatch_due(now_ms: u32, events_only: bool) -> bool {
        if events_only {
            if !Self::has_pending_wakes() {
                return false;
            }
            unsafe { *core::ptr::addr_of_mut!(ANY_WAKE_PENDING) = false };
        }
        let apps_cfg = &crate::master_config_ref().apps;
        let (budget_ms, max_strikes) = (apps_cfg.daemon_budget_ms.max(2), apps_cfg.max_strikes);
        let mut has_ov = false;
        for &idx in &Self::prio_order() {
            let idx = idx as usize;
            let (reason, is_safety, is_overlay) = {
                let s = &mut slots_mut()[idx];
                if !s.active || s.entry_point == 0 {
                    continue;
                }
                let r = if events_only {
                    s.wake_pending & s.wake_mask
                } else {
                    s.due_reason(now_ms)
                };
                if r == 0 {
                    continue;
                }
                s.wake_pending &= !r;
                if (r & ::abi::sub::wake::TICK) != 0 {
                    s.last_tick_ms = now_ms;
                }
                (
                    r,
                    s.priority == Priority::Safety,
                    (s.wake_mask & ::abi::sub::wake::OVERLAY) != 0,
                )
            };
            if is_overlay {
                has_ov = true;
            }
            let min_margin = if is_safety { 256 } else { 320 };
            if kernel::sys::SystemDiagnostics::stack_margin_bytes() < min_margin {
                continue;
            }
            let tick_ev = kernel::proc::abi::KrxEvent {
                kind: kernel::proc::abi::KRX_EV_TICK,
                key: 0,
                flags: reason,
                reserved: 0,
                payload: reason as u32,
            };
            let t0 = py32_hal::delay::millis();
            let _ = Self::invoke_slot_op(
                idx,
                kernel::proc::abi::KRX_OP_EVENT,
                &raw const tick_ev as *const (),
            );
            let elapsed = py32_hal::delay::millis().wrapping_sub(t0);
            Self::enforce_budget(idx, elapsed, budget_ms, max_strikes);
        }
        has_ov
    }

    /// Sub-1ms fast event pump called from the 1 ms system loop when hardware/IPC wakes latch.
    #[inline(always)]
    pub fn dispatch_pending_wakes(now_ms: u32) -> bool {
        Self::dispatch_due(now_ms, true)
    }

    /// Cooperative OS tick hook called from the orchestrator when background tasks are loaded.
    /// Returns `true` if any active Zone A service has `wake::OVERLAY` armed and actually ran
    /// (requesting a compositor redraw without forcing 33 FPS redraws on idle/stationary overlays).
    #[inline(always)]
    pub fn tick_system(now_ms: u32) -> bool {
        Self::dispatch_due(now_ms, false)
    }
}

#[cfg(test)]
mod overlay_wake_tests {
    use super::*;
    use crate::runtime::background::tests::BgTestGuard;
    use ::abi::CapabilitySet;
    use ::abi::sub::wake;
    use kernel::runtime::KrxExecType;

    #[test]
    fn stationary_overlay_daemon_never_spams_dirty_render_on_unrelated_wakes() {
        let _guard = BgTestGuard::lock();
        BgManager::reset();

        // Slot 0: stationary overlay daemon (e.g. sticky notifyd toast: OVERLAY | OVERLAY_KEY, no TICK).
        let (ov_slot, _) = BgManager::alloc_slot(
            Pid(40),
            KrxExecType::Daemon,
            Priority::Ui,
            CapabilitySet::NONE,
            256,
            0,
        )
        .unwrap();
        assert!(BgManager::activate(ov_slot, 0x1001, 0x2000_0000));
        assert!(BgManager::set_wait_mask(
            Pid(40),
            wake::OVERLAY | wake::OVERLAY_KEY,
            0
        ));

        // Slot 1: event-driven USB daemon (no OVERLAY).
        let (usb_slot, _) = BgManager::alloc_slot(
            Pid(41),
            KrxExecType::Driver,
            Priority::Radio,
            CapabilitySet::NONE,
            256,
            0,
        )
        .unwrap();
        assert!(BgManager::activate(usb_slot, 0x1001, 0x2000_0000));
        assert!(BgManager::set_wait_mask(Pid(41), wake::USB_EP, 0));

        // 1. Periodic tick_system with stationary overlay must NOT request a redraw (0% idle CPU).
        assert!(!BgManager::tick_system(100));
        assert!(!BgManager::tick_system(1_000));

        // 2. Unrelated USB_EP wake on slot 1 must NOT make dispatch_pending_wakes return true
        //    just because slot 0 has wake::OVERLAY armed!
        assert!(BgManager::notify_pid(41, wake::USB_EP));
        // Clear slot 1 entry_point so host test doesn't jump to synthetic 0x1001, while still
        // keeping ANY_WAKE_PENDING latched and slot 0 active with wake::OVERLAY.
        slots_mut()[usb_slot].entry_point = 0;
        assert!(!BgManager::dispatch_pending_wakes(1_050));

        BgManager::reset();
    }
}
