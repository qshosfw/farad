//! Block 5: VFO-Style Clean Slide-In Side Drawer (`x=46..126`) with Smooth Kinetic Scrolling.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, icon, krx_entry,
    nth_packed_slice,
};
use shared::*;

const LABELS: &[u8] = b"\
View\0Peak Focus\0Found Hits\0Set Freq\0Band\0Span\0Bandwidth\0Split\0Dither\0Refresh\0Baseline\0Mask Spur\0Log Hit\0Tune VFO\0Settings\0";

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let sx = (st.menu_x_q4 >> 4).clamp(46, 128);
    if sx >= 126 {
        return 0;
    }
    let sw = (126 - sx) as u8;
    api.fill_rect(sx, 9, sw, 55, COLOR_CLEAR);
    api.draw_rect(sx, 9, sw, 55, COLOR_FILL);
    api.clear_corners(sx, 9, sw, 55);

    let total = BASE_MENU_ITEMS + st.plugin_cnt;
    let scroll_y = st.menu_pill_q4;
    let mut idx = 0u8;
    while idx < total {
        let ry = 11 + (idx as i16) * 10 - scroll_y;
        if ry >= 10 && ry <= 54 {
            let sel = idx == st.menu_sel;
            if sel {
                api.fill_rect(sx + 3, ry, sw.saturating_sub(9), 9, COLOR_FILL);
                api.clear_corners(sx + 3, ry, sw.saturating_sub(9), 9);
            }
            let col = if sel { COLOR_CLEAR } else { COLOR_FILL };
            let lbl: &[u8] = if idx < BASE_MENU_ITEMS {
                nth_packed_slice(LABELS, idx)
            } else {
                cstr(&st.plugins[(idx - BASE_MENU_ITEMS) as usize].label)
            };
            api.draw_text(sx + 6, ry + 6, lbl, FONT_TOMTHUMB, col, ALIGN_LEFT);

            let val: &[u8] = match idx {
                0 => nth_packed_slice(b"Split\0Spec\0Wfall\0Scope\0", st.cfg.view_mode.min(3)),
                1 => nth_packed_slice(b"Off\0Auto\0Track\0", st.cfg.auto_listen.min(2)),
                2 => {
                    if st.hit_cnt == 0 {
                        b"0"
                    } else {
                        b""
                    }
                }
                3 | 4 => b"",
                5 => nth_packed_slice(SPAN_NAMES, st.cfg.span_idx),
                6 => nth_packed_slice(b"6.25\012.5\025k\050k\0", st.cfg.bw_idx.min(3)),
                7 => nth_packed_slice(
                    b"30/70\040/60\050/50\060/40\070/30\0",
                    st.cfg.split_ratio.min(4),
                ),
                8 => nth_packed_slice(
                    b"Bay4\0FRC2\0FRC3\0Dots\0Crisp\0",
                    st.cfg.dither_mode.min(4),
                ),
                9 => nth_packed_slice(b"OS\055Hz\066Hz\083Hz\0", st.cfg.lcd_refresh.min(3)),
                10 => nth_packed_slice(REF_NAMES, st.cfg.ref_mode.min(2)),
                11 => {
                    if ((st.spur_mask >> st.cur_bin) & 1) != 0 {
                        b"On"
                    } else {
                        b"Off"
                    }
                }
                _ => b"",
            };
            if val.is_empty() {
                api.draw_icon(112, ry + 1, icon::ARROW_RIGHT, col);
            } else {
                api.draw_text(117, ry + 6, val, FONT_TOMTHUMB, col, ALIGN_RIGHT);
            }
        }
        idx += 1;
    }

    api.draw_scrollbar(122, 11, 49, st.menu_top as u16, total as u16, 5);
    0
}

krx_entry!(block_entry);
