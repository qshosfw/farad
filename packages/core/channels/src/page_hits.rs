//! P1 v2 Block 15 (`PAGE_HITS`): Native Farad Settings-Exact 4-Row `13 px` Scan Hits.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable, Op, icon,
    key, krx_entry, sub,
};
use shared::*;

#[inline(never)]
fn read_hit(api: &KrxApiTable, idx: u8, dst: &mut HitRec) -> bool {
    let raw = unsafe { core::slice::from_raw_parts_mut(dst as *mut HitRec as *mut u8, 32) };
    api.read_file_at(HIT_PATH, 16u32 + ((idx as u32) << 5), raw) == 32
}

#[inline(never)]
fn render_hits(api: &KrxApiTable, st: &mut ChState) {
    let mut hdr = [0u8; 16];
    st.hit_count = if api.read_file_at(HIT_PATH, 0, &mut hdr) == 16 && &hdr[0..4] == b"HITS" {
        hdr_count(&hdr).min(64) as u8
    } else {
        0
    };
    if st.hit_count == 0 {
        api.draw_icon(60, 18, icon::VFO, COLOR_FILL);
        api.draw_text(64, 38, b"No Scan Hits", FONT_MUMATRIX, COLOR_FILL, ALIGN_CENTER);
        api.draw_text(64, 49, b"Scan in VFO to log", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        return;
    }
    if st.hit_sel >= st.hit_count { st.hit_sel = st.hit_count - 1; }
    let first = api.udivmod(st.cur_y.max(0) as u32, 13) as u8;
    let mut rec_u: core::mem::MaybeUninit<HitRec> = core::mem::MaybeUninit::uninit();
    let mut row = 0u8;
    while row < 5 {
        let idx = first + row;
        if idx >= st.hit_count { break; }
        let y = 10 + (idx as i16) * 13 - st.cur_y;
        let rec = unsafe { &mut *rec_u.as_mut_ptr() };
        if y >= -2 && y < 64 && read_hit(api, idx, rec) {
            let ico = if (rec.flags & HIT_FLAG_LOCKED_OUT) != 0 { icon::LOCK } else { icon::SCAN };
            let mut fb = [b' '; 7];
            fmt_freq(api, rec.freq_hz, &mut fb);
            let mut s = 0usize;
            while s < 3 && fb[s] == b' ' { s += 1; }
            let tag: &[u8] = if (rec.flags & HIT_FLAG_LOCKED_OUT) != 0 {
                b"Blocked"
            } else if (rec.flags & HIT_FLAG_SAVED_TO_CH) != 0 {
                b"Saved"
            } else {
                b"Hit"
            };
            api.draw_menu_item(y, &fb[s..7], tag, ico, u8::from(idx == st.hit_sel));
        }
        row += 1;
    }
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    if st.hit_count > 4 {
        api.draw_scrollbar(126, 9, 53, st.cur_y.max(0) as u16, (st.hit_count as u16) * 13, 52);
    }
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state != key::STATE_PRESSED { return u32::from(k != key::EXIT); }
    let d = match k {
        key::KEY2 => -1,
        key::KEY8 => 1,
        _ => nav_step(api, k),
    };
    if d != 0 && st.hit_count > 0 {
        let wrap = st.hold_dir == 0;
        st.hit_sel = if d < 0 {
            if st.hit_sel == 0 { if wrap { st.hit_count - 1 } else { 0 } } else { st.hit_sel - 1 }
        } else if st.hit_sel + 1 >= st.hit_count {
            if wrap { 0 } else { st.hit_count - 1 }
        } else {
            st.hit_sel + 1
        };
    } else {
        match k {
            key::MENU if st.hit_count > 0 => {
                let mut rec_u: core::mem::MaybeUninit<HitRec> = core::mem::MaybeUninit::uninit();
                let rec = unsafe { &mut *rec_u.as_mut_ptr() };
                if read_hit(api, st.hit_sel, rec) {
                    let mut ch_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
                    let ch = unsafe { &mut *ch_u.as_mut_ptr() };
                    let _ = api.call_op(Op::RfVfo, sub::rf_vfo::GET_CHANNEL as usize, 0, ch as *mut ChannelRec as usize);
                    ch.rx_frequency_hz = rec.freq_hz;
                    ch.tx_frequency_hz = rec.freq_hz;
                    ch.modulation = rec.modulation;
                    let _ = api.call_op(Op::RfVfo, sub::rf_vfo::SET_CHANNEL as usize, 0, ch as *const ChannelRec as usize);
                    let _ = api.launch_pkg(VFO_PKG);
                }
            }
            key::KEY5 if st.hit_count > 0 => queue_blk(st, PAGE_STORE, CMD_STO_PROMOTE_HIT, st.hit_sel),
            key::KEY7 if st.hit_count > 0 => queue_blk(st, PAGE_ACTIONS, CMD_KEY, 0),
            key::HASH | key::F if st.hit_count > 0 => queue_blk(st, PAGE_ACTIONS, CMD_KEY, 1),
            key::EXIT => {
                st.view = VIEW_HUB;
                st.cur_y = (st.hub_top as i16) * 13;
                st.target_y = st.cur_y;
                st.slide_q4 = -16;
                st.exit_swallow = 1;
                api.set_status_title(b"Memories");
            }
            _ => {}
        }
    }
    if st.hit_sel < st.hit_top { st.hit_top = st.hit_sel; }
    else if st.hit_sel >= st.hit_top + 4 { st.hit_top = st.hit_sel - 3; }
    st.target_y = (st.hit_top as i16) * 13;
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    match cmd as u8 {
        CMD_RENDER => { render_hits(api, st); 1 }
        CMD_KEY => on_key(api, st, st.op_arg),
        CMD_SUB_ACTION => {
            let _ = api.remove_file(HIT_PATH);
            st.hit_count = 0; st.hit_sel = 0; st.hit_top = 0; st.cur_y = 0; st.target_y = 0;
            api.show_toast(b"Hits Cleared", 700);
            1
        }
        _ => 0,
    }
}

krx_entry!(entry);
