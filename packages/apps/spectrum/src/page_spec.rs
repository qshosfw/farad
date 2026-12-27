//! Block 1: Direct-Framebuffer Spectrum Trace & Live-Resizable Split Waterfall Renderer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

#[inline(never)]
fn px(fb: *mut u8, x: usize, y: usize) {
    unsafe { fb_set(fb, x, y) };
}

#[inline(never)]
fn val_to_y(api: &KrxApiTable, val: u8, nf: u8, rng: u8, top: usize, h: usize) -> usize {
    let rel = val.saturating_sub(nf).min(rng) as u32;
    let dy = api.udivmod(rel * (h as u32), rng.max(1) as u32) as usize;
    (top + h).saturating_sub(dy).clamp(top, top + h)
}

fn render_spectrum_area(api: &KrxApiTable, fb: *mut u8, st: &State, top: usize, bot: usize) {
    let h = bot.saturating_sub(top).max(1);
    let nf = st.nf_val;
    let rng = st.dyn_rng.max(24);
    let dmode = st.cfg.dither_mode;
    let mem = st.cfg.scan_mode == SCAN_MEM && st.ch_count > 0;
    let style = if mem { STYLE_BARS } else { st.cfg.trace_style };
    let frame = if (st.frozen | st.menu_open | st.freq_edit) != 0 {
        0
    } else {
        st.frame
    };

    // Organic quarter-span graticule: Axis Ticks (1) or Full dB + Span Grid (2)
    if st.cfg.show_grid >= GRID_TICKS {
        let mut qx = 32usize;
        while qx < 128 {
            px(fb, qx, top);
            px(fb, qx, bot);
            if st.cfg.show_grid >= GRID_FULL {
                let mut gy = top + 3;
                while gy < bot {
                    px(fb, qx, gy);
                    gy += 4;
                }
            }
            qx += 32;
        }
        if h >= 16 {
            let mut q = 1usize;
            while q <= 3 {
                let gy = top + ((h * q) >> 2);
                px(fb, 0, gy);
                px(fb, 1, gy);
                px(fb, 126, gy);
                px(fb, 127, gy);
                if st.cfg.show_grid >= GRID_FULL {
                    let mut gx = 8usize;
                    while gx < 124 {
                        px(fb, gx, gy);
                        gx += 8;
                    }
                }
                q += 1;
            }
        }
    }

    // Precomputed bandplan edge markers (zero division per frame!)
    let edges = [st.band_x0, st.band_x1];
    let mut ei = 0usize;
    while ei < 2 {
        let ex = edges[ei] as usize;
        if ex < 128 {
            let mut ey = top;
            while ey <= bot {
                px(fb, ex, ey);
                ey += 2;
            }
        }
        ei += 1;
    }

    let mut prev_y = bot;
    let mut x = 0usize;
    while x < 128 {
        let b = x >> 1;
        let v0 = (st.smooth_q4[b] >> 4) as u8;
        let v = if (x & 1) == 1 && b + 1 < NUM_BINS {
            ((v0 as u16 + (st.smooth_q4[b + 1] >> 4)) >> 1) as u8
        } else {
            v0
        };
        let y = val_to_y(api, v, nf, rng, top, h);
        let pk_y = val_to_y(api, st.peak[b], nf, rng, top, h);

        if style == STYLE_BARS {
            if (x & 1) == 0 {
                let mut yy = y;
                while yy <= bot {
                    let lvl = if yy == y { 15u8 } else { 9u8 };
                    if dither_on(lvl, x, yy, dmode, frame) {
                        px(fb, x, yy);
                    }
                    yy += 1;
                }
            }
        } else if style == STYLE_PHOSPHOR {
            let mut yy = pk_y;
            while yy < y {
                if dither_on(5, x, yy, dmode, frame) {
                    px(fb, x, yy);
                }
                yy += 1;
            }
            px(fb, x, y);
            if y + 1 <= bot {
                px(fb, x, y + 1);
            }
        } else {
            let y0 = if x == 0 { y } else { y.min(prev_y) };
            let y1 = if x == 0 { y } else { y.max(prev_y) };
            let mut yy = y0;
            while yy <= y1 {
                px(fb, x, yy);
                yy += 1;
            }
            if style == STYLE_FILL {
                let mut fy = y + 1;
                while fy <= bot {
                    let dist = fy - y;
                    let lvl = if dist < 4 {
                        6u8
                    } else if dist < 12 {
                        4u8
                    } else {
                        2u8
                    };
                    if dither_on(lvl, x, fy, dmode, frame) {
                        px(fb, x, fy);
                    }
                    fy += 1;
                }
            }
        }

        if st.cfg.peak_mode != PEAK_OFF && pk_y < y {
            px(fb, x, pk_y);
        }
        // Optional dotted Baseline Reference overlay
        if st.ref_valid != 0 && st.cfg.ref_mode == REF_OVERLAY && (x & 1) == 0 {
            let ry = val_to_y(api, st.ref_trace[b], nf, rng, top, h);
            unsafe { fb_xor(fb, x, ry) };
        }
        prev_y = y;
        x += 1;
    }

    if st.cfg.sql_dbm > -128 {
        let sv = dbm_to_val(st.cfg.sql_dbm as i16);
        let sy = val_to_y(api, sv, nf, rng, top, h);
        let mut sx = 0usize;
        while sx < 128 {
            if (sx & 3) == 0 {
                unsafe { fb_xor(fb, sx, sy) };
            }
            sx += 1;
        }
    }
}

fn render_split_waterfall(api: &KrxApiTable, fb: *mut u8, st: &State, split_y: usize) {
    let mut x = 0usize;
    while x < 128 {
        unsafe { fb_set(fb, x, split_y) };
        x += 1;
    }
    let wf_top = split_y + 1;
    let wf_bot = if st.cfg.show_scale != 0 {
        55usize
    } else {
        63usize
    };
    let wf_h = wf_bot.saturating_sub(wf_top);
    if wf_h == 0 {
        return;
    }
    let dmode = st.cfg.dither_mode;
    let frame = if (st.frozen | st.menu_open | st.freq_edit) != 0 {
        0
    } else {
        st.frame
    };
    let mut dy = 0usize;
    while dy < wf_h {
        let y = if st.cfg.wf_up != 0 {
            wf_bot - 1 - dy
        } else {
            wf_top + dy
        };
        let r_off = if wf_h <= WF_ROWS {
            dy
        } else {
            api.udivmod((dy * WF_ROWS) as u32, wf_h as u32) as usize
        };
        let ring_r = (st.wf_head as usize) + r_off;
        let mut b = 0usize;
        while b < NUM_BINS {
            let lvl = wf_get_nibble(st, ring_r, b);
            if lvl > 0 {
                let x0 = b << 1;
                if dither_on(lvl, x0, ring_r, dmode, frame) {
                    unsafe { fb_set(fb, x0, y) };
                }
                if dither_on(lvl, x0 + 1, ring_r, dmode, frame) {
                    unsafe { fb_set(fb, x0 + 1, y) };
                }
            }
            b += 1;
        }
        dy += 1;
    }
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
    let split_y = ((st.split_y_q4 >> 4).clamp(22, 50)) as usize;
    let spec_bot = if st.active_view == VIEW_SPLIT {
        split_y.saturating_sub(1)
    } else if st.cfg.show_scale != 0 {
        54usize
    } else {
        62usize
    };
    render_spectrum_area(api, fb, st, 9, spec_bot);
    if st.active_view == VIEW_SPLIT {
        render_split_waterfall(api, fb, st, split_y);
    }
    0
}

krx_entry!(block_entry);
