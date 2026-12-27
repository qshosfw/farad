//! P1 v2 Block 4 (`PAGE_ICON_IPC`): Zero-Wear Volatile SRAM Handoff with `os.iconpicker`
//! (`iconpicker.mod`, 128 `.icn` symbols) + Seamless Fallback to Built-In 4x4 Picker.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, iconpicker, krx_entry};
use shared::*;

#[inline(never)]
fn try_launch(api: &KrxApiTable, st: &mut ChState) {
    let mut buf = [0u8; 80];
    buf[0] = st.icon_ret_view;
    buf[1] = st.filter;
    buf[2] = st.wiz_step;
    buf[3] = st.edit_sel;
    let sb = st.sel.to_le_bytes();
    let pb = st.cur_phys.to_le_bytes();
    buf[4] = sb[0]; buf[5] = sb[1];
    buf[6] = pb[0]; buf[7] = pb[1];
    let src = unsafe { core::slice::from_raw_parts(&st.cur as *const ChannelRec as *const u8, 64) };
    let mut i = 0usize;
    while i < 64 { buf[8 + i] = src[i]; i += 1; }
    let _ = api.ipc_handoff_put(HANDOFF_DRAFT, &buf[..72]);

    let init_id = if has_kit_tag(&st.cur) { st.cur.user_tag[4] } else { 0 };
    if iconpicker::launch_with_scratch(
        api,
        &mut buf,
        1,
        b"Pick Symbol",
        init_id,
        KIT_PACK_PATH,
        0,
        PKG_PATH,
    ) {
        return;
    }
    st.icon_sel = rec_icon_raw(&st.cur);
    st.view = VIEW_ICONS;
    api.set_status_title(b"Pick Icon");
}

#[inline(never)]
fn restore(api: &KrxApiTable, st: &mut ChState) -> u32 {
    let mut tmp = [0u8; 80];
    let Some((_tag, confirmed, kit_id)) = iconpicker::take_result_with_scratch(api, &mut tmp) else {
        return 0;
    };
    if api.ipc_handoff_take(HANDOFF_DRAFT, &mut tmp) >= 72 {
        st.view = tmp[0];
        st.filter = tmp[1];
        st.wiz_step = tmp[2];
        st.edit_sel = tmp[3];
        st.sel = u16::from_le_bytes([tmp[4], tmp[5]]);
        st.cur_phys = u16::from_le_bytes([tmp[6], tmp[7]]);
        let dst = unsafe { core::slice::from_raw_parts_mut(&mut st.cur as *mut ChannelRec as *mut u8, 64) };
        let mut i = 0usize;
        while i < 64 { dst[i] = tmp[8 + i]; i += 1; }
        if confirmed {
            rec_set_kit_icon(&mut st.cur, kit_id);
            if st.view == VIEW_EDIT { st.edit_dirty = 1; }
            else if st.view == VIEW_LIST { queue_blk(st, PAGE_OPS, CMD_OPS_SAVE_CUR, 0); }
        }
        return 1;
    }
    0
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    match cmd as u8 {
        CMD_SUB_ACTION => { try_launch(api, st); 1 }
        3 => restore(api, st),
        _ => 0,
    }
}

krx_entry!(entry);
