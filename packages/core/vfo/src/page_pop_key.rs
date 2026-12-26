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

const SL_PID: [u8; 3] = [prop::RF_SQUELCH, prop::MIC_GAIN, prop::RF_AFC];
const SL_MAX: [u8; 3] = [9, 31, 8];

#[inline(never)]
fn dots(api: &KrxApiTable, mut x: i16, end: i16, y: i16, step: i16, col: u8) {
    while x <= end { rect(api, x, y, 1, 1, col); x += step; }
}

// Packed 4-bit (ox, oy, w, h) micro-icon table: Person (0..3), Group (3..8), UpDn (8..12), L (12..17), R (17..22)
const ICONS: [u16; 22] = [
    0x2132, 0x1451, 0x0571,                         // 0..3:  Person (Icom/Kenwood bust)
    0x5022, 0x1122, 0x4341, 0x5431, 0x0442,         // 3..8:  Group of Persons
    0x3111, 0x2231, 0x2431, 0x3511,                 // 8..12: Up/Down keycap arrows
    0x2021, 0x1121, 0x0221, 0x1321, 0x2421,         // 12..17: Left chevron
    0x0021, 0x1121, 0x2221, 0x1321, 0x0421,         // 17..22: Right chevron
];

#[inline(never)]
fn draw_ico(api: &KrxApiTable, x: i16, y: i16, spec: u8) {
    let mut i = (spec >> 3) as usize;
    let col = if i == 8 { COLOR_CLEAR } else { COLOR_FILL };
    let end = i + ((spec & 7) as usize);
    while i < end {
        let g = unsafe { *ICONS.get_unchecked(i) };
        rect(api, x + ((g >> 12) as i16), y + (((g >> 8) & 15) as i16), ((g >> 4) & 15) as u8, (g & 15) as u8, col);
        i += 1;
    }
}

fn render_zone_contact(api: &KrxApiTable, st: &VfoState) {
    let y0 = 34 + (st.menu_x_q4 >> 4);
    rect(api, 0, y0, 128, 1, COLOR_FILL);
    rect(api, 0, y0 + 1, 128, 30, COLOR_CLEAR);

    let is_ct = st.pop_kind == POP_CONTACT;
    let (title, tw): (&[u8], i16) = if is_ct { (b"CONTACTS", 39) } else { (b"ZONE", 23) };
    rect(api, 5, y0 + 1, tw as u8, 8, COLOR_FILL);
    dots(api, 4, 5 + tw, y0 + 1, tw + 1, COLOR_FILL);
    dots(api, 5, 4 + tw, y0 + 8, tw - 1, COLOR_CLEAR);
    txt(api, 8, y0 + 6, title, COLOR_CLEAR, ALIGN_LEFT);

    let n = ((st.tick_div >> 4) & 1) as i16;
    draw_ico(api, 9 - n, y0 + 12, (12 << 3) | 5);
    draw_ico(api, 115 + n, y0 + 12, (17 << 3) | 5);

    let mut rec_u = core::mem::MaybeUninit::<[u8; 32]>::uninit();
    let rec: &mut [u8; 32] = unsafe { &mut *rec_u.as_mut_ptr() };
    let z = st.pop_val as u8;
    let mut zb = *b"Zone 00";
    if z >= 10 { zb[5] = b'1'; zb[6] += z - 10; } else { zb[5] = b' '; zb[6] += z; }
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
    if !hdr.is_empty() { txt(api, 124, y0 + 7, hdr, COLOR_FILL, ALIGN_RIGHT); }
    let ico_spec = if !is_ct { (3 << 3) | 5 } else if !ok { 0 } else if rec[12] == 0 { 3 } else { (3 << 3) | 5 };
    let (tx, al) = if ico_spec != 0 {
        let x0 = (64 - ((10 + (val.len() as i16) * 4) >> 1)).max(16);
        draw_ico(api, x0, y0 + 11, ico_spec);
        (x0 + 10, ALIGN_LEFT)
    } else {
        (64, ALIGN_CENTER)
    };
    txt(api, tx, y0 + 17, val, COLOR_FILL, al);

    dots(api, 0, 127, y0 + 20, 2, COLOR_FILL);
    let by = y0 + 22;
    rect(api, 3, by, 7, 7, COLOR_FILL);
    draw_ico(api, 3, by, (8 << 3) | 4);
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
    let d: i32 = match k {
        key::UP | key::KEY6 => 1,
        key::DOWN | key::KEY4 => -1,
        _ => 0,
    };
    if state == key::STATE_HELD {
        if d != 0 {
            st.hold_dir = d as i8;
            st.hold_key = k;
            return 1;
        }
        return u32::from(k != key::EXIT);
    }
    if state != key::STATE_PRESSED { return 1; }
    let s = (st.active_slot as usize) & 3;
    let pk = st.pop_kind;
    let is_sl = pk >= POP_SLIDER && pk <= POP_RF_AFC;
    if d != 0 {
        st.pop_val += d;
        if is_sl {
            let si = (pk - POP_SLIDER) as usize;
            st.pop_val = st.pop_val.clamp(0, SL_MAX[si] as i32);
            if pk == POP_SLIDER { st.channels[s].squelch_level = st.pop_val as u8; }
            let _ = api.prop_set(SL_PID[si], st.pop_val as u8);
        } else if pk == POP_SAVE_CH {
            st.save_slot = (st.save_slot as i32 + d).clamp(0, 254) as u16;
        } else {
            let lim = if pk == POP_FONT { FONT_COUNT as i32 - 1 }
                else if pk == POP_ZONE { st.zone_total.max(16) as i32 }
                else if pk == POP_CONTACT { (st.ct_total as i32 - 1).max(0) }
                else { 8 };
            if st.pop_val < 0 { st.pop_val = lim; } else if st.pop_val > lim { st.pop_val = 0; }
            if pk == POP_FONT {
                st.cfg.digit_font_id = st.pop_val as u8;
                q(st, PAGE_FONTS, 0, 0);
                q(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
            } else if pk == POP_OFFSET {
                q(st, PAGE_MENU_OPS, CMD_MENU_APPLY_SHIFT, 0);
            }
        }
    } else if k == key::STAR {
        if pk == POP_FONT {
            st.cfg.flags ^= CFG_FLAG_HALO;
            q(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
        } else if is_sl {
            let ni = if pk == POP_RF_AFC { 0 } else { (pk - POP_SLIDER + 1) as usize };
            st.pop_kind = POP_SLIDER + ni as u8;
            st.pop_val = (api.prop_get32(SL_PID[ni]) as i32).clamp(0, SL_MAX[ni] as i32);
        }
    } else if k == key::MENU || k == key::EXIT {
        if k == key::MENU {
            if pk == POP_SAVE_CH { q(st, PAGE_MEMORY, CMD_STO_SAVE_CH, 0); }
            else if pk == POP_ZONE {
                st.active_zone = st.pop_val as u8;
                if st.op_modes[s] != 0 { q(st, PAGE_MEMORY, CMD_STO_STEP_CH, 1); }
            } else if pk == POP_CONTACT {
                q(st, PAGE_MEMORY, CMD_STO_CALL_CT, 0);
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
