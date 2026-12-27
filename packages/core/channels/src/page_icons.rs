//! P1 v2 Block 1 (`PAGE_ICONS`): Interactive 4x4 Custom 8x8 Icon Picker (`user_tag`).
//! Shows all 16 crisp monochrome icons with live label, dynamic auto-preview & instant save.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, key, krx_entry,
    nth_packed_slice, util::{draw_key_code_badge, draw_key_code_badge_right},
};
use shared::*;

#[inline(never)]
fn render_picker(api: &KrxApiTable, st: &ChState) {
    api.clear();
    // 4x4 grid centered on the left side (x = 4..=96, y = 11..=55)
    let mut i = 0u8;
    while i < ICON_COUNT {
        let col = (i & 3) as i16;
        let row = (i >> 2) as i16;
        let x = 6 + col * 20;
        let y = 10 + row * 10;
        let sel = i == st.icon_sel;
        let fg = if sel { COLOR_CLEAR } else { COLOR_FILL };
        if sel {
            api.fill_rect(x - 2, y - 1, 14, 10, COLOR_FILL);
            api.clear_corners(x - 2, y - 1, 14, 10);
        }
        api.draw_bitmap_color(x + 1, y, 8, 8, &CUSTOM_ICONS[i as usize], fg);
        i += 1;
    }

    // Right preview panel
    api.draw_line(86, 10, 86, 51, COLOR_FILL);
    api.draw_rect(94, 13, 28, 22, COLOR_FILL);
    api.clear_corners(94, 13, 28, 22);
    let draw_id = if st.icon_sel == ICON_AUTO { resolve_auto_icon(&st.cur) } else { st.icon_sel };
    api.draw_bitmap_color(104, 20, 8, 8, &CUSTOM_ICONS[draw_id as usize], COLOR_FILL);

    let name = nth_packed_slice(ICON_NAMES, st.icon_sel);
    api.draw_text(108, 42, name, FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
    if st.icon_sel == ICON_AUTO {
        api.draw_text(108, 50, b"(dyn)", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
    }

    // Official model-agnostic keycap softbar
    api.draw_dotted_h(0, 127, 53, 2, COLOR_FILL);
    draw_key_code_badge(api, 2, 56, key::MENU, b"Set");
    draw_key_code_badge_right(api, 126, 56, key::EXIT, b"Back");
    api.commit();
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    if state != key::STATE_PRESSED { return u32::from(k != key::EXIT); }
    match k {
        key::UP | key::KEY2 => st.icon_sel = (st.icon_sel + 12) & 15,
        key::DOWN | key::KEY8 => st.icon_sel = (st.icon_sel + 4) & 15,
        key::KEY4 => st.icon_sel = (st.icon_sel + 15) & 15,
        key::KEY6 | key::STAR => st.icon_sel = (st.icon_sel + 1) & 15,
        key::MENU => {
            rec_set_icon(&mut st.cur, st.icon_sel);
            if st.icon_ret_view == VIEW_WIZARD {
                st.view = VIEW_WIZARD;
                api.set_status_title(b"New Channel");
            } else if st.icon_ret_view == VIEW_EDIT {
                st.edit_dirty = 1;
                st.view = VIEW_EDIT;
                api.set_status_title(b"Edit Channel");
            } else {
                queue_blk(st, PAGE_OPS, CMD_OPS_SET_ICON, st.icon_sel);
                st.view = VIEW_LIST;
                api.set_status_title(b"Channels");
            }
        }
        key::EXIT => {
            st.view = st.icon_ret_view;
            st.exit_swallow = 1;
            let t: &[u8] = match st.view {
                VIEW_WIZARD => b"New Channel",
                VIEW_EDIT => b"Edit Channel",
                _ => b"Channels",
            };
            api.set_status_title(t);
        }
        _ => {}
    }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    match cmd as u8 {
        CMD_RENDER => { render_picker(api, st); 1 }
        CMD_KEY => on_key(api, st, st.op_arg),
        _ => 0,
    }
}

krx_entry!(entry);
