//! Block 2: SDR Passband Bandwidth Cursor (`CUR_SDR_BW`), Reticles, M1 Marker & Floating HUD Pill.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry};
use shared::*;

#[inline(never)]
fn xpx(fb: *mut u8, x: usize, y: usize) {
    unsafe { fb_xor(fb, x, y) };
}

fn xor_px(fb: *mut u8, x: i32, y: i32, hi: i32) {
    if x >= 0 && x < 128 && y >= 9 && y <= hi {
        xpx(fb, x as usize, y as usize);
    }
}

#[inline(never)]
fn val_y(api: &KrxApiTable, st: &State, v: u8, bot: usize) -> usize {
    let h = bot.saturating_sub(9).max(1) as u32;
    let rng = st.dyn_rng.max(24) as u32;
    let rel = v.saturating_sub(st.nf_val).min(rng as u8) as u32;
    let dy = api.udivmod(rel * h, rng) as usize;
    bot.saturating_sub(dy).clamp(9, bot)
}

#[inline(never)]
fn draw_pill(api: &KrxApiTable, xy: u32, text: &[u8]) {
    let ax = (xy & 0xFF) as i16;
    let py = ((xy >> 8) & 0xFF) as i16;
    let pw = (api.measure_text(text, FONT_TOMTHUMB) + 4).clamp(11, 78) as u8;
    let px = ax.clamp(1, 126 - pw as i16);
    api.fill_rect(px - 1, py - 1, pw + 2, 9, COLOR_CLEAR);
    api.fill_rect(px, py, pw, 7, COLOR_FILL);
    api.clear_corners(px, py, pw, 7);
    api.draw_text(px + 2, py + 5, text, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
}

#[inline(never)]
fn draw_mask_ticks(fb: *mut u8, p: *const u32, ty: usize) {
    let mut wi = 0usize;
    while wi < 2 {
        let mut m = unsafe { *p.add(wi) };
        let mut bx = (wi << 6) + 1;
        while m != 0 {
            if (m & 1) != 0 {
                xpx(fb, bx, ty);
            }
            m >>= 1;
            bx += 2;
        }
        wi += 1;
    }
}

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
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

    let pk_y = val_y(api, st, st.peak_val, spec_bot);
    let pk_x = ((st.peak_bin as usize) << 1) + 1;
    if pk_y >= spec_top + 3 {
        xpx(fb, pk_x, pk_y - 2);
        if pk_x > 0 {
            xpx(fb, pk_x - 1, pk_y - 3);
        }
        xpx(fb, pk_x, pk_y - 3);
        if pk_x + 1 < 127 {
            xpx(fb, pk_x + 1, pk_y - 3);
        }
    }

    // Visual ticks along baseline: masked spurs (spec_bot-1) & saved memory channels (spec_top+1)
    if spec_bot > spec_top + 2 {
        draw_mask_ticks(fb, (&raw const st.spur_mask) as *const u32, spec_bot - 1);
        draw_mask_ticks(fb, (&raw const st.ch_mask) as *const u32, spec_top + 1);
    }

    // Marker M1 vertical dotted line + crisp rounded Farad tag pill
    if st.marker_on != 0 {
        let mx = ((st.marker_bin as usize) << 1) + 1;
        let mut y = spec_top;
        while y <= scale_bot {
            if (y & 3) == 0 {
                xpx(fb, mx, y);
            }
            y += 1;
        }
        draw_pill(api, (mx.saturating_sub(5) as u32) | (10 << 8), b"M1");
    }

    // SDR Passband Bandwidth Curtain & Brackets (`CUR_SDR_BW` default!)
    let cv = (st.smooth_q4[st.cur_bin as usize] >> 4) as u8;
    let cy = val_y(api, st, cv, spec_bot);
    let (cxi, cyi, hi) = (cx as i32, cy as i32, spec_bot as i32);

    if st.cfg.cursor_style == CUR_SDR_BW && st.cfg.scan_mode != SCAN_MEM {
        let hw = bw_half_px(api, st) as usize;
        let lx = cx.saturating_sub(hw);
        let rx = (cx + hw).min(127);
        // Translucent SDR passband filter hood + crisp IF skirt edges
        let mut bx = lx;
        while bx <= rx {
            xpx(fb, bx, 9);
            if (bx & 1) == 0 {
                xpx(fb, bx, 10);
            }
            bx += 1;
        }
        let mut sy = 10usize;
        while sy <= spec_bot {
            xpx(fb, lx, sy);
            xpx(fb, rx, sy);
            sy += 4;
        }
    }

    // Subtle 1-in-3 center carrier hairline across spectrum + waterfall
    let mut y = spec_top;
    while y <= scale_bot {
        if (y & 3) == 0 {
            xpx(fb, cx, y);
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
            xor_px(fb, cxi + dx as i32, cyi + dy as i32, hi);
            pi += 1;
        }
    }

    let mut pbuf = [0u8; 22];
    // Miniature inverted squelch-level tag right on the dotted squelch line (`-102`)
    if st.cfg.sql_dbm > -128 && (st.menu_open | st.freq_edit) == 0 {
        let sy = val_y(api, st, dbm_to_val(st.cfg.sql_dbm as i16), spec_bot).max(12) as u32;
        let sl = push_i16(&mut pbuf, 0, st.cfg.sql_dbm as i16);
        draw_pill(api, 1 | ((sy - 3) << 8), &pbuf[..sl]);
    }

    // Auto-flipping floating dBm / Delta-kHz + Delta-dB readout pill
    let mut p = if st.marker_on != 0 {
        let df_hz = ((st.cur_bin as i32) - (st.marker_bin as i32)) * (bin_step_hz(st) as i32);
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
        // Rate-limit numeric HUD pill (~4 Hz) or while cursor glides so numbers stay crisp on STN LCD
        if (st.tick & 7) == 0 || st.disp_val == 0 {
            st.disp_val = cv;
        }
        let dbm = val_to_dbm(st.disp_val);
        let snr = (st.disp_val as i16) - (st.nf_val as i16);
        q = push_i16(&mut pbuf, q, dbm);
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
    let px = (st.pill_x_q4 >> 4).clamp(2, 124) as u32;
    draw_pill(api, px | (10 << 8), &pbuf[..p]);
    0
}

krx_entry!(block_entry);
