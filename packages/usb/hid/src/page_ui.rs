//! P1 v2 Block 1 (`PAGE_UI`): Symbol/Icon Tab Bar, Status Chrome & Renderer
//! for `Media`, `Macros` (with T9 quick-type/edit), and `Numpad` (Host LEDs) modes.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable,
    krx_entry, nth_packed_slice, prop,
};
use shared::*;

/// 5×7×7 MSB-first 1-bit tab icons: Mouse, Media, Macros, Numpad, Gamepad.
const TAB_ICONS: [[u8; 7]; 5] = [
    [0x80, 0xC0, 0xE0, 0xF0, 0xF8, 0xD0, 0x10],
    [0x40, 0x60, 0x70, 0x78, 0x70, 0x60, 0x40],
    [0xFE, 0xAA, 0x82, 0xAA, 0x92, 0xBA, 0xFE],
    [0x00, 0x54, 0x00, 0x54, 0x00, 0x54, 0x00],
    [0x38, 0x38, 0xFE, 0xD6, 0xFE, 0x38, 0x38],
];

/// 5×5 MSB-first media glyphs: Play, Skip, Mute, Vol+, Sleep.
const MEDIA_ICONS: [[u8; 5]; 5] = [
    [0x80, 0xC0, 0xE0, 0xC0, 0x80],
    [0x88, 0xC8, 0xE8, 0xC8, 0x88],
    [0x90, 0x50, 0x20, 0x50, 0x90],
    [0x20, 0x20, 0xF8, 0x20, 0x20],
    [0xF0, 0x20, 0x40, 0x80, 0xF0],
];
const MEDIA_XS: [u8; 5] = [4, 42, 92, 4, 92];
const MEDIA_YS: [u8; 5] = [23, 23, 23, 34, 34];
const MEDIA_KEYS: &[u8] = b"M\0U/D\01\02/8\09\0";
const TAB_NAMES: &[u8] = b"Mouse\0Media\0Macros\0Numpad\0Gamepad\0";
const LEDS: &[u8] = b"NUM\0CAP\0SCR\0";

#[inline(never)]
fn draw_tab_bar(api: &KrxApiTable, mode: u8) {
    let mut i = 0u8;
    while i < MODE_COUNT {
        let x = 2 + (i as i16) * 16;
        let act = i == mode;
        if act {
            api.fill_rect(x, 8, 13, 11, COLOR_FILL);
        } else {
            api.draw_rect(x, 8, 13, 11, COLOR_FILL);
        }
        api.clear_corners(x, 8, 13, 11);
        let icon = unsafe { TAB_ICONS.get_unchecked(i as usize) };
        api.draw_bitmap_color(x + 3, 10, 7, 7, icon, if act { COLOR_CLEAR } else { COLOR_FILL });
        i += 1;
    }
    api.draw_text(126, 16, nth_packed_slice(TAB_NAMES, mode), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
}

#[inline(never)]
fn draw_led_dot(api: &KrxApiTable, x: i16, y: i16, lbl: &[u8], on: bool) {
    let fg = if on { COLOR_CLEAR } else { COLOR_FILL };
    if on {
        api.fill_rect(x, y, 28, 10, COLOR_FILL);
        api.fill_rect(x + 3, y + 3, 4, 4, COLOR_CLEAR);
    } else {
        api.draw_rect(x, y, 28, 10, COLOR_FILL);
        api.draw_rect(x + 3, y + 3, 4, 4, COLOR_FILL);
    }
    api.clear_corners(x, y, 28, 10);
    api.draw_text(x + 17, y + 8, lbl, FONT_TOMTHUMB, fg, ALIGN_CENTER);
}

#[inline(never)]
fn draw_hints(api: &KrxApiTable, y: i16, xs: &[u8], pairs: &[u8]) {
    let mut i = 0usize;
    while i < xs.len() {
        draw_key_badge(
            api,
            xs[i] as i16,
            y,
            nth_packed_slice(pairs, (i * 2) as u8),
            nth_packed_slice(pairs, (i * 2 + 1) as u8),
        );
        i += 1;
    }
}

#[inline(never)]
fn render(api: &KrxApiTable, st: &mut HidState) {
    api.clear();
    let mode = if st.mode < MODE_COUNT { st.mode } else { 0 };
    draw_tab_bar(api, mode);

    match mode {
        MODE_MEDIA => {
            let mut j = 0usize;
            while j < 5 {
                let x = MEDIA_XS[j] as i16;
                let y = MEDIA_YS[j] as i16;
                api.draw_bitmap_color(x, y + 1, 5, 5, unsafe { MEDIA_ICONS.get_unchecked(j) }, COLOR_FILL);
                draw_key_badge(api, x + 8, y, nth_packed_slice(MEDIA_KEYS, j as u8), b"");
                j += 1;
            }
            draw_hints(api, 34, &[50], b"4/6\0Nav\0");
        }
        MODE_MACRO if st.macro_count > 0 => {
            let idx = (st.macro_sel as usize).min((st.macro_count - 1) as usize);
            let m = unsafe { st.macros.get_unchecked(idx) };
            let mut l = 0usize;
            while l < 16 && byte_at(m, l) != 0 && byte_at(m, l) != b'\n' && byte_at(m, l) != b':' {
                l += 1;
            }
            api.fill_rect(3, 22, 122, 13, COLOR_FILL);
            api.clear_corners(3, 22, 122, 13);
            api.draw_text(8, 31, subslice(m, 0, l), FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);
            let mut f = (st.anim_phase >> 1) & 3;
            if f == 3 {
                f = 0;
            }
            let run_lbl: &[u8] = if st.typing != 0 {
                nth_packed_slice(b".  \0.. \0...\0", f)
            } else {
                b">"
            };
            api.draw_text(120, 31, run_lbl, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_RIGHT);
            draw_hints(api, 37, &[3, 46, 76], b"1-8\0Run\00\0T9\09\0Edit\0");
            let q = push_u16_dec(&mut st.fmt, 0, (idx + 1) as u16, 1);
            let q = copy_bytes(&mut st.fmt, q, b"/");
            let q = push_u16_dec(&mut st.fmt, q, st.macro_count as u16, 1);
            api.draw_text(125, 42, subslice(&st.fmt, 0, q), FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT);
        }
        MODE_BRIDGE => {
            let mut j = 0u8;
            while j < 3 {
                draw_led_dot(
                    api,
                    16 + (j as i16) * 34,
                    22,
                    nth_packed_slice(LEDS, j),
                    (st.host_leds & (1 << j)) != 0,
                );
                j += 1;
            }
            draw_hints(api, 35, &[6, 52, 88], b"0-9\0Keys\0#\0Ent\0PTT\0F13\0");
        }
        _ => {}
    }

    let conn = api.prop_get(prop::USB_CONNECTED) != 0;
    let p = copy_bytes(&mut st.fmt, 0, if conn { b"USB  " } else { b"No USB  " });
    let p = push_u16_dec(&mut st.fmt, p, st.tx_count, 1);
    if conn {
        if st.typing != 0 && ((st.anim_phase & 1) != 0) {
            api.fill_rect(6, 46, 3, 3, COLOR_FILL);
        } else {
            api.draw_rect(6, 46, 3, 3, COLOR_FILL);
        }
    }
    api.draw_text(64, 49, subslice(&st.fmt, 0, p), FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
    api.fill_rect(0, 53, 128, 11, COLOR_CLEAR);
    api.draw_line(0, 53, 128, 53, COLOR_FILL);
    draw_hints(api, 55, &[2, 46], b"*\0Mode\0F\0T9\0");
    draw_key_badge_right(api, 125, 55, b"EXIT", b"Back");
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut HidState) };
    render(api, st);
    1
}

krx_entry!(page_entry);
