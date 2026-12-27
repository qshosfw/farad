//! P1 v2 Block 0 (`page_render.rs`): $O(1)$ Flash-Streamed 5x3 `.icn` (`ICN1`) Symbol Grid Renderer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, div_rem_10, div_rem_10_u16,
    icon, key, krx_entry, util::{draw_key_code_badge_right, draw_nav_badge},
};
use shared::*;

#[inline(never)]
fn d3(v: u8, out: &mut [u8; 3]) {
    let (q, r) = div_rem_10_u16(v as u16);
    let (a, b) = div_rem_10(q as u8);
    out[0] = b'0' + a;
    out[1] = b'0' + b;
    out[2] = b'0' + r;
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &*(arg as *const PickerState) };
    api.clear();
    if st.count == 0 {
        api.draw_text(64, 30, b"No .icn Pack Found", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
        draw_key_code_badge_right(api, 126, 56, key::EXIT, b"Back");
        api.commit();
        return 1;
    }

    let page = api.udivmod(st.sel as u32, PER_PAGE as u32) as u8;
    let total_pages = (api.udivmod((st.count as u32) + (PER_PAGE as u32) - 1, PER_PAGE as u32) as u8).max(1);
    let page_start = page * PER_PAGE;
    let path = &st.pack_path[..st.pack_len as usize];

    let mut bits = [0u8; 8];
    let mut sel_bits = [0u8; 8];
    let mut i = 0u8;
    while i < PER_PAGE {
        let slot = page_start + i;
        if slot >= st.count { break; }
        let col = (i % COLS) as i16;
        let row = (i / COLS) as i16;
        let x = 4 + col * 17;
        let y = 11 + row * 13;
        let is_sel = slot == st.sel;
        let fg = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
        if is_sel {
            api.fill_rect(x - 2, y - 1, 14, 11, COLOR_FILL);
            api.clear_corners(x - 2, y - 1, 14, 11);
        }
        if api.read_file_at(path, 16u32 + ((slot as u32) << 3), &mut bits) == 8 {
            api.draw_bitmap_color(x + 1, y, 8, 8, &bits, fg);
            if is_sel { sel_bits = bits; }
        }
        i += 1;
    }

    // Right preview panel
    api.draw_line(91, 11, 91, 50, COLOR_FILL);
    api.draw_rect(97, 13, 26, 20, COLOR_FILL);
    api.clear_corners(97, 13, 26, 20);
    api.draw_bitmap_color(106, 19, 8, 8, &sel_bits, COLOR_FILL);

    let mut idb = [b'#', b'0', b'0', b'0'];
    let mut num = [0u8; 3];
    d3(st.base_id.wrapping_add(st.sel), &mut num);
    idb[1] = num[0]; idb[2] = num[1]; idb[3] = num[2];
    api.draw_text(110, 41, &idb, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);

    let (p1, p0) = div_rem_10(page + 1);
    let (t1, t0) = div_rem_10(total_pages);
    let pb = [
        if p1 > 0 { b'0' + p1 } else { b' ' },
        b'0' + p0,
        b'/',
        if t1 > 0 { b'0' + t1 } else { b'0' + t0 },
        if t1 > 0 { b'0' + t0 } else { b' ' },
    ];
    if page > 0 { api.draw_icon(92, 43, icon::ARROW_LEFT, COLOR_FILL); }
    api.draw_text(110, 49, &pb, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
    if page + 1 < total_pages { api.draw_icon(120, 43, icon::ARROW_RIGHT, COLOR_FILL); }

    // Official keycap softbar with crisp pixel-art up/down arrows
    api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
    draw_nav_badge(api, 2, 56, false, b"Move");
    draw_key_code_badge_right(api, 126, 56, key::MENU, b"Pick");
    api.commit();
    1
}

krx_entry!(entry);
