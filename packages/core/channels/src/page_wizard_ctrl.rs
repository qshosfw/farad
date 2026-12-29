//! P1 v2 Block 9 (`PAGE_WIZARD_CTRL`): Streamlined Single-Screen New Channel Form Controller.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, key, krx_entry, sub};
use shared::*;

const FORM_COUNT: u8 = 9;

#[inline(never)]
fn adjust_field(api: &KrxApiTable, st: &mut ChState, dir: i8) {
    match st.wiz_step {
        0 => {
            queue_blk(st, PAGE_STORE, CMD_STO_COMMIT_WIZ, 0);
            st.view = VIEW_LIST;
            st.slide_q4 = -(20 << 4);
            api.set_status_title(b"Memories");
        }
        1 => {
            let step = 25_000u32;
            let f = if dir > 0 {
                st.cur.rx_frequency_hz.saturating_add(step).min(1_300_000_000)
            } else {
                st.cur.rx_frequency_hz.saturating_sub(step).max(18_000_000)
            };
            if st.cur.tx_frequency_hz == st.cur.rx_frequency_hz {
                st.cur.tx_frequency_hz = f;
            }
            st.cur.rx_frequency_hz = f;
        }
        3 => {
            st.cur.modulation = if dir > 0 {
                if st.cur.modulation >= 10 { 0 } else { st.cur.modulation + 1 }
            } else if st.cur.modulation == 0 {
                10
            } else {
                st.cur.modulation - 1
            };
        }
        4 => {
            st.cur.power_mw = if st.cur.power_mw < 1500 {
                if dir > 0 { 2000 } else { 5000 }
            } else if st.cur.power_mw < 4000 {
                if dir > 0 { 5000 } else { 500 }
            } else if dir > 0 {
                500
            } else {
                2000
            };
        }
        5 => {
            let rx = st.cur.rx_frequency_hz;
            let off = if rx >= 350_000_000 { 5_000_000u32 } else { 600_000u32 };
            st.cur.tx_frequency_hz = if st.cur.tx_frequency_hz == rx {
                if dir > 0 { rx.saturating_add(off) } else { rx.saturating_sub(off) }
            } else if st.cur.tx_frequency_hz > rx {
                if dir > 0 { rx.saturating_sub(off) } else { rx }
            } else if dir > 0 {
                rx
            } else {
                rx.saturating_add(off)
            };
        }
        6 => {
            let lim = st.zone_count.clamp(1, 16);
            let cur_z = (st.cur.zone_mask.trailing_zeros() as u8).min(lim - 1);
            let nz = if dir > 0 {
                if cur_z + 1 >= lim { 0 } else { cur_z + 1 }
            } else if cur_z == 0 {
                lim - 1
            } else {
                cur_z - 1
            };
            st.cur.zone_mask = 1u16 << nz;
        }
        7 => {
            let raw = rec_icon_raw(&st.cur);
            let next = if dir > 0 { (raw + 1) & 15 } else { (raw + 15) & 15 };
            rec_set_icon(&mut st.cur, next);
        }
        8 => rec_toggle_fav(&mut st.cur),
        _ => {}
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    if cmd as u8 == CMD_SUB_ACTION {
        let raw = unsafe { core::slice::from_raw_parts_mut(&mut st.cur as *mut ChannelRec as *mut u8, 64) };
        let mut i = 0usize;
        while i < 64 { raw[i] = 0; i += 1; }
        let _ = api.call_op(Op::RfVfo, sub::rf_vfo::GET_CHANNEL as usize, 0, &mut st.cur as *mut ChannelRec as usize);
        if st.cur.rx_frequency_hz < 18_000_000 {
            st.cur.rx_frequency_hz = 145_500_000;
            st.cur.tx_frequency_hz = 145_500_000;
        }
        if st.cur.power_mw == 0 { st.cur.power_mw = 2000; }
        if st.cur.zone_mask == 0 { st.cur.zone_mask = 1; }
        st.cur.name = [0; 16];
        st.wiz_step = 0;
        st.wiz_sub = 0;
        return 1;
    }
    let k = st.op_arg & 0x3F;
    if ((st.op_arg >> 6) as u32) != key::STATE_PRESSED { return 1; }

    let d = match k {
        key::KEY2 => -1,
        key::KEY8 => 1,
        _ => nav_step(api, k),
    };
    if d != 0 {
        let wrap = st.hold_dir == 0;
        st.wiz_step = if d < 0 {
            if st.wiz_step == 0 { if wrap { FORM_COUNT - 1 } else { 0 } } else { st.wiz_step - 1 }
        } else if st.wiz_step + 1 >= FORM_COUNT {
            if wrap { 0 } else { FORM_COUNT - 1 }
        } else {
            st.wiz_step + 1
        };
    } else {
        match k {
            key::KEY4 | key::STAR => adjust_field(api, st, -1),
            key::KEY6 | key::HASH | key::F => adjust_field(api, st, 1),
            key::MENU => match st.wiz_step {
                1 => queue_blk(st, PAGE_FREQ_CTRL, CMD_SUB_ACTION, VIEW_WIZARD),
                2 => queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_RENAME_CH),
                3..=6 => {
                    const PICK_MAP: [u8; 4] = [6, 7, 5, 13];
                    queue_blk(st, PAGE_PICKER, 0, unsafe {
                        *PICK_MAP.get_unchecked((st.wiz_step - 3) as usize)
                    });
                }
                7 => {
                    st.icon_ret_view = VIEW_WIZARD;
                    queue_blk(st, PAGE_ICON_IPC, CMD_SUB_ACTION, 0);
                }
                _ => adjust_field(api, st, 1),
            },
            key::EXIT => {
                st.view = VIEW_HUB;
                st.cur_y = (st.hub_top as i16) * 13;
                st.target_y = st.cur_y;
                st.slide_q4 = -16;
                st.exit_swallow = 1;
                api.set_status_title(b"Memories");
                return 1;
            }
            _ => {}
        }
    }
    if st.wiz_step < st.wiz_sub {
        st.wiz_sub = st.wiz_step;
    } else if st.wiz_step >= st.wiz_sub + 3 {
        st.wiz_sub = st.wiz_step - 2;
    }
    1
}

krx_entry!(entry);
