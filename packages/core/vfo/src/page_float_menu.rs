//! P1 v2 Block 2 (`PAGE_FLOAT_MENU`): Clean 5-Row Side Drawer (`x=46..126`) ->
//! Native Farad Settings-Style Full Menu (`draw_menu_item`), with `VFO / Mem`, instant inline
//! `Zone` switching, and Settings-style outline edit mode (`ROW_OUTLINE` + `< val >`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    VFO_MENU_OP_COUNT, VFO_MENU_OP_GET_ROW, VfoMenuRow, icon, krx_entry,
    nav::{ROW_ARROW_LEFT, ROW_ARROW_RIGHT, ROW_CHEVRON, ROW_OUTLINE, ROW_SELECTED},
    nth_packed_slice,
};
use shared::*;

const BASE_ITEMS: u8 = 15;
// Streamlined from most-frequent live ops to deeper tools & full VFO Setup:
// 0=Squelch(sheet), 1=Power, 2=Mode, 3=Step, 4=Bandwidth, 5=VFO/Mem, 6=Zone(sheet),
// 7=Watch, 8=Tone/DCS(sheet), 9=TX Shift(sheet), 10=Scan, 11=Save Ch(sheet),
// 12=Contacts(sheet), 13=Audio & DSP(full), 14=VFO Setup(full)
const LABELS: &[u8] = b"Squelch\0Power\0Mode\0Step\0Bandwidth\0VFO / Mem\0Zone\0Watch\0Tone / DCS\0TX Shift\0Scan\0Save Ch\0Contacts\0Audio & DSP\0VFO Setup\0";
const VALS: &[u8] = b"Off\0ON\0CT\0DN\0DI\0SMP\0SPL\0REV\0TLK\0VFO\0MEM\0";
const ICONS: [u8; 15] = [
    icon::AUDIO, icon::BATTERY, icon::APP_RADIO, icon::GEAR, icon::VFO, icon::CH, icon::FOLDER,
    icon::DEVICE, icon::AUDIO, icon::SYSTEM, icon::VFO, icon::CH, icon::DEVICE, icon::AUDIO,
    icon::GEAR,
];

#[inline(never)]
fn nth(tbl: &'static [u8], i: u8) -> &'static [u8] {
    nth_packed_slice(tbl, i)
}

#[inline(never)]
fn cstr(b: &[u8]) -> &[u8] {
    let mut n = 0usize;
    while n < b.len() && b[n] != 0 {
        n += 1;
    }
    &b[..n]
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
fn format_val<'a>(st: &'a VfoState, idx: u8, buf: &'a mut [u8; 4]) -> &'a [u8] {
    let ch = active_ch(st);
    let s = (st.active_slot & 3) as usize;
    match idx {
        0 => {
            buf[0] = b'0' + ch.squelch_level.min(9);
            &buf[..1]
        }
        1 => nth(PWR_NAMES, if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 }),
        2 => nth(MOD_NAMES, ch.modulation),
        3 => nth(STEP_NAMES, st.step_idx[s]),
        4 => nth(BW_NAMES, ch_bw_idx(ch)),
        5 => nth(VALS, if st.op_modes[s] != 0 { 10 } else { 9 }),
        6 => {
            let z = st.active_zone[s];
            if z == 0 {
                b"All"
            } else if st.zone_name[0] != 0 {
                cstr(&st.zone_name)
            } else {
                buf[0] = b'Z';
                buf[1] = if z >= 10 { b'1' } else { b'0' };
                buf[2] = b'0' + if z >= 10 { z - 10 } else { z };
                &buf[..3]
            }
        }
        7 => nth(WATCH_NAMES, st.cfg.watch_mode),
        8 => {
            let sub = if ch.rx_subaudible != 0 { ch.rx_subaudible } else { ch.tx_subaudible };
            nth(
                VALS,
                if sub == 0 { 0 } else if (sub & SUBAUDIBLE_DCS_FLAG) == 0 { 2 }
                else if (sub & SUBAUDIBLE_DCS_INV_FLAG) != 0 { 4 } else { 3 },
            )
        }
        9 => nth(
            VALS,
            if (ch.flags & CH_FLAG_REVERSE) != 0 { 7 }
            else if (ch.flags & CH_FLAG_TALKAROUND) != 0 { 8 }
            else if ch.tx_frequency_hz != 0 && ch.tx_frequency_hz != ch.rx_frequency_hz { 6 }
            else { 5 },
        ),
        10 => nth(VALS, u8::from(st.scanning != 0)),
        _ => b"",
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    if cmd as u8 == CMD_MENU_OPEN {
        st.menu_editing = 0;
        st.plugin_menu_count =
            SVC_MENU.call(api, VFO_MENU_OP_COUNT, core::ptr::null()).unwrap_or(0).min(6) as u8;
        let tx = if st.menu_expanded != 0 { 0 } else { 46 << 4 };
        st.menu_target_x_q4 = tx;
        st.menu_x_q4 = if st.anim_speed == 0 { tx } else { 96 << 4 };
        return 1;
    }

    let total = BASE_ITEMS + st.plugin_menu_count + st.hook_count;
    let sx = (st.menu_x_q4 >> 4).clamp(0, 96);
    let full = st.menu_expanded != 0 && sx <= 4;
    let sw = (126 - sx) as u8;
    let vis = if full { 4u8 } else { 5u8 };
    if full {
        api.clear();
    } else {
        rect(api, sx, 9, sw, 55, COLOR_CLEAR);
        api.draw_rect(sx, 9, sw, 55, COLOR_FILL);
        api.clear_corners(sx, 9, sw, 55);
    }

    let mut vbuf = [0u8; 4];
    let pr_ptr = st.io_buf.as_mut_ptr() as *mut VfoMenuRow;
    let mut row = 0u8;
    while row < vis {
        let idx = st.menu_top + row;
        if idx >= total {
            break;
        }
        let (lbl, val, ic): (&[u8], &[u8], u8) = if idx < BASE_ITEMS {
            (nth(LABELS, idx), format_val(st, idx, &mut vbuf), ICONS[idx as usize])
        } else if idx < BASE_ITEMS + st.plugin_menu_count {
            let pr = unsafe { &mut *pr_ptr };
            pr.item_id = (idx - BASE_ITEMS) as u16;
            pr.label[0] = 0;
            pr.value[0] = 0;
            if SVC_MENU.call(api, VFO_MENU_OP_GET_ROW, (pr as *const VfoMenuRow).cast()) == Some(1) {
                (cstr(&pr.label), cstr(&pr.value), icon::APPS)
            } else {
                (b"", b"", icon::APPS)
            }
        } else {
            let hi = (idx - BASE_ITEMS - st.plugin_menu_count) as usize;
            (cstr(&st.hooks[hi].label), b"", icon::APPS)
        };
        let sel = idx == st.menu_sel;
        let ed = sel && st.menu_editing != 0;
        if full {
            let mut fl = if sel { ROW_SELECTED } else { 0 };
            if ed {
                fl |= ROW_OUTLINE | ROW_ARROW_LEFT | ROW_ARROW_RIGHT;
            } else if val.is_empty() {
                fl |= ROW_CHEVRON;
            }
            api.draw_menu_item(10 + (row as i16) * 13, lbl, val, 0xFF, fl);
        } else {
            let ry = 11 + (row as i16) * 10;
            if ed {
                api.draw_rect(sx + 3, ry, sw - 9, 9, COLOR_FILL);
            } else if sel {
                rect(api, sx + 3, ry, sw - 9, 9, COLOR_FILL);
            }
            if ed || sel {
                api.clear_corners(sx + 3, ry, sw - 9, 9);
            }
            let col = if sel && !ed { COLOR_CLEAR } else { COLOR_FILL };
            txt(api, sx + 6, ry + 6, lbl, col, ALIGN_LEFT);
            if val.is_empty() {
                api.draw_icon(112, ry + 1, icon::ARROW_RIGHT, col);
            } else if ed {
                txt(api, 117, ry + 6, b">", col, ALIGN_RIGHT);
                txt(api, 112, ry + 6, val, col, ALIGN_RIGHT);
            } else {
                txt(api, 117, ry + 6, val, col, ALIGN_RIGHT);
            }
        }
        row += 1;
    }
    let (sb_x, sb_y, sb_h): (i16, i16, u8) = if full { (125, 10, 52) } else { (122, 11, 49) };
    api.draw_scrollbar(sb_x, sb_y, sb_h, st.menu_top as u16, total as u16, vis as u16);
    1
}

krx_entry!(entry);
