//! P1 v2 Block 14 (`PAGE_STANDBY`): Zone A `SLOT_OPPOSITE_HALF` Plugin Compositor
//! + Watch-Aware Whole-Half TX Inversion & RX Border/Dither/Invert Post-Processor.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    VFO_SLOT_ATTR_LINE, VFO_SLOT_OP_QUERY, VFO_SLOT_OP_RENDER, VFO_SLOT_OPPOSITE_HALF, VfoSlotCtx,
    krx_entry, nth_packed_slice, prop,
};
use shared::*;

const ATTR_TAGS: &[u8] = b"CT\0DN\0DI\0T\0+\0-\0LOW\0MID\0HIGH\0WIDE\0NAR\0VNAR\0OPEN\0UP\0";
const MICRO_ICONS: [[u8; 5]; 6] = [
    [0x1C, 0x1F, 0x15, 0x1F, 0x1C], // 0: Padlock (TX Inhibit)
    [0x06, 0x09, 0x06, 0x04, 0x1C], // 1: Key (Scrambler)
    [0x04, 0x0A, 0x15, 0x0A, 0x15], // 2: Wave (Compander)
    [0x07, 0x0D, 0x15, 0x0D, 0x07], // 3: Shield (Busy Lock)
    [0x0A, 0x0A, 0x1F, 0x0A, 0x0A], // 4: Swap Arrows (Reverse)
    [0x1C, 0x1D, 0x04, 0x1D, 0x1C], // 5: Group of Persons (Active Zone)
];

const TOK_ICON: u8 = 0x80;

#[inline(never)]
fn blit_ico5(fb: *mut u8, x: i16, y: i16, id: u8) {
    if fb.is_null() { return; }
    let cols = unsafe { MICRO_ICONS.get_unchecked(id as usize) };
    let base = (((y as usize) >> 3) << 7) + (x as usize);
    let mut c = 0usize;
    while c < 5 {
        unsafe { *fb.add(base + c) |= (*cols.get_unchecked(c)) << 1; }
        c += 1;
    }
}

#[inline(never)]
fn tok_slice(tok: u8, tier: u8) -> &'static [u8] {
    let id = tok & 0x7F;
    let s = nth_packed_slice(ATTR_TAGS, id);
    let cap = if id >= 6 && id <= 8 {
        if tier == 0 { 4 } else if tier == 1 { 2 } else { 1 }
    } else if id == 9 || id == 10 {
        if tier == 0 { 4 } else { 1 }
    } else {
        4
    };
    let len = if cap < s.len() { cap } else { s.len() };
    unsafe { core::slice::from_raw_parts(s.as_ptr(), len) }
}

#[inline(never)]
fn tok_width(tok: u8, tier: u8) -> i16 {
    if (tok & TOK_ICON) != 0 {
        5
    } else {
        (tok_slice(tok, tier).len() as i16) * 4 - 1
    }
}

#[inline(never)]
fn render_attrs(api: &KrxApiTable, st: &VfoState, slot: u8) {
    let su = slot as usize;
    let ch = &st.channels[su];
    let fb = api.framebuffer_ptr();
    let ay = if slot == 0 { 29i16 } else { 61i16 };
    let iy = ay - 4;

    // Mode 3 (`Frq+Name`): show channel name cleanly aligned on the attribute line!
    if st.op_modes[su] != 0 && (st.cfg.ch_display_mode & 7) == 3 && ch.name[0] != 0 {
        let p = ch.name.as_ptr();
        let mut n = 0usize;
        while n < 16 && unsafe { *p.add(n) } != 0 {
            n += 1;
        }
        let al = (st.cfg.ch_display_mode >> 4) & 3;
        let (nx, na) = if al == 0 {
            (64, ALIGN_CENTER)
        } else if al == 1 {
            (24, ALIGN_LEFT)
        } else {
            (102, ALIGN_RIGHT)
        };
        api.draw_text(nx, ay, unsafe { core::slice::from_raw_parts(p, n) }, FONT_TOMTHUMB, COLOR_FILL, na);
        return;
    }

    // Pass 1: Declarative token collection (max 8 active attributes, zero overlap)
    let mut toks = [0u8; 8];
    let mut n = 0usize;
    if (ch.flags & CH_FLAG_TX_INHIBIT) != 0 {
        toks[n] = TOK_ICON | 0; n += 1; // Padlock replaces power when TX is inhibited
    } else {
        let pi = if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 };
        toks[n] = 6 + pi; n += 1;
    }
    toks[n] = 9 + ch_bw_idx(&ch); n += 1;
    let sub = if ch.rx_subaudible != 0 { ch.rx_subaudible } else { ch.tx_subaudible };
    if sub != 0 {
        toks[n] = if (sub & SUBAUDIBLE_DCS_FLAG) == 0 { 0 } else if (sub & SUBAUDIBLE_DCS_INV_FLAG) != 0 { 2 } else { 1 };
        n += 1;
    }
    if (ch.flags & CH_FLAG_REVERSE) != 0 {
        toks[n] = TOK_ICON | 4; n += 1;
    } else if (ch.flags & CH_FLAG_TALKAROUND) != 0 {
        toks[n] = 3; n += 1;
    } else if ch.tx_frequency_hz != 0 && ch.tx_frequency_hz != ch.rx_frequency_hz {
        toks[n] = if ch.tx_frequency_hz > ch.rx_frequency_hz { 4 } else { 5 };
        n += 1;
    }
    if ch.scram_mode != 0 && n < 8 { toks[n] = TOK_ICON | 1; n += 1; }
    if ch.compand != 0 && n < 8 { toks[n] = TOK_ICON | 2; n += 1; }
    if (ch.flags & CH_FLAG_BCLO) != 0 && (ch.flags & CH_FLAG_TX_INHIBIT) == 0 && n < 8 {
        toks[n] = TOK_ICON | 3; n += 1;
    }
    if st.cfg.lo_offset_khz != 0 && n < 8 { toks[n] = 13; n += 1; }
    if st.active_zone > 0 && st.op_modes[slot as usize] != 0 && n < 8 {
        toks[n] = TOK_ICON | 5; n += 1;
    }

    // Pass 2: Dynamic available-width fit + automatic abbreviation tier + justified spacing
    let right_w: i16 = if st.active_slot == slot {
        (nth_packed_slice(STEP_NAMES, st.step_idx[slot as usize]).len() as i16) * 4
    } else {
        12
    };
    let avail_w = (126 - right_w - 6) - 26;
    let mut tier = 0u8;
    let mut sum_w: i16;
    loop {
        sum_w = 0;
        let mut i = 0usize;
        while i < n { sum_w += tok_width(toks[i], tier); i += 1; }
        let min_need = sum_w + ((n.saturating_sub(1)) as i16) * 3;
        if min_need <= avail_w || tier >= 2 { break; }
        tier += 1;
    }
    let gap: i16 = if n <= 1 {
        0
    } else {
        let extra = (avail_w - sum_w).max(0);
        let g = api.udivmod(extra as u32, (n - 1) as u32) as i16;
        g.min(6).max(3)
    };

    let mut tx = 26i16;
    let mut i = 0usize;
    while i < n {
        let tk = toks[i];
        let w = tok_width(tk, tier);
        if tx + w > 26 + avail_w { break; }
        if (tk & TOK_ICON) != 0 {
            blit_ico5(fb, tx, iy, tk & 0x7F);
        } else {
            api.draw_text(tx, ay, tok_slice(tk, tier), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        }
        tx += w + gap;
        i += 1;
    }
}

#[inline(never)]
fn try_slot(api: &KrxApiTable, ctx: &VfoSlotCtx) {
    if SVC_SLOT.call_with(api, VFO_SLOT_OP_QUERY, ctx) == Some(1) {
        let _ = SVC_SLOT.call_with(api, VFO_SLOT_OP_RENDER, ctx);
    }
}

#[inline(never)]
fn apply_half_fx(api: &KrxApiTable, st: &VfoState, top: bool) {
    let fx: u8 = if st.radio.ptt_active != 0 {
        if st.cfg.tx_style == TX_STYLE_INVERT { 2 }
        else if st.cfg.tx_style == TX_STYLE_BORDER { 1 }
        else { 0 }
    } else if st.radio.squelch_open != 0 || (st.radio._reserved & 1) != 0 {
        match st.cfg.rx_style {
            RX_STYLE_BORDER => 1,
            RX_STYLE_INVERT => 2,
            RX_STYLE_DITHER => 3,
            _ => 0,
        }
    } else {
        0
    };
    if fx == 0 { return; }
    let y0 = if top { 8i16 } else { 40i16 };
    if fx <= 2 {
        if fx == 2 {
            let fb = api.framebuffer_ptr();
            if fb.is_null() { return; }
            let (mut i, end) = if top { (128usize, 512usize) } else { (640usize, 1024usize) };
            while i < end {
                unsafe { *fb.add(i) ^= 0xFF; }
                i += 1;
            }
        } else {
            api.draw_rect(0, y0, 128, 24, COLOR_FILL);
        }
        api.clear_corners(0, y0, 128, 24);
    } else {
        let ph = ((st.tick_div >> 2) & 1) as i16;
        api.draw_dotted_h(1 + ph, 126, y0, 2, COLOR_FILL);
        api.draw_dotted_h(2 - ph, 126, y0 + 23, 2, COLOR_FILL);
        api.fill_rect(0, y0 + 1, 1, 22, COLOR_FILL);
        api.fill_rect(127, y0 + 1, 1, 22, COLOR_FILL);
    }
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    render_attrs(api, st, 0);
    render_attrs(api, st, 1);
    if st.has_slot_plugin != 0 {
        let ch = *active_ch(st);
        let opp_y = if st.active_slot == 0 { 40i16 } else { 8i16 };
        let ctx = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut VfoSlotCtx) };
        *ctx = VfoSlotCtx {
            fb_ptr: api.framebuffer_ptr() as u32,
            active_freq_hz: ch.rx_frequency_hz,
            rssi_dbm: st.radio.rssi_dbm,
            afc_raw: api.prop_get32(prop::RF_AFC) as u16 as i16,
            x: 0, y: opp_y as u8, w: 128, h: 24,
            region_id: VFO_SLOT_OPPOSITE_HALF,
            active_slot: st.active_slot,
            mod_mode: ch.modulation,
            mic_af_db: (api.prop_get32(prop::AUD_MIC_LEVEL) & 0x7F) as u8,
            flags: st.radio.ptt_active | (st.radio.squelch_open << 1) | (u8::from(st.hold_dir != 0) << 2),
            tick_div: st.tick_div as u8,
            anim_progress: st.half_wipe,
            squelch_lvl: ch.squelch_level,
            key_event: 0,
            step_dir: st.hold_dir,
            priority: 0,
            aux: [0; 4],
        };
        try_slot(api, ctx);
        ctx.region_id = VFO_SLOT_ATTR_LINE;
        ctx.x = 24; ctx.y = if st.active_slot == 0 { 24 } else { 56 }; ctx.w = 76; ctx.h = 7;
        try_slot(api, ctx);
    }
    let on_top = if st.radio.ptt_active != 0 {
        st.radio.active_vfo == 0
    } else if st.cfg.watch_mode == 0 {
        st.active_slot == 0
    } else {
        st.radio.listening_vfo == 0
    };
    apply_half_fx(api, st, on_top);
    if st.f_mod != 0 && st.radio.ptt_active == 0 && st.sniffing_tone == 0 {
        api.fill_rect(0, 32, 128, 7, COLOR_CLEAR);
        const FK: [u8; 5] = [b'1', b'2', b'3', b'6', b'#'];
        const FL: &[u8] = b"Bnd\0A/B\0V/M\0Pwr\0Ton\0";
        let mut i = 0usize;
        while i < 5 {
            let x = 3 + (i as i16) * 25;
            api.fill_rect(x, 32, 7, 7, COLOR_FILL);
            api.draw_text(x + 2, 37, &FK[i..i + 1], FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
            api.draw_text(x + 9, 37, nth_packed_slice(FL, i as u8), FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
            i += 1;
        }
    }
    1
}

krx_entry!(entry);
