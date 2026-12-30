//! P1 v2 Block 4 (`PAGE_UI_PAD`): Symbol/Icon Tab Bar + Animated 8-Way Mouse Arrows,
//! Speed Meter Bars, Tactile `L`/`M`/`R` Buttons & Gamepad D-Pad/ABXY Renderer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, key,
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

/// 5×5 MSB-first 1-bit arrow sprites (`U`, `D`, `L`, `R`).
const ARROW_UP: [u8; 5] = [0x20, 0x70, 0xF8, 0x20, 0x20];
const ARROW_DN: [u8; 5] = [0x20, 0x20, 0xF8, 0x70, 0x20];
const ARROW_LT: [u8; 5] = [0x20, 0x60, 0xF8, 0x60, 0x20];
const ARROW_RT: [u8; 5] = [0x20, 0x30, 0xF8, 0x30, 0x20];

#[inline(never)]
fn pill(api: &KrxApiTable, x: i16, y: i16, w: u8, lbl: &[u8], act: bool) {
    if act {
        api.fill_rect(x, y, w, 9, COLOR_FILL);
    } else {
        api.draw_rect(x, y, w, 9, COLOR_FILL);
    }
    api.clear_corners(x, y, w, 9);
    api.draw_text(
        x + ((w as i16) >> 1),
        y + 7,
        lbl,
        FONT_TOMTHUMB,
        if act { COLOR_CLEAR } else { COLOR_FILL },
        ALIGN_CENTER,
    );
}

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
    api.draw_text(
        126,
        16,
        if mode == MODE_MOUSE { b"Mouse" } else { b"Gamepad" },
        FONT_TOMTHUMB,
        COLOR_FILL,
        ALIGN_RIGHT,
    );
}

#[inline(never)]
fn draw_arrow(api: &KrxApiTable, x: i16, y: i16, bits: &[u8; 5], act: bool, pulse: i16, dx: i16, dy: i16) {
    let ox = if act { dx * pulse } else { 0 };
    let oy = if act { dy * pulse } else { 0 };
    if act {
        api.fill_rect(x + ox - 1, y + oy - 1, 7, 7, COLOR_FILL);
        api.draw_bitmap_color(x + ox, y + oy, 5, 5, bits, COLOR_CLEAR);
    } else {
        api.draw_bitmap_color(x, y, 5, 5, bits, COLOR_FILL);
    }
}

#[inline(never)]
fn draw_dir_pad(api: &KrxApiTable, st: &HidState, cx: i16, cy: i16) {
    let d = if st.dir_flash != 0 { st.last_dir } else { 0 };
    let scr = (d & 0x10) != 0 || (st.held_mask & (1u32 << key::KEY0)) != 0;
    let l = (d & 1) != 0;
    let r = (d & 2) != 0;
    let u = (d & 4) != 0;
    let dn = (d & 8) != 0;
    let pulse = ((st.anim_phase >> 1) & 1) as i16 + 1;

    api.draw_rect(cx - 12, cy - 11, 25, 23, COLOR_FILL);
    api.clear_corners(cx - 12, cy - 11, 25, 23);

    draw_arrow(api, cx - 2, cy - 9, &ARROW_UP, u, pulse, 0, -1);
    draw_arrow(api, cx - 2, cy + 5, &ARROW_DN, dn, pulse, 0, 1);
    draw_arrow(api, cx - 9, cy - 2, &ARROW_LT, l, pulse, -1, 0);
    draw_arrow(api, cx + 5, cy - 2, &ARROW_RT, r, pulse, 1, 0);

    let mx = cx + (i16::from(r) - i16::from(l)) * pulse;
    let my = cy + (i16::from(dn) - i16::from(u)) * pulse;
    if scr {
        api.draw_rect(mx - 2, my - 2, 5, 5, COLOR_FILL);
    } else {
        api.fill_rect(mx - 1, my - 1, 3, 3, COLOR_FILL);
    }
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
    const LMR: &[u8] = b"L\0M\0R\0";
    const ABXY: &[u8] = b"A\0B\0X\0Y\0";
    api.clear();
    let mode = if st.mode < MODE_COUNT { st.mode } else { 0 };
    draw_tab_bar(api, mode);
    draw_dir_pad(api, st, 18, 33);

    if mode == MODE_MOUSE {
        let g = st.speed_gear.min(2);
        let mut s = 0u8;
        while s < 3 {
            let bx = 39 + (s as i16) * 6;
            let bh = 4 + s * 2;
            let by = 30 - bh as i16;
            if s <= g {
                api.fill_rect(bx, by, 4, bh, COLOR_FILL);
            } else {
                api.draw_rect(bx, by, 4, bh, COLOR_FILL);
            }
            s += 1;
        }
        let lmr = (st.mouse_btn & 1) | ((st.mouse_btn & 4) >> 1) | ((st.mouse_btn & 2) << 1);
        let mut j = 0u8;
        while j < 3 {
            pill(api, 72 + (j as i16) * 18, 22, 16, nth_packed_slice(LMR, j), (lmr & (1 << j)) != 0);
            j += 1;
        }
        draw_hints(api, 34, &[39, 82], b"0\0Scroll\0#\0Speed\0");
    } else {
        let m = st.held_mask;
        let pm = u8::from((m & ((1u32 << key::MENU) | (1u32 << key::KEY5))) != 0)
            | (u8::from((m & (1u32 << key::PTT)) != 0) << 1)
            | (u8::from((m & (1u32 << key::SIDE1)) != 0) << 2)
            | (u8::from((m & (1u32 << key::SIDE2)) != 0) << 3);
        let mut j = 0u8;
        while j < 4 {
            pill(api, 40 + (j as i16) * 20, 22, 16, nth_packed_slice(ABXY, j), (pm & (1 << j)) != 0);
            j += 1;
        }
        draw_hints(api, 34, &[40, 84], b"0\0Start\0#\0Sel\0");
    }

    let conn = api.prop_get(prop::USB_CONNECTED) != 0;
    let p = copy_bytes(&mut st.fmt, 0, if conn { b"USB  " } else { b"No USB  " });
    let p = push_u16_dec(&mut st.fmt, p, st.tx_count, 1);
    if conn {
        if st.dir_flash != 0 && ((st.anim_phase & 1) != 0) {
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
