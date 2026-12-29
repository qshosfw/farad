//! P1 v2 Block 19 (`PAGE_FREQ`): VFO-Modern `13×12` Hero-Digit RX/TX Frequency Renderer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry,
};
use shared::*;

static MODERN_13X12: &[u8; 260] = include_bytes!("../../../core/vfo/assets/modern_13x16.bin");

#[inline(never)]
fn blit_modern(fb: *mut u8, x: i16, y: i16, d: u8) {
    if fb.is_null() || d >= 10 || x < 0 || x > 114 { return; }
    let off = (d as usize) * 26;
    let p = MODERN_13X12.as_ptr();
    let p0 = (y as usize) >> 3;
    let sh = (y as u32) & 7;
    let clip = 0x0FFFu32 << sh;
    let mut c = 0usize;
    while c < 13 {
        let cx = (x as usize) + c;
        let raw = unsafe { (*p.add(off + c) as u32) | ((*p.add(off + 13 + c) as u32) << 8) };
        let bits = (raw << sh) & clip;
        unsafe {
            *fb.add((p0 << 7) + cx) |= bits as u8;
            *fb.add(((p0 + 1) << 7) + cx) |= (bits >> 8) as u8;
            *fb.add(((p0 + 2) << 7) + cx) |= (bits >> 16) as u8;
        }
        c += 1;
    }
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &*(arg as *const ChState) };
    let is_tx = (st.modal_val & 0x10) != 0;

    api.draw_rect(5, 11, 118, 50, COLOR_FILL);
    api.clear_corners(5, 11, 118, 50);
    api.fill_rect(5, 11, 118, 9, COLOR_FILL);
    api.clear_corners(5, 11, 118, 9);
    api.draw_text(9, 17, if is_tx { b"TX FREQ" } else { b"RX FREQ" }, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    api.draw_text(119, 17, b"MHz AUTO", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_RIGHT);

    let mut disp_u = core::mem::MaybeUninit::<[u8; 8]>::uninit();
    let disp = unsafe { &mut *disp_u.as_mut_ptr() };
    let n = (st.modal_len as usize).min(8);
    let show_len = if n == 0 {
        let hz = if is_tx && st.cur.tx_frequency_hz != 0 { st.cur.tx_frequency_hz } else { st.cur.rx_frequency_hz };
        let mut fb_u = core::mem::MaybeUninit::<[u8; 7]>::uninit();
        let fb = unsafe { &mut *fb_u.as_mut_ptr() };
        fmt_freq(api, hz, fb);
        let mut s = 0usize;
        while s < 2 && fb[s] == b' ' { s += 1; }
        let mut p = 0usize;
        while s + p < 7 { disp[p] = fb[s + p]; p += 1; }
        p
    } else {
        let mut i = 0usize;
        while i < n { disp[i] = st.modal_buf[i]; i += 1; }
        if n < 8 { disp[n] = b'_'; n + 1 } else { n }
    };

    let big = show_len.min(7);
    let mut tw = 0i16;
    let mut k = 0usize;
    while k < big { tw += if disp[k] == b'.' { 5 } else { 14 }; k += 1; }
    if show_len > 7 { tw += 6; }
    let fb = api.framebuffer_ptr();
    let mut x = (64 - (tw >> 1)).max(8);
    k = 0;
    while k < big {
        let ch = disp[k];
        if ch >= b'0' && ch <= b'9' {
            blit_modern(fb, x, 26, ch - b'0');
            x += 14;
        } else if ch == b'.' {
            api.fill_rect(x + 1, 36, 2, 2, COLOR_FILL);
            x += 5;
        } else {
            api.fill_rect(x + 1, 36, 11, 2, COLOR_FILL);
            x += 14;
        }
        k += 1;
    }
    if show_len > 7 {
        api.draw_text(x, 37, &disp[7..8], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    }

    api.fill_rect(7, 46, 114, 1, COLOR_FILL);
    api.draw_key_badge(8, 49, b"M", b"Save");
    api.draw_key_badge(47, 49, b"#", b"Clr");
    api.draw_key_badge(82, 49, b"EX", if n > 0 { b"Del" } else { b"Back" });
    1
}

krx_entry!(entry);
