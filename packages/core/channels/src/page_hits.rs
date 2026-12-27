//! P1 v2 Block 11 (`PAGE_HITS`): Persistent Scan Hits & Blacklist (`/user/scanner.hit`, 32 B `HITS`).
//! Live tune (`[MENU]`), 1-press Promote to Channel (`[5]`), Blacklist toggle (`[7]`),
//! and confirmed Clear Hits (`[#]`). Survives power-off unlike volatile scanner scratchpads.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    Op, key, krx_entry, sub,
};
use shared::*;

const ICO_BOLT: [u8; 8] = [0x0C, 0x18, 0x30, 0x7E, 0x0C, 0x18, 0x30, 0x20];
const ICO_LOCK: [u8; 8] = [0x3C, 0x42, 0x42, 0xFF, 0xE7, 0xE7, 0xFF, 0xFF];

#[inline(never)]
fn read_hit(api: &KrxApiTable, idx: u8, dst: &mut HitRec) -> bool {
    let raw = unsafe { core::slice::from_raw_parts_mut(dst as *mut HitRec as *mut u8, 32) };
    api.read_file_at(HIT_PATH, 16u32 + ((idx as u32) << 5), raw) == 32
}

#[inline(never)]
fn render_hits(api: &KrxApiTable, st: &mut ChState) {
    api.clear();
    let mut hdr = [0u8; 16];
    st.hit_count = if api.read_file_at(HIT_PATH, 0, &mut hdr) == 16 && &hdr[0..4] == b"HITS" {
        u16::from_le_bytes([hdr[6], hdr[7]]).min(64) as u8
    } else {
        0
    };
    if st.hit_count == 0 {
        api.draw_text(64, 34, b"No Hits", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
        kb(api, 80, key::STAR, b"Channels");
    } else {
        if st.hit_sel >= st.hit_count { st.hit_sel = st.hit_count - 1; }
        let mut rec_u: core::mem::MaybeUninit<HitRec> = core::mem::MaybeUninit::uninit();
        let mut row = 0u8;
        while row < 3 {
            let idx = st.hit_top + row;
            if idx >= st.hit_count { break; }
            let rec = unsafe { &mut *rec_u.as_mut_ptr() };
            if read_hit(api, idx, rec) {
                let y = 19 + (row as i16) * 11;
                let is_sel = idx == st.hit_sel;
                let fg = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
                if is_sel {
                    api.fill_rect(1, y, 121, 10, COLOR_FILL);
                    api.clear_corners(1, y, 121, 10);
                }
                let ico = if (rec.flags & HIT_FLAG_LOCKED_OUT) != 0 { &ICO_LOCK } else { &ICO_BOLT };
                api.draw_bitmap_color(4, y + 1, 8, 8, ico, fg);
                let mut fb = [b' '; 7];
                fmt_freq(api, rec.freq_hz, &mut fb);
                api.draw_text(15, y + 7, &fb, FONT_TOMTHUMB, fg, ALIGN_LEFT);
                let tag: &[u8] = if (rec.flags & HIT_FLAG_LOCKED_OUT) != 0 {
                    b"BLK"
                } else if (rec.flags & HIT_FLAG_SAVED_TO_CH) != 0 {
                    b"SAV"
                } else {
                    b"HIT"
                };
                api.draw_text(119, y + 7, tag, FONT_TOMTHUMB, fg, ALIGN_RIGHT);
            }
            row += 1;
        }
        api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
        kb(api, 2, key::KEY5, b"Save");
        kb(api, 46, key::KEY7, b"Blk");
        kb(api, 92, key::STAR, b"Ch");
        api.draw_scrollbar(125, 19, 32, st.hit_top as u16, st.hit_count as u16, 3);
    }
    queue_blk(st, PAGE_LIST_HUD, CMD_SUB_ACTION, 3);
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
        key::KEY5 if st.hit_count > 0 => {
            queue_blk(st, PAGE_STORE, CMD_STO_PROMOTE_HIT, st.hit_sel);
        }
        key::KEY7 if st.hit_count > 0 => queue_blk(st, PAGE_ACTIONS, CMD_KEY, 0),
        key::HASH if st.hit_count > 0 => queue_blk(st, PAGE_ACTIONS, CMD_KEY, 1),
        key::STAR | key::EXIT => {
            st.view = VIEW_LIST;
            if k == key::EXIT { st.exit_swallow = 1; }
            api.set_status_title(b"Channels");
        }
        _ => {}
    }
    if st.hit_sel < st.hit_top { st.hit_top = st.hit_sel; }
    else if st.hit_sel >= st.hit_top + 3 { st.hit_top = st.hit_sel - 2; }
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
