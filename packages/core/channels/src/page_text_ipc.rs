//! P1 v2 Block 19 (`PAGE_TEXT_IPC`): Launch `os.textinput` (`textinput.mod`) via Zero-Wear SRAM.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, krx_entry,
    textinput::{self, FLAG_DIGITS_ONLY, FLAG_SINGLE_LINE},
};
use shared::*;

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &*(arg as *const ChState) };
    let tag = st.op_arg;

    // Stage 72-byte draft in volatile SRAM (0 Flash writes)
    let mut buf = [0u8; 88];
    buf[0] = st.view;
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

    let mut init = [0u8; 16];
    let (title, ilen, max_len, flags): (&[u8], usize, u8, u8) = match tag {
        MODAL_RENAME_CH => {
            let nl = name_len(&st.cur.name);
            let mut i = 0usize;
            while i < nl { init[i] = st.cur.name[i]; i += 1; }
            (b"Channel Name", nl, 16, FLAG_SINGLE_LINE)
        }
        MODAL_SEARCH => {
            let nl = st.search_len as usize;
            let mut i = 0usize;
            while i < nl { init[i] = st.search_buf[i]; i += 1; }
            (b"Search Ch", nl, 12, FLAG_SINGLE_LINE)
        }
        MODAL_FREQ_RX => {
            let mut v = api.udivmod(st.cur.rx_frequency_hz, 1_000);
            let mut tmp = [0u8; 8];
            let mut n = 0usize;
            while v > 0 && n < 8 {
                let mut rem = 0u32;
                v = api.udivmod_rem(v, 10, &mut rem);
                tmp[n] = b'0' + (rem as u8);
                n += 1;
            }
            let mut i = 0usize;
            while i < n { init[i] = tmp[n - 1 - i]; i += 1; }
            (b"RX Freq kHz", n, 7, FLAG_SINGLE_LINE | FLAG_DIGITS_ONLY)
        }
        MODAL_JUMP_CH => (b"Jump to #", 0, 4, FLAG_SINGLE_LINE | FLAG_DIGITS_ONLY),
        MODAL_ADD_ZONE => (b"New Zone", 0, 12, FLAG_SINGLE_LINE),
        _ => {
            let zi = st.zone_sel.saturating_sub(FILTER_ZONE_BASE) as usize;
            let nl = if zi < 16 { name_len(&st.zone_names[zi]) } else { 0 };
            let mut i = 0usize;
            while i < nl { init[i] = st.zone_names[zi][i]; i += 1; }
            (b"Rename Zone", nl, 12, FLAG_SINGLE_LINE)
        }
    };
    if !textinput::launch_with_scratch(api, &mut buf, tag, title, &init[..ilen], max_len, flags, PKG_PATH) {
        api.show_toast(b"Need textinput.mod", 900);
    }
    1
}

krx_entry!(entry);
