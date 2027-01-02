//! P1 v2 Block 4 (`PAGE_IPC`): Zero-Wear SRAM Handoff Load & Session Finish.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KRX_STATUS_PRESERVE_BG, KrxApiTable, Op, krx_entry, prop, sub};
use shared::*;

#[inline(never)]
fn load_request(api: &KrxApiTable, st: &mut TextState) {
    st.title_len = copy_bytes(&mut st.title, 0, b"Text Input") as u8;
    st.dialog_open = DIALOG_ANIM_MAX;
    let nr = api.ipc_handoff_take(HANDOFF_REQ, &mut st.io_scratch);
    if nr >= 6 {
        st.req_tag = byte_at(&st.io_scratch, 0);
        st.max_len = byte_at(&st.io_scratch, 1).clamp(1, MAX_TEXT as u8);
        st.req_flags = byte_at(&st.io_scratch, 2);
        if (st.req_flags & FLAG_DIGITS_ONLY) != 0 {
            st.mode = MODE_DIGITS;
        } else if (st.req_flags & FLAG_UPPER) != 0 {
            st.mode = MODE_UPPER;
        }
        if (st.req_flags & FLAG_SINGLE_LINE) != 0 {
            st.multiline = 0;
        }
        let t_len = (byte_at(&st.io_scratch, 3) as usize).min(16);
        let r_len = (byte_at(&st.io_scratch, 4) as usize).min(32);
        let i_len = (byte_at(&st.io_scratch, 5) as usize).min(st.max_len as usize);
        let mut pos = 6usize;
        if pos + t_len <= nr && t_len > 0 {
            st.title_len =
                copy_bytes(&mut st.title, 0, subslice(&st.io_scratch, pos, pos + t_len)) as u8;
        }
        pos += t_len;
        if pos + r_len <= nr && r_len > 0 {
            let _ = copy_bytes(&mut st.ret_path, 0, subslice(&st.io_scratch, pos, pos + r_len));
            st.ret_len = r_len as u8;
        }
        pos += r_len;
        if pos + i_len <= nr && i_len > 0 {
            let _ = copy_bytes(&mut st.buf, 0, subslice(&st.io_scratch, pos, pos + i_len));
            st.len = i_len as u8;
            st.cursor = i_len as u8;
        }
    }
    if st.is_dialog() {
        fill_bytes(kern_sdk::util::subslice_mut(&mut st.io_scratch, 0, 64), 0);
        set_byte(&mut st.io_scratch, 0, KRX_STATUS_PRESERVE_BG);
        let _ = api.call_op(
            Op::UiModal,
            sub::ui_modal::SET_BAR as usize,
            st.io_scratch.as_ptr() as usize,
            0,
        );
        st.dialog_open = if api.prop_get(prop::UI_ANIMATIONS) != 0 { 4 } else { DIALOG_ANIM_MAX };
    } else {
        set_title(api, subslice(&st.title, 0, st.title_len as usize));
    }
}

#[inline(never)]
fn finish_session(api: &KrxApiTable, st: &mut TextState, confirmed: bool) {
    set_byte(&mut st.io_scratch, 0, st.req_tag);
    set_byte(&mut st.io_scratch, 1, u8::from(confirmed));
    let n = if confirmed { st.len as usize } else { 0 };
    set_byte(&mut st.io_scratch, 2, n as u8);
    if n > 0 {
        let _ = copy_bytes(&mut st.io_scratch, 3, subslice(&st.buf, 0, n));
    }
    let _ = api.ipc_handoff_put(HANDOFF_RES, subslice(&st.io_scratch, 0, 3 + n));
    if confirmed && st.ret_len == 0 {
        api.show_toast(b"Saved Text", 900);
    }
    let _ = api.launch_pkg(b"");
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut TextState) };
    match cmd {
        1 => finish_session(api, st, true),
        2 => finish_session(api, st, false),
        _ => load_request(api, st),
    }
    0
}

krx_entry!(page_entry);
