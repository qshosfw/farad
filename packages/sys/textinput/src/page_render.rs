//! P1 v2 Block 0 (`PAGE_RENDER`): Normal & Tiny Text Body, Multiline Scroll & Cursors.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_LEFT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable, KrxTextReq, Op,
    krx_entry,
};
use shared::*;

// Layout slots packed into `st.io_scratch[0..10]` (0 B stack overhead):
const LO_FONT: usize = 0;
const LO_LINE_H: usize = 1;
const LO_BASE: usize = 2;
const LO_CUR_H: usize = 3;
const LO_MAX_W: usize = 4;
const LO_SB_X: usize = 5;
const LO_BASE_Y: usize = 6;
const LO_MAX_VIS: usize = 7;
const LO_HSCROLL_LO: usize = 8;
const LO_HSCROLL_HI: usize = 9;

#[inline(always)]
fn text_req(st: &mut TextState, ch: u8, x: i16, y: i16, font: u8, color: u8, measure: bool) -> *const KrxTextReq {
    set_byte(&mut st.io_scratch, 12, ch);
    let ptr = unsafe { st.io_scratch.as_mut_ptr().add(16) as *mut KrxTextReq };
    unsafe {
        ptr.write(KrxTextReq {
            text: st.io_scratch.as_ptr().add(12),
            x,
            y,
            len: 1,
            arg: ALIGN_LEFT,
            font,
            color,
            flags: u8::from(measure),
            _pad: 0,
        });
    }
    ptr
}

#[inline(always)]
fn char_adv(api: &KrxApiTable, st: &mut TextState, ch: u8, font: u8) -> i16 {
    if ch == b' ' {
        4
    } else {
        let req = text_req(st, ch, 0, 0, font, 0, true);
        (api.call_op(Op::GfxText, req as usize, 0, 0) as u16 as i16).max(2)
    }
}

#[inline(never)]
fn init_layout(st: &mut TextState) {
    let is_dlg = st.is_dialog();
    let is_tiny = st.is_tiny();
    let multi = st.multiline != 0;
    let grid = st.show_grid != 0;
    let sy = if is_dlg { st.dialog_sheet_y() as u8 } else { 0 };

    let (base_y, max_vis): (u8, u8) = if is_dlg {
        if grid {
            (sy + 10, 1)
        } else if !multi {
            (sy + if is_tiny { 22 } else { 20 }, 1)
        } else {
            (sy + 18, if is_tiny { 3 } else { 2 })
        }
    } else if grid {
        (if is_tiny { 21 } else { 20 }, 1)
    } else if !multi {
        (if is_tiny { 29 } else { 27 }, 1)
    } else {
        (if is_tiny { 19 } else { 20 }, if is_tiny { 5 } else { 3 })
    };

    set_byte(&mut st.io_scratch, LO_FONT, if is_tiny { FONT_TOMTHUMB } else { FONT_MUMATRIX });
    set_byte(&mut st.io_scratch, LO_LINE_H, if is_tiny { 7 } else { 10 });
    set_byte(&mut st.io_scratch, LO_BASE, if is_tiny { 5 } else { 7 });
    set_byte(&mut st.io_scratch, LO_CUR_H, if is_tiny { 7 } else { 9 });
    set_byte(&mut st.io_scratch, LO_MAX_W, if is_dlg { 116 } else { 118 });
    set_byte(&mut st.io_scratch, LO_SB_X, if is_dlg { 123 } else { 125 });
    set_byte(&mut st.io_scratch, LO_BASE_Y, base_y);
    set_byte(&mut st.io_scratch, LO_MAX_VIS, max_vis);
}

/// Pass 1: update `st.scroll_row` / `h_scroll` and return `tot_rows`.
#[inline(never)]
fn compute_scroll(api: &KrxApiTable, st: &mut TextState) -> i16 {
    let font = byte_at(&st.io_scratch, LO_FONT);
    let max_w = byte_at(&st.io_scratch, LO_MAX_W) as i16;
    if st.multiline == 0 {
        let mut px = 0i16;
        let mut idx = 0u8;
        while idx < st.cursor && idx < st.len {
            let ch = byte_at(&st.buf, idx as usize);
            px += char_adv(api, st, ch, font);
            idx += 1;
        }
        st.scroll_row = 0;
        let hs = (px - (max_w - 4)).max(0) as u16;
        set_byte(&mut st.io_scratch, LO_HSCROLL_LO, hs as u8);
        set_byte(&mut st.io_scratch, LO_HSCROLL_HI, (hs >> 8) as u8);
        return 1;
    }

    let mut cur_row = 0i16;
    let mut col_x = 0i16;
    let mut r = 0i16;
    let mut idx = 0u8;
    while idx <= st.len {
        if idx == st.cursor {
            cur_row = r;
        }
        if idx < st.len {
            let ch = byte_at(&st.buf, idx as usize);
            if ch == b'\n' {
                col_x = 0;
                r += 1;
            } else {
                let adv = char_adv(api, st, ch, font);
                if col_x > 0 && col_x + adv > max_w {
                    col_x = 0;
                    r += 1;
                }
                col_x += adv;
            }
        }
        idx += 1;
    }
    let tot_rows = (r + 1).max(1);
    let max_vis = byte_at(&st.io_scratch, LO_MAX_VIS) as i16;
    let mut sr = st.scroll_row as i16;
    if cur_row < sr {
        sr = cur_row;
    } else if cur_row >= sr + max_vis {
        sr = cur_row - (max_vis - 1);
    }
    let max_sr = (tot_rows - max_vis).max(0);
    if sr > max_sr {
        sr = max_sr;
    }
    st.scroll_row = sr as u8;
    set_byte(&mut st.io_scratch, LO_HSCROLL_LO, 0);
    set_byte(&mut st.io_scratch, LO_HSCROLL_HI, 0);
    tot_rows
}

#[inline(always)]
fn is_inverted(st: &TextState, i: u8) -> bool {
    if st.tap_key > 0 && st.cursor > 0 && i == st.cursor - 1 {
        return true;
    }
    if st.sel_anchor != 0xFF {
        let a = st.sel_anchor;
        let b = st.cursor;
        let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
        return i >= lo && i < hi;
    }
    false
}

/// Pass 2: render glyphs, inverted selection/cycle highlights, newline markers, and blinking cursor.
#[inline(never)]
fn render_body(api: &KrxApiTable, st: &mut TextState) {
    const TEXT_X: i16 = 4;
    let mut col_x = 0i16;
    let mut row = 0i16;
    let mut i = 0u8;
    let h_scroll = (byte_at(&st.io_scratch, LO_HSCROLL_LO) as i16)
        | ((byte_at(&st.io_scratch, LO_HSCROLL_HI) as i16) << 8);

    while i <= st.len {
        let ch = if i < st.len { byte_at(&st.buf, i as usize) } else { 0 };
        let is_nl = i < st.len && ch == b'\n' && st.multiline != 0;
        let adv = if i < st.len && !is_nl {
            let font = byte_at(&st.io_scratch, LO_FONT);
            char_adv(api, st, ch, font)
        } else {
            4
        };
        let max_w = byte_at(&st.io_scratch, LO_MAX_W) as i16;
        if i < st.len && !is_nl && st.multiline != 0 && col_x > 0 && col_x + adv > max_w {
            col_x = 0;
            row += 1;
        }
        let vrow = row - st.scroll_row as i16;
        let x = TEXT_X + col_x - h_scroll;
        if vrow >= 0
            && vrow < byte_at(&st.io_scratch, LO_MAX_VIS) as i16
            && x >= TEXT_X
            && x <= TEXT_X + max_w + 1
        {
            let y = byte_at(&st.io_scratch, LO_BASE_Y) as i16
                + vrow * byte_at(&st.io_scratch, LO_LINE_H) as i16;
            let inv = i < st.len && is_inverted(st, i);
            let cur_h = byte_at(&st.io_scratch, LO_CUR_H);
            if i < st.len && (inv || !is_nl) && x + adv <= TEXT_X + max_w + 2 {
                if inv {
                    api.fill_rect(x - 1, y, (adv + 1) as u8, cur_h, COLOR_FILL);
                }
                let base = byte_at(&st.io_scratch, LO_BASE) as i16;
                let gfont = if is_nl { FONT_TOMTHUMB } else { byte_at(&st.io_scratch, LO_FONT) };
                let req = text_req(
                    st,
                    if is_nl { b'~' } else { ch },
                    x,
                    y + base,
                    gfont,
                    if inv { COLOR_CLEAR } else { COLOR_FILL },
                    false,
                );
                let _ = api.call_op(Op::GfxText, req as usize, 0, 0);
            }
            if i == st.cursor
                && (st.tap_key == 0 || st.cursor == 0)
                && (st.blink_ticks & 4) == 0
            {
                let cx = if i < st.len && !is_nl { x - 1 } else { x };
                api.fill_rect(cx, y, 1, cur_h, if inv { COLOR_CLEAR } else { COLOR_FILL });
            }
        }
        if is_nl {
            col_x = 0;
            row += 1;
        } else if i < st.len {
            col_x += adv;
        }
        i += 1;
    }
}

#[inline(never)]
fn draw_sb(api: &KrxApiTable, st: &TextState, tot_rows: i16) {
    let max_vis = byte_at(&st.io_scratch, LO_MAX_VIS) as i16;
    if st.multiline != 0 && tot_rows > max_vis {
        api.draw_scrollbar(
            byte_at(&st.io_scratch, LO_SB_X) as i16,
            byte_at(&st.io_scratch, LO_BASE_Y) as i16,
            byte_at(&st.io_scratch, LO_MAX_VIS) * byte_at(&st.io_scratch, LO_LINE_H) - 1,
            st.scroll_row as u16,
            tot_rows as u16,
            max_vis as u16,
        );
    }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut TextState) };
    init_layout(st);
    let tot_rows = compute_scroll(api, st);
    render_body(api, st);
    draw_sb(api, st, tot_rows);
    0
}

krx_entry!(page_entry);
