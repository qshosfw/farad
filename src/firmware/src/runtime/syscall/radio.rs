//! Radio & Broadcast FM System Call Handlers (`Op::RfTune`, `Op::RfVfo`, `Op::RfBulk`)
//! and Shared Radio Property Accessors (`0xE0..=0xF8`).

#[cfg(feature = "rf_fsk")]
use super::ptr_slice;
use super::{ptr_ref, ptr_ref_mut, ptr_slice_mut};
use crate::data::ChannelRecord;
#[cfg(feature = "rf_fsk")]
use kernel::proc::abi::KrxSymbol;
use kernel::proc::abi::{KrxRadioState, KrxSweepReq};
use kernel::service::radio::{
    Actor, ClaimIntent, CssTailMode, ModulationMode, RfPowerLevel, RfRes, SubaudibleTone,
    TxPayload, VfoSlot, claim_flags, tier,
};

#[inline(always)]
fn caller_actor() -> Actor {
    let pid = super::service::active_caller_pid();
    if pid > 1 {
        Actor::Proc(pid)
    } else {
        Actor::INPUT
    }
}

/// Result of an operation refused because the image lacks `Cap::RadioTx`.
pub const RF_TX_DENIED: usize = 0xFF;

#[inline(always)]
fn has_tx_cap() -> bool {
    super::has_cap(::abi::Cap::RadioTx)
}

#[inline(always)]
fn decode_vfo_slot(slot: u8) -> Option<VfoSlot> {
    match slot {
        0 => Some(VfoSlot::VfoA),
        1 => Some(VfoSlot::VfoB),
        2 => Some(VfoSlot::VfoC),
        _ => None,
    }
}

fn decode_subaudible(kind: u8, value: u16) -> SubaudibleTone {
    if value == 0 {
        return SubaudibleTone::None;
    }
    match kind {
        1 => SubaudibleTone::Ctcss(value),
        2 => SubaudibleTone::DcsNormal(value),
        3 => SubaudibleTone::DcsInverted(value),
        _ => SubaudibleTone::None,
    }
}

#[inline(always)]
fn sync_tx_irq(tx: bool) {
    crate::TX_ACTIVE_IRQ.store(tx, core::sync::atomic::Ordering::Release);
}

#[inline(never)]
fn tx_begin() -> (Actor, kernel::service::radio::RadioEnv) {
    let env = crate::services::radio::radio_env();
    sync_tx_irq(true);
    (caller_actor(), env)
}

#[inline(never)]
fn tx_end(rc: usize) -> usize {
    sync_tx_irq(crate::services::radio_mut().is_tx());
    rc
}

/// Read any live radio scalar (`0xE0..=0xF8`) through `Radio`.
pub fn radio_prop_get(id: u8) -> usize {
    use ::abi::prop;
    let r = crate::services::radio_mut();
    match id {
        prop::RF_FREQ => r.active().rx_frequency_hz as usize,
        prop::RF_BANDWIDTH => {
            let bw50 = r.active().bandwidth_50hz;
            if bw50 > 0 {
                (bw50 as usize) * 50
            } else {
                r.active().bandwidth().in_hz() as usize
            }
        }
        prop::RF_MODULATION => r.active().modulation as usize,
        prop::RF_SQUELCH => r.active().squelch_level as usize,
        prop::RF_TX_POWER => r.active().power_level() as usize,
        prop::RF_WATCH_MODE => {
            (r.active_vfo as usize)
                | ((r.watch_mode.code() as usize) << 8)
                | ((r.cross_band as usize) << 16)
                | ((r.bclo as usize) << 24)
        }
        prop::RF_TX => r.is_tx() as usize,
        prop::RF_RSSI => r.rssi_dbm() as i32 as u32 as usize,
        prop::RF_CARRIER => usize::from(r.is_carrier_open()),
        prop::RF_MONITOR => r.monitor as usize,
        prop::RF_CHIP_ID
        | prop::AUD_MIC_LEVEL
        | prop::RF_GLITCH..=prop::RF_NOISE
        | prop::RF_AFC..=prop::RF_CTCSS_SCAN => {
            const REG_LUT: [u8; 7] = [0x63, 0x66, 0x65, 0x6D, 0x6E, 0x6F, 0x68];
            let reg = if id == prop::RF_CHIP_ID {
                drivers::bk4829::registers::REG_CHIP_ID
            } else if id == prop::AUD_MIC_LEVEL {
                drivers::bk4829::registers::REG_AUDIO_AMP
            } else {
                REG_LUT[(id - prop::RF_GLITCH) as usize]
            };
            let raw = r.read_diag_reg(reg);
            if id == prop::RF_CTCSS_SCAN {
                if (raw & 0x8000) == 0 {
                    drivers::bk4829::subaudible::reg_to_ctcss_deci_hz(raw) as usize
                } else {
                    0
                }
            } else if id.wrapping_sub(prop::RF_GLITCH) <= (prop::RF_NOISE - prop::RF_GLITCH) {
                (raw & 0xFF) as usize
            } else {
                raw as usize
            }
        }
        prop::RF_SUBDATA_RX => r
            .poll_subdata_rx()
            .map_or(0, |w| 0x8000_0000usize | ((w as usize) & 0x00FF_FFFF)),
        prop::FM_RSSI..=prop::FM_MUTE => {
            #[cfg(feature = "krx_native")]
            {
                super::service::dispatch_kernel_hook(
                    ::abi::fold_hook_16(::abi::hook::RF_EXT_TUNER),
                    id as u32,
                    core::ptr::null(),
                )
                .unwrap_or(0) as usize
            }
            #[cfg(not(feature = "krx_native"))]
            0
        }
        _ => 0,
    }
}

pub fn set_rf_tx(val: usize) -> usize {
    let r = crate::services::radio_mut();
    if val != 0 {
        crate::services::abort_tones_on(r);
        crate::services::abort_dac_tone();
        let (actor, env) = tx_begin();
        let perm = r.request_tx_start(actor, tier::FG, TxPayload::Voice, &env);
        tx_end(if perm.is_granted() {
            0
        } else {
            (perm as usize) + 1
        })
    } else {
        r.request_tx_stop();
        tx_end(0)
    }
}

/// Write any live radio scalar (`0xE4..=0xF8`) through `Radio`.
pub fn radio_prop_set(id: u8, val: usize) -> usize {
    use ::abi::prop;
    let r = crate::services::radio_mut();
    let slot = r.active_vfo;
    match id {
        prop::RF_MODULATION => {
            r.set_modulation(slot, ModulationMode::from_u8(val as u8));
            0
        }
        prop::RF_SQUELCH => {
            r.set_squelch(slot, val as u8);
            0
        }
        prop::RF_TX_POWER => {
            r.set_power(slot, RfPowerLevel::from_u8(val as u8));
            0
        }
        prop::RF_AF_MODE => {
            r.set_af_mode_raw(val as u8);
            0
        }
        prop::RF_MIC_MUTE => {
            r.mute_mic(val != 0);
            0
        }
        prop::RF_AGC => {
            r.set_agc_enabled(val != 0);
            0
        }
        prop::RF_TX => set_rf_tx(val),
        prop::RF_MONITOR => {
            let target = if val >= 2 { !r.monitor } else { val != 0 };
            r.set_monitor(target);
            usize::from(r.monitor)
        }
        prop::RF_WATCH_MODE => usize::from(!r.apply_watch_packed(val as u32)),
        prop::RF_TAIL => {
            r.send_css_tail(CssTailMode::Tone55Hz);
            0
        }
        prop::RF_UNLOCK_VFO => {
            r.revoke_actor(caller_actor());
            0
        }
        prop::RF_SCRAMBLER => {
            r.set_scrambler_hz(val as u16);
            0
        }
        prop::RF_SUBDATA_TX => {
            if val != 0 && !has_tx_cap() {
                return RF_TX_DENIED;
            }
            r.set_subdata_tx((val as u32) & 0x00FF_FFFF, (val & (1 << 24)) != 0);
            0
        }
        #[cfg(feature = "krx_native")]
        prop::FM_RSSI..=prop::FM_MUTE => super::service::dispatch_kernel_hook(
            ::abi::fold_hook_16(::abi::hook::RF_EXT_TUNER),
            0x100 | (id as u32),
            val as *const (),
        )
        .map_or(::abi::Status::Unsupported.to_raw(), |r| r as usize),
        _ => 0,
    }
}

pub unsafe fn op_rf_tune(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::rf_tune;
    use kernel::service::radio::{Bandwidth, StepSetting};
    let r = crate::services::radio_mut();
    if a0 >= 16 {
        let Some(step) = StepSetting::from_request_hz(a2 as u32) else {
            return 1;
        };
        let slot = r.active_vfo;
        const BW_MAP: [Bandwidth; 4] = [
            Bandwidth::Narrow12k5,
            Bandwidth::Wide25k,
            Bandwidth::Narrow6k25,
            Bandwidth::WideOpen,
        ];
        let bw = if a1 >= 16 {
            r.slot_mut(slot).set_bandwidth_50hz(a1 as u16);
            None
        } else if let Some(&b) = BW_MAP.get(a1) {
            Some(b)
        } else {
            return 1;
        };
        r.tune(slot, a0 as u32, bw, Some(step));
        return 0;
    }
    let sub = a0 as u8;
    if sub == rf_tune::BURST && (a2 as u16) != 0 && !has_tx_cap() {
        return RF_TX_DENIED;
    }
    match sub {
        rf_tune::SUBAUDIBLE => {
            let mask = a1 as u8;
            let kind = (a1 >> 8) as u8;
            r.set_subaudible(
                (mask & 1) != 0,
                (mask & 2) != 0,
                decode_subaudible(kind, a2 as u16),
            );
            0
        }
        rf_tune::DTMF => {
            r.set_dtmf(a1 as u8, a2 as u8);
            0
        }
        rf_tune::BURST => {
            let dur = a2 as u16;
            if dur == 0 {
                r.stop_1750hz();
                tx_end(0)
            } else {
                let (actor, env) = tx_begin();
                tx_end(usize::from(!r.trigger_1750hz(actor, dur, &env)))
            }
        }
        rf_tune::TONES_RAW | rf_tune::TONES_HZ => {
            let (t1, g1) = (a1 as u16, (a1 >> 16) as u8);
            let (t2, g2) = (a2 as u16, (a2 >> 16) as u8);
            if sub == rf_tune::TONES_HZ {
                r.set_dual_tones_hz(t1, g1, t2, g2);
            } else {
                r.set_dual_tones_raw(t1, g1, t2, g2);
            }
            0
        }
        rf_tune::PROFILE => {
            let prof = if a1 == 0 {
                None
            } else {
                let Some(p) = (unsafe { ptr_ref::<::abi::KrxRfProfile>(a1 as *const _) }) else {
                    return 1;
                };
                Some(p)
            };
            r.set_rf_profile(caller_actor(), prof);
            0
        }
        rf_tune::VERNIER => {
            let Some(vfo) = decode_vfo_slot(a1 as u8) else {
                return 1;
            };
            r.set_fine_offset(vfo, a2 as i16);
            0
        }
        _ => 1,
    }
}

pub unsafe fn op_rf_vfo(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::rf_vfo;
    let r = crate::services::radio_mut();
    match a0 as u8 {
        rf_vfo::GET_CHANNEL | rf_vfo::SET_CHANNEL => {
            let is_get = (a0 as u8) == rf_vfo::GET_CHANNEL;
            let (Some(vfo), Some(rec)) = (decode_vfo_slot(a1 as u8), unsafe {
                ptr_ref_mut(a2 as *mut ChannelRecord)
            }) else {
                return 1;
            };
            if is_get {
                unsafe { core::ptr::write_bytes(rec, 0, 1) };
                rec.zone_mask = 1;
                r.save_channel(vfo, rec);
                let memory = r.mem_index[vfo.index().min(2)];
                return memory.map_or(0, |i| i as usize + 1) << 8;
            }
            let memory = ((a1 >> 8) as u16).checked_sub(1);
            r.load_channel(vfo, memory, rec);
            0
        }
        rf_vfo::STATE => {
            let Some(out) = (unsafe { ptr_ref_mut(a1 as *mut KrxRadioState) }) else {
                return 1;
            };
            let env = crate::services::radio::radio_env();
            r.fill_krx_state(caller_actor(), tier::FG, &env, out);
            0
        }
        rf_vfo::LOCK => {
            let slot = (a1 >> 16) as u8;
            let exclusive = ((a1 >> 24) as u8) != 0;
            let Some(vfo) = decode_vfo_slot(slot) else {
                return 1;
            };
            let res = RfRes(a1 as u16);
            let t = if exclusive { tier::EXCL } else { tier::FG };
            let lease_ms = if (a2 as u16) == 0 { 1500 } else { a2 as u16 };
            usize::from(!r.acquire_claim(
                caller_actor(),
                t,
                res,
                vfo,
                ClaimIntent::HoldSlot,
                lease_ms,
                claim_flags::NONE,
            ))
        }
        _ => 1,
    }
}

pub unsafe fn op_rf_bulk(
    a0: usize,
    a1: usize,
    #[cfg_attr(not(feature = "rf_fsk"), allow(unused_variables))] a2: usize,
) -> usize {
    use ::abi::sub::rf_bulk;
    let sub = a0 as u8;
    if sub == rf_bulk::FSK_SEND && !has_tx_cap() {
        return RF_TX_DENIED;
    }
    let r = crate::services::radio_mut();
    match sub {
        rf_bulk::SWEEP => {
            // Never hijack the BK4829 PLL during TX, while another actor holds PRIMARY,
            // or while a key/alert beep is actively sounding (prevents sizzle & stutter).
            let actor = caller_actor();
            if r.is_tx()
                || r.claims
                    .winner(RfRes::PRIMARY)
                    .is_some_and(|c| c.actor != actor)
            {
                return 0;
            }
            {
                let seq = &mut crate::radio_state().tone_seq;
                if seq.is_sounding() {
                    return 0;
                }
                if seq.is_in_pa_hold() {
                    seq.abort(r);
                }
            }
            let Some(req) = (unsafe { ptr_ref(a1 as *const KrxSweepReq) }) else {
                return 0;
            };
            if (req.out_rssi as usize & 1) != 0 {
                return 0;
            }
            let Some(bytes) =
                (unsafe { ptr_slice_mut(req.out_rssi as *mut u8, (req.count as usize) * 2) })
            else {
                return 0;
            };
            let slice = unsafe {
                core::slice::from_raw_parts_mut(bytes.as_mut_ptr() as *mut i16, req.count as usize)
            };
            let mut done = 0usize;
            let mut cur_hz = req.start_hz;
            let total = if crate::system::is_wire_streaming() {
                slice.len().min(16)
            } else {
                slice.len()
            };
            while done < total {
                let chunk = (total - done).min(8);
                let n = r.sweep_rssi(cur_hz, req.step_hz, &mut slice[done..done + chunk]);
                done += n;
                cur_hz = cur_hz.saturating_add((n as u32).wrapping_mul(req.step_hz));
                if n < chunk || crate::system::has_pending_wire_io() {
                    break;
                }
            }
            done
        }
        #[cfg(feature = "rf_fsk")]
        rf_bulk::SYMBOLS => {
            if !has_tx_cap() || !r.is_tx() {
                return RF_TX_DENIED;
            }
            let count = (a2 as u16).min(64) as usize;
            if count == 0 {
                return 0;
            }
            if (a1 & (core::mem::align_of::<KrxSymbol>() - 1)) != 0 {
                return 1;
            }
            let Some(bytes) = (unsafe { ptr_slice(a1 as *const u8, count << 2) }) else {
                return 1;
            };
            let slice =
                unsafe { core::slice::from_raw_parts(bytes.as_ptr() as *const KrxSymbol, count) };
            let mut total_us = 0u32;
            for sym in slice {
                if crate::PVD_TX_QUENCHED.load(core::sync::atomic::Ordering::Acquire) {
                    r.stop_tx_now();
                    sync_tx_irq(false);
                    return RF_TX_DENIED;
                }
                let dur = (sym.duration_us as u32).min(25_000);
                total_us = total_us.saturating_add(dur);
                if total_us > 250_000 || !r.emit_symbol_word(sym.freq_word) {
                    break;
                }
                py32_hal::delay::delay_us(dur);
            }
            0
        }
        #[cfg(feature = "rf_fsk")]
        rf_bulk::FSK_INIT => {
            r.fsk_arm_rx(a1 as u16);
            0
        }
        #[cfg(feature = "rf_fsk")]
        rf_bulk::FSK_SEND => {
            let Some(slice) = (unsafe { ptr_slice(a1 as *const u8, (a2 as u16) as usize) }) else {
                return 1;
            };
            let (actor, env) = tx_begin();
            tx_end(match r.fsk_send(actor, slice, &env) {
                Ok(()) => 0,
                Err(perm) => (perm as usize) + 1,
            })
        }
        #[cfg(feature = "rf_fsk")]
        rf_bulk::FSK_RECV => {
            let Some(slice) = (unsafe { ptr_slice_mut(a1 as *mut u8, (a2 as u16) as usize) })
            else {
                return 0;
            };
            r.fsk_recv(slice)
        }
        #[cfg(not(feature = "rf_fsk"))]
        rf_bulk::FSK_SEND => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::abi::{Cap, CapabilitySet, Op, prop, sub};

    #[test]
    fn test_krx_vfo_slot_subaudible_and_ctcss_scale() {
        assert_eq!(decode_vfo_slot(0), Some(VfoSlot::VfoA));
        assert_eq!(decode_vfo_slot(1), Some(VfoSlot::VfoB));
        assert_eq!(decode_vfo_slot(2), Some(VfoSlot::VfoC));
        assert_eq!(decode_vfo_slot(3), None);

        assert_eq!(decode_subaudible(1, 885), SubaudibleTone::Ctcss(885));
        assert_eq!(
            decode_subaudible(3, 0o754),
            SubaudibleTone::DcsInverted(0o754)
        );
        assert_eq!(decode_subaudible(1, 0), SubaudibleTone::None);
        // BK4829 silicon-verified 20.380/Hz CTCSS scan scale: 1804 -> 885 (88.5 Hz)
        assert_eq!(drivers::bk4829::subaudible::reg_to_ctcss_deci_hz(1804), 885);

        // Verify read symmetry for RF_SQUELCH / RF_TX_POWER / RF_WATCH_MODE and Vernier bounds check
        let _bg_guard = crate::runtime::background::tests::BgTestGuard::lock();
        let slot = crate::runtime::native_runner::slot_mut();
        slot.is_loaded = true;
        slot.caps = CapabilitySet::empty().with(Cap::RadioRx);
        // Invalid VFO slot (> 2) must be rejected cleanly by VERNIER without touching hardware
        let bad_rc = unsafe {
            crate::runtime::syscall::kern_call(
                Op::RfTune.u32_id(),
                sub::rf_tune::VERNIER as usize,
                9,
                62usize,
            )
        };
        assert_eq!(bad_rc, 1);
        let r = crate::services::radio_mut();
        r.channels[0].squelch_level = 6;
        r.channels[0].set_power_level(RfPowerLevel::Medium);
        let sql_get = (prop::RF_SQUELCH as usize) | ((sub::sys_prop::GET as usize) << 8);
        let pwr_get = (prop::RF_TX_POWER as usize) | ((sub::sys_prop::GET as usize) << 8);
        assert_eq!(
            unsafe { crate::runtime::syscall::kern_call(Op::SysProp.u32_id(), sql_get, 0, 0) },
            6
        );
        assert_eq!(
            unsafe { crate::runtime::syscall::kern_call(Op::SysProp.u32_id(), pwr_get, 0, 0) },
            RfPowerLevel::Medium as usize
        );
        crate::runtime::native_runner::init_native_slot();
    }

    #[test]
    fn tx_gate_requires_radio_tx_capability() {
        let _bg_guard = crate::runtime::background::tests::BgTestGuard::lock();
        let slot = crate::runtime::native_runner::slot_mut();
        slot.is_loaded = true;
        slot.caps = CapabilitySet::empty().with(Cap::RadioRx);

        let tx_a0 = (prop::RF_TX as usize) | ((sub::sys_prop::SET as usize) << 8);
        assert_eq!(
            unsafe { crate::runtime::syscall::kern_call(Op::SysProp.u32_id(), tx_a0, 1, 0) },
            RF_TX_DENIED
        );
        assert_eq!(
            unsafe {
                crate::runtime::syscall::kern_call(
                    Op::RfTune.u32_id(),
                    sub::rf_tune::BURST as usize,
                    0,
                    500,
                )
            },
            RF_TX_DENIED
        );
        assert_eq!(
            unsafe {
                crate::runtime::syscall::kern_call(
                    Op::RfBulk.u32_id(),
                    sub::rf_bulk::FSK_SEND as usize,
                    0,
                    0,
                )
            },
            RF_TX_DENIED
        );
        crate::runtime::native_runner::init_native_slot();
    }

    #[test]
    fn sweep_refuses_to_hijack_primary_claim_owned_by_another_actor() {
        let _bg_guard = crate::runtime::background::tests::BgTestGuard::lock();
        let r = crate::services::radio_mut();
        let bg_mod = Actor::Proc(77);
        assert!(r.claims.acquire(
            bg_mod,
            tier::FG,
            RfRes::PRIMARY,
            VfoSlot::VfoA,
            ClaimIntent::HoldSlot,
            1500,
            claim_flags::NONE,
        ));
        let mut rssi = [-127i16; 4];
        let req = KrxSweepReq {
            out_rssi: rssi.as_mut_ptr(),
            start_hz: 145_500_000,
            step_hz: 12_500,
            count: 4,
            _pad: 0,
        };
        // Foreground caller (Actor::INPUT) must not hijack BK4829 while Proc(77) holds PRIMARY.
        assert_eq!(
            unsafe { op_rf_bulk(sub::rf_bulk::SWEEP as usize, &req as *const _ as usize, 0) },
            0
        );
        r.claims.revoke(bg_mod);
    }
}
