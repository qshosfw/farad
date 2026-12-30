//! P1 v2 Block 5 (`PAGE_T9`): Zero-Wear `os.textinput` T9 Quick-Type & Macro Editor Launcher.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, textinput};
use shared::*;

const SELF_PATH: &[u8] = b"/apps/usb_hid.mod";

#[inline(never)]
fn launch_t9(api: &KrxApiTable, st: &mut HidState, edit: bool) {
    let mut scr = [0u8; 128];
    let (tag, title, init) = if edit && st.macro_count > 0 {
        let slot = st.macro_sel.min(st.macro_count - 1);
        let _ = api.ipc_handoff_put(HANDOFF_EDIT_SLOT, &[slot]);
        let src = unsafe { st.macros.get_unchecked(slot as usize) };
        let mut l = 0usize;
        while l < MACRO_LEN - 1 && byte_at(src, l) != 0 {
            l += 1;
        }
        (TAG_T9_EDIT, b"Edit Macro" as &[u8], subslice(src, 0, l))
    } else {
        (TAG_T9_TYPE, b"Type Text" as &[u8], &[] as &[u8])
    };
    let _ = textinput::launch_with_scratch(
        api,
        &mut scr,
        tag,
        title,
        init,
        (MACRO_LEN - 1) as u8,
        textinput::FLAG_SINGLE_LINE | textinput::FLAG_DIALOG | textinput::FLAG_TINY_TEXT,
        SELF_PATH,
    );
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut HidState) };
    launch_t9(api, st, (cmd & 0xFF) as u8 == PCMD_T9_EDIT);
    1
}

krx_entry!(page_entry);
