//! Block 3: Farad Focus View (`view_mode == VIEW_FOCUS`).
//!
//! Clean, borderless single-app focal view following the Farad monochrome design language:
//! centered rounded 28x28 inverted icon squircle, crisp full-weight MuMatrix title,
//! anchored left/right navigation chevrons, live active badge only when relevant,
//! and standard Farad pagination pills (zero drop-shadows, zero peeking card boxes,
//! zero footer clutter).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, KrxApiTable, icon, krx_entry, prop,
};
use shared::*;

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &*(param as *const State) };
    let total = total_len(st);
    if total == 0 {
        return 0;
    }
    let torch_on = api.prop_get(prop::FLASHLIGHT) != 0;
    let slide_x = st.page_slide_q4 >> 4;
    let anim = effective_anim(st);
    let bob = i16::from(
        anim != 0 && st.cfg.icon_bob != 0 && st.pressed == 0 && ((st.tick >> 3) & 1) == 1,
    );

    // 1. Anchored flanking navigation chevrons (vertically centered with the 28x28 focal tile)
    if total > 1 {
        api.draw_icon(6, 24, icon::ARROW_LEFT, COLOR_FILL);
        api.draw_icon(114, 24, icon::ARROW_RIGHT, COLOR_FILL);
    }

    // 2. Centered 28x28 rounded focal icon squircle (inverted when idle, 1px outline when pressed)
    let sx = 50 + slide_x;
    let sy = 13i16;
    if st.pressed != 0 {
        api.draw_rect(sx, sy, 28, 28, COLOR_FILL);
    } else {
        api.fill_rect(sx, sy, 28, 28, COLOR_FILL);
    }
    api.clear_corners(sx, sy, 28, 28);

    let icon_col = if st.pressed != 0 {
        COLOR_FILL
    } else {
        COLOR_CLEAR
    };
    api.draw_bitmap_color(
        sx + 6,
        sy + 6 - bob,
        16,
        16,
        item_icon_16(st, st.sel),
        icon_col,
    );

    // 3. Live status tag (only when active — never noisy static labels)
    let is_torch = st.sel == st.total_apps;
    if st.cfg.live_badges != 0 {
        let badge: &[u8] = if is_torch && torch_on {
            b"ON"
        } else if is_radio_item(st, st.sel) && st.rf_active != 0 {
            b"RX"
        } else {
            b""
        };
        if !badge.is_empty() {
            api.draw_tag_badge(sx + 31, sy + 1, badge, true);
        }
    }

    // 4. Crisp centered full-weight app title
    api.draw_text(
        64 + slide_x,
        51,
        item_title(st, st.sel),
        FONT_MUMATRIX,
        COLOR_FILL,
        ALIGN_CENTER,
    );

    // 5. Standard Farad pagination pill strip (matching Grid view)
    if total > 1 {
        let vis = total.min(9);
        let first = st.sel.saturating_sub(4).min(total - vis);
        let mut dx = 64i16 - (((vis as i16 - 1) * 5 + 8) >> 1);
        let mut i = 0u16;
        while i < vis {
            let w: u8 = if first + i == st.sel { 8 } else { 2 };
            api.fill_rect(dx, 60, w, 2, COLOR_FILL);
            dx += (w as i16) + 3;
            i += 1;
        }
    }
    0
}

krx_entry!(block_entry);
