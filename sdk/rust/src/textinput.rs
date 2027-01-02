//! App-Agnostic `os.textinput` Zero-Wear SRAM Handoff Protocol (`textinput.mod`).
//!
//! Uses volatile kernel SRAM (`Op::Ipc` `HANDOFF_PUT` / `HANDOFF_TAKE`) so launching
//! `textinput.mod` and returning results causes **0 SPI NOR Flash writes** and leaves
//! zero temporary files on the filesystem.

use crate::hooks::scan_hook_first_buf;
use crate::util::{byte_at, copy_bytes, set_byte, subslice};
use abi::hook_id;
use abi::types::KrxApiTable;

pub const HOOK_POINT: &[u8] = b"os.textinput";
/// Volatile SRAM handoff mailbox kinds for TextInput request & result.
pub const HANDOFF_REQ: u8 = 0x54; // 'T'
pub const HANDOFF_RES: u8 = 0x52; // 'R'

pub const FLAG_DIGITS_ONLY: u8 = 1 << 0;
pub const FLAG_SINGLE_LINE: u8 = 1 << 1;
pub const FLAG_UPPER: u8 = 1 << 2;
/// Render as a `modald`-style slide-up popup dialog over the dimmed caller screen instead of full-screen.
pub const FLAG_DIALOG: u8 = 1 << 3;
/// Render text with the compact `FONT_TOMTHUMB` (3x5) font with tiny cursors and more visible lines.
pub const FLAG_TINY_TEXT: u8 = 1 << 4;

/// Stage a binary TextInput request in volatile SRAM and launch a known `os.textinput` provider.
///
/// Binary layout (`<= 192 B`):
/// `[tag, max_len, flags, title_len, ret_len, init_len, title..., ret_path..., initial...]`
#[inline]
pub fn launch_at_path(
    api: &KrxApiTable,
    provider_path: &[u8],
    scratch: &mut [u8],
    tag: u8,
    title: &[u8],
    initial: &[u8],
    max_len: u8,
    flags: u8,
    return_path: &[u8],
) -> bool {
    if scratch.len() < 16 || provider_path.is_empty() {
        return false;
    }
    let cap = scratch.len().min(192);
    let t_len = title.len().min(16);
    let r_len = return_path.len().min(32);
    let avail_init = cap.saturating_sub(6 + t_len + r_len);
    let i_len = initial.len().min(128).min(avail_init);
    set_byte(scratch, 0, tag);
    set_byte(scratch, 1, max_len.clamp(1, 128));
    set_byte(scratch, 2, flags);
    set_byte(scratch, 3, t_len as u8);
    set_byte(scratch, 4, r_len as u8);
    set_byte(scratch, 5, i_len as u8);
    let mut pos = 6usize;
    pos = copy_bytes(scratch, pos, subslice(title, 0, t_len));
    pos = copy_bytes(scratch, pos, subslice(return_path, 0, r_len));
    pos = copy_bytes(scratch, pos, subslice(initial, 0, i_len));
    if !api.ipc_handoff_put(HANDOFF_REQ, subslice(scratch, 0, pos)) {
        return false;
    }
    api.launch_pkg_arg(provider_path, tag as usize)
}

/// Discover any installed module hooking `"os.textinput"`, stage the request in SRAM, and launch it.
#[inline]
pub fn launch_with_scratch(
    api: &KrxApiTable,
    scratch: &mut [u8],
    tag: u8,
    title: &[u8],
    initial: &[u8],
    max_len: u8,
    flags: u8,
    return_path: &[u8],
) -> bool {
    let mut hook = crate::hooks::KrxHookEntry::empty();
    if !scan_hook_first_buf(api, hook_id(HOOK_POINT), &mut hook, scratch) {
        return false;
    }
    launch_at_path(
        api,
        hook.path_bytes(),
        scratch,
        tag,
        title,
        initial,
        max_len,
        flags,
        return_path,
    )
}

/// Atomically consume a pending result from volatile SRAM (`HANDOFF_RES`) using caller `scratch`.
///
/// Returns `Some((tag, confirmed, text_len))` with the confirmed text copied into `out_buf`.
#[inline]
pub fn take_result_with_scratch(
    api: &KrxApiTable,
    scratch: &mut [u8],
    out_buf: &mut [u8],
) -> Option<(u8, bool, usize)> {
    let n = api.ipc_handoff_take(HANDOFF_RES, scratch);
    if n < 3 {
        return None;
    }
    let tag = byte_at(scratch, 0);
    let confirmed = byte_at(scratch, 1) != 0;
    let t_len = (byte_at(scratch, 2) as usize).min(n - 3).min(out_buf.len());
    let _ = copy_bytes(out_buf, 0, subslice(scratch, 3, 3 + t_len));
    Some((tag, confirmed, t_len))
}
