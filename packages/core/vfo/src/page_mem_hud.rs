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

/// Pixel-dilation halo outline identical to `page_hud::apply_outline` (proper glyph halo,
/// never a rectangle border around the text). Operates on the 16-row band starting at `y_top`.
#[inline(never)]
fn apply_name_halo(fb: *mut u8, x0: usize, x1: usize, y_top: usize, y_bot: usize) {
    if fb.is_null() || x1 <= x0 || y_bot <= y_top {
        return;
    }
    let p0 = y_top >> 3;
    let p1 = ((y_bot - 1) >> 3).min(7);
    let bit_lo = y_top & 7;
    let band_h = (y_bot - y_top).min(16);
    let band_mask = ((1u32 << band_h) - 1) << bit_lo;
    let xs = x0.saturating_sub(2).max(1);
    let xe = (x1 + 2).min(127);
    unsafe {
        let up = fb.add(p0 << 7);
        let lo = if p1 > p0 { fb.add((p0 + 1) << 7) } else { up };
        let mut l2 = 0u32;
        let mut l1 = 0u32;
        let mut cur = 0u32;
        let mut r1 = 0u32;
        let mut x = xs.saturating_sub(2);
        while x < xe {
            let cx = x + 2;
            let mut r2 = 0u32;
            if cx < xe {
                let raw = (*up.add(cx) as u32)
                    | if p1 > p0 { (*lo.add(cx) as u32) << 8 } else { 0 };
                let ink = raw & band_mask;
                let mut b = ink & ink.wrapping_neg();
                while b != 0 && b <= ink {
                    r2 |= b;
                    b <<= 1;
                }
            }
            if x >= xs {
                let mut m = l1 | cur | r1;
                m |= (m << 1) | (m >> 1) | l2 | r2;
                m &= band_mask;
                *up.add(x) ^= m as u8;
                if p1 > p0 {
                    *lo.add(x) ^= (m >> 8) as u8;
                }
            }
            l2 = l1;
            l1 = cur;
            cur = r1;
            r1 = r2;
            x += 1;
        }
    }
}

/// `xy`: `(x0 as u16) | ((y as u16) << 16)`.
/// `w_ls`: `(w_max as u32) | ((len as u32) << 8) | ((flags as u32) << 16) | ((slot as u32) << 24)`.
/// `flags`: bits 0..1 font, bit 2 bold (`NAME_STYLE_BOLD`),
/// bit 4 tall, bit 5 icon, bit 6 pixel-dilation halo (`CFG_FLAG_HALO`).
#[inline(never)]
fn draw_styled(api: &KrxApiTable, st: &mut VfoState, xy: u32, ptr: *const u8, w_ls: u32) -> u32 {
    let x0 = (xy & 0xFFFF) as i16;
    let y = (xy >> 16) as i16;
    let w_max = (w_ls & 0xFF) as i16;
    let len = ((w_ls >> 8) & 0xFF) as u16;
    let fl = ((w_ls >> 16) & 0xFF) as u8;
    let slot = (w_ls >> 24) as usize;
    let font = fl & 3;
    let is_bold = ((fl >> 2) & 1) != 0;
    let is_tall = (fl & 16) != 0;
    let has_ico = (fl & 32) != 0;
    let has_halo = (fl & 64) != 0;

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
    let total_w = ico_w + ink_w;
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
    let left_clip = box_x;
    let clip_r = (box_x + box_w as i16).min(x0 + w_max);
    let content_x = left_clip - scroll;
    if has_ico && content_x >= left_clip && content_x + 8 <= clip_r {
        api.draw_bitmap_color(content_x, y - 7, 8, 8, &st.ch_icons[slot], COLOR_FILL);
    }
    let mut cx = content_x + ico_w;
    req.color = COLOR_FILL;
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
        if scroll > 0 && box_x > 2 {
            rect(api, box_x - 6, py, 6, ph, COLOR_CLEAR);
        }
    } else {
        req.x = cx;
        req.arg = (clip_r - cx).max(0);
        req.flags = KRX_TEXT_CLIP;
        let _ = call_text(api, req);
    }

    if has_halo {
        let hx0 = (box_x + ico_w).max(x0).max(0) as u32;
        let hx1 = clip_r.max(0) as u32;
        return hx0 | (hx1 << 8) | (1u32 << 16);
    }
    0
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
    let ns = st.cfg.text_font_id & 1;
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
        let h = draw_styled(api, st, pack_xy(6 + slide, ny), rp, pack_wls(116, nlen, fl, su));
        if h != 0 {
            apply_name_halo(api.framebuffer_ptr(), (h & 0xFF) as usize, ((h >> 8) & 0xFF) as usize, (ny - 9).max(8) as usize, (ny + 3).min(64) as usize);
        }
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
    let ny = if name_only { y0 + 11 } else { y0 + 8 };
    let p = unsafe { st.io_buf.as_mut_ptr().add(32) };

    let h = if dm == 5 {
        let cb = [b'C', b'H', b'-', unsafe { *p.add(1) }, unsafe { *p.add(2) }, unsafe { *p.add(3) }];
        draw_styled(api, st, pack_xy(x0, ny), cb.as_ptr(), pack_wls(96, 6, fl, su))
    } else {
        draw_styled(api, st, pack_xy(x0, ny), rp, pack_wls(96, nlen, fl, su))
    };
    if h != 0 {
        let hy0 = (ny - 8).max(y0) as usize;
        let hy1 = (ny + 2).min(if name_only { y0 + 15 } else { y0 + 10 }) as usize;
        apply_name_halo(api.framebuffer_ptr(), (h & 0xFF) as usize, ((h >> 8) & 0xFF) as usize, hy0, hy1);
    }

    if !name_only {
        let start = if dm == 4 { 0 } else { 5 + usize::from(unsafe { *p.add(5) } == b'0') };
        draw_styled(api, st, pack_xy(x0, y0 + 15), unsafe { p.add(start) }, pack_wls(96, (14 - start) as u16, FONT_TOMTHUMB, su));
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
    if is_sel && st.entry_len > 0 {
        return chain_page(PAGE_SCOPE_HUD, 6, (y0 + 21) as u8);
    }
    1
}

krx_entry!(entry);
