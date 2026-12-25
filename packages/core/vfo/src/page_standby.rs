//! P1 v2 Block 14 (`PAGE_STANDBY`): Zone A `SLOT_OPPOSITE_HALF` Plugin Compositor
//! + Watch-Aware Whole-Half TX Inversion & RX Border/Dither/Invert Post-Processor.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, VFO_SLOT_ATTR_LINE, VFO_SLOT_OP_QUERY,
    VFO_SLOT_OP_RENDER, VFO_SLOT_OPPOSITE_HALF, VfoSlotCtx, krx_entry, nth_packed_slice, prop,
};
use shared::*;

const ATTR_TAGS: &[u8] = b"CT\0DN\0DI\0T\0+\0-\0LOW\0MID\0HIGH\0WIDE\0NAR\0";
const MICRO_ICONS: [[u8; 5]; 5] = [
    [0x1C, 0x1F, 0x15, 0x1F, 0x1C], // 0: Padlock (TX Inhibit)
    [0x06, 0x09, 0x06, 0x04, 0x1C], // 1: Key (Scrambler)
    [0x04, 0x0A, 0x15, 0x0A, 0x15], // 2: Wave (Compander)
    [0x07, 0x0D, 0x15, 0x0D, 0x07], // 3: Shield (Busy Lock)
    [0x0A, 0x0A, 0x1F, 0x0A, 0x0A], // 4: Swap Arrows (Reverse)
];

#[inline(never)]
fn blit_ico5(fb: *mut u8, tx: &mut i16, y: i16, id: u8) {
    if fb.is_null() || *tx > 94 { return; }
    let cols = unsafe { MICRO_ICONS.get_unchecked(id as usize) };
    let base = (((y as usize) >> 3) << 7) + (*tx as usize);
    let mut c = 0usize;
    while c < 5 {
        unsafe { *fb.add(base + c) |= (*cols.get_unchecked(c)) << 1; }
        c += 1;
    }
    *tx += 8;
}

#[inline(never)]
fn tag_i(api: &KrxApiTable, tx: &mut i16, ty: i16, spec: u8) {
    let s = nth_packed_slice(ATTR_TAGS, spec & 0x1F);
    let cap = (spec >> 5) as usize;
    let len = if cap != 0 && cap < s.len() { cap } else { s.len() };
    if *tx <= 96 {
        let sl = unsafe { core::slice::from_raw_parts(s.as_ptr(), len) };
        api.draw_text(*tx, ty, sl, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
        *tx += (len as i16) * 4 + 4;
    }
}

#[inline(never)]
fn render_attrs(api: &KrxApiTable, st: &VfoState, slot: u8) {
    let ch = &st.channels[slot as usize];
    let fb = api.framebuffer_ptr();
    let ay = if slot == 0 { 29i16 } else { 61i16 };
    let iy = ay - 4;
    // Adaptive density: auto-abbreviates Power (HIGH->HI->H, LOW->LO->L) & BW (WIDE->W, NAR->N)
    let sub = if ch.rx_subaudible != 0 { ch.rx_subaudible } else { ch.tx_subaudible };
    let shift = ch.tx_frequency_hz != 0 && ch.tx_frequency_hz != ch.rx_frequency_hz;
    let fbits = ch.flags & (CH_FLAG_REVERSE | CH_FLAG_TALKAROUND | CH_FLAG_TX_INHIBIT | CH_FLAG_BCLO);
    let extras = (sub != 0) as u8 + shift as u8 + ((ch.scram_mode | ch.compand) != 0) as u8 + (fbits != 0) as u8;
    let p_cap: u8 = if extras == 0 { 0 } else if extras == 1 { 2 } else { 1 };
    let bw_cap: u8 = u8::from(extras != 0);

    let mut tx = 26i16;
    let pi = if ch.power_mw >= 4000 { 2 } else if ch.power_mw >= 1500 { 1 } else { 0 };
    tag_i(api, &mut tx, ay, (6 + pi) | (p_cap << 5));
    tag_i(api, &mut tx, ay, (9 + u8::from((ch.flags & CH_FLAG_WIDE) == 0)) | (bw_cap << 5));
    if sub != 0 {
        let ti = if (sub & SUBAUDIBLE_DCS_FLAG) == 0 { 0 } else if (sub & SUBAUDIBLE_DCS_INV_FLAG) != 0 { 2 } else { 1 };
        tag_i(api, &mut tx, ay, ti);
    }
    if (ch.flags & CH_FLAG_REVERSE) != 0 { blit_ico5(fb, &mut tx, iy, 4); }
    else if (ch.flags & CH_FLAG_TALKAROUND) != 0 { tag_i(api, &mut tx, ay, 3); }
    else if shift {
        tag_i(api, &mut tx, ay, if ch.tx_frequency_hz > ch.rx_frequency_hz { 4 } else { 5 });
    }
    if ch.scram_mode != 0 { blit_ico5(fb, &mut tx, iy, 1); }
    if ch.compand != 0 { blit_ico5(fb, &mut tx, iy, 2); }
    if (ch.flags & CH_FLAG_TX_INHIBIT) != 0 { blit_ico5(fb, &mut tx, iy, 0); }
    else if (ch.flags & CH_FLAG_BCLO) != 0 { blit_ico5(fb, &mut tx, iy, 3); }
}

#[inline(never)]
fn apply_half_fx(api: &KrxApiTable, st: &VfoState, top: bool) {
    let fx: u8 = if st.radio.ptt_active != 0 {
        if st.cfg.tx_style == TX_STYLE_INVERT { 2 }
        else if st.cfg.tx_style == TX_STYLE_BORDER { 1 }
        else { 0 }
    } else if st.radio.squelch_open != 0 {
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
    if fx == 2 {
        let fb = api.framebuffer_ptr();
        if fb.is_null() { return; }
        let (mut i, end) = if top { (128usize, 512usize) } else { (640usize, 1024usize) };
        while i < end {
            unsafe { *fb.add(i) ^= 0xFF; }
            i += 1;
        }
        api.clear_corners(0, y0, 128, 24);
    } else if fx == 1 {
        api.draw_rect(0, y0, 128, 24, COLOR_FILL);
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
    let st = unsafe { &*(arg as *const VfoState) };
    render_attrs(api, st, 0);
    render_attrs(api, st, 1);
    if st.has_slot_plugin != 0 {
        let ch = active_ch(st);
        let opp_y = if st.active_slot == 0 { 40i16 } else { 8i16 };
        let mut ctx = VfoSlotCtx {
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
        if SVC_SLOT.call_with(api, VFO_SLOT_OP_QUERY, &ctx) == Some(1) {
            let _ = SVC_SLOT.call_with(api, VFO_SLOT_OP_RENDER, &ctx);
        }
        ctx.region_id = VFO_SLOT_ATTR_LINE;
        ctx.x = 24; ctx.y = if st.active_slot == 0 { 24 } else { 56 }; ctx.w = 76; ctx.h = 7;
        if SVC_SLOT.call_with(api, VFO_SLOT_OP_QUERY, &ctx) == Some(1) {
            let _ = SVC_SLOT.call_with(api, VFO_SLOT_OP_RENDER, &ctx);
        }
    }
    let on_top = if st.radio.ptt_active != 0 {
        st.radio.active_vfo == 0
    } else if st.cfg.watch_mode == 0 {
        st.active_slot == 0
    } else {
        st.radio.listening_vfo == 0
    };
    apply_half_fx(api, st, on_top);
    1
}

krx_entry!(entry);
