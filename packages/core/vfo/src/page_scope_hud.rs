//! P1 v2 Block 22 (`PAGE_SCOPE_HUD`): Flagship `Split Scope` & `DX/CW Cockpit` Layouts.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    KrxTextReq, Op, div_rem_10, div_rem_10_u16, krx_entry, nth_packed_slice, prop,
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

const BUILTIN_ICONS: [[u8; 8]; 16] = [
    [0x08, 0x08, 0x2A, 0x1C, 0x7F, 0x1C, 0x2A, 0x08],
    [0x18, 0x3C, 0x18, 0x24, 0x42, 0x7E, 0x24, 0x42],
    [0x10, 0x10, 0x38, 0x7C, 0xFE, 0x10, 0x38, 0x00],
    [0x18, 0x24, 0x18, 0x7E, 0x18, 0x5A, 0x3C, 0x18],
    [0x18, 0x18, 0x7E, 0xFF, 0xFF, 0x7E, 0x18, 0x18],
    [0x10, 0x10, 0x38, 0xFE, 0x7C, 0x38, 0x6C, 0x44],
    [0x04, 0x04, 0x3C, 0x24, 0x3C, 0x3C, 0x24, 0x3C],
    [0x00, 0x1C, 0x3E, 0x7F, 0xFF, 0x7E, 0x00, 0x2A],
    [0x00, 0x42, 0x99, 0x24, 0x24, 0x99, 0x42, 0x00],
    [0x00, 0x3C, 0x42, 0xFF, 0xFF, 0x5A, 0x24, 0x00],
    [0x08, 0x14, 0x22, 0x2A, 0x49, 0x55, 0x80, 0xFF],
    [0x10, 0x38, 0x7C, 0xFE, 0x44, 0x54, 0x54, 0x7C],
    [0xC3, 0xE7, 0x3C, 0x18, 0x18, 0x3C, 0xE7, 0xC3],
    [0x0C, 0x18, 0x30, 0x7E, 0x0C, 0x18, 0x30, 0x20],
    [0x3C, 0x42, 0x42, 0xFF, 0xE7, 0xE7, 0xFF, 0xFF],
    [0x18, 0x3C, 0x3C, 0x3C, 0x7E, 0xFF, 0x00, 0x18],
];

#[inline(never)]
fn cache_slot_icon(api: &KrxApiTable, st: &mut VfoState, s: usize) {
    let ut = st.channels[s].user_tag;
    st.ch_icon_ok[s] = 0;
    if ut[0] == b'K' && ut[1] == b'I' && ut[2] == b'T' && ut[3] == 1 {
        if api.read_file_at(KIT_PACK_PATH, 16u32 + ((ut[4] as u32) << 3), &mut st.ch_icons[s]) == 8 {
            st.ch_icon_ok[s] = 1;
        }
    } else if ut[0] == b'I' && ut[1] == b'C' && ut[2] == b'O' && ut[3] == 1 {
        let id = (ut[4] & 15) as usize;
        if id != 0 {
            let mut k = 0usize;
            while k < 8 { st.ch_icons[s][k] = BUILTIN_ICONS[id][k]; k += 1; }
            st.ch_icon_ok[s] = 1;
        }
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 1;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    if cmd == 6 {
        let ay = st.op_arg as i16;
        let mut mb = [b'M', b'_', b'_', b'_'];
        let el = (st.entry_len as usize).min(3);
        let mut k = 0usize;
        while k < el {
            mb[1 + k] = b'0' + unsafe { *st.entry_digits.get_unchecked(k) };
            k += 1;
        }
        rect(api, 1, ay - 6, 20, 7, COLOR_FILL);
        dtxt(api, 2, ay, &mb, FONT_TOMTHUMB | (COLOR_CLEAR << 3));
        return 1;
    }
    if cmd == 5 {
        let max_d: u8 = if st.ch_total >= 1000 { 4 } else { 3 };
        let el = st.entry_len;
        if el < max_d {
            unsafe { *st.entry_digits.get_unchecked_mut(el as usize) = st.op_arg & 0x0F; }
            st.entry_len = el + 1;
        }
        let mut val = 0u16;
        let mut k = 0usize;
        while k < st.entry_len as usize {
            val = val.saturating_mul(10).saturating_add(unsafe { *st.entry_digits.get_unchecked(k) } as u16);
            k += 1;
        }
        if st.entry_len >= max_d || (st.ch_total > 0 && val > 0 && val * 10 > st.ch_total) {
            return chain_page(PAGE_MEMORY, CMD_STO_JUMP_CH, 0);
        }
        return 1;
    }
    if cmd == 4 {
        if st.cfg.layout_id == LAYOUT_TRIPLE && st.cfg.watch_mode != 0 {
            st.cfg.watch_mode = 4;
        }
        select_vfo_watch(api, st.active_slot, st.cfg.watch_mode);
        return 1;
    }
    if cmd == 3 {
        let phys = st.ch_total.saturating_sub(1) as usize;
        if !api.launch_pkg_arg(b"/apps/channels.pkg", 0x10000 | phys) {
            api.show_toast(b"Channel Saved", 1000);
        }
        return 1;
    }
    if cmd == 2 {
        if st.op_arg >= 3 {
            let mut si = 0usize;
            while si < 3 { cache_slot_icon(api, st, si); si += 1; }
        } else {
            cache_slot_icon(api, st, st.op_arg as usize);
        }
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
