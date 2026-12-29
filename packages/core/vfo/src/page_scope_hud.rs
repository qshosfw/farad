//! P1 v2 Block 22 (`PAGE_SCOPE_HUD`): Flagship `Split Scope` & `DX/CW Cockpit` Layouts.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    KrxSweepReq, KrxTextReq, Op, div_rem_10, div_rem_10_u16, krx_entry, nth_packed_slice, prop,
    sub,
};
use shared::*;

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn rbox(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8) {
    api.draw_rect(x, y, w, h, COLOR_FILL);
    api.clear_corners(x, y, w, h);
}

#[inline(never)]
fn dtxt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], fca: u8) {
    let req = KrxTextReq {
        text: s.as_ptr(),
        x,
        y,
        len: s.len() as u16,
        arg: (fca >> 4) as i16,
        font: fca & 7,
        color: (fca >> 3) & 1,
        flags: 0,
        _pad: 0,
    };
    let _ = api.call_op(Op::GfxText, &req as *const KrxTextReq as usize, 0, 0);
}

#[inline(always)]
fn tt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    dtxt(api, x, y, s, FONT_TOMTHUMB | (COLOR_FILL << 3) | ((align as u8) << 4));
}

#[inline(never)]
fn d3_into(v: u16, out: *mut u8) {
    let (q, r) = div_rem_10_u16(v);
    let (a, b) = div_rem_10(q as u8);
    unsafe {
        *out = b'0' + a;
        *out.add(1) = b'0' + b;
        *out.add(2) = b'0' + r;
    }
}

#[inline(never)]
fn vfo_burst_scan(api: &KrxApiTable, st: &mut VfoState) {
    let s = (st.active_slot & 3).min(2) as usize;
    let fwd = st.scan_dir == 0;
    let step = step_hz_for(st.step_idx[s]);
    let cur = st.channels[s].rx_frequency_hz;
    let start = if fwd {
        let f = cur + step;
        if f > MAX_FREQ_HZ { MIN_FREQ_HZ } else { f }
    } else if cur > MIN_FREQ_HZ + (step << 3) {
        cur - (step << 3)
    } else {
        MAX_FREQ_HZ - (step << 3)
    };
    let rssi_ptr = st.io_buf.as_mut_ptr() as *mut i16;
    let req = KrxSweepReq {
        out_rssi: rssi_ptr,
        start_hz: start,
        step_hz: step,
        count: 8,
        _pad: 0,
    };
    let got = api.call_op(Op::RfBulk, sub::rf_bulk::SWEEP as usize, &req as *const KrxSweepReq as usize, 0).min(8);
    let thresh = -124i16 + ((st.channels[s].squelch_level.min(9) as i16) * 6);
    let mut i = 0usize;
    while i < got && unsafe { *rssi_ptr.add(i) } < thresh { i += 1; }
    let adv = if i < got { i } else if fwd { 7 } else { 0 };
    let next_f = start + (adv as u32) * step;
    st.channels[s].rx_frequency_hz = next_f;
    st.channels[s].tx_frequency_hz = next_f;
    if i < got {
        st.scan_hang = 48;
        let _ = api.call_op(Op::RfTune, next_f as usize, 0, step as usize);
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 1;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    if cmd == 1 {
        vfo_burst_scan(api, st);
        return 1;
    }
    api.clear();
    let slot = st.active_slot.min(2);
    let su = slot as usize;
    let ch = st.channels[su];

    // Dual-VFO style header line
    let tag = [b'A' + slot];
    rect(api, 2, 10, 11, 9, COLOR_FILL);
    api.clear_corners(2, 10, 11, 9);
    dtxt(api, 5, 17, &tag, FONT_MUMATRIX | (COLOR_CLEAR << 3));
    let mut rem = 0u32;
    let m = api.udivmod_rem(ch.rx_frequency_hz, 1_000_000, &mut rem) as u16;
    let mut r2 = 0u32;
    let k = api.udivmod_rem(rem, 1_000, &mut r2) as u16;
    let fp = unsafe { st.io_buf.as_mut_ptr().add(32) };
    d3_into(m, fp);
    unsafe { *fp.add(3) = b'.'; }
    d3_into(k, unsafe { fp.add(4) });
    d3_into(r2 as u16, unsafe { fp.add(7) });
    let off = usize::from(unsafe { *fp } == b'0');
    dtxt(
        api,
        96,
        17,
        unsafe { core::slice::from_raw_parts(fp.add(off), 7 - off) },
        FONT_MUMATRIX | (COLOR_FILL << 3) | ((ALIGN_RIGHT as u8) << 4),
    );
    tt(api, 106, 17, unsafe { core::slice::from_raw_parts(fp.add(7), 2) }, ALIGN_RIGHT);
    tt(api, 126, 17, nth_packed_slice(MOD_NAMES, ch.modulation), ALIGN_RIGHT);

    if st.cfg.layout_id == LAYOUT_DX_COCKPIT {
        let dhz = st.fine_dhz[su];
        let mut vb = [if dhz < 0 { b'-' } else { b'+' }, 0, 0, 0, b'H', b'z'];
        d3_into(dhz.unsigned_abs().min(999), unsafe { vb.as_mut_ptr().add(1) });
        tt(api, 3, 27, b"DX", ALIGN_LEFT);
        tt(api, 125, 27, &vb, ALIGN_RIGHT);
        tt(api, 2, 42, b"AFC", ALIGN_LEFT);
        rbox(api, 18, 36, 108, 7);
        rect(api, 72, 37, 1, 5, COLOR_FILL);
        let afc = (api.prop_get32(prop::RF_AFC) as i16 >> 3).min(49).max(-49);
        rect(api, 70 + afc, 37, 5, 5, COLOR_FILL);
        tt(api, 2, 55, b"SIG", ALIGN_LEFT);
        rbox(api, 18, 49, 108, 7);
        let fw = (((st.s_bar_q4 >> 4) as u8).min(12) * 9).min(106);
        if fw > 0 {
            rect(api, 19, 50, fw, 5, COLOR_FILL);
        }
    } else {
        rbox(api, 0, 26, 128, 37);
        api.draw_dotted_h(2, 125, 44, 2, COLOR_FILL);
        let mut i = 0usize;
        while i < 62 {
            let h = (st.scope_bins[i] >> 3).min(30);
            if h > 0 {
                rect(api, 2 + ((i as i16) << 1), 61 - h as i16, 2, h, COLOR_FILL);
            }
            i += 1;
        }
        tt(api, 3, 33, b"-400k", ALIGN_LEFT);
        tt(api, 125, 33, b"+400k", ALIGN_RIGHT);
    }
    1
}

krx_entry!(entry);
