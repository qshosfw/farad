//! Block 5: VFO-Style Clean Slide-In Side Drawer (`x=46..126`), Ergonomic Order & Zero-Skip Scrolling.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, Op, icon,
    krx_entry, nth_packed_slice,
};
use shared::*;

const LABELS: &[u8] = b"\
Set Freq\0Span\0Scan Mode\0Band\0View\0Bandwidth\0Peak Focus\0Found Hits\0Tune VFO\0Mask Spur\0Baseline\0Log Hit\0Split\0Dither\0Refresh\0Settings\0";

fn cycle_next_peak(api: &KrxApiTable, st: &mut State) {
    let mut best_bins = [st.peak_bin; 4];
    let mut u = [st.spur_mask as u32, (st.spur_mask >> 32) as u32];
    let mut found = 0usize;
    let thr = st.nf_val.saturating_add(4);
    while found < 4 {
        let mut bv = 0u8;
        let mut bi = 0u8;
        let mut b = 0usize;
        while b < NUM_BINS {
            if ((u[(b >> 5) & 1] >> (b & 31)) & 1) == 0 && st.raw[b] > bv {
                bv = st.raw[b];
                bi = b as u8;
            }
            b += 1;
        }
        if bv <= thr {
            break;
        }
        best_bins[found] = bi;
        found += 1;
        let mut m = bi.saturating_sub(2) as usize;
        let hi = (bi as usize + 2).min(NUM_BINS - 1);
        while m <= hi {
            u[(m >> 5) & 1] |= 1u32 << (m & 31);
            m += 1;
        }
    }
    let rank = if (st.peak_rank as usize) < found {
        st.peak_rank as usize
    } else {
        0
    };
    st.cur_bin = best_bins[rank & 3];
    st.peak_rank = (rank + 1) as u8;
    if st.monitoring != 0 {
        let freq = bin_freq_hz(st, st.cur_bin);
        let bw_code = BW_TUNE_CODE[(st.cfg.bw_idx as usize).min(3)];
        let _ = api.call_op(Op::RfTune, freq as usize, bw_code, 12_500);
        st.mon_ctcss = 0;
    }
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    if (cmd & 0xFF) == CMD_PEAK_NEXT {
        cycle_next_peak(api, st);
        return 0;
    }
    let sx = (st.menu_x_q4 >> 4).clamp(46, 128);
    if sx >= 126 {
        return 0;
    }
    let sw = (126 - sx) as u8;
    api.fill_rect(sx, 9, sw, 55, COLOR_CLEAR);
    api.draw_rect(sx, 9, sw, 55, COLOR_FILL);
    api.clear_corners(sx, 9, sw, 55);

    let total = BASE_MENU_ITEMS + st.plugin_cnt;
    let mut row = 0u8;
    while row < 5 {
        let idx = st.menu_top + row;
        if idx >= total {
            break;
        }
        let ry = 11 + (row as i16) * 10;
        let sel = idx == st.menu_sel;
        if sel {
            api.fill_rect(sx + 3, ry, sw.saturating_sub(9), 9, COLOR_FILL);
            api.clear_corners(sx + 3, ry, sw.saturating_sub(9), 9);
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
            1 => nth_packed_slice(SPAN_NAMES, st.cfg.span_idx.min(8)),
            2 => nth_packed_slice(b"Free\0Band\0MemCh\0", st.cfg.scan_mode.min(2)),
            4 => nth_packed_slice(b"Split\0Spec\0Wfall\0Scope\0", st.cfg.view_mode.min(3)),
            5 => nth_packed_slice(b"6.25\012.5\025k\050k\0", st.cfg.bw_idx.min(3)),
            6 => nth_packed_slice(b"Off\0Auto\0Track\0", st.cfg.auto_listen.min(2)),
            7 => {
                if st.hit_cnt == 0 {
                    b"0"
                } else {
                    b""
                }
            }
            9 => {
                if ((st.spur_mask >> st.cur_bin) & 1) != 0 {
                    b"On"
                } else {
                    b"Off"
                }
            }
            10 => nth_packed_slice(REF_NAMES, st.cfg.ref_mode.min(2)),
            12 => nth_packed_slice(
                b"30/70\040/60\050/50\060/40\070/30\0",
                st.cfg.split_ratio.min(4),
            ),
            13 => nth_packed_slice(
                b"Bay4\0FRC2\0FRC3\0Dots\0Crisp\0",
                st.cfg.dither_mode.min(4),
            ),
            14 => nth_packed_slice(b"OS\055Hz\066Hz\083Hz\0", st.cfg.lcd_refresh.min(3)),
            _ => b"",
        };
        if val.is_empty() {
            api.draw_icon(112, ry + 1, icon::ARROW_RIGHT, col);
        } else {
            api.draw_text(117, ry + 6, val, FONT_TOMTHUMB, col, ALIGN_RIGHT);
        }
        row += 1;
    }

    api.draw_scrollbar(122, 11, 49, st.menu_top as u16, total as u16, 5);
    0
}

krx_entry!(block_entry);
