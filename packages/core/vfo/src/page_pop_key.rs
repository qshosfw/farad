//! P1 v2 Block 19 (`PAGE_POP_KEY`): Popover Key/Encoder Input + Zone & Contacts Bottom Sheets
//! (streams real `32 B` `/user/zones.zn` `ZONE` and `/user/contacts.ct` `CONT` records).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    key, krx_entry, prop,
};
use shared::*;

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], col: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, col, align);
}

#[inline(never)]
fn cstr(b: &[u8]) -> &[u8] {
    let mut n = 0usize;
    while n < b.len() && b[n] != 0 { n += 1; }
    &b[..n]
}

#[inline(never)]
fn q(st: &mut VfoState, b: u8, c: u8, a: u8) {
    queue_blk(st, b, c, a);
}

const SL_TBL: [[u8; 3]; 3] = [
    [POP_SLIDER, prop::RF_SQUELCH, 9],
    [POP_MIC_GAIN, prop::MIC_GAIN, 31],
    [POP_RF_AFC, prop::RF_AFC, 8],
];

// Packed 4-bit (ox, oy, w, h) micro-icon table: Person (0..3), Folder (3..8), UpDn (8..12), LR (12..16), L (16..21), R (21..26)
const ICONS: [u16; 26] = [
    0x2132, 0x1451, 0x0571,                         // 0..3:   Person (bust)
    0x0031, 0x0171, 0x0213, 0x6213, 0x0571,         // 3..8:   Folder (Zone / Bank)
    0x3111, 0x2231, 0x2431, 0x3511,                 // 8..12:  Up/Down keycap arrows
    0x1311, 0x2213, 0x4213, 0x5311,                 // 12..16: Left/Right keycap arrows
    0x2021, 0x1121, 0x0221, 0x1321, 0x2421,         // 16..21: Left chevron
    0x0021, 0x1121, 0x2221, 0x1321, 0x0421,         // 21..26: Right chevron
];

#[inline(never)]
fn draw_ico(api: &KrxApiTable, x: i16, y: i16, spec: u8) {
    let mut i = (spec >> 3) as usize;
    let col = if i < 8 || i >= 16 { COLOR_FILL } else { COLOR_CLEAR };
    let end = i + ((spec & 7) as usize);
    while i < end {
        let g = unsafe { *ICONS.get_unchecked(i) };
        rect(api, x + ((g >> 12) as i16), y + (((g >> 8) & 15) as i16), ((g >> 4) & 15) as u8, (g & 15) as u8, col);
        i += 1;
    }
}

fn render_zone_contact(api: &KrxApiTable, st: &mut VfoState) {
    let y0 = 34 + (st.menu_x_q4 >> 4);
    rect(api, 0, y0, 128, 1, COLOR_FILL);
    rect(api, 0, y0 + 1, 128, 30, COLOR_CLEAR);

    let is_ct = st.pop_kind == POP_CONTACT;
    let (title, tw): (&[u8], i16) = if is_ct { (b"CONTACTS", 39) } else { (b"ZONE", 23) };
    // Unified symmetric flared inverted tab (4 px L/R, 1 px T/B padding, concave top + rounded bottom)
    rect(api, 4, y0 + 1, (tw + 2) as u8, 1, COLOR_FILL);
    rect(api, 5, y0 + 2, tw as u8, 5, COLOR_FILL);
    rect(api, 6, y0 + 7, (tw - 2) as u8, 1, COLOR_FILL);
    txt(api, 6 + (tw >> 1), y0 + 6, title, COLOR_CLEAR, ALIGN_CENTER);

    let n = ((st.tick_div >> 4) & 1) as i16;
    draw_ico(api, 9 - n, y0 + 12, (16 << 3) | 5);
    draw_ico(api, 115 + n, y0 + 12, (21 << 3) | 5);

    let rec = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut [u8; 32]) };
    let z = st.pop_val as u8;
    let mut zb = *b"Zone  0";
    if z >= 10 { zb[5] = b'1'; zb[6] += z - 10; } else { zb[6] += z; }
    let idx = if is_ct { st.pop_val as u32 } else { z.wrapping_sub(1) as u32 };
    let ok = (if is_ct { st.ct_total > 0 } else { z > 0 })
        && api.read_file_at(if is_ct { CONTACT_PATH } else { ZONE_PATH }, 16u32 + (idx << 5), rec) == 32;
    let (hdr, val): (&[u8], &[u8]) = if is_ct {
        if ok {
            let id = cstr(&rec[0..8]);
            let nm = cstr(&rec[18..32]);
            (id, if nm.is_empty() { id } else { nm })
        } else {
            (b"", b"No Contacts")
        }
    } else if z == 0 {
        (b"ALL", b"All Zones")
    } else {
        (&zb[5..7], if ok && rec[14] != 0 { cstr(&rec[14..30]) } else { &zb })
    };
    txt(api, 124, y0 + 7, hdr, COLOR_FILL, ALIGN_RIGHT);
    let ico_spec = if !is_ct { (3 << 3) | 5 } else if !ok { 0 } else if rec[12] == 0 { 3 } else { (3 << 3) | 5 };
    let (tx, al) = if ico_spec != 0 {
        let x0 = (59 - ((val.len() as i16) << 1)).max(16);
        draw_ico(api, x0, y0 + 11, ico_spec);
        (x0 + 10, ALIGN_LEFT)
    } else {
        (64, ALIGN_CENTER)
    };
    txt(api, tx, y0 + 17, val, COLOR_FILL, al);

    let mut dx = 0i16;
    while dx < 128 { rect(api, dx, y0 + 20, 1, 1, COLOR_FILL); dx += 2; }
    let by = y0 + 22;
    rect(api, 3, by, 7, 7, COLOR_FILL);
    draw_ico(api, 3, by, (if st.nav_layout == 0 { 12 } else { 8 } << 3) | 4);
    txt(api, 12, by + 5, b"Pick", COLOR_FILL, ALIGN_LEFT);
    rect(api, 98, by, 9, 7, COLOR_FILL);
    txt(api, 100, by + 5, b"M", COLOR_CLEAR, ALIGN_LEFT);
    txt(api, 109, by + 5, if is_ct { b"Call" } else { b"Set" }, COLOR_FILL, ALIGN_LEFT);
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    if cmd as u8 == CMD_MENU_RENDER {
        render_zone_contact(api, st);
        return 1;
    }
    let packed = st.op_arg;
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state != key::STATE_PRESSED {
        return u32::from(state != key::STATE_HELD || k != key::EXIT);
    }
    const DEC_M: u32 = (1 << key::UP) | (1 << key::KEY4) | (1 << key::KEY8);
    const INC_M: u32 = (1 << key::DOWN) | (1 << key::KEY6) | (1 << key::KEY2);
    let mut d: i32 = if ((DEC_M >> (k & 31)) & 1) != 0 { -1 }
        else if ((INC_M >> (k & 31)) & 1) != 0 { 1 }
        else { 0 };
    if st.nav_layout != 0 && (k == key::UP || k == key::DOWN) { d = -d; }
    let s = (st.active_slot as usize) & 3;
    let pk = st.pop_kind;
    let mut si = 0usize;
    while si < 3 && unsafe { SL_TBL.get_unchecked(si)[0] } != pk { si += 1; }
    if d != 0 {
        st.pop_val += d;
        if si < 3 {
            let row = unsafe { SL_TBL.get_unchecked(si) };
            st.pop_val = st.pop_val.clamp(0, row[2] as i32);
            if si == 0 { st.channels[s].squelch_level = st.pop_val as u8; }
            let _ = api.prop_set(row[1], st.pop_val as u8);
        } else if pk == POP_SAVE_CH {
            st.save_slot = (st.save_slot as i32 + d).clamp(0, 254) as u16;
        } else {
            let lim = if pk == POP_FONT { FONT_COUNT as i32 - 1 }
                else if pk == POP_ZONE { st.zone_total.max(1).min(16) as i32 }
                else if pk == POP_CONTACT { (st.ct_total as i32 - 1).max(0) }
                else { 8 };
            if st.pop_val < 0 { st.pop_val = lim; } else if st.pop_val > lim { st.pop_val = 0; }
            if pk == POP_FONT {
                q(st, PAGE_FONTS, 2, st.pop_val as u8);
            } else if pk == POP_OFFSET {
                q(st, PAGE_MENU_OPS, CMD_MENU_APPLY_SHIFT, 0);
            }
        }
    } else if k == key::STAR {
        if pk == POP_FONT {
            q(st, PAGE_FONTS, 1, 0);
        } else if si < 3 {
            let row = unsafe { SL_TBL.get_unchecked(if si == 2 { 0 } else { si + 1 }) };
            st.pop_kind = row[0];
            st.pop_val = (api.prop_get32(row[1]) as i32).clamp(0, row[2] as i32);
        }
    } else if k == key::MENU || k == key::EXIT {
        if k == key::MENU {
            if pk == POP_SAVE_CH { q(st, PAGE_MEMORY, CMD_STO_SAVE_CH, 0); }
            else if pk == POP_ZONE {
                let nz = st.pop_val as u8;
                st.active_zone[s] = nz;
                if nz > 0 && st.op_modes[s] == 0 {
                    st.shadow_freqs[s] = st.channels[s].rx_frequency_hz;
                    st.op_modes[s] = 1;
                }
                if st.op_modes[s] != 0 { q(st, PAGE_MEMORY, CMD_STO_STEP_CH, 1); }
            } else if pk == POP_CONTACT {
                q(st, PAGE_STORAGE, CMD_STO_CALL_CT, 0);
            }
            st.dirty_vfo_ticks = 60;
        } else {
            st.exit_swallow = 1;
        }
        st.ui_mode = st.nav_prev;
    }
    1
}

krx_entry!(entry);
