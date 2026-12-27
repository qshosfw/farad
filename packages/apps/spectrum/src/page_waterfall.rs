//! Block 2: Full-Screen Deep Dithered Waterfall Renderer (`VIEW_WF`).
//!
//! Combines a compact 7px live intensity sparkline at the top (`y = 9..16`) with a
//! deep 38-row multi-level dithered waterfall, gliding cursor crosshair, M1 delta marker,
//! and frequency scale footer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, krx_entry};
use shared::*;

#[inline(never)]
fn pill(api: &KrxApiTable, x: i16, y: i16, s: &[u8]) {
    let w = (api.measure_text(s, FONT_TOMTHUMB) + 4).clamp(11, 60) as u8;
    let px = x.clamp(2, 126 - w as i16);
    api.fill_rect(px - 1, y - 1, w + 2, 9, COLOR_CLEAR);
    api.fill_rect(px, y, w, 7, COLOR_FILL);
    api.clear_corners(px, y, w, 7);
    api.draw_text(px + 2, y + 5, s, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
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
    let dmode = st.cfg.dither_mode;
    let frame = st.frame;
    let nf = st.nf_val;
    let rng = st.dyn_rng.max(24) as usize;

    // 1. Live 7px mini-spectrum sparkline bar at top (y = 9..16)
    let mut b = 0usize;
    while b < NUM_BINS {
        let v = (st.smooth_q4[b] >> 4) as u8;
        let rel = v.saturating_sub(nf).min(rng as u8) as u32;
        let h = api.udivmod(rel * 6, rng as u32) as usize;
        let x0 = b << 1;
        let mut dy = 0usize;
        while dy <= h {
            unsafe {
                fb_set(fb, x0, 15 - dy);
                fb_set(fb, x0 + 1, 15 - dy);
            }
            dy += 1;
        }
        b += 1;
    }
    api.fill_rect(0, 16, 128, 1, COLOR_FILL);

    // 2. Deep 38-row Waterfall (supports Down newest-at-top or Up newest-at-bottom)
    let mut dy = 0usize;
    while dy < 38 {
        let y = if st.cfg.wf_up != 0 { 54 - dy } else { 17 + dy };
        let r_off = api.udivmod((dy * WF_ROWS) as u32, 38) as usize;
        let ring_r = (st.wf_head as usize) + r_off;
        let mut bin = 0usize;
        while bin < NUM_BINS {
            let lvl = wf_get_nibble(st, ring_r, bin);
            if lvl > 0 {
                let x0 = bin << 1;
                if dither_on(lvl, x0, ring_r, dmode, frame) {
                    unsafe { fb_set(fb, x0, y) };
                }
                if dither_on(lvl, x0 + 1, ring_r, dmode, frame) {
                    unsafe { fb_set(fb, x0 + 1, y) };
                }
            }
            bin += 1;
        }
        dy += 1;
    }

    // 3. Gliding cursor tracking hairline + Marker M1
    let cx = ((st.cur_x_q4 >> 4) as i16).clamp(0, 127) as usize;
    let mut y = 9usize;
    while y < 55 {
        if (y & 3) == 0 {
            unsafe { fb_xor(fb, cx, y) };
        }
        y += 1;
    }
    if st.marker_on != 0 {
        let mx = ((st.marker_bin as usize) << 1) + 1;
        let mut my = 17usize;
        while my < 55 {
            if (my & 3) == 0 {
                unsafe { fb_xor(fb, mx, my) };
            }
            my += 1;
        }
        pill(api, (mx as i16) - 5, 18, b"M1");
    }

    // 4. Auto-flipping floating dBm + SNR pill (smoothed, Farad inverted halo)
    let cv = (st.smooth_q4[st.cur_bin as usize] >> 4) as u8;
    let mut pbuf = [0u8; 16];
    let mut p = push_i16(&mut pbuf, 0, val_to_dbm(cv));
    let snr = (cv as i16) - (st.nf_val as i16);
    if snr >= 6 {
        p = copy_bytes(&mut pbuf, p, b" +");
        p = push_i16(&mut pbuf, p, snr);
    } else {
        p = copy_bytes(&mut pbuf, p, b" dBm");
    }
    let px = (st.pill_x_q4 >> 4).clamp(2, 124);
    pill(api, px, 18, &pbuf[..p]);

    // Inverted status tag on opposite corner when Frozen / AutoRX / -REF
    let stag: &[u8] = if st.frozen != 0 {
        b"HOLD"
    } else if st.ref_valid != 0 && st.cfg.ref_mode == REF_SUBTRACT {
        b"-REF"
    } else if st.cfg.auto_listen == 1 {
        b"AUTO"
    } else {
        b""
    };
    if !stag.is_empty() {
        pill(api, if cx > 64 { 104 } else { 2 }, 46, stag);
    }
    0
}

krx_entry!(block_entry);
