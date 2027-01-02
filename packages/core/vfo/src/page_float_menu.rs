//! P1 v2 Block 2 (`PAGE_FLOAT_MENU`): Clean 5-Row Side Drawer (`x=46..126`) ->
//! Native Farad Settings-Style Full Menu (`draw_menu_item`), with `VFO / Mem`, instant inline
//! `Zone` switching, and Settings-style outline edit mode (`ROW_OUTLINE` + `< val >`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    VFO_MENU_OP_GET_ROW, VfoMenuRow, icon, krx_entry,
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

#[inline(never)]
fn cstr(b: &[u8]) -> &[u8] {
    let mut n = 0usize;
    while n < b.len() && b[n] != 0 {
        n += 1;
    }
    &b[..n]
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], col: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, col, align);
}

#[inline(never)]
fn format_val<'a>(st: &'a VfoState, idx: u8, buf: &'a mut [u8; 4]) -> &'a [u8] {
    let s = (st.active_slot & 3).min(2) as usize;
    let ch = &st.channels[s];
    let (tbl, ti): (&'static [u8], u8) = match idx {
        0 => {
            buf[0] = b'0' + ch.squelch_level.min(9);
            return &buf[..1];
        }
        1 => (PWR_NAMES, if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 }),
        2 => (MOD_NAMES, ch.modulation),
        3 => (STEP_NAMES, st.step_idx[s]),
        4 => (BW_15_NAMES, ch_bw_idx(ch)),
        6 => {
            let z = st.active_zone[s];
            if z == 0 {
                return b"All";
            } else if st.zone_name[0] != 0 {
                return cstr(&st.zone_name);
            } else {
                let d = u8::from(z >= 10);
                buf[0] = b'Z';
                buf[1] = b'0' + d;
                buf[2] = b'0' + (z - d * 10);
                return &buf[..3];
            }
        }
        7 => (WATCH_NAMES, st.cfg.watch_mode),
        5 | 8 | 9 | 10 => (
            VALS,
            if idx == 5 {
                9 + u8::from(st.op_modes[s] != 0)
            } else if idx == 8 {
                let sub = if ch.rx_subaudible != 0 { ch.rx_subaudible } else { ch.tx_subaudible };
                if sub == 0 { 0 } else if (sub & SUBAUDIBLE_DCS_FLAG) == 0 { 2 }
                else if (sub & SUBAUDIBLE_DCS_INV_FLAG) != 0 { 4 } else { 3 }
            } else if idx == 9 {
                if (ch.flags & CH_FLAG_REVERSE) != 0 { 7 }
                else if (ch.flags & CH_FLAG_TALKAROUND) != 0 { 8 }
                else if ch.tx_frequency_hz != 0 && ch.tx_frequency_hz != ch.rx_frequency_hz { 6 }
                else { 5 }
            } else {
                u8::from(st.scanning != 0)
            },
        ),
        _ => return b"",
    };
    nth_packed_slice(tbl, ti)
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };

    let total = BASE_ITEMS + st.plugin_menu_count + st.hook_count;
    let sx = (st.menu_x_q4 >> 4).clamp(0, 96);
    let full = st.menu_expanded != 0 && sx <= 4;
    let sw = (126 - sx) as u8;
    let vis = if full { 4u8 } else { 5u8 };
    if full {
        api.clear();
    } else {
        api.fill_rect(sx, 9, sw, 55, COLOR_CLEAR);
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
        let (lbl, val): (&[u8], &[u8]) = if idx < BASE_ITEMS {
            (nth_packed_slice(LABELS, idx), format_val(st, idx, &mut vbuf))
        } else if idx < BASE_ITEMS + st.plugin_menu_count {
            let pr = unsafe { &mut *pr_ptr };
            pr.item_id = (idx - BASE_ITEMS) as u16;
            if SVC_MENU.call(api, VFO_MENU_OP_GET_ROW, (pr as *const VfoMenuRow).cast()) == Some(1) {
                (cstr(&pr.label), cstr(&pr.value))
            } else {
                (b"", b"")
            }
        } else {
            let hi = (idx - BASE_ITEMS - st.plugin_menu_count) as usize;
            (cstr(&st.hooks[hi].label), b"")
        };
        let sel = idx == st.menu_sel;
        let ed = sel && st.menu_editing != 0;
        if full {
            let fl = u8::from(sel)
                | if ed { ROW_OUTLINE | ROW_ARROW_LEFT | ROW_ARROW_RIGHT }
                  else if val.is_empty() { ROW_CHEVRON } else { 0 };
            api.draw_menu_item(10 + (row as i16) * 13, lbl, val, 0xFF, fl);
        } else {
            let ry = 11 + (row as i16) * 10;
            let bx = sx + 3;
            let bw = sw - 9;
            if sel {
                if ed {
                    api.draw_rect(bx, ry, bw, 9, COLOR_FILL);
                } else {
                    api.fill_rect(bx, ry, bw, 9, COLOR_FILL);
                }
                api.clear_corners(bx, ry, bw, 9);
            }
            let col = u8::from(!sel || ed);
            txt(api, sx + 6, ry + 6, lbl, col, ALIGN_LEFT);
            if val.is_empty() {
                api.draw_icon(112, ry + 1, icon::ARROW_RIGHT, col);
            } else {
                if ed {
                    txt(api, 117, ry + 6, b">", col, ALIGN_RIGHT);
                }
                txt(api, if ed { 112 } else { 117 }, ry + 6, val, col, ALIGN_RIGHT);
            }
        }
        row += 1;
    }
    let (sb_x, sb_y, sb_h): (i16, i16, u8) = if full { (125, 10, 52) } else { (122, 11, 49) };
    api.draw_scrollbar(sb_x, sb_y, sb_h, st.menu_top as u16, total as u16, vis as u16);
    1
}

krx_entry!(entry);
