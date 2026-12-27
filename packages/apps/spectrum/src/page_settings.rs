//! Block 6: Categorized Native Settings Renderer (Hub, Radio & Tuning, Display & Ghosting).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{COLOR_CLEAR, KrxApiTable, krx_entry, nth_packed_slice};
use shared::*;

const HUB_TITLES: &[u8] = b"\
Radio & Tuning\0Display & Ghost\0Signal & Trigger\0Audio Scope\0Save Settings\0Reset Defaults\0";
const RADIO_TITLES: &[u8] = b"\
Frequency Span\0Scan Mode\0Channel BW\0Modulation\0Auto AGC\0Sweep Speed\0Band Preset\0Set Frequency\0Log Hit\0";
const DISP_TITLES: &[u8] = b"\
Active View\0Split Ratio\0LCD Refresh\0Dither Engine\0Trace Style\0Cursor Style\0Waterfall Gamma\0Waterfall Speed\0Waterfall Up\0Bottom Bar\0";

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let sy = st.set_scroll_y;
    let cat = st.set_cat;
    let count = cat_item_count(cat);

    let mut idx = 0u8;
    while idx < count {
        let y = 10 + (idx as i16) * 13 - sy;
        if y > -12 && y < 64 {
            let is_sel = idx == st.set_sel;
            let mut flags = u8::from(is_sel);
            let (title, val): (&[u8], &[u8]) = match cat {
                CAT_HUB => {
                    if is_sel {
                        flags |= FLAG_CHEVRON;
                    }
                    (nth_packed_slice(HUB_TITLES, idx), b"")
                }
                CAT_RADIO => {
                    if is_sel && idx != 4 {
                        flags |= FLAG_CHEVRON;
                    }
                    let v: &[u8] = match idx {
                        0 => nth_packed_slice(SPAN_NAMES, st.cfg.span_idx.min(8)),
                        1 => nth_packed_slice(SCAN_NAMES, st.cfg.scan_mode.min(2)),
                        2 => nth_packed_slice(BW_NAMES, st.cfg.bw_idx.min(3)),
                        3 => nth_packed_slice(MOD_NAMES, st.cfg.mod_mode.min(2)),
                        4 => {
                            flags |= FLAG_TOGGLE
                                | if st.cfg.agc_on != 0 {
                                    FLAG_TOGGLE_ON
                                } else {
                                    0
                                };
                            b""
                        }
                        5 => nth_packed_slice(SWEEP_SPD_NAMES, st.cfg.sweep_spd.min(3)),
                        _ => b"",
                    };
                    (nth_packed_slice(RADIO_TITLES, idx), v)
                }
                _ => {
                    if is_sel && idx != 8 {
                        flags |= FLAG_CHEVRON;
                    }
                    let v: &[u8] = match idx {
                        0 => nth_packed_slice(VIEW_NAMES, st.cfg.view_mode.min(3)),
                        1 => nth_packed_slice(SPLIT_NAMES, st.cfg.split_ratio.min(4)),
                        2 => nth_packed_slice(REFRESH_NAMES, st.cfg.lcd_refresh.min(3)),
                        3 => nth_packed_slice(DITHER_NAMES, st.cfg.dither_mode.min(4)),
                        4 => nth_packed_slice(STYLE_NAMES, st.cfg.trace_style.min(3)),
                        5 => nth_packed_slice(CURSOR_NAMES, st.cfg.cursor_style.min(3)),
                        6 => nth_packed_slice(WF_GAMMA_NAMES, st.cfg.wf_gamma.min(3)),
                        7 => nth_packed_slice(WF_SPD_NAMES, st.cfg.wf_div.min(3)),
                        8 => {
                            flags |=
                                FLAG_TOGGLE | if st.cfg.wf_up != 0 { FLAG_TOGGLE_ON } else { 0 };
                            b""
                        }
                        _ => nth_packed_slice(FOOTER_NAMES, st.cfg.show_scale.min(2)),
                    };
                    (nth_packed_slice(DISP_TITLES, idx), v)
                }
            };
            api.draw_menu_item(y, title, val, 0, flags);
        }
        idx += 1;
    }
    api.fill_rect(0, 0, 128, 8, COLOR_CLEAR);
    if count > 4 {
        let scroll_row = api.udivmod(sy.max(0) as u32, 13) as u16;
        api.draw_scrollbar(126, 9, 53, scroll_row, count as u16, 4);
    }
    0
}

krx_entry!(block_entry);
