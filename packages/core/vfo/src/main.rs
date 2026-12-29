//! Farad Flagship Dual-VFO Transceiver Cockpit (`/apps/vfo.pkg`, `P1 v2` Paged).
//!
//! Ultra-lean Resident Root (`<= 2,048 B` incl. `.bss` `VfoState`):
//! - 3-way dirty-band compositing (`DIRTY_HUD` / `DIRTY_BAR` / `DIRTY_STANDBY`): 1 block fault per live tune/RSSI tick.
//! - Zero-lag Farad Quick-Sheet: when `UI_FLOAT_MENU` is open, ONLY `PAGE_FLOAT_MENU` faults (1 block per key/repeat!).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER,
    KRX_OP_START, KrxApiTable, KrxEvent, key, krx_entry, prop, util::call_paged,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<VfoState> = core::mem::MaybeUninit::uninit();

#[inline(always)]
fn st_mut() -> &'static mut VfoState {
    unsafe { &mut *(*core::ptr::addr_of_mut!(STATE)).as_mut_ptr() }
}

#[inline(never)]
fn run_root(api: &KrxApiTable, st: &mut VfoState, mut blk: u8, mut cmd: u8, mut arg: u8) -> u32 {
    let mut rc = 0u32;
    let mut guard = 0u8;
    loop {
        st.op_arg = arg;
        let sub_rc = call_paged(api, blk, st, cmd);
        if (sub_rc & 0x8000_0000) != 0 {
            blk = ((sub_rc >> 16) & 0xFF) as u8;
            cmd = ((sub_rc >> 8) & 0xFF) as u8;
            arg = (sub_rc & 0xFF) as u8;
            continue;
        }
        if guard == 0 {
            rc = sub_rc;
        } else if sub_rc != 0 {
            rc |= 1;
        }
        if st.q_head == st.q_tail || guard >= 16 {
            break;
        }
        let item = st.q[(st.q_head & 7) as usize];
        st.q_head = (st.q_head + 1) & 7;
        blk = item[0];
        cmd = item[1];
        arg = item[2];
        guard += 1;
    }
    rc
}

fn app_entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let st = st_mut();
    match op {
        KRX_OP_START => {
            st.q_head = 0;
            st.q_tail = 0;
            st.dirty_mask = DIRTY_ALL;
            st.nav_prev = UI_VFO;
            st.menu_expanded = 0;
            st.menu_editing = 0;
            st.rep.clear();
            st.start_arg = arg as usize;
            run_root(api, st, PAGE_BOOT, 0, 0)
        }
        KRX_OP_EVENT if !arg.is_null() => {
            let ev = unsafe { &*(arg as *const KrxEvent) };
            match ev.kind {
                KRX_EV_TICK => {
                    st.tick_dt = (ev.payload as u16).max(16);
                    run_root(api, st, PAGE_TICK, CMD_CTRL_TICK, 0)
                }
                KRX_EV_ENCODER => {
                    let d = ev.payload as i32;
                    if d == 0 {
                        0
                    } else {
                        let list_mode = st.menu_editing == 0
                            && st.ui_mode != UI_VFO
                            && st.ui_mode != UI_POPOVER
                            && st.ui_mode != UI_TONE_DCS;
                        st.dirty_mask |= if st.ui_mode == UI_VFO { DIRTY_HUD } else { DIRTY_ALL };
                        let k = if st.menu_editing != 0 {
                            if d > 0 { key::KEY6 } else { key::KEY4 }
                        } else if (d > 0) ^ list_mode {
                            key::UP
                        } else {
                            key::DOWN
                        } & 0x3F;
                        let mut n = d.unsigned_abs().min(if list_mode { 1 } else { 4 });
                        while n > 0 {
                            let _ = run_root(api, st, PAGE_CTRL, CMD_CTRL_KEY, k);
                            n -= 1;
                        }
                        1
                    }
                }
                KRX_EV_KEY => {
                    if ev.key == key::PTT {
                        0
                    } else {
                        let k = ev.key;
                        let fast_hud = st.ui_mode == UI_VFO
                            && st.f_mod == 0
                            && (k == key::UP || k == key::DOWN || (k >= key::KEY0 && k <= key::KEY9));
                        st.dirty_mask |= if fast_hud { DIRTY_HUD } else { DIRTY_ALL };
                        let packed = (k & 0x3F) | ((ev.payload as u8) << 6);
                        run_root(api, st, PAGE_CTRL, CMD_CTRL_KEY, packed)
                    }
                }
                _ => 0,
            }
        }
        KRX_OP_RENDER => {
            if st.ui_mode == UI_SETTINGS {
                run_root(api, st, PAGE_SETTINGS, CMD_SET_RENDER, 0)
            } else if st.ui_mode == UI_DSP {
                run_root(api, st, PAGE_DSP, CMD_SET_RENDER, 0)
            } else {
                // Compositor clears canvas before KRX_OP_RENDER, so always render the full
                // visible VFO frame (zero blank-band ghosting!) then overlay any active sheet.
                st.dirty_mask = 0;
                let full_menu = st.ui_mode == UI_FLOAT_MENU
                    && st.menu_expanded != 0
                    && (st.menu_x_q4 >> 4) <= 4;
                if !full_menu {
                    if st.cfg.layout_id == LAYOUT_PRO_DUAL {
                        run_root(api, st, PAGE_HUD, 0, 0);
                        run_root(api, st, PAGE_HUD, 1, 0);
                        run_root(api, st, PAGE_BAR, 0, 0);
                        run_root(api, st, PAGE_STANDBY, 0, 0);
                    } else {
                        const ALT_BLK: [u8; 4] = [
                            PAGE_MONO_HUD,
                            PAGE_ALT_HUD,
                            PAGE_SCOPE_HUD,
                            PAGE_SCOPE_HUD,
                        ];
                        let bi = (st.cfg.layout_id.saturating_sub(1) as usize).min(3);
                        run_root(api, st, ALT_BLK[bi], 0, 0);
                    }
                }
                if st.ui_mode == UI_FLOAT_MENU {
                    run_root(api, st, PAGE_FLOAT_MENU, CMD_MENU_RENDER, 0);
                } else if st.ui_mode == UI_TONE_DCS {
                    run_root(api, st, PAGE_TONE_DCS, CMD_MENU_RENDER, 0);
                } else if st.ui_mode == UI_POPOVER {
                    let pg = if st.pop_kind >= POP_ZONE { PAGE_POP_KEY } else { PAGE_POPOVER };
                    run_root(api, st, pg, CMD_MENU_RENDER, 0);
                }
                api.commit();
                1
            }
        }
        KRX_OP_EXIT => {
            st.scanning = 0;
            st.sniffing_tone = 0;
            let _ = api.prop_set(prop::RF_TX, 0);
            let _ = api.prop_set(prop::RF_UNLOCK_VFO, 0);
            if st.dirty_vfo_ticks > 0 {
                st.dirty_vfo_ticks = 0;
                run_root(api, st, PAGE_STORAGE, CMD_STO_FLUSH_VFO, 0);
            }
            0
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
