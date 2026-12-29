//! App-Agnostic `os.iconpicker` Zero-Wear SRAM Handoff Protocol (`iconpicker.mod`).
//!
//! Mirrors [`crate::textinput`]: uses volatile kernel SRAM (`Op::Ipc` `HANDOFF_PUT` /
//! `HANDOFF_TAKE`) so launching `iconpicker.mod` to browse any `.icn` (`ICN1`) icon or symbol
//! pack and returning the selected glyph ID causes **0 SPI NOR Flash writes**.

use crate::hooks::scan_hook_first_buf;
use crate::util::{byte_at, copy_bytes, set_byte, subslice};
use abi::hook_id;
use abi::types::KrxApiTable;

pub const HOOK_POINT: &[u8] = b"os.iconpicker";
/// Volatile SRAM handoff mailbox kinds for IconPicker request & result.
pub const HANDOFF_REQ: u8 = 0x49; // 'I'
pub const HANDOFF_RES: u8 = 0x4A; // 'J'

pub const DEFAULT_PACK_PATH: &[u8] = b"/sys/icons/farad_kit.icn";
pub const SYS_PACK_PATH: &[u8] = b"/sys/icons.icn";

/// Stage a binary IconPicker request in volatile SRAM and launch a known `os.iconpicker` provider.
///
/// Binary layout (`<= 128 B`):
/// `[tag, initial_id, flags, title_len, pack_len, ret_len, title..., pack_path..., ret_path...]`
#[inline]
pub fn launch_at_path(
    api: &KrxApiTable,
    provider_path: &[u8],
    scratch: &mut [u8],
    tag: u8,
    title: &[u8],
    initial_id: u8,
    pack_path: &[u8],
    flags: u8,
    return_path: &[u8],
) -> bool {
    if scratch.len() < 16 || provider_path.is_empty() {
        return false;
    }
    let cap = scratch.len().min(128);
    let t_len = title.len().min(16);
    let p_len = pack_path.len().min(40);
    let r_len = return_path
        .len()
        .min(32)
        .min(cap.saturating_sub(6 + t_len + p_len));
    set_byte(scratch, 0, tag);
    set_byte(scratch, 1, initial_id);
    set_byte(scratch, 2, flags);
    set_byte(scratch, 3, t_len as u8);
    set_byte(scratch, 4, p_len as u8);
    set_byte(scratch, 5, r_len as u8);
    let mut pos = 6usize;
    pos = copy_bytes(scratch, pos, subslice(title, 0, t_len));
    pos = copy_bytes(scratch, pos, subslice(pack_path, 0, p_len));
    pos = copy_bytes(scratch, pos, subslice(return_path, 0, r_len));
    if !api.ipc_handoff_put(HANDOFF_REQ, subslice(scratch, 0, pos)) {
        return false;
    }
    api.launch_pkg_arg(provider_path, tag as usize)
}

/// Discover any installed module hooking `"os.iconpicker"`, stage the request in SRAM, and launch it.
#[inline]
pub fn launch_with_scratch(
    api: &KrxApiTable,
    scratch: &mut [u8],
    tag: u8,
    title: &[u8],
    initial_id: u8,
    pack_path: &[u8],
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
        initial_id,
        pack_path,
        flags,
        return_path,
    )
}

/// Atomically consume a pending result from volatile SRAM (`HANDOFF_RES`) using caller `scratch`.
///
/// Returns `Some((tag, confirmed, icon_id))`.
#[inline]
pub fn take_result_with_scratch(api: &KrxApiTable, scratch: &mut [u8]) -> Option<(u8, bool, u8)> {
    let n = api.ipc_handoff_take(HANDOFF_RES, scratch);
    if n < 3 {
        return None;
    }
    Some((
        byte_at(scratch, 0),
        byte_at(scratch, 1) != 0,
        byte_at(scratch, 2),
    ))
}
