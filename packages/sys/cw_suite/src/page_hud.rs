//! P1 v2 Block 0 (`PAGE_HUD`): Live CW Keyer HUD + Adaptive RSSI Morse RX Decoder.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable,
    div_rem_10, krx_entry, nth_packed_slice, prop,
};
use shared::*;

const KEYER_SHORT: &[u8] = b"STR\0IA\0IB\0ULT\0BUG\0";
const TX_SHORT: &[u8] = b"A1A\0F2A\0FSK\0PRC\0";

#[inline(never)]
fn tick_rx_decode(api: &KrxApiTable, st: &mut CwState, dt: u16) {
    if st.cfg[6] == 0 || st.rf_tx_on != 0 {
        st.rx_mark = 0;
        st.rx_tree = 1;
        st.rx_state_ms = 0;
        return;
    }
    let rssi = (api.prop_get(prop::RF_RSSI) as i32).clamp(-135, -30);
    st.rx_rssi = rssi as i8;
    let r_q8 = rssi << 8;
    if st.rx_noise_q8 == 0 {
        st.rx_noise_q8 = r_q8;
    }
    let noise_db = st.rx_noise_q8 >> 8;
    let snr = (rssi - noise_db).clamp(0, 30);
    st.rx_sig_bar = ((snr as u8) >> 1).min(12);

    // Threshold: noise + 5 dB on rising edge, noise + 2 dB on falling edge (3 dB hysteresis)
    let mark_now = if st.rx_mark != 0 { rssi >= noise_db + 2 } else { rssi >= noise_db + 5 };
    if !mark_now {
        // Track idle noise floor slowly (1/64 EMA)
        st.rx_noise_q8 += (r_q8 - st.rx_noise_q8) >> 6;
    }

    st.rx_state_ms = st.rx_state_ms.saturating_add(dt);
    if mark_now != (st.rx_mark != 0) {
        let dur = st.rx_state_ms;
        st.rx_state_ms = 0;
        st.rx_mark = u8::from(mark_now);
        if !mark_now {
            // End of mark: classify dit vs dah and adapt rx_dot_ms
            if dur >= 15 && dur <= 1200 {
                let dot = st.rx_dot_ms.clamp(25, 250);
                let is_dah = dur > (dot + (dot >> 1));
                let next = (st.rx_tree as usize) * 2 + usize::from(is_dah);
                if next < 64 {
                    st.rx_tree = next as u8;
                }
                let est = if is_dah { (((dur as u32) * 21846) >> 16) as u16 } else { dur };
                let cl = est.clamp(25, 250);
                st.rx_dot_ms = ((dot * 3) + cl) >> 2;
            } else if dur > 1200 {
                // Rebase stuck noise floor
                st.rx_noise_q8 = r_q8;
                st.rx_tree = 1;
            }
        }
    } else if !mark_now && st.rx_tree > 1 {
        let dot = st.rx_dot_ms.clamp(25, 250);
        if st.rx_state_ms >= dot * 2 + (dot >> 1) {
            let ch = MORSE_TREE[(st.rx_tree as usize).min(63)];
            if ch != b' ' {
                push_line(&mut st.rx_line, ch);
            }
            st.rx_tree = 1;
        }
    } else if !mark_now && st.rx_tree == 1 {
        let dot = st.rx_dot_ms.clamp(25, 250);
        if st.rx_state_ms >= dot * 6 && st.rx_line[19] != b' ' && st.rx_line[19] != 0 {
            push_line(&mut st.rx_line, b' ');
        }
    }
}

#[inline(never)]
fn push_u8(buf: &mut [u8], pos: usize, v: u8) -> usize {
    let (d, r) = div_rem_10(v);
    if d > 0 {
        buf[pos] = b'0' + d;
        buf[pos + 1] = b'0' + r;
        pos + 2
    } else {
        buf[pos] = b'0' + r;
        pos + 1
    }
}

#[inline(never)]
fn render_hud(api: &KrxApiTable, st: &CwState) {
    // Top meta strip (y = 10..17): WPM | Mode | Keyer | USB status
    let mut b = [b' '; 22];
    let mut p = push_u8(&mut b, 0, st.cfg[1]);
    b[p] = b'W'; b[p + 1] = b' '; p += 2;
    let tx_s = nth_packed_slice(TX_SHORT, st.cfg[3].min(3));
    let mut i = 0usize;
    while i < tx_s.len() && p < 20 { b[p] = tx_s[i]; p += 1; i += 1; }
    b[p] = b' '; p += 1;
    let ks = nth_packed_slice(KEYER_SHORT, st.cfg[0].min(4));
    i = 0;
    while i < ks.len() && p < 22 { b[p] = ks[i]; p += 1; i += 1; }
    api.draw_text(2, 16, &b[..p], FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);

    let usb_lbl: &[u8] = if st.cfg[4] == 2 {
        b"USB:OFF"
    } else if st.usb_busy != 0 {
        b"USB:SER"
    } else {
        b"USB:PAD"
    };
    api.draw_text(126, 16, usb_lbl, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);

    // TX / RX live status bar (y = 19..25)
    let is_tx = st.key_down != 0 || st.rf_tx_on != 0;
    if is_tx {
        api.fill_rect(2, 19, 14, 7, COLOR_FILL);
        api.draw_text(4, 25, b"TX", FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
    } else {
        api.draw_rect(2, 19, 14, 7, COLOR_FILL);
        api.draw_text(4, 25, b"RX", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    }
    // Live signal / keying bar (12 segments)
    let segs = if st.key_down != 0 { 12 } else { st.rx_sig_bar };
    let mut s = 0u8;
    while s < 12 {
        let bx = 20 + (s as i16) * 5;
        if s < segs {
            api.fill_rect(bx, 20, 4, 5, COLOR_FILL);
        } else {
            api.fill_rect(bx, 24, 4, 1, COLOR_FILL);
        }
        s += 1;
    }
    // Dit / Dah live paddle indicators
    if st.pad_dit != 0 {
        api.fill_rect(84, 20, 5, 5, COLOR_FILL);
    } else {
        api.draw_rect(84, 20, 5, 5, COLOR_FILL);
    }
    if st.pad_dah != 0 {
        api.fill_rect(91, 20, 11, 5, COLOR_FILL);
    } else {
        api.draw_rect(91, 20, 11, 5, COLOR_FILL);
    }
    if st.cfg[7] != 0 {
        api.draw_text(126, 25, b"BCN", FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
    }

    // TX line (y = 35) & RX decoded line (y = 48)
    api.draw_text(2, 34, b"T:", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(12, 36, &st.tx_line, FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(2, 47, b"R:", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(12, 49, &st.rx_line, FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);

    // Bottom shortcut strip (y = 62)
    api.fill_rect(0, 54, 128, 1, COLOR_FILL);
    api.draw_text(2, 62, b"1-6:Mac  S1/S2:Pad  #:Cfg", FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut CwState) };
    if cmd == 0 {
        render_hud(api, st);
    } else {
        tick_rx_decode(api, st, st.op_arg);
    }
    1
}

krx_entry!(entry);
