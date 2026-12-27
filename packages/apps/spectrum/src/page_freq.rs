//! Block 17: VFO-Modern Direct `MHz` Frequency Entry UI (`13×12` hero digits, `CMD_FREQ_KEY` / `CMD_RENDER`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, key, krx_entry,
};
use shared::*;

static MODERN_13X12: &[u8; 260] = include_bytes!("../../../core/vfo/assets/modern_13x16.bin");

#[inline(never)]
fn blit_modern(fb: *mut u8, x: i16, y: i16, d: u8) {
    if fb.is_null() || d >= 10 || x < 0 || x > 114 {
        return;
    }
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

fn has_dot(st: &State) -> bool {
    let mut i = 0usize;
    let n = (st.freq_len as usize).min(8);
    while i < n {
        if st.freq_buf[i] == b'.' {
            return true;
        }
        i += 1;
    }
    false
}

fn handle_freq_key(api: &KrxApiTable, st: &mut State, k: u8, state: u32) -> u32 {
    if state == key::STATE_RELEASED {
        if k == key::EXIT && st.exit_arm != 0 {
            st.exit_arm = 0;
            return 1;
        }
        return 0;
    }
    if state != key::STATE_PRESSED {
        return u32::from(k == key::EXIT && st.exit_arm != 0);
    }
    st.exit_arm = 0;
    if k >= key::KEY0 && k <= key::KEY9 {
        let len = st.freq_len as usize;
        if len < 7 {
            st.freq_buf[len] = b'0' + (k - key::KEY0);
            st.freq_len = (len + 1) as u8;
            if st.freq_len == 3 && !has_dot(st) {
                st.freq_buf[3] = b'.';
                st.freq_len = 4;
            }
        }
        return 1;
    }
    match k {
        key::STAR => {
            let len = st.freq_len as usize;
            if len > 0 && len < 4 && !has_dot(st) {
                st.freq_buf[len] = b'.';
                st.freq_len = (len + 1) as u8;
            }
            1
        }
        key::HASH => {
            st.freq_len = 0;
            1
        }
        key::EXIT => {
            st.exit_arm = 1;
            if st.freq_len > 0 {
                st.freq_len -= 1;
                if st.freq_len > 0 && st.freq_buf[(st.freq_len - 1) as usize] == b'.' {
                    st.freq_len -= 1;
                }
            } else {
                st.freq_edit = 0;
            }
            1
        }
        key::MENU => {
            let n = (st.freq_len as usize).min(8);
            let mut mhz = 0u32;
            let mut frac = 0u32;
            const MULT: [u32; 4] = [100_000, 10_000, 1_000, 100];
            let mut fi = 0usize;
            let mut in_frac = false;
            let mut i = 0usize;
            while i < n {
                let c = st.freq_buf[i];
                if c == b'.' {
                    in_frac = true;
                } else if c >= b'0' && c <= b'9' {
                    let d = (c - b'0') as u32;
                    if !in_frac {
                        mhz = mhz.saturating_mul(10).saturating_add(d);
                    } else if fi < 4 {
                        frac = frac.saturating_add(d * MULT[fi]);
                        fi += 1;
                    }
                }
                i += 1;
            }
            let hz = mhz.saturating_mul(1_000_000).saturating_add(frac);
            if hz >= 18_000_000 && hz <= 1_299_000_000 {
                st.center_hz = hz;
                st.sweep_pos = 0;
                st.cur_bin = (NUM_BINS / 2) as u8;
                let mut b = 0;
                while b < NUM_BINS {
                    st.peak[b] = 0;
                    st.smooth_q4[b] = 0;
                    b += 1;
                }
                st.freq_edit = 0;
                st.freq_len = 0;
                if st.monitoring != 0 {
                    1 | (22 << 8)
                } else {
                    1 | (29 << 8)
                }
            } else {
                api.show_toast(b"18-1299 MHz", 750);
                1
            }
        }
        _ => 1,
    }
}

fn render_freq_entry(api: &KrxApiTable, st: &State) {
    api.fill_rect(5, 10, 118, 51, COLOR_CLEAR);
    api.draw_rect(6, 11, 116, 49, COLOR_FILL);
    api.clear_corners(6, 11, 116, 49);
    api.fill_rect(6, 11, 116, 9, COLOR_FILL);
    api.clear_corners(6, 11, 116, 9);
    api.draw_text(10, 17, b"CENTER FREQ", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    api.draw_text(118, 17, b"MHz", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_RIGHT);

    let mut disp = [b'_'; 8];
    let n = (st.freq_len as usize).min(7);
    let mut i = 0usize;
    while i < n {
        disp[i] = st.freq_buf[i];
        i += 1;
    }
    let show_len = if n == 0 {
        let mut rem = 0u32;
        let m = api.udivmod_rem(st.center_hz, 1_000_000, &mut rem) as u16;
        let khz = api.udivmod(rem, 1_000) as u16;
        let (m10, m0) = kern_sdk::div_rem_10_u16(m);
        let (m2, m1) = kern_sdk::div_rem_10(m10 as u8);
        let (k10, k0) = kern_sdk::div_rem_10_u16(khz);
        let (k2, k1) = kern_sdk::div_rem_10(k10 as u8);
        let mut p = 0usize;
        if m2 > 0 {
            disp[p] = b'0' + m2;
            p += 1;
        }
        disp[p] = b'0' + m1;
        disp[p + 1] = b'0' + (m0 as u8);
        disp[p + 2] = b'.';
        disp[p + 3] = b'0' + k2;
        disp[p + 4] = b'0' + k1;
        disp[p + 5] = b'0' + (k0 as u8);
        p + 6
    } else if n < 7 {
        disp[n] = b'_';
        n + 1
    } else {
        n
    };

    // Measure total pixel width in VFO Modern 13x12 hero digits
    let mut tw = 0i16;
    let mut k = 0usize;
    while k < show_len {
        tw += if disp[k] == b'.' { 5 } else { 14 };
        k += 1;
    }
    let fb = api.framebuffer_ptr();
    let mut x = (64 - (tw >> 1)).max(9);
    let y = 26i16;
    k = 0;
    while k < show_len {
        let ch = disp[k];
        if ch >= b'0' && ch <= b'9' {
            blit_modern(fb, x, y, ch - b'0');
            x += 14;
        } else if ch == b'.' {
            api.fill_rect(x + 1, y + 10, 2, 2, COLOR_FILL);
            x += 5;
        } else {
            if ((st.frame >> 3) & 1) == 0 {
                api.fill_rect(x + 1, y + 10, 11, 2, COLOR_FILL);
            }
            x += 14;
        }
        k += 1;
    }

    api.fill_rect(8, 46, 112, 1, COLOR_FILL);
    api.draw_key_badge(9, 49, b"M", b"Tune");
    api.draw_key_badge(47, 49, b"#", b"Clr");
    api.draw_key_badge(82, 49, b"EX", if n > 0 { b"Del" } else { b"Back" });
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    if (cmd & 0xFF) == CMD_FREQ_KEY {
        handle_freq_key(api, st, ((cmd >> 8) & 0xFF) as u8, (cmd >> 16) & 0xFF)
    } else {
        render_freq_entry(api, st);
        0
    }
}

krx_entry!(block_entry);
