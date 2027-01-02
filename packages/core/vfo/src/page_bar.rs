//! P1 v2 Block 8 (`PAGE_BAR`): Farad Center Strip (`y = 32..39`)
//! + `SLOT_CENTER_BAR`, `SLOT_HEADER_BADGE`, and `SLOT_POPOVER` plugin compositor.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, COLOR_INVERT, FONT_TOMTHUMB, KrxApiTable,
    VFO_SLOT_CENTER_BAR, VFO_SLOT_HEADER_BADGE, VFO_SLOT_OP_QUERY, VFO_SLOT_OP_RENDER,
    VFO_SLOT_POPOVER, VfoSlotCtx, div_rem_10, div_rem_10_u16, krx_entry, prop,
};
use shared::*;

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], col: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, col, align);
}

#[inline(never)]
fn fmt3(val: u16, out: &mut [u8], lead_space: bool) {
    let (q, r0) = div_rem_10_u16(val);
    let (d2, d1) = div_rem_10(q as u8);
    out[0] = if lead_space && d2 == 0 { b' ' } else { b'0' + d2 };
    out[1] = b'0' + d1;
    out[2] = b'0' + r0;
}

#[inline(never)]
fn try_slot(api: &KrxApiTable, ctx: &VfoSlotCtx) -> bool {
    if SVC_SLOT.call_with(api, VFO_SLOT_OP_QUERY, ctx) == Some(1) {
        let _ = SVC_SLOT.call_with(api, VFO_SLOT_OP_RENDER, ctx);
        true
    } else {
        false
    }
}

#[inline(always)]
fn dbox(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8) {
    api.draw_rect(x, y, w, h, COLOR_FILL);
}

fn draw_meter_bars(api: &KrxApiTable, ms: u8, y0: i16, level: u8) {
    let bx0 = 26i16;
    if ms == METER_SOLID {
        rect(api, bx0, y0 + 5, 59, 1, COLOR_FILL);
        rect(api, bx0, y0 + 1, (level * 5).min(59), 4, COLOR_FILL);
    } else if ms == METER_COMPACT {
        dbox(api, bx0 - 1, y0 + 1, 62, 5);
        rect(api, bx0 + 1, y0 + 2, (level * 5).min(58), 3, COLOR_FILL);
    } else {
        let mut i = 0u8;
        while i < level {
            let bx = bx0 + (i as i16) * 5;
            let h = if ms == METER_ASCENDING { 1 + (i >> 1).min(4) } else { 5 };
            let by = y0 + 6 - h as i16;
            if i >= 9 {
                dbox(api, bx, by, 4, h);
            } else {
                rect(api, bx, by, 4, h, COLOR_FILL);
            }
            i += 1;
        }
    }
}

#[inline(never)]
fn draw_center(api: &KrxApiTable, st: &VfoState, mic_db: u8) {
    let preview = st.ui_mode == UI_SETTINGS
        && st.menu_editing != 0
        && st.set_sel == 6
        && st.return_to_settings == 0;
    let y0: i16 = if preview { 26 } else { 32 };
    let ty = y0 + 5;
    rect(api, 0, y0, 128, 7, COLOR_CLEAR);
    if !preview && st.sniffing_tone != 0 {
        rect(api, 0, 32, 128, 7, COLOR_FILL);
        if st.sniffed_ctcss > 0 {
            let mut tb = *b"CTCSS 000.0Hz";
            let (q, r) = div_rem_10_u16(st.sniffed_ctcss);
            fmt3(q, &mut tb[6..9], true);
            tb[10] = b'0' + r;
            txt(api, 4, 37, &tb, COLOR_CLEAR, ALIGN_LEFT);
            rect(api, 114, 32, 9, 7, COLOR_CLEAR);
            txt(api, 116, 37, b"M", COLOR_FILL, ALIGN_LEFT);
        } else {
            txt(api, 4, 37, b"SNIFFING...", COLOR_CLEAR, ALIGN_LEFT);
        }
        return;
    }

    let is_tx = !preview && st.radio.ptt_active != 0;
    if !preview && !is_tx && st.radio.squelch_open == 0 && api.prop_get(prop::RF_MONITOR) == 0 {
        return;
    }

    let bar_x0 = 26i16;
    let level = (if preview {
        7 + ((st.tick_div >> 3) & 3) as u8
    } else if is_tx {
        (st.mic_q4 >> 4) as u8
    } else {
        (st.s_bar_q4 >> 4) as u8
    })
    .min(12);
    let peak = if preview { 11 } else if is_tx { st.mic_peak } else { st.s_peak };

    let mut lbuf = *b"S9+00";
    let lbl: &[u8] = if is_tx {
        b"MIC"
    } else if level <= 9 {
        lbuf[1] = b'0' + level;
        &lbuf[..2]
    } else {
        lbuf[3] = b'0' + (level - 9);
        &lbuf[..5]
    };
    txt(api, 2, ty, lbl, COLOR_FILL, ALIGN_LEFT);
    draw_meter_bars(api, st.cfg.meter_style, y0, level);
    if peak > 0 && (is_tx || peak < 10 || preview) {
        rect(api, bar_x0 + (peak as i16) * 5 - 3, y0 + 1, 2, 5, COLOR_FILL);
    }
    let sq = active_ch(st).squelch_level;
    if !is_tx && sq != 0 && (st.cfg.flags & CFG_FLAG_SQL_CARET) != 0 {
        let sx = bar_x0 + (sq as i16) * 5 + 1;
        let mut dy = (((st.tick_div >> 2) & (st.radio.squelch_open as u16)) & 1) as i16;
        while dy < 5 {
            rect(api, sx, y0 + 1 + dy, 1, 1, COLOR_INVERT);
            dy += 2;
        }
    }

    if is_tx && st.cfg.tx_bar_mode == 1 {
        let secs = api.udivmod(st.tx_ticks as u32, 33) as u16;
        let mut s_rem = 0u32;
        let mins = api.udivmod_rem(secs as u32, 60, &mut s_rem) as u8;
        let (m1, m0) = div_rem_10(mins.min(99));
        let (s1, s0) = div_rem_10(s_rem as u8);
        txt(api, 126, ty, &[b'0' + m1, b'0' + m0, b':', b'0' + s1, b'0' + s0], COLOR_FILL, ALIGN_RIGHT);
        return;
    }
    let val_u = if preview { 73 } else if is_tx { mic_db as u16 } else { st.radio.rssi_dbm.unsigned_abs() };
    let mut rbuf = *b"-000dB";
    fmt3(val_u, &mut rbuf[1..4], true);
    let s = if preview || (!is_tx && st.radio.rssi_dbm < 0) { 0 } else { 1 };
    txt(api, 126, ty, &rbuf[s..], COLOR_FILL, ALIGN_RIGHT);
}

#[inline(never)]
fn apply_outline(fb: *mut u8, x0: usize, p0: usize) {
    if fb.is_null() { return; }
    unsafe {
        let up = fb.add(p0 << 7);
        let lo = fb.add((p0 + 1) << 7);
        let col_span = |cx: usize| -> u32 {
            if cx >= 112 { return 0; }
            let ink = (*up.add(cx) as u32) | ((*lo.add(cx) as u32) << 8);
            if ink == 0 { return 0; }
            let mut r = 0u32;
            let mut b = ink & ink.wrapping_neg();
            while b != 0 && b <= ink { r |= b; b <<= 1; }
            r
        };
        let x_start = x0.saturating_sub(2).max(15);
        let mut l2 = 0u32;
        let mut l1 = 0u32;
        let mut cur = col_span(x_start);
        let mut r1 = col_span(x_start + 1);
        let mut x = x_start;
        while x < 112 {
            let r2 = col_span(x + 2);
            let mut m = l1 | cur | r1;
            m |= (m << 1) | (m >> 1) | l2 | r2;
            *up.add(x) ^= m as u8;
            *lo.add(x) ^= (m >> 8) as u8;
            l2 = l1; l1 = cur; cur = r1; r1 = r2;
            x += 1;
        }
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    let s = (st.active_slot & 1) as usize;
    let dm = ch_disp(st.cfg.ch_display_mode);
    let show_nm = st.op_modes[s] != 0
        && st.entry_len == 0
        && dm != 0
        && dm != 3
        && (dm == 5 || st.channels[s].name[0] != 0);
    if cmd == 0 && (st.cfg.flags & CFG_FLAG_HALO) != 0 && !show_nm {
        let p0 = if s == 0 { 1usize } else { 5usize };
        apply_outline(api.framebuffer_ptr(), 104 - (st.hero_w.min(13) as usize) * 6, p0);
    }
    let sp = st.has_slot_plugin != 0;
    let mic_db = if st.radio.ptt_active != 0 || sp {
        (api.prop_get32(prop::AUD_MIC_LEVEL) & 0x7F) as u8
    } else {
        0
    };
    let mut handled = false;
    if sp {
        let (rx_hz, mod_m, sql) = {
            let ch = active_ch(st);
            (ch.rx_frequency_hz, ch.modulation, ch.squelch_level)
        };
        let ctx = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut VfoSlotCtx) };
        *ctx = VfoSlotCtx {
            fb_ptr: api.framebuffer_ptr() as u32,
            active_freq_hz: rx_hz,
            rssi_dbm: st.radio.rssi_dbm,
            afc_raw: api.prop_get32(prop::RF_AFC) as u16 as i16,
            x: 0, y: 35, w: 128, h: 8,
            region_id: VFO_SLOT_CENTER_BAR,
            active_slot: st.active_slot,
            mod_mode: mod_m,
            mic_af_db: mic_db,
            flags: st.radio.ptt_active | (st.radio.squelch_open << 1) | (u8::from(st.hold_dir != 0) << 2),
            tick_div: st.tick_div as u8,
            anim_progress: st.center_wipe,
            squelch_lvl: sql,
            key_event: 0,
            step_dir: st.hold_dir,
            priority: 0,
            aux: [0; 4],
        };
        handled = try_slot(api, ctx);
        ctx.region_id = VFO_SLOT_HEADER_BADGE;
        ctx.x = 64; ctx.y = 8; ctx.w = 32; ctx.h = 7;
        let _ = try_slot(api, ctx);
        ctx.region_id = VFO_SLOT_POPOVER;
        ctx.x = 12; ctx.y = 14; ctx.w = 104; ctx.h = 38;
        let _ = try_slot(api, ctx);
    }
    if !handled {
        draw_center(api, st, mic_db);
    }
    1
}

krx_entry!(entry);
