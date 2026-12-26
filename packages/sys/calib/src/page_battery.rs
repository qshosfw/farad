//! P1 v2 Block 7 (`PAGE_BATTERY`): Factory 6-Point Battery ADC Curve & Auto-Fit Calibration.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KRX_WIDGET_MENU_ITEM, KrxApiTable,
    KrxWidget, Op, krx_entry, nth_packed_slice,
};
use shared::*;

const BAT_LABELS: &[u8] = b"0% Empty\020% Low\040% Mid\07.6V Ref\080% High\0100% Full\0Meter Ref\0";

fn adjust_batt(st: &mut CalibState) {
    let idx = st.sub_sel.min(6);
    if idx == 6 {
        let next = clamp_i16(st.ext.bat_ref_mv as i16 + (st.adj_dir as i16) * 20, 6000, 8500);
        st.ext.bat_ref_mv = next as u16;
        st.dirty_ext = 1;
    } else {
        let off = 0x140 + (idx as usize) * 2;
        let cur = rd_u16(&st.raw, off) as i16;
        let next = clamp_i16(cur + (st.adj_dir as i16) * 5, 1000, 3500) as u16;
        wr_u16(&mut st.raw, off, next);
        st.dirty_fac = 1;
    }
}

fn auto_fit_batt(api: &KrxApiTable, st: &mut CalibState) {
    if st.batt_adc < 800 || st.ext.bat_ref_mv < 6000 {
        api.show_toast(b"Invalid ADC/Ref", 1000);
        return;
    }
    // W3 is exact 7.60V ADC anchor; scale monotonic 2S Li-Ion curve proportionally
    let w3 = udiv32(api, (st.batt_adc as u32) * 7600, st.ext.bat_ref_mv as u32);
    let w3 = clamp_i32(w3 as i32, 1800, 2600) as u32;
    const RATIOS: [u16; 6] = [646, 915, 954, 1000, 1039, 1168];
    let mut i = 0usize;
    while i < 6 {
        let r = unsafe { *RATIOS.get_unchecked(i) } as u32;
        let v = udiv32(api, w3 * r, 1000) as u16;
        wr_u16(&mut st.raw, 0x140 + i * 2, v);
        i += 1;
    }
    st.dirty_fac = 1;
    st.dirty_ext = 1;
    st.ext.self_cal_flags |= SC_BATT_FIT;
    api.show_toast(b"6-Pt Curve Fitted", 1000);
}

fn render_battery(api: &KrxApiTable, st: &mut CalibState) {
    let mut h = copy_bytes(&mut st.fmt_buf, 0, b"ADC ");
    h = push_u16_dec(&mut st.fmt_buf, h, st.batt_adc, 1);
    api.draw_text(4, 15, subslice(&st.fmt_buf, 0, h), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    let vc = udiv32(api, st.batt_mv as u32, 10) as u16;
    let p = push_fixed2(&mut st.fmt_buf, 0, vc);
    set_byte(&mut st.fmt_buf, p, b'V');
    api.draw_text(124, 15, subslice(&st.fmt_buf, 0, p + 1), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

    let mut row = 0u8;
    while row < 3 {
        let idx = st.sub_top + row;
        if idx >= 7 {
            break;
        }
        let is_sel = idx == st.sub_sel;
        let mut flags = u8::from(is_sel);
        let len = if idx == 6 {
            if is_sel && st.editing != 0 {
                flags |= FLAG_OUTLINE | FLAG_ARROW_LEFT | FLAG_ARROW_RIGHT;
            }
            let vc = udiv32(api, st.ext.bat_ref_mv as u32, 10) as u16;
            let p = push_fixed2(&mut st.fmt_buf, 0, vc);
            set_byte(&mut st.fmt_buf, p, b'V');
            p + 1
        } else {
            let v = rd_u16(&st.raw, 0x140 + (idx as usize) * 2);
            if is_sel && st.editing != 0 {
                flags |= FLAG_OUTLINE | FLAG_ARROW_LEFT | FLAG_ARROW_RIGHT;
            }
            push_u16_dec(&mut st.fmt_buf, 0, v, 1)
        };
        let lbl = nth_packed_slice(BAT_LABELS, idx);
        let w = KrxWidget {
            p0: lbl.as_ptr(),
            p1: st.fmt_buf.as_ptr(),
            x: 2,
            y: 17 + (row as i16) * 13,
            len0: lbl.len() as u16,
            len1: len as u16,
            extra: 0,
            w: 120,
            h: 13,
            a: flags,
            b: 0xFF,
            _pad: [0; 2],
        };
        let _ = api.call_op(Op::UiWidget, KRX_WIDGET_MENU_ITEM as usize, &raw const w as usize, 0);
        row += 1;
    }

    api.draw_scrollbar(125, 17, 38, st.sub_top as u16, 7, 3);
    draw_key_badge(api, 2, 56, b"*", b"AutoFit");
    draw_key_badge_right(api, 126, 56, b"M", if st.editing != 0 { b"Done" } else { b"Edit" });
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut CalibState) };
    if cmd == 1 {
        adjust_batt(st);
    } else if cmd == 2 {
        auto_fit_batt(api, st);
    } else {
        render_battery(api, st);
    }
    0
}

krx_entry!(page_entry);
