//! Block 2: SDR Passband Bandwidth Cursor (`CUR_SDR_BW`), Reticles, M1 Marker & Floating HUD Pill.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry};
use shared::*;

#[inline(never)]
fn xor_px(fb: *mut u8, x: i32, y: i32, lo: i32, hi: i32) {
    if x >= 0 && x < 128 && y >= lo && y <= hi {
        unsafe { fb_xor(fb, x as usize, y as usize) };
    }
}

/// Canonical Farad floating pill: 1px clear halo, 7px rounded fill, exact measured width + 4px pad,
/// and TomThumb `y + 5` baseline (1px top + 5px glyph + 1px bottom).
#[inline(never)]
fn draw_pill(api: &KrxApiTable, anchor_x: i16, flip_left: bool, text: &[u8]) {
    let pw = (api.measure_text(text, FONT_TOMTHUMB) + 4).clamp(11, 78) as u8;
    let px = if flip_left {
        anchor_x - (pw as i16) - 4
    } else {
        anchor_x + 4
    }
    .clamp(2, 126 - pw as i16);
    api.fill_rect(px - 1, 9, pw + 2, 9, COLOR_CLEAR);
    api.fill_rect(px, 10, pw, 7, COLOR_FILL);
    api.clear_corners(px, 10, pw, 7);
    api.draw_text(px + 2, 15, text, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
}

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &*(param as *const State) };
    let fb = api.framebuffer_ptr();
    if fb.is_null() {
        return 0;
    }
    let spec_top = 9usize;
    let split_y = ((st.split_y_q4 >> 4).clamp(22, 50)) as usize;
    let scale_bot = if st.cfg.show_scale != 0 {
        54usize
    } else {
        62usize
    };
    let spec_bot = if st.active_view == VIEW_SPLIT {
        split_y.saturating_sub(1)
    } else {
        scale_bot
    };
    let cx = ((st.cur_x_q4 >> 4) as i16).clamp(0, 127) as usize;

    // Live 1px micro-sweep progress bar right below status divider (y = 8)
    let sw_x = ((st.sweep_pos as usize) << 1).min(127);
    if st.frozen == 0 && st.monitoring == 0 && sw_x > 0 {
        let mut sx = sw_x.saturating_sub(14);
        while sx <= sw_x {
            unsafe { fb_set(fb, sx, 8) };
            sx += 1;
        }
    }

    // Peak indicator inverted triangle above strongest unmasked signal
    let pk_h = spec_bot.saturating_sub(spec_top).max(1);
    let pk_rng = st.dyn_rng.max(24) as u32;
    let pk_rel = st.peak_val.saturating_sub(st.nf_val).min(pk_rng as u8) as u32;
    let pk_dy = api.udivmod(pk_rel * (pk_h as u32), pk_rng) as usize;
    let pk_y = spec_bot.saturating_sub(pk_dy).clamp(spec_top, spec_bot);
    let pk_x = ((st.peak_bin as usize) << 1) + 1;
    if pk_y >= spec_top + 3 {
        unsafe {
            fb_set(fb, pk_x, pk_y - 2);
            if pk_x > 0 {
                fb_set(fb, pk_x - 1, pk_y - 3);
            }
            fb_set(fb, pk_x, pk_y - 3);
            if pk_x + 1 < 127 {
                fb_set(fb, pk_x + 1, pk_y - 3);
            }
        }
    }

    // Falcon-style visual lockout marks along baseline for blacklisted/masked spur bins
    let mut m = st.spur_mask;
    if m != 0 && spec_bot > spec_top + 2 {
        let mut bx = 1usize;
        while m != 0 {
            if (m & 1) != 0 {
                unsafe { fb_xor(fb, bx, spec_bot - 1) };
            }
            m >>= 1;
            bx += 2;
        }
    }

    // Marker M1 vertical dotted line + crisp rounded Farad tag pill
    if st.marker_on != 0 {
        let mx = ((st.marker_bin as usize) << 1) + 1;
        let mut y = spec_top;
        while y <= scale_bot {
            if (y & 3) == 0 {
                unsafe { fb_xor(fb, mx, y) };
            }
            y += 1;
        }
        draw_pill(api, (mx as i16) - 9, false, b"M1");
    }

    // SDR Passband Bandwidth Curtain & Brackets (`CUR_SDR_BW` default!)
    let cv = st.raw[st.cur_bin as usize];
    let h = spec_bot.saturating_sub(spec_top).max(1);
    let rng = st.dyn_rng.max(24) as u32;
    let rel = cv.saturating_sub(st.nf_val).min(rng as u8) as u32;
    let dy = api.udivmod(rel * (h as u32), rng) as usize;
    let cy = spec_bot.saturating_sub(dy).clamp(spec_top, spec_bot);
    let (cxi, cyi, lo, hi) = (cx as i32, cy as i32, spec_top as i32, spec_bot as i32);

    if st.cfg.cursor_style == CUR_SDR_BW {
        let hw = bw_half_px(api, st) as i32;
        let lx = (cxi - hw).max(0);
        let rx = (cxi + hw).min(127);
        // Subtle 25% stipple highlight inside passband + crisp passband edge ticks
        let mut yy = spec_top;
        while yy <= spec_bot {
            if (yy & 3) == 0 {
                let mut xx = lx + 1;
                while xx < rx {
                    if ((xx + yy as i32) & 3) == 0 {
                        xor_px(fb, xx, yy as i32, lo, hi);
                    }
                    xx += 2;
                }
            }
            if (yy & 1) == 0 {
                xor_px(fb, lx, yy as i32, lo, hi);
                xor_px(fb, rx, yy as i32, lo, hi);
            }
            yy += 1;
        }
        // Top passband cap bar `[---]`
        let mut bx = lx;
        while bx <= rx {
            xor_px(fb, bx, lo, lo, hi);
            bx += 1;
        }
    }

    // Center carrier hairline across spectrum + waterfall
    let mut y = spec_top;
    while y <= scale_bot {
        if (y & 1) == 0 {
            unsafe { fb_xor(fb, cx, y) };
        }
        y += 1;
    }

    if st.cfg.cursor_style != CUR_LINE {
        const DIA: [(i8, i8); 8] = [
            (-2, 0), (2, 0), (-1, -1), (1, -1), (-1, 1), (1, 1), (0, -2), (0, 2),
        ];
        const XHR: [(i8, i8); 6] = [(-2, 0), (-1, 0), (1, 0), (2, 0), (0, -1), (0, 1)];
        let pts: &[(i8, i8)] = if st.cfg.cursor_style == CUR_DIAMOND {
            &DIA
        } else {
            &XHR
        };
        let mut pi = 0usize;
        while pi < pts.len() {
            let (dx, dy) = pts[pi];
            xor_px(fb, cxi + dx as i32, cyi + dy as i32, lo, hi);
            pi += 1;
        }
    }

    // Auto-flipping floating dBm / Delta-kHz + Delta-dB readout pill
    let mut pbuf = [0u8; 22];
    let mut p = if st.marker_on != 0 {
        let df_hz = (bin_freq_hz(st, st.cur_bin) as i32) - (bin_freq_hz(st, st.marker_bin) as i32);
        let df_khz = api.udivmod(df_hz.unsigned_abs(), 1_000) as i16;
        let mut q = 0usize;
        pbuf[q] = if df_hz < 0 { b'-' } else { b'+' };
        q += 1;
        q = push_i16(&mut pbuf, q, df_khz);
        q = copy_bytes(&mut pbuf, q, b"k ");
        let ddb = val_to_dbm(cv) - val_to_dbm(st.marker_val);
        if ddb >= 0 && q < pbuf.len() {
            pbuf[q] = b'+';
            q += 1;
        }
        q = push_i16(&mut pbuf, q, ddb);
        copy_bytes(&mut pbuf, q, b"dB")
    } else {
        let mut q = if st.cfg.auto_listen == 1 {
            copy_bytes(&mut pbuf, 0, b"AX ")
        } else if st.cfg.auto_listen == 2 {
            copy_bytes(&mut pbuf, 0, b"PK ")
        } else {
            0
        };
        let dbm = val_to_dbm(cv);
        q = push_i16(&mut pbuf, q, dbm);
        let snr = (cv as i16) - (st.nf_val as i16);
        if snr >= 6 {
            q = copy_bytes(&mut pbuf, q, b" +");
            push_i16(&mut pbuf, q, snr)
        } else {
            copy_bytes(&mut pbuf, q, b" dBm")
        }
    };
    if p > 18 {
        p = 18;
    }
    draw_pill(api, cx as i16, cx > 64, &pbuf[..p]);
    0
}

krx_entry!(block_entry);
