//! P1 v2 Block 9 (`PAGE_POPOVER`): Farad-Native Bottom Sheets over Live Hero VFO
//! (Squelch Bar, Band-Aware Repeater Shift, Live Digit Font Picker + Halo, Save Channel).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    div_rem_10, div_rem_10_u16, icon, key, krx_entry, nth_packed_slice, prop,
};
use shared::*;

const TITLES: &[u8] = b"TONE\0SQUELCH\0TX SHIFT\0DIGIT FONT\0SAVE CH\0";
const SHIFT_LBLS: &[u8] =
    b"SIMPLEX\0-600 kHz\0+600 kHz\0-5.0 MHz\0+5.0 MHz\0-7.6 MHz\0+7.6 MHz\0REVERSE\0TALKAROUND\0";
const KEY_TXT: &[u8] = b"Type\0Adjust\0Shift\0Halo\0Slot\0";

#[inline(never)]
fn nth(tbl: &'static [u8], i: u8) -> &'static [u8] {
    nth_packed_slice(tbl, i)
}

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], col: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, col, align);
}

#[inline(never)]
fn pill(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8) {
    rect(api, x, y, w, h, COLOR_FILL);
    api.clear_corners(x, y, w, h);
}

#[inline(never)]
fn key_badge(api: &KrxApiTable, x: i16, y: i16, k: &[u8], lbl: &[u8]) {
    let kw = if k.is_empty() { 9u8 } else { (k.len() as u8) * 4 + 4 };
    pill(api, x, y, kw, 7);
    if k.is_empty() {
        for &b in &[0x41u8, 0x32, 0x34, 0x45] {
            let dx = (b >> 4) as i16;
            rect(api, x + dx, y + (b & 7) as i16, if dx == 4 { 1 } else { 3 }, 1, COLOR_CLEAR);
        }
    } else {
        txt(api, x + 2, y + 5, k, COLOR_CLEAR, ALIGN_LEFT);
    }
    txt(api, x + kw as i16 + 3, y + 5, lbl, COLOR_FILL, ALIGN_LEFT);
}

#[inline(never)]
fn render_sheet(api: &KrxApiTable, st: &VfoState) {
    rect(api, 0, 34, 128, 1, COLOR_FILL);
    rect(api, 0, 35, 128, 29, COLOR_CLEAR);

    let pk = st.pop_kind.min(4);
    let title = nth(TITLES, pk);
    let tw = ((title.len() as u8) * 4 + 6).min(84);
    pill(api, 3, 36, tw, 8);
    txt(api, 6, 42, title, COLOR_CLEAR, ALIGN_LEFT);

    if pk == POP_SLIDER {
        let v = st.pop_val.clamp(0, 9) as u8;
        let nb = [b'S', b'Q', b' ', b'0' + v];
        txt(api, 124, 42, &nb, COLOR_FILL, ALIGN_RIGHT);
        // Farad-native sleek rounded progress bar: zero interior padding gap, spring-animated fill!
        api.draw_rect(4, 46, 120, 7, COLOR_FILL);
        api.clear_corners(4, 46, 120, 7);
        let fill_w = ((st.sel_y_q4 >> 4) as i16).clamp(0, 118) as u8;
        if fill_w > 0 {
            rect(api, 5, 47, fill_w, 5, COLOR_FILL);
        }
    } else {
        api.draw_icon(8, 46, icon::ARROW_LEFT, COLOR_FILL);
        api.draw_icon(112, 46, icon::ARROW_RIGHT, COLOR_FILL);
        if pk == POP_FONT {
            let halo: &[u8] = if (st.cfg.flags & CFG_FLAG_HALO) != 0 { b"Halo:ON" } else { b"Halo:OFF" };
            txt(api, 124, 42, halo, COLOR_FILL, ALIGN_RIGHT);
            txt(api, 64, 52, nth(FONT_NAMES, st.cfg.digit_font_id), COLOR_FILL, ALIGN_CENTER);
        } else if pk == POP_SAVE_CH {
            let (q, r) = div_rem_10_u16(st.save_slot + 1);
            let (d2, d1) = div_rem_10(q as u8);
            let sb = [b'C', b'H', b' ', b'0' + d2, b'0' + d1, b'0' + r];
            txt(api, 64, 52, &sb, COLOR_FILL, ALIGN_CENTER);
        } else {
            let si = st.pop_val.clamp(0, 8) as u8;
            txt(api, 64, 52, nth(SHIFT_LBLS, si), COLOR_FILL, ALIGN_CENTER);
        }
    }
    let lk: &[u8] = if pk == POP_FONT || pk == POP_TONE { b"*" } else { b"" };
    key_badge(api, 3, 56, lk, nth(KEY_TXT, pk));
    key_badge(api, 92, 56, b"OK", if pk == POP_SAVE_CH { b"Save" } else { b"Done" });
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut VfoState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state == key::STATE_RELEASED { return 1; }
    if state == key::STATE_HELD {
        if k == key::UP || k == key::DOWN || k == key::KEY4 || k == key::KEY6 {
            st.hold_dir = if k == key::UP || k == key::KEY6 { 1 } else { -1 };
            st.hold_key = k;
        }
        return 1;
    }
    if state != key::STATE_PRESSED { return 1; }
    let s = (st.active_slot & 3).min(2) as usize;
    match k {
        key::UP | key::KEY6 | key::DOWN | key::KEY4 => {
            let d = if k == key::UP || k == key::KEY6 { 1 } else { -1 };
            st.pop_val += d;
            if st.pop_kind == POP_SLIDER {
                st.pop_val = st.pop_val.clamp(0, 9);
                st.channels[s].squelch_level = st.pop_val as u8;
                let _ = api.prop_set(prop::RF_SQUELCH, st.pop_val as u8);
            } else if st.pop_kind == POP_SAVE_CH {
                st.save_slot = (st.save_slot as i32 + d).clamp(0, 254) as u16;
            } else {
                let lim = if st.pop_kind == POP_FONT { FONT_COUNT as i32 - 1 } else { 8 };
                if st.pop_val < 0 { st.pop_val = lim; } else if st.pop_val > lim { st.pop_val = 0; }
                if st.pop_kind == POP_FONT {
                    st.cfg.digit_font_id = st.pop_val as u8;
                    queue_blk(st, PAGE_FONTS, 0, 0);
                    queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
                } else {
                    let f = st.channels[s].rx_frequency_hz;
                    st.channels[s].flags &= !(CH_FLAG_REVERSE | CH_FLAG_TALKAROUND);
                    const OFF_KHZ: [i16; 7] = [0, -600, 600, -5000, 5000, -7600, 7600];
                    let pv = st.pop_val as usize;
                    st.channels[s].tx_frequency_hz = if pv < 7 {
                        f.saturating_add_signed(OFF_KHZ[pv] as i32 * 1000)
                    } else if pv == 7 {
                        st.channels[s].flags |= CH_FLAG_REVERSE;
                        st.channels[s].tx_frequency_hz
                    } else {
                        st.channels[s].flags |= CH_FLAG_TALKAROUND;
                        f
                    };
                    push_channel_to_radio(api, st, st.active_slot);
                }
            }
        }
        key::STAR if st.pop_kind == POP_FONT => {
            st.cfg.flags ^= CFG_FLAG_HALO;
            queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
        }
        key::MENU => {
            if st.pop_kind == POP_SAVE_CH {
                queue_blk(st, PAGE_MEMORY, CMD_STO_SAVE_CH, 0);
            }
            st.dirty_vfo_ticks = 60;
            st.ui_mode = st.nav_prev;
        }
        key::EXIT => {
            st.ui_mode = st.nav_prev;
            st.exit_swallow = 1;
        }
        _ => {}
    }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    match cmd as u8 {
        CMD_MENU_RENDER => render_sheet(api, st),
        CMD_MENU_KEY => return on_key(api, st, st.op_arg),
        _ => {}
    }
    1
}

krx_entry!(entry);
