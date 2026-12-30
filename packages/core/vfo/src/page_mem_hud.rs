//! P1 v2 Block 24 (`PAGE_MEM_HUD`): Unified Dual & Mono VFO Memory Name Renderer
//! (`Normal`/`Bold`/`Pill`/`Box`, symmetric Left/Center/Right alignment, inline icon, marquee).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable, KrxTextReq, Op, krx_entry,
    sub,
    types::{KRX_TEXT_CLIP, KRX_TEXT_MEASURE},
};
use shared::*;

#[inline(never)]
fn gdraw(api: &KrxApiTable, sub_c: usize, x: i16, y: i16, w: u8, h: u8) {
    let xy = (x as u16 as usize) | ((y as u16 as usize) << 16);
    let wh = (w as usize) | ((h as usize) << 16);
    let _ = api.call_op(Op::GfxDraw, sub_c, xy, wh);
}

#[inline(always)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    gdraw(api, (sub::gfx_draw::FILL_RECT as usize) | ((c as usize) << 8), x, y, w, h);
}

#[inline(never)]
fn call_text(api: &KrxApiTable, req: &KrxTextReq) -> i16 {
    api.call_op(Op::GfxText, req as *const KrxTextReq as usize, 0, 0) as i16
}

/// `xy`: `(x0 as u16) | ((y as u16) << 16)`.
/// `w_ls`: `(w_max as u32) | ((len as u32) << 8) | ((flags as u32) << 16) | ((slot as u32) << 24)`.
/// `flags`: bits 0..1 font, bits 2..3 name style (0=Normal,1=Bold,2=Pill,3=Box),
/// bit 4 tall, bit 5 icon, bit 6 halo outline (`CFG_FLAG_HALO`).
#[inline(never)]
fn draw_styled(api: &KrxApiTable, st: &mut VfoState, xy: u32, ptr: *const u8, w_ls: u32) {
    let x0 = (xy & 0xFFFF) as i16;
    let y = (xy >> 16) as i16;
    let w_max = (w_ls & 0xFF) as i16;
    let len = ((w_ls >> 8) & 0xFF) as u16;
    let fl = ((w_ls >> 16) & 0xFF) as u8;
    let slot = (w_ls >> 24) as usize;
    let font = fl & 3;
    let ns = (fl >> 2) & 3;
    let is_bold = ns == NAME_STYLE_BOLD;
    let is_pill = ns == NAME_STYLE_PILL;
    let is_box = ns == NAME_STYLE_BOX;
    let is_tall = (fl & 16) != 0;
    let has_ico = (fl & 32) != 0;
    let has_halo = (fl & 64) != 0;
    let framed = is_pill || is_box || has_halo;

    let req = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut KrxTextReq) };
    req.text = ptr;
    req.x = x0;
    req.y = y;
    req.len = len;
    req.arg = 0;
    req.font = font;
    req.color = COLOR_FILL;
    req.flags = KRX_TEXT_MEASURE;
    req._pad = 0;
    let mut ink_w = call_text(api, req).saturating_sub(1);
    if is_bold {
        ink_w += len as i16;
    }
    let ico_w = if has_ico { 10i16 } else { 0 };
    let pad = if framed { 3i16 } else { 0 };
    let total_w = ico_w + ink_w + (pad << 1);
    let free = w_max - total_w;

    let mut box_x = x0;
    let mut scroll = 0i16;
    if free < 0 {
        if st.anim_speed != 0 {
            let span = (-free) as u32;
            let half = span + 16;
            let cyc = half << 1;
            let mut ph = 0u32;
            let _ = api.udivmod_rem(st.marquee_px as u32, cyc, &mut ph);
            let pos = if ph < half { ph } else { cyc - ph };
            scroll = pos.saturating_sub(8).min(span) as i16;
        }
    } else {
        let al = (st.cfg.ch_display_mode >> 4) & 3;
        if al == CH_ALIGN_CENTER {
            box_x = x0 + (free >> 1);
        } else if al == CH_ALIGN_RIGHT {
            box_x = x0 + (free - 4).max(0);
        } else {
            box_x = x0 + free.min(4);
        }
    }

    let box_w = total_w.min(w_max) as u8;
    let (py, ph) = if is_tall { (y - 8, 11u8) } else { (y - 7, 9u8) };
    if framed {
        let op = if is_pill { sub::gfx_draw::FILL_RECT } else { sub::gfx_draw::RECT };
        gdraw(api, (op as usize) | ((COLOR_FILL as usize) << 8), box_x, py, box_w, ph);
        gdraw(api, sub::gfx_draw::CLR_CORNER as usize, box_x, py, box_w, ph);
    }

    let fg = if is_pill { COLOR_CLEAR } else { COLOR_FILL };
    let left_clip = box_x + pad;
    let clip_r = (box_x + box_w as i16 - pad).min(x0 + w_max);
    let content_x = left_clip - scroll;
    if has_ico && content_x >= left_clip && content_x + 8 <= clip_r {
        api.draw_bitmap_color(content_x, y - 7, 8, 8, &st.ch_icons[slot], fg);
    }
    let mut cx = content_x + ico_w;
    req.color = fg;
    if is_bold || scroll > 0 {
        let mut i = 0usize;
        while i < len as usize && cx < clip_r {
            req.text = unsafe { ptr.add(i) };
            req.len = 1;
            req.flags = KRX_TEXT_MEASURE;
            let cw = call_text(api, req);
            let step = cw + i16::from(is_bold);
            if cx + step > left_clip {
                req.flags = KRX_TEXT_CLIP;
                let passes = if is_bold { 2i16 } else { 1i16 };
                let mut p = 0i16;
                while p < passes && cx + p < clip_r {
                    req.x = cx + p;
                    req.arg = clip_r - req.x;
                    let _ = call_text(api, req);
                    p += 1;
                }
            }
            cx += step;
            i += 1;
        }
        // Cleanly mask any partial glyph pixels that started slightly left of `left_clip`.
        if scroll > 0 {
            if framed {
                let bg = if is_pill { COLOR_FILL } else { COLOR_CLEAR };
                rect(api, box_x + 1, py + 1, (pad - 1) as u8, ph - 2, bg);
                rect(api, box_x, py + 1, 1, ph - 2, COLOR_FILL);
            } else if box_x > 2 {
                rect(api, box_x - 6, py, 6, ph, COLOR_CLEAR);
            }
        }
    } else {
        req.x = cx;
        req.arg = (clip_r - cx).max(0);
        req.flags = KRX_TEXT_CLIP;
        let _ = call_text(api, req);
    }

    // Outer double-ring halo when `Outline` (`CFG_FLAG_HALO`) is enabled with Pill or Box
    // and there is vertical headroom (`is_tall` / Mono).
    if has_halo && (is_pill || is_box) && is_tall && box_x >= 2 && (box_x + box_w as i16) <= 126 {
        gdraw(
            api,
            (sub::gfx_draw::RECT as usize) | ((COLOR_FILL as usize) << 8),
            box_x - 2,
            py - 2,
            box_w + 4,
            ph + 4,
        );
        gdraw(api, sub::gfx_draw::CLR_CORNER as usize, box_x - 2, py - 2, box_w + 4, ph + 4);
    }
}

#[inline(always)]
fn pack_xy(x: i16, y: i16) -> u32 {
    (x as u16 as u32) | ((y as u16 as u32) << 16)
}

#[inline(always)]
fn pack_wls(w: i16, len: u16, fl: u8, slot: usize) -> u32 {
    (w as u32 & 0xFF) | ((len as u32) << 8) | ((fl as u32) << 16) | ((slot as u32) << 24)
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    let dm = st.cfg.ch_display_mode & 7;
    let ns = st.cfg.text_font_id & 3;
    let slide = if st.cfg.anim_style != ANIM_NONE {
        (st.vfo_slide_q4 >> 4).min(4).max(-4)
    } else {
        0
    };
    let is_mono = (cmd as u8) == 2;
    let slot = if is_mono { st.active_slot.min(2) } else { (cmd as u8) & 1 };
    let su = slot as usize;
    let rp = st.channels[su].name.as_ptr();
    let mut nlen = 0u16;
    while (nlen as usize) < 16 && unsafe { *rp.add(nlen as usize) } != 0 {
        nlen += 1;
    }
    let halo_bit = if (st.cfg.flags & CFG_FLAG_HALO) != 0 { 64u8 } else { 0 };
    if is_mono {
        let (ny, fl) = if dm == 3 {
            (42i16, FONT_TOMTHUMB)
        } else {
            (
                if dm == 1 { 34i16 } else { 26i16 },
                FONT_MUMATRIX | (ns << 2) | (if dm == 1 { 16 } else { 0 }) | halo_bit,
            )
        };
        draw_styled(api, st, pack_xy(6 + slide, ny), rp, pack_wls(116, nlen, fl, su));
        return chain_page(PAGE_MONO_BAR, 0, 0);
    }

    let y0 = if slot == 0 { 8i16 } else { 40i16 };
    let is_sel = st.active_slot == slot;
    let name_only = dm == 1;
    let fl = FONT_MUMATRIX
        | (if is_sel { (ns << 2) | halo_bit } else { 0 })
        | (if name_only { 16 } else { 0 })
        | (if st.ch_icon_ok[su] != 0 { 32 } else { 0 });
    let x0 = 16 + if is_sel { slide } else { 0 };
    let ny = if name_only { y0 + 11 } else { y0 + 9 };
    let p = unsafe { st.io_buf.as_mut_ptr().add(32) };

    if dm == 5 {
        let cb = [b'C', b'H', b'-', unsafe { *p.add(1) }, unsafe { *p.add(2) }, unsafe { *p.add(3) }];
        draw_styled(api, st, pack_xy(x0, ny), cb.as_ptr(), pack_wls(96, 6, fl, su));
    } else {
        draw_styled(api, st, pack_xy(x0, ny), rp, pack_wls(96, nlen, fl, su));
    }

    if !name_only {
        let start = if dm == 4 { 0 } else { 5 + usize::from(unsafe { *p.add(5) } == b'0') };
        let framed_sel = is_sel && (ns == NAME_STYLE_PILL || ns == NAME_STYLE_BOX || halo_bit != 0);
        let fy = if framed_sel { y0 + 16 } else { y0 + 15 };
        draw_styled(api, st, pack_xy(x0, fy), unsafe { p.add(start) }, pack_wls(96, (14 - start) as u16, FONT_TOMTHUMB, su));
    }

    // Clear left gutter so marquee/slide never bleeds under [A]/[B] badge
    rect(api, 0, y0, 15, 17, COLOR_CLEAR);
    let vtag = [b'A' + slot];
    let by = if name_only { y0 + 4 } else { y0 + 3 };
    rect(api, 2, by, 11, 9, COLOR_FILL);
    gdraw(api, sub::gfx_draw::CLR_CORNER as usize, 2, by, 11, 9);
    let req = unsafe { &mut *(st.io_buf.as_mut_ptr() as *mut KrxTextReq) };
    req.text = vtag.as_ptr();
    req.len = 1;
    req.arg = 0;
    req.flags = 0;
    req._pad = 0;
    if is_sel {
        req.x = 5;
        req.y = by + 7;
        req.font = FONT_MUMATRIX;
        req.color = COLOR_CLEAR;
    } else {
        rect(api, 3, by + 1, 9, 7, COLOR_CLEAR);
        req.x = 6;
        req.y = by + 6;
        req.font = FONT_TOMTHUMB;
        req.color = COLOR_FILL;
    }
    let _ = call_text(api, req);
    1
}

krx_entry!(entry);
