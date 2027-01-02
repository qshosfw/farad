//! Block 3: Live Baseband Audio Oscilloscope & 32-Bin Audio Spectrum (`TIM15/ADC1` DMA).
//!
//! Captures real-time signed PCM from `PA4` (`BK4829 AF_OUT`) via non-blocking `Op::Aud`
//! `RX_DMA_START`/`RX_DMA_READ` at 12 kHz:
//! - Waveform mode: rising-edge zero-crossing trigger lock, CRT phosphor persistence trail,
//!   1x/2x/4x timebase, and live Vpp + frequency estimator.
//! - Audio Spectrum mode (`MENU`/`5`): 32-band Bayer-dithered audio energy analyzer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, Op, krx_entry, sub,
};
use shared::*;

const SCOPE_RATE_HZ: usize = 12_000;

fn start_dma(api: &KrxApiTable, st: &mut State) {
    if st.dma_active != 0 {
        return;
    }
    let a0 = (sub::aud::RX_DMA_START as usize) | (4usize << 8); // ADC1 CH4 = PA4 AF_OUT
    let rc = api.call_op(Op::Aud, a0, SCOPE_RATE_HZ, 0);
    if rc == 0 {
        st.dma_active = 1;
    }
}

fn stop_dma(api: &KrxApiTable, st: &mut State) {
    if st.dma_active != 0 {
        let _ = api.call_op(Op::Aud, sub::aud::RX_DMA_STOP as usize, 0, 0);
        st.dma_active = 0;
    }
}

fn poll_dma(api: &KrxApiTable, st: &mut State) -> u32 {
    if st.dma_active == 0 {
        start_dma(api, st);
        return 0;
    }
    // Pace scope capture to ~12-15 Hz so 1-bit STN LCD glass never fades the waveform.
    if (st.tick & 3) != 0 {
        return 0;
    }
    let a0 = (sub::aud::RX_DMA_READ as usize) | (1usize << 8); // bit 8 = signed i16
    let buf = unsafe { &mut st.aux.scope.buf };
    let got = api.call_op(Op::Aud, a0, buf.as_mut_ptr() as usize, 96);
    if got < 32 || got > 96 {
        return 0;
    }

    // Remove per-frame PA4 DC bias so trigger, waveform, Hz counter & FFT stay centered
    let mut sum = 0i32;
    let mut i = 0usize;
    while i < got {
        sum += buf[i] as i32;
        i += 1;
    }
    let mean = api.udivmod(sum.unsigned_abs(), got as u32) as i32;
    let dc = if sum < 0 { -mean } else { mean };

    // Compute Peak-to-Peak amplitude & zero-crossing frequency estimate
    let mut lo = 32767i32;
    let mut hi = -32768i32;
    let mut crossings = 0u32;
    let mut prev = (buf[0] as i32) - dc;
    i = 0;
    while i < got {
        let s = ((buf[i] as i32) - dc).clamp(-32768, 32767);
        buf[i] = s as i16;
        if s < lo {
            lo = s;
        }
        if s > hi {
            hi = s;
        }
        if prev < 0 && s >= 0 {
            crossings += 1;
        }
        prev = s;
        i += 1;
    }
    if (st.tick & 15) == 0 || st.scope_vpp == 0 {
        st.scope_vpp = ((hi - lo).clamp(0, 65535) >> 4) as u16;
        st.scope_hz = if st.scope_vpp < 24 {
            0
        } else {
            api.udivmod(crossings * (SCOPE_RATE_HZ as u32), got as u32) as u16
        };
    }
    1
}

fn render_waveform(api: &KrxApiTable, fb: *mut u8, st: &mut State) {
    let top = 11usize;
    let bot = 53usize;
    let mid = 32usize;
    let half_h = 20i32;

    // Left-axis trigger arrow indicator when edge trigger is active
    if st.cfg.scope_trig != 2 {
        unsafe {
            fb_set(fb, 0, mid - 1);
            fb_set(fb, 0, mid);
            fb_set(fb, 1, mid);
            fb_set(fb, 2, mid);
            fb_set(fb, 0, mid + 1);
        }
    }

    // Dotted oscilloscope graticule (centerline + 4 divisions)
    let mut x = 2usize;
    while x < 126 {
        unsafe { fb_set(fb, x, mid) };
        x += 4;
    }
    let mut gx = 32usize;
    while gx < 128 {
        let mut gy = top + 2;
        while gy < bot {
            unsafe { fb_set(fb, gx, gy) };
            gy += 4;
        }
        gx += 32;
    }

    // Configurable Vertical Gain (0=Auto AGC, 1=1x, 2=2x, 3=4x)
    let sbuf = unsafe { &st.aux.scope.buf };
    let mut peak = match st.cfg.scope_gain {
        1 => 16_384i32,
        2 => 8_192i32,
        3 => 4_096i32,
        _ => {
            let mut p = 256i32;
            let mut k = 0usize;
            while k < 96 {
                let a = (sbuf[k] as i32).abs();
                if a > p {
                    p = a;
                }
                k += 1;
            }
            p
        }
    };
    if peak < 64 {
        peak = 64;
    }

    // Schmitt-trigger hysteresis edge sync over first 48 samples (locks down to ~250 Hz!)
    let mut trig = 0usize;
    if st.cfg.scope_trig != 2 {
        let falling = st.cfg.scope_trig == 1;
        let hyst = (peak >> 4).max(16) as i16;
        let mut armed = false;
        let mut i = 1usize;
        while i < 48 {
            let s = sbuf[i];
            if !armed {
                if (falling && s >= hyst) || (!falling && s <= -hyst) {
                    armed = true;
                }
            } else if (falling && s <= 0) || (!falling && s >= 0) {
                trig = i;
                break;
            }
            i += 1;
        }
    }

    // Draw CRT Phosphor persistence trail (previous frame stippled at ~35%)
    let frame = st.frame as usize;
    let mut tx = 0usize;
    while tx < 64 {
        let ty = unsafe { st.aux.scope.trail[tx] } as usize;
        if ty >= top && ty <= bot && ((tx + ty + frame) & 1) == 0 {
            unsafe { fb_set(fb, tx << 1, ty) };
        }
        tx += 1;
    }

    // Draw crisp connected live waveform (full 128px span without right-edge clamping)
    let tb = st.cfg.scope_tbase.min(2);
    let mut prev_y = mid;
    let mut sx = 0usize;
    while sx < 128 {
        let off = if tb == 0 {
            (sx * 9) >> 4
        } else {
            sx >> (tb as usize)
        };
        let idx = (trig + off).min(95);
        let s = unsafe { st.aux.scope.buf[idx] } as i32;
        let mag = api.udivmod((s.unsigned_abs()) * (half_h as u32), peak as u32) as i32;
        let dy = if s < 0 { -mag } else { mag };
        let y = (mid as i32 - dy).clamp(top as i32, bot as i32) as usize;
        if (sx & 1) == 0 {
            unsafe { st.aux.scope.trail[sx >> 1] = y as u8 };
        }
        let y0 = if sx == 0 { y } else { y.min(prev_y) };
        let y1 = if sx == 0 { (y + 1).min(bot) } else { y.max(prev_y).max((y + 1).min(bot)) };
        let mut yy = y0;
        while yy <= y1 {
            unsafe { fb_set(fb, sx, yy) };
            yy += 1;
        }
        prev_y = y;
        sx += 1;
    }
}

#[inline(never)]
fn scope_pill(api: &KrxApiTable, right: bool, s: &[u8]) {
    let w = ((s.len() as u8) * 4 + 4).min(72);
    let x = if right { 126 - (w as i16) } else { 2 };
    api.fill_rect(x, 10, w, 7, COLOR_FILL);
    api.clear_corners(x, 10, w, 7);
    api.draw_text(x + 2, 15, s, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
}

fn render_scope(api: &KrxApiTable, st: &mut State) {
    let fb = api.framebuffer_ptr();
    if fb.is_null() {
        return;
    }
    render_waveform(api, fb, st);

    // Inverted Farad top-left live frequency & Vpp pill
    let mut buf = [0u8; 18];
    let mut p = push_i16(&mut buf, 0, st.scope_hz as i16);
    p = copy_bytes(&mut buf, p, b"Hz Pk");
    p = push_i16(&mut buf, p, st.scope_vpp as i16);
    scope_pill(api, false, &buf[..p]);

    // Inverted Farad top-right timebase + trigger/mute pill
    let tag: &[u8] = if st.muted != 0 {
        b"MT "
    } else if st.cfg.scope_trig == 1 {
        b"FL "
    } else if st.cfg.scope_trig == 2 {
        b"FR "
    } else {
        b"RS "
    };
    let mut rp = copy_bytes(&mut buf, 0, tag);
    buf[rp] = b'0' + (1u8 << st.cfg.scope_tbase.min(2));
    buf[rp + 1] = b'x';
    rp += 2;
    scope_pill(api, true, &buf[..rp]);

    // Native Farad Key-Badge Soft Bar (y = 56..63)
    api.fill_rect(0, 55, 128, 1, COLOR_FILL);
    api.draw_key_badge(2, 57, b"M", b"FFT");
    api.draw_key_badge(44, 57, b"*", b"View");
    api.draw_key_badge(86, 57, b"#", b"Menu");
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd & 0xFF {
        CMD_SCOPE_START => start_dma(api, st),
        CMD_SCOPE_STOP => stop_dma(api, st),
        CMD_SCOPE_TICK => return poll_dma(api, st),
        CMD_RENDER => render_scope(api, st),
        _ => {}
    }
    0
}

krx_entry!(block_entry);
