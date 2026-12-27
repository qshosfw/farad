//! P1 v2 Block 2 (`page_edit`): Zero-Wear `os.textinput` Name Editor Handoff (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, textinput};
use shared::*;

const SELF_PATH: &[u8] = b"/apps/bluetooth.mod";
const TAG_BT_NAME: u8 = 0xB1;

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut BtState) };
    match cmd as u8 {
        EDIT_CMD_LAUNCH_NAME => {
            let cur = subslice(&st.name, 0, (st.name_len as usize).min(20));
            u32::from(textinput::launch_with_scratch(
                api,
                &mut st.scratch,
                TAG_BT_NAME,
                b"Device Name",
                cur,
                20,
                textinput::FLAG_SINGLE_LINE,
                SELF_PATH,
            ))
        }
        EDIT_CMD_TAKE_NAME => {
            let mut out = [0u8; 20];
            if let Some((tag, confirmed, len)) =
                textinput::take_result_with_scratch(api, &mut st.scratch, &mut out)
                && tag == TAG_BT_NAME
                && confirmed
                && len > 0
            {
                let n = len.min(20);
                let _ = copy_bytes(&mut st.name, 0, subslice(&out, 0, n));
                st.name_len = n as u8;
                return 1;
            }
            0
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
