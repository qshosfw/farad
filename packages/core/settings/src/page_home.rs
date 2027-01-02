//! P1 v2 Block 14 (`PAGE_HOME`): Top-Level Settings Category List Renderer (`<= 2,048 B`).
//!
//! Renders all Settings home categories with self-contained 8x8 monochrome icons
//! (zero `/sys/icons.icn` dependency).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{COLOR_CLEAR, COLOR_FILL, KrxApiTable, krx_entry, nth_packed_slice, prop};
use shared::*;

/// Self-contained 8x8 Settings home category icons (zero `/sys/icons.icn` dependency).
const CAT_GLYPHS: [[u8; 8]; 13] = [
    [0xFF, 0x81, 0x81, 0x81, 0xFF, 0x18, 0x3C, 0x00], // 0: Display
    [0x00, 0x22, 0x69, 0xE9, 0xE9, 0x69, 0x22, 0x00], // 1: Audio
    [0xDB, 0xDB, 0x00, 0xDB, 0xDB, 0x00, 0xDB, 0xDB], // 2: Buttons
    [0x3C, 0x7E, 0x42, 0x5A, 0x42, 0x5A, 0x7E, 0x00], // 3: Battery
    [0x3C, 0x42, 0x81, 0xFF, 0x85, 0x81, 0x7E, 0x00], // 4: Storage
    [0x40, 0x46, 0x7E, 0x42, 0x42, 0x7E, 0x66, 0x7E], // 5: Device (OG handheld radio)
    [0x30, 0x30, 0xFC, 0x3F, 0x3F, 0xFC, 0xCC, 0x00], // 6: Apps
    [0x3C, 0x5A, 0xA5, 0xFF, 0xA5, 0x5A, 0x3C, 0x00], // 7: Language
    [0x1C, 0x39, 0x33, 0x3E, 0x70, 0xE0, 0xC0, 0x00], // 8: Calibration
    [0x99, 0x7E, 0x66, 0xC3, 0x66, 0x7E, 0x99, 0x00], // 9: System
    [0x3C, 0x42, 0x42, 0xFF, 0xE7, 0xE7, 0xFF, 0x00], // 10: Security
    [0x3C, 0x42, 0x99, 0x81, 0x99, 0x99, 0x42, 0x3C], // 11: Information
    [0x40, 0x40, 0x7E, 0x81, 0xBD, 0x81, 0xA9, 0x7E], // 12: Radio (CAT_RADIO = 15)
];

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    let count = st.visible_cats();
    let mut i = 0u8;
    while i < count {
        let cid = st.home_cat_id(i);
        let y = ROW_START_Y + (i as i16) * ROW_STEP_Y - st.cur_y;
        if y > -ROW_STEP_Y && y < 64 {
            let is_sel = i == st.sel;
            let mut flags = u8::from(is_sel);
            let val: &[u8] = if cid == CAT_LANGUAGE {
                cstr_slice(&st.str_fields[3])
            } else if cid == CAT_BATTERY {
                let p = api.prop_get(prop::BATT_PCT);
                if p >= 100 {
                    b"100%"
                } else {
                    let (q, r) = kern_sdk::div_rem_10(p);
                    let dst = st.fmt_buf.as_mut_ptr();
                    let mut n = 0usize;
                    unsafe {
                        if q > 0 {
                            *dst = b'0' + q;
                            n = 1;
                        }
                        *dst.add(n) = b'0' + r;
                        *dst.add(n + 1) = b'%';
                        core::slice::from_raw_parts(dst, n + 2)
                    }
                }
            } else {
                flags |= FLAG_CHEVRON;
                b""
            };
            draw_row(
                api,
                y,
                nth_packed_slice(CAT_NAMES, cid),
                val,
                0xFE | ((flags as u16) << 8),
                st.anim_tick,
            );
            if y >= 7 && y + 10 <= 64 {
                let gi = if cid == CAT_RADIO { 12 } else { (cid as usize).min(11) };
                api.draw_bitmap_color(
                    5,
                    y + 2,
                    8,
                    8,
                    unsafe { CAT_GLYPHS.get_unchecked(gi) },
                    if is_sel { COLOR_CLEAR } else { COLOR_FILL },
                );
            }
        }
        i += 1;
    }
    0
}

krx_entry!(page_entry);
