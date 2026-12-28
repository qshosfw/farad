//! P1 v2 Block 18 (`PAGE_ACTIONS`): `modald.dmn` Actions Sheet, Live Filter Sheet,
//! Batch Filter Sheet & Scan-Hit Blacklist Dispatch.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxFsReq, Op, krx_entry, sub};
use shared::*;

const BATCH_SHEET: &[u8] =
    b"All Power LOW\0All Power MID\0All Power HIGH\0All Skip ON\0All Skip OFF\0All Wide 25k\0All Narrow 12.5\0All Mode FM\0All Mode AM\0";

#[inline(never)]
fn toggle_hit_blacklist(api: &KrxApiTable, st: &ChState) {
    let mut hdr = [0u8; 16];
    if api.read_file_at(HIT_PATH, 0, &mut hdr) != 16 { return; }
    if !api.write_file(HIT_TMP_PATH, &hdr) { return; }
    let mut rec_u: core::mem::MaybeUninit<HitRec> = core::mem::MaybeUninit::uninit();
    let mut i = 0u8;
    let mut blk = false;
    while i < st.hit_count {
        let raw = unsafe { core::slice::from_raw_parts_mut(rec_u.as_mut_ptr() as *mut u8, 32) };
        if api.read_file_at(HIT_PATH, 16u32 + ((i as u32) << 5), raw) == 32 {
            let rec = unsafe { &mut *rec_u.as_mut_ptr() };
            if i == st.hit_sel {
                rec.flags ^= HIT_FLAG_LOCKED_OUT;
                blk = (rec.flags & HIT_FLAG_LOCKED_OUT) != 0;
            }
            let _ = api.append_file(HIT_TMP_PATH, raw);
        }
        i += 1;
    }
    let req = KrxFsReq {
        path: HIT_TMP_PATH.as_ptr(),
        path_len: HIT_TMP_PATH.len() as u8,
        extra: 0,
        len: HIT_PATH.len() as u16,
        buf: HIT_PATH.as_ptr() as *mut u8,
        offset: 0,
    };
    if api.call_op(Op::FsMeta, sub::fs_meta::RENAME as usize, &req as *const KrxFsReq as usize, 0) == 0 {
        api.show_toast(if blk { b"Blacklisted" } else { b"Unblocked" }, 650);
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    if cmd as u8 == CMD_KEY {
        if st.op_arg != 0 {
            api.show_confirm(MODAL_HITS_CLEAR, b"Clear Hits?", b"Erase scan hits?", b"Clear", b"Cancel", 500);
        } else {
            toggle_hit_blacklist(api, st);
        }
        return 1;
    }
    let act = st.op_arg;
    if matches!(act, 0 | 1 | 4 | 5 | 6 | 12 | 13 | 14) {
        queue_blk(st, PAGE_IO, CMD_IO_LOAD_CUR, 0);
    }
    match act {
        0 => queue_blk(st, PAGE_IO, CMD_IO_TUNE, 0),
        1 => {
            st.view = VIEW_EDIT; st.edit_sel = 0; st.edit_top = 0; st.cur_y = 0; st.target_y = 0; st.slide_q4 = 12;
            api.set_status_title(b"Edit Channel");
        }
        2 => {
            st.view = VIEW_WIZARD; st.wiz_step = 0; st.wiz_sub = 0; st.slide_q4 = 12;
            queue_blk(st, PAGE_WIZARD_CTRL, CMD_SUB_ACTION, 0);
            api.set_status_title(b"New Channel");
        }
        3 => queue_blk(st, PAGE_STORE, CMD_STO_ADD_VFO, 0),
        4 => queue_blk(st, PAGE_OPS, CMD_OPS_TOGGLE_FAV, 0),
        5 => queue_blk(st, PAGE_OPS, CMD_OPS_TOGGLE_SKIP, 0),
        6 => {
            st.icon_ret_view = VIEW_LIST;
            queue_blk(st, PAGE_ICON_IPC, CMD_SUB_ACTION, 0);
        }
        7 => queue_blk(st, PAGE_TEXT_IPC, CMD_SUB_ACTION, MODAL_SEARCH),
        8 => {
            st.view = VIEW_ZONES; st.zone_sel = 0; st.zone_top = 0; st.cur_y = 0; st.target_y = 0;
            api.set_status_title(b"Zones");
        }
        9 => {
            st.view = VIEW_BANDS; st.band_sel = 0; st.band_top = 0; st.cur_y = 0; st.target_y = 0;
            api.set_status_title(b"Band Presets");
        }
        10 => {
            st.view = VIEW_HITS; st.hit_sel = 0; st.hit_top = 0; st.cur_y = 0; st.target_y = 0;
            api.set_status_title(b"Scan Hits");
        }
        11 => api.show_sheet(MODAL_BATCH, b"Batch Edit", BATCH_SHEET, 0, false),
        12 => queue_blk(st, PAGE_OPS, CMD_OPS_DUP, 0),
        13 => queue_blk(st, PAGE_OPS, CMD_OPS_MOVE, 0),
        14 => queue_blk(st, PAGE_OPS, CMD_OPS_MOVE, 1),
        15 => api.show_confirm(MODAL_DEL_CONFIRM, b"Delete Ch?", b"Remove channel?", b"Delete", b"Cancel", 500),
        _ => {}
    }
    1
}

krx_entry!(entry);
