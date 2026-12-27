//! P1 v2 Block 17 (`PAGE_HITS`): Native Farad 4-Row Persistent Scan Hits (`/user/scanner.hit`).
//! Live tune (`MENU`), 1-press Promote to Memory (`5`), Blacklist toggle (`7`), Clear (`#`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_WIDGET_MENU_ITEM, KrxApiTable,
    KrxWidget, Op, icon, key, krx_entry, sub,
    util::{draw_key_code_badge, draw_key_code_badge_right},
};
use shared::*;

const ROW_SELECTED: u8 = 1 << 0;

#[inline(never)]
fn read_hit(api: &KrxApiTable, idx: u8, dst: &mut HitRec) -> bool {
    let raw = unsafe { core::slice::from_raw_parts_mut(dst as *mut HitRec as *mut u8, 32) };
    api.read_file_at(HIT_PATH, 16u32 + ((idx as u32) << 5), raw) == 32
}

#[inline(never)]
fn render_hits(api: &KrxApiTable, st: &mut ChState) {
    let mut hdr = [0u8; 16];
    st.hit_count = if api.read_file_at(HIT_PATH, 0, &mut hdr) == 16 && &hdr[0..4] == b"HITS" {
        u16::from_le_bytes([hdr[6], hdr[7]]).min(64) as u8
    } else {
        0
    };
    if st.hit_count == 0 {
        api.draw_rect(10, 14, 108, 36, COLOR_FILL);
        api.clear_corners(10, 14, 108, 36);
        api.draw_icon(60, 18, icon::SCAN, COLOR_FILL);
        api.draw_text(64, 38, b"No Scan Hits", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
    } else {
        if st.hit_sel >= st.hit_count { st.hit_sel = st.hit_count - 1; }
        let sx = st.slide_q4 >> 4;
        let first = api.udivmod(st.cur_y.max(0) as u32, 11) as u8;
        let mut rec_u: core::mem::MaybeUninit<HitRec> = core::mem::MaybeUninit::uninit();
        let mut row = 0u8;
        while row < 5 {
            let idx = first + row;
            if idx >= st.hit_count { break; }
            let y = 10 + (idx as i16) * 11 - st.cur_y;
            let rec = unsafe { &mut *rec_u.as_mut_ptr() };
            if y >= 0 && y < 55 && read_hit(api, idx, rec) {
                let flags = u8::from(idx == st.hit_sel);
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
                let w = KrxWidget {
                    x: 2 + sx, y, w: 120, h: 11, a: flags, b: ico, extra: 0, _pad: [0; 2],
                    p0: fb[s..].as_ptr(), len0: (7 - s) as u16,
                    p1: tag.as_ptr(), len1: tag.len() as u16,
                };
                let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, (&w as *const KrxWidget) as usize, 0);
            }
            row += 1;
        }
        api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
        api.fill_rect(0, 55, 128, 9, COLOR_CLEAR);
        if st.hit_count > 4 {
            api.draw_scrollbar(125, 10, 44, st.cur_y.max(0) as u16, (st.hit_count as u16) * 11, 44);
        }
        draw_key_code_badge(api, 2, 56, key::KEY5, b"Save");
        draw_key_code_badge(api, 48, 56, key::HASH, b"Clr");
        draw_key_code_badge_right(api, 126, 56, key::MENU, b"Tune");
    }
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state != key::STATE_PRESSED { return u32::from(k != key::EXIT); }
    match k {
        key::UP | key::KEY2 if st.hit_count > 0 => {
            st.hit_sel = if st.hit_sel == 0 { st.hit_count - 1 } else { st.hit_sel - 1 };
        }
        key::DOWN | key::KEY8 if st.hit_count > 0 => {
            st.hit_sel = if st.hit_sel + 1 >= st.hit_count { 0 } else { st.hit_sel + 1 };
        }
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
        key::HASH if st.hit_count > 0 => queue_blk(st, PAGE_ACTIONS, CMD_KEY, 1),
        key::EXIT => {
            st.view = VIEW_HUB;
            st.cur_y = (st.hub_top as i16) * 11;
            st.target_y = st.cur_y;
            st.slide_q4 = -(20 << 4);
            st.exit_swallow = 1;
            api.set_status_title(b"Memories");
        }
        _ => {}
    }
    if st.hit_sel < st.hit_top { st.hit_top = st.hit_sel; }
    else if st.hit_sel >= st.hit_top + 4 { st.hit_top = st.hit_sel - 3; }
    st.target_y = (st.hit_top as i16) * 11;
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
            st.hit_count = 0;
            st.hit_sel = 0;
            st.hit_top = 0;
            api.show_toast(b"Hits Cleared", 700);
            1
        }
        _ => 0,
    }
}

krx_entry!(entry);
