//! P1 v2 Block 23 (`PAGE_MONO_BAR`): Mono VFO Dedicated 12-Segment S-Meter (`y = 44..52`),
//! Rich Uncramped Bottom Attributes (`y = 54..62`), and TX/RX Frame Feedback.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, COLOR_INVERT, FONT_TOMTHUMB, KrxApiTable, div_rem_10,
    div_rem_10_u16, krx_entry, nth_packed_slice, prop,
};
use shared::*;

const ATTR_POOL: &[u8] = b"RX\0LOW\0MID\0HIGH\0CT\0DN\0DI\0REV\0TALK\0+\0-\0SCR\0CMP\0";

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn dbox(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8) {
    api.draw_rect(x, y, w, h, COLOR_FILL);
}

#[inline(never)]
fn tt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, COLOR_FILL, align);
}

#[inline(never)]
fn emit_tok(api: &KrxApiTable, x: &mut i16, s: &[u8]) {
    let w = (s.len() as i16) * 4;
    if *x + w <= 108 {
        tt(api, *x, 61, s, ALIGN_LEFT);
        *x += w + 3;
    }
}

#[inline(never)]
fn emit_id(api: &KrxApiTable, x: &mut i16, id: u8) {
    emit_tok(api, x, nth_packed_slice(ATTR_POOL, id));
}

fn draw_meter(api: &KrxApiTable, st: &VfoState, is_tx: bool, rx_live: bool) {
    if !is_tx && !rx_live {
        let mut x = 4i16;
        while x <= 123 {
            rect(api, x, 47, 1, 1, COLOR_FILL);
            x += 2;
        }
        return;
    }
    let bar_x0 = 26i16;
    let level = if is_tx {
        ((st.mic_q4 >> 4) as u8).min(12)
    } else {
        ((st.s_bar_q4 >> 4) as u8).min(12)
    };
    let peak = if is_tx { st.mic_peak } else { st.s_peak };
    let mut lb = [b'S', b'9', b'+', b'0', b'0'];
    let lbl: &[u8] = if is_tx {
        b"MIC"
    } else if level <= 9 {
        lb[1] = b'0' + level;
        &lb[..2]
    } else {
        lb[3] = b'0' + (level - 9);
        &lb[..5]
    };
    tt(api, 3, 50, lbl, ALIGN_LEFT);

    let ms = st.cfg.meter_style.min(3);
    if ms == METER_SOLID {
        rect(api, bar_x0, 50, 59, 1, COLOR_FILL);
        let w = level * 5;
        if w > 0 {
            rect(api, bar_x0, 45, w.min(59), 5, COLOR_FILL);
        }
    } else if ms == METER_COMPACT {
        dbox(api, bar_x0 - 1, 45, 62, 6);
        let w = (level * 5).min(58);
        if w > 0 {
            rect(api, bar_x0 + 1, 46, w, 4, COLOR_FILL);
        }
    } else {
        let mut i = 0u8;
        while i < level && i < 12 {
            let bx = bar_x0 + (i as i16) * 5;
            let h = if ms == METER_ASCENDING { 2 + (i >> 1).min(4) } else { 6 };
            let by = 51 - h as i16;
            if i >= 9 {
                dbox(api, bx, by, 4, h);
            } else {
                rect(api, bx, by, 4, h, COLOR_FILL);
            }
            i += 1;
        }
    }
    if peak > 0 && peak <= 12 && (is_tx || peak < 10) {
        rect(api, bar_x0 + ((peak - 1) as i16) * 5 + 2, 45, 2, 6, COLOR_FILL);
    }
    let sq = active_ch(st).squelch_level;
    if !is_tx && sq != 0 && (st.cfg.flags & CFG_FLAG_SQL_CARET) != 0 {
        let sx = bar_x0 + (sq as i16) * 5 + 1;
        let mut dy = (((st.tick_div >> 2) & (st.radio.squelch_open as u16)) & 1) as i16;
        while dy < 6 {
            rect(api, sx, 45 + dy, 1, 1, COLOR_INVERT);
            dy += 2;
        }
    }

    let val_u = if is_tx { (st.mic_q4 >> 4) as u16 * 5 } else { st.radio.rssi_dbm.unsigned_abs() };
    let (q, r) = div_rem_10_u16(val_u);
    let (d2, d1) = div_rem_10(q as u8);
    let rbuf = [b'-', b'0' + d2, b'0' + d1, b'0' + r, b'd', b'B'];
    let off = if is_tx || st.radio.rssi_dbm >= 0 { 1usize } else { 0usize };
    tt(api, 125, 50, unsafe { core::slice::from_raw_parts(rbuf.as_ptr().add(off), 6 - off) }, ALIGN_RIGHT);
}

fn draw_attrs(api: &KrxApiTable, ch: &ChannelRec) {
    let mut x = 3i16;
    let p_id = if (ch.flags & CH_FLAG_TX_INHIBIT) != 0 {
        0
    } else if ch.power_mw >= 4000 {
        3
    } else if ch.power_mw >= 1500 {
        2
    } else {
        1
    };
    emit_id(api, &mut x, p_id);
    emit_tok(api, &mut x, nth_packed_slice(BW_15_NAMES, ch_bw_idx(ch)));
    let sub = if ch.rx_subaudible != 0 { ch.rx_subaudible } else { ch.tx_subaudible };
    if sub != 0 {
        let sid = if (sub & SUBAUDIBLE_DCS_FLAG) == 0 {
            4
        } else if (sub & SUBAUDIBLE_DCS_INV_FLAG) != 0 {
            6
        } else {
            5
        };
        emit_id(api, &mut x, sid);
    }
    if (ch.flags & CH_FLAG_REVERSE) != 0 {
        emit_id(api, &mut x, 7);
    } else if (ch.flags & CH_FLAG_TALKAROUND) != 0 {
        emit_id(api, &mut x, 8);
    } else if ch.tx_frequency_hz != 0 && ch.tx_frequency_hz != ch.rx_frequency_hz {
        emit_id(api, &mut x, if ch.tx_frequency_hz > ch.rx_frequency_hz { 9 } else { 10 });
    }
    if ch.scram_mode != 0 {
        emit_id(api, &mut x, 11);
    }
    if ch.compand != 0 {
        emit_id(api, &mut x, 12);
    }
    let sq = [b'S', b'Q', b'0' + ch.squelch_level.min(9)];
    tt(api, 125, 61, &sq, ALIGN_RIGHT);
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 1;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    let su = st.active_slot.min(2) as usize;
    let is_tx = st.radio.ptt_active != 0;
    let rx_live = st.radio.squelch_open != 0 || api.prop_get(prop::RF_MONITOR) != 0;
    draw_meter(api, st, is_tx, rx_live);
    let ch = st.channels[su];
    draw_attrs(api, &ch);

    if (is_tx && st.cfg.tx_style == TX_STYLE_BORDER)
        || (rx_live && (st.cfg.rx_style == RX_STYLE_BORDER || st.cfg.rx_style == RX_STYLE_DITHER))
    {
        dbox(api, 0, 8, 128, 56);
        api.clear_corners(0, 8, 128, 56);
    } else if (is_tx && st.cfg.tx_style == TX_STYLE_INVERT)
        || (rx_live && st.cfg.rx_style == RX_STYLE_INVERT)
    {
        let fb = api.framebuffer_ptr();
        if !fb.is_null() {
            let mut i = 128usize;
            while i < 1024 {
                unsafe { *fb.add(i) ^= 0xFF; }
                i += 1;
            }
            api.clear_corners(0, 8, 128, 56);
        }
    }
    1
}

krx_entry!(entry);
