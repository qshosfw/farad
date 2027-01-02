//! P1 v2 Block 17 (`PAGE_TEXT_IPC`): Low-Stack `os.textinput` (`textinput.mod`) Zero-Wear SRAM Launcher.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, krx_entry,
    textinput::{self, FLAG_DIALOG, FLAG_DIGITS_ONLY, FLAG_SINGLE_LINE},
};
use shared::*;

const TEXTINPUT_PATH: &[u8] = b"/apps/textinput.mod";

#[inline(never)]
fn stage_draft(api: &KrxApiTable, st: &ChState) {
    let sb = st.sel.to_le_bytes();
    let pb = st.cur_phys.to_le_bytes();
    let buf = [st.view, st.filter, st.wiz_step, st.edit_sel, sb[0], sb[1], pb[0], pb[1]];
    let _ = api.ipc_handoff_put(HANDOFF_DRAFT, &buf);
}

#[inline(never)]
fn fmt_khz(api: &KrxApiTable, hz: u32, out: &mut [u8; 16]) -> usize {
    let mut v = api.udivmod(hz, 1_000);
    let mut tmp = [0u8; 8];
    let mut n = 0usize;
    while v > 0 && n < 8 {
        let mut rem = 0u32;
        v = api.udivmod_rem(v, 10, &mut rem);
        tmp[n] = b'0' + (rem as u8);
        n += 1;
    }
    let mut i = 0usize;
    while i < n {
        out[i] = tmp[n - 1 - i];
        i += 1;
    }
    n
}

#[inline(never)]
fn launch_text(api: &KrxApiTable, st: &ChState, tag: u8) {
    let mut init = [0u8; 16];
    let (title, ilen, max_len, flags): (&[u8], usize, u8, u8) = match tag {
        MODAL_RENAME_CH => {
            let nl = name_len(&st.cur.name);
            let mut i = 0usize;
            while i < nl { init[i] = st.cur.name[i]; i += 1; }
            (b"Channel Name", nl, 16, FLAG_SINGLE_LINE | FLAG_DIALOG)
        }
        MODAL_SEARCH => {
            let nl = st.search_len as usize;
            let mut i = 0usize;
            while i < nl { init[i] = st.search_buf[i]; i += 1; }
            (b"Search Ch", nl, 12, FLAG_SINGLE_LINE | FLAG_DIALOG)
        }
        MODAL_FREQ_RX => {
            let n = fmt_khz(api, st.cur.rx_frequency_hz, &mut init);
            (b"RX Freq kHz", n, 7, FLAG_SINGLE_LINE | FLAG_DIGITS_ONLY | FLAG_DIALOG)
        }
        MODAL_JUMP_CH => (b"Jump to #", 0, 4, FLAG_SINGLE_LINE | FLAG_DIGITS_ONLY | FLAG_DIALOG),
        MODAL_ADD_ZONE => (b"New Zone", 0, 12, FLAG_SINGLE_LINE | FLAG_DIALOG),
        _ => {
            let zi = st.zone_sel as usize;
            let nl = if zi < 16 { name_len(&st.zone_names[zi]) } else { 0 };
            let mut i = 0usize;
            while i < nl { init[i] = st.zone_names[zi][i]; i += 1; }
            (b"Rename Zone", nl, 12, FLAG_SINGLE_LINE | FLAG_DIALOG)
        }
    };
    let mut scratch = [0u8; 72];
    if !textinput::launch_at_path(
        api,
        TEXTINPUT_PATH,
        &mut scratch,
        tag,
        title,
        &init[..ilen],
        max_len,
        flags,
        PKG_PATH,
    ) {
        api.show_toast(b"Need textinput.mod", 900);
    }
}

#[inline(never)]
fn parse_u32(s: &[u8]) -> u32 {
    let mut v = 0u32;
    let mut i = 0usize;
    while i < s.len() {
        let c = s[i];
        if c >= b'0' && c <= b'9' { v = v.saturating_mul(10).saturating_add((c - b'0') as u32); }
        i += 1;
    }
    v
}

#[inline(never)]
fn restore_text(api: &KrxApiTable, st: &mut ChState) -> u32 {
    let mut scratch_u: core::mem::MaybeUninit<[u8; 80]> = core::mem::MaybeUninit::uninit();
    let mut out_u: core::mem::MaybeUninit<[u8; 20]> = core::mem::MaybeUninit::uninit();
    let scratch = unsafe { &mut *scratch_u.as_mut_ptr() };
    let out = unsafe { &mut *out_u.as_mut_ptr() };
    let Some((tag, confirmed, n)) = textinput::take_result_with_scratch(api, scratch, out) else {
        return 0;
    };
    if api.ipc_handoff_take(HANDOFF_DRAFT, &mut scratch[..8]) >= 8 {
        st.view = scratch[0];
        st.filter = scratch[1];
        st.wiz_step = scratch[2];
        st.edit_sel = scratch[3];
        st.sel = u16::from_le_bytes([scratch[4], scratch[5]]);
        st.cur_phys = u16::from_le_bytes([scratch[6], scratch[7]]);
        let dst = unsafe { core::slice::from_raw_parts_mut(&mut st.cur as *mut ChannelRec as *mut u8, 64) };
        let _ = api.read_file_at(CH_PATH, 16u32 + ((st.cur_phys as u32) << 6), dst);
        if st.view == VIEW_EDIT {
            st.edit_top = st.edit_sel.saturating_sub(3);
            api.set_status_title(b"Edit Channel");
        }
    }
    if !confirmed { return 1; }
    match tag {
        MODAL_RENAME_CH => {
            let len = n.min(16);
            let mut i = 0usize;
            while i < 16 { st.cur.name[i] = if i < len { out[i] } else { 0 }; i += 1; }
            st.edit_dirty = 1;
        }
        MODAL_SEARCH => {
            let len = n.min(12);
            let mut i = 0usize;
            while i < len { st.search_buf[i] = out[i]; i += 1; }
            st.search_len = len as u8;
            st.sel = 0; st.top = 0; st.view = VIEW_LIST;
            queue_blk(st, PAGE_IO, CMD_IO_SCAN, 0);
        }
        MODAL_FREQ_RX => {
            let khz = parse_u32(&out[..n]);
            if khz >= 18_000 && khz <= 1_300_000 {
                let new_rx = khz * 1_000;
                if st.cur.tx_frequency_hz == st.cur.rx_frequency_hz || st.cur.tx_frequency_hz == 0 {
                    st.cur.tx_frequency_hz = new_rx;
                }
                st.cur.rx_frequency_hz = new_rx;
                st.edit_dirty = 1;
            }
        }
        MODAL_JUMP_CH => {
            st.modal_val = parse_u32(&out[..n]);
            queue_blk(st, PAGE_IO, CMD_IO_JUMP, 0);
        }
        MODAL_ADD_ZONE | MODAL_RENAME_ZONE => {
            let len = n.min(12);
            let mut i = 0usize;
            while i < len { st.modal_buf[i] = out[i]; i += 1; }
            st.modal_len = len as u8;
            if len > 0 {
                let c = if tag == MODAL_ADD_ZONE { CMD_STO_ADD_ZONE } else { CMD_STO_RENAME_ZONE };
                queue_blk(st, PAGE_STORE, c, 0);
            }
        }
        _ => {}
    }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    if cmd as u8 == 3 {
        return restore_text(api, st);
    }
    stage_draft(api, st);
    launch_text(api, st, st.op_arg);
    1
}

krx_entry!(entry);
