//! P1 v2 Block 5 (`PAGE_THERMAL`): Dual-Thermal Observer (`T_die` vs `T_amb`), VDDA & LCD VOP Trim.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KRX_WIDGET_MENU_ITEM, KrxApiTable,
    KrxWidget, Op, krx_entry, nth_packed_slice,
};
use shared::*;

const TH_LABELS: &[u8] = b"Room Ref\0CPU Heat\0PA Coeff\0Die Offset\0VDDA Ref\0LCD VOP\0";

#[inline(never)]
fn get_th(st: &CalibState, idx: u8) -> (i16, i16, i16, i16) {
    if idx == 0 {
        (st.ext.t_amb_ref_dc, 0, 500, 5)
    } else if idx == 1 {
        (st.ext.theta_cpu_dc, 0, 150, 5)
    } else if idx == 2 {
        (st.ext.theta_pa_dc, 0, 200, 5)
    } else if idx == 3 {
        (st.ext.temp_offset_dc, -150, 150, 5)
    } else if idx == 4 {
        (st.ext.vdda_ref_mv as i16, 2800, 3600, 10)
    } else {
        (st.ext.lcd_vop_trim as i16, -15, 15, 1)
    }
}

fn adjust_th(st: &mut CalibState) {
    let idx = st.sub_sel.min(5);
    let (cur, lo, hi, step) = get_th(st, idx);
    let next = clamp_i16(cur + (st.adj_dir as i16) * step, lo, hi);
    if idx == 0 {
        st.ext.t_amb_ref_dc = next;
    } else if idx == 1 {
        st.ext.theta_cpu_dc = next;
    } else if idx == 2 {
        st.ext.theta_pa_dc = next;
    } else if idx == 3 {
        st.ext.temp_offset_dc = next;
    } else if idx == 4 {
        st.ext.vdda_ref_mv = next as u16;
    } else {
        st.ext.lcd_vop_trim = next as i8;
    }
    st.dirty_ext = 1;
}

fn self_cal_room_temp(api: &KrxApiTable, st: &mut CalibState) {
    let delta = clamp_i16(st.temp_dc + st.ext.temp_offset_dc - st.ext.t_amb_ref_dc, 0, 150);
    st.ext.theta_cpu_dc = delta;
    st.ext.self_cal_flags |= SC_THERMAL;
    st.dirty_ext = 1;
    api.show_toast(b"Room Temp Locked", 1000);
}

fn render_thermal(api: &KrxApiTable, st: &mut CalibState) {
    let tdie = st.temp_dc + st.ext.temp_offset_dc;
    let tamb = tdie - st.ext.theta_cpu_dc;
    let mut h = copy_bytes(&mut st.fmt_buf, 0, b"Die:");
    h = push_signed_fixed1(&mut st.fmt_buf, h, tdie, false);
    h = copy_bytes(&mut st.fmt_buf, h, b" Amb:");
    h = push_signed_fixed1(&mut st.fmt_buf, h, tamb, false);
    api.draw_text(4, 15, subslice(&st.fmt_buf, 0, h), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(
        124,
        15,
        if st.temp_stable != 0 { b"Stable" } else { b"Warming" },
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_RIGHT,
    );

    let mut row = 0u8;
    while row < 3 {
        let idx = st.sub_top + row;
        if idx >= 6 {
            break;
        }
        let (val, lo, hi, _) = get_th(st, idx);
        let is_sel = idx == st.sub_sel;
        let mut flags = u8::from(is_sel);
        if is_sel && st.editing != 0 {
            flags |= FLAG_OUTLINE;
            if val > lo { flags |= FLAG_ARROW_LEFT; }
            if val < hi { flags |= FLAG_ARROW_RIGHT; }
        }
        let len = if idx < 4 {
            let p = push_signed_fixed1(&mut st.fmt_buf, 0, val, idx == 3);
            set_byte(&mut st.fmt_buf, p, b'C');
            p + 1
        } else if idx == 4 {
            let p = push_u16_dec(&mut st.fmt_buf, 0, val as u16, 1);
            copy_bytes(&mut st.fmt_buf, p, b"mV")
        } else {
            push_signed_i16(&mut st.fmt_buf, 0, val)
        };
        let lbl = nth_packed_slice(TH_LABELS, idx);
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

    api.draw_scrollbar(125, 17, 38, st.sub_top as u16, 6, 3);
    draw_key_badge(api, 2, 56, b"*", b"CalRoom");
    draw_key_badge_right(api, 126, 56, b"M", if st.editing != 0 { b"Done" } else { b"Edit" });
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut CalibState) };
    if cmd == 1 {
        adjust_th(st);
    } else if cmd == 2 {
        self_cal_room_temp(api, st);
    } else {
        render_thermal(api, st);
    }
    0
}

krx_entry!(page_entry);
