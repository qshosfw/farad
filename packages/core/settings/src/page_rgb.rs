//! P1 v2 Block 12 (`PAGE_RGB`): Native Farad RGB Backlight Presets & Custom Channel Editor (`<= 2,048 B`).
//!
//! Single demand-paged block: 0 page faults between Backlight Color presets and Custom Color,
//! using native `draw_row` / `finish_list_frame` components for 100% firmware visual consistency.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, KrxApiTable, Op, krx_entry, nth_packed_slice, prop, sub,
};
use shared::*;

const PRESET_COUNT: u8 = 12;
const TOTAL_ROWS: u8 = 13; // 0..=11 presets + 12=Custom
const CH_PROPS: [u8; 4] = [
    prop::BACKLIGHT_R,
    prop::BACKLIGHT_G,
    prop::BACKLIGHT_B,
    prop::BACKLIGHT_COLOR,
];
const CUSTOM_NAMES: &[u8] = b"Hue\0Saturation\0";
const HUE_COUNT: u8 = 12;
const HS_VALS: &[u8] =
    b"0\030\060\090\0120\0150\0180\0210\0240\0270\0300\0330\00%\015%\030%\045%\060%\075%\090%\0100%\0";

/// Packed `(hue << 3) | sat` seeds (`hue: 0..=11` in 30° steps, `sat: 0..=7`) for the 12 presets.
const PRESET_HS: [u8; 12] = [
    (1 << 3) | 7,  // 0: Amber (30°)
    (1 << 3) | 3,  // 1: Warm White
    (1 << 3) | 1,  // 2: Daylight
    (2 << 3) | 6,  // 3: Gold (60°)
    (1 << 3) | 6,  // 4: Coral
    (0 << 3) | 7,  // 5: Night Red (0°)
    (4 << 3) | 7,  // 6: Emerald (120°)
    (5 << 3) | 5,  // 7: Mint (150°)
    (6 << 3) | 7,  // 8: Ice Cyan (180°)
    (7 << 3) | 7,  // 9: Cobalt (210°)
    (9 << 3) | 7,  // 10: Violet (270°)
    (11 << 3) | 6, // 11: Rose (330°)
];

/// 12-step phase triangle wave (`0..=2`) for 30°-step HSV -> RGB conversion.
const TRI12: [u8; 12] = [2, 2, 2, 1, 0, 0, 0, 0, 0, 0, 0, 1];

/// Convert stored `(hue 0..=11, sat 0..=7)` in `raw[161..=162]` to RGB `0..=7` and apply live or persist.
#[inline(never)]
fn apply_hs(api: &KrxApiTable, st: &mut SharedState, persist: bool) {
    let raw = unsafe { &st.cache.raw };
    let mut x = byte_at(raw, 161).min(HUE_COUNT - 1);
    let s = byte_at(raw, 162).min(7);
    let mode = if persist { sub::sys_prop::PREF } else { sub::sys_prop::SET };
    let lo = 7u8 - s;
    let mut i = 0usize;
    while i < 4 {
        let val = if i < 3 {
            let t = unsafe { *TRI12.get_unchecked(x as usize) };
            x = if x >= 4 { x - 4 } else { x + 8 };
            lo + ((s * t + 1) >> 1)
        } else {
            PRESET_COUNT
        };
        let id = unsafe { *CH_PROPS.get_unchecked(i) };
        let _ = api.call_op(Op::SysProp, ((mode as usize) << 8) | (id as usize), val as usize, 0);
        i += 1;
    }
}

#[inline(never)]
fn render_presets(api: &KrxApiTable, st: &mut SharedState) {
    let sy = st.cur_y;
    let sel = st.sel;
    let committed = byte_at(unsafe { &st.cache.raw }, 160).min(PRESET_COUNT);

    let mut row = 0u8;
    while row < TOTAL_ROWS {
        let y = ROW_START_Y + (row as i16) * ROW_STEP_Y - sy;
        if row == PRESET_COUNT && y >= 10 && y < 63 {
            api.draw_dotted_h(6, 117, y - 1, 2, 1);
        }
        if y > -ROW_STEP_Y && y < 64 {
            let is_sel = row == sel;
            let mut fl = u8::from(is_sel);
            if row == PRESET_COUNT {
                fl |= FLAG_CHEVRON;
            }
            let lbl = nth_packed_slice(prop::options::BACKLIGHT_COLOR.as_bytes(), row);
            draw_row(api, y, lbl, b"", (fl as u16) << 8, st.anim_tick);

            let col = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
            if row < PRESET_COUNT {
                draw_radio(api, 113, y + 2, row == committed, col);
            } else if committed == PRESET_COUNT {
                draw_radio(api, 107, y + 2, true, col);
            }
        }
        row += 1;
    }
}

#[inline(never)]
fn render_custom(api: &KrxApiTable, st: &mut SharedState) {
    let sel = st.sel;
    let anim = st.anim_tick;
    let raw = unsafe { &st.cache.raw };
    let h = byte_at(raw, 161).min(HUE_COUNT - 1);
    let s = byte_at(raw, 162).min(7);
    let mut i = 0u8;
    while i < 2 {
        let is_sel = i == sel;
        let mut fl = u8::from(is_sel);
        if is_sel && st.editing != 0 {
            fl |= FLAG_OUTLINE
                | if i == 0 || s > 0 { FLAG_ARROW_LEFT } else { 0 }
                | if i == 0 || s < 7 { FLAG_ARROW_RIGHT } else { 0 };
        }
        let idx = if i == 0 { h } else { HUE_COUNT + s };
        draw_row(
            api,
            ROW_START_Y + (i as i16) * ROW_STEP_Y,
            nth_packed_slice(CUSTOM_NAMES, i),
            nth_packed_slice(HS_VALS, idx),
            (fl as u16) << 8,
            anim,
        );
        i += 1;
    }
}

#[inline(never)]
fn enter_presets(api: &KrxApiTable, st: &mut SharedState, sel: u8, slide: i8) {
    st.sel = sel;
    st.editing = 0;
    scroll_adjust(st, sel, TOTAL_ROWS, false);
    enter_view(api, st, VIEW_RGB, b"Backlight Color", slide);
}

#[inline(never)]
fn return_to_display_effects(api: &KrxApiTable, st: &mut SharedState, ret_code: u8) -> u32 {
    st.slice_start = 3;
    st.slice_count = 5;
    st.sel = 0;
    st.top_row = 0;
    st.cur_y = 0;
    st.target_y = 0;
    enter_view(api, st, VIEW_SUBMENU, b"Display Effects", -16);
    chain_page(PAGE_CHOICES, CMD_CH_HYDRATE, ret_code)
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    match cmd as u8 {
        CMD_RGB_OPEN => {
            let cur = api.prop_get(prop::BACKLIGHT_COLOR).min(PRESET_COUNT);
            set_byte(st.raw_mut(), 160, cur);
            set_byte(st.raw_mut(), 161, 0xFF);
            enter_presets(api, st, cur, 16);
        }
        CMD_RGB_RENDER => render_presets(api, st),
        CMD_RGB_RENDER_CUSTOM => render_custom(api, st),
        CMD_RGB_PREVIEW => {
            let _ = api.prop_set(prop::BACKLIGHT_COLOR, st.sel.min(PRESET_COUNT));
        }
        CMD_RGB_CONFIRM => {
            if st.view == VIEW_RGB {
                if st.sel < PRESET_COUNT {
                    let sel = st.sel;
                    let _ = api.pref_set(prop::BACKLIGHT_COLOR, sel);
                    set_byte(st.raw_mut(), 160, sel);
                    st.dirty = 1;
                    return return_to_display_effects(api, st, 0);
                }
                let committed = byte_at(unsafe { &st.cache.raw }, 160);
                if committed < PRESET_COUNT {
                    let pk = unsafe { *PRESET_HS.get_unchecked(committed as usize) };
                    set_byte(st.raw_mut(), 161, pk >> 3);
                    set_byte(st.raw_mut(), 162, pk & 7);
                } else if byte_at(unsafe { &st.cache.raw }, 161) >= HUE_COUNT {
                    let mut c = [0u8; 3];
                    let mut i = 0usize;
                    while i < 3 {
                        unsafe {
                            *c.get_unchecked_mut(i) =
                                api.prop_get(*CH_PROPS.get_unchecked(i)).min(7);
                        }
                        i += 1;
                    }
                    let (r, g, b) = (c[0], c[1], c[2]);
                    let hi = r.max(g).max(b);
                    let sat = hi - r.min(g).min(b);
                    let hh = if hi == r {
                        u8::from(g > b)
                    } else if hi == g {
                        4 + u8::from(b > r)
                    } else {
                        8 + u8::from(r > g)
                    };
                    set_byte(st.raw_mut(), 161, hh);
                    set_byte(st.raw_mut(), 162, sat);
                }
                apply_hs(api, st, false);
                st.sel = 0;
                st.cur_y = 0;
                st.target_y = 0;
                st.editing = 0;
                enter_view(api, st, VIEW_RGB_CUSTOM, b"Custom Color", 16);
            } else {
                st.editing ^= 1;
            }
        }
        CMD_RGB_ADJUST => {
            let dir = st.arg0 as i8;
            let raw = unsafe { &st.cache.raw };
            let mut h = byte_at(raw, 161).min(HUE_COUNT - 1);
            let mut s = byte_at(raw, 162).min(7);
            if st.sel == 0 {
                h += if dir < 0 { HUE_COUNT - 1 } else { 1 };
                if h >= HUE_COUNT {
                    h -= HUE_COUNT;
                }
            } else {
                let ns = if dir < 0 { s.saturating_sub(1) } else { (s + 1).min(7) };
                if ns == s {
                    return 0;
                }
                s = ns;
            }
            set_byte(st.raw_mut(), 161, h);
            set_byte(st.raw_mut(), 162, s);
            apply_hs(api, st, false);
            return 1;
        }
        CMD_RGB_BACK => {
            if st.view == VIEW_RGB_CUSTOM {
                apply_hs(api, st, true);
                set_byte(st.raw_mut(), 160, PRESET_COUNT);
                st.dirty = 1;
                enter_presets(api, st, PRESET_COUNT, -16);
                return 1;
            }
            let _ = api.prop_set(
                prop::BACKLIGHT_COLOR,
                byte_at(unsafe { &st.cache.raw }, 160).min(PRESET_COUNT),
            );
            return return_to_display_effects(api, st, 1);
        }
        _ => {}
    }
    0
}

krx_entry!(page_entry);
