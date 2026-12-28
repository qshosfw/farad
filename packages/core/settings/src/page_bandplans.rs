//! P1 v2 Block 5 (`PAGE_BANDPLANS`): RAM-Cached Bandplans Viewer & TX-Permit Toggler.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, icon, krx_entry, nth_packed_slice};
use shared::*;

const BP_PATH: &[u8] = b"/user/bandplans.bnd";

#[inline(always)]
fn is_bndp(buf: &[u8], n: usize) -> bool {
    n >= 16
        && byte_at(buf, 0) == b'B'
        && byte_at(buf, 1) == b'N'
        && byte_at(buf, 2) == b'D'
        && byte_at(buf, 3) == b'P'
}

#[inline(never)]
fn bp_load(api: &KrxApiTable, st: &mut SharedState, enter: bool) {
    let mut rec = [0u8; 32];
    let hn = api.read_file_at(BP_PATH, 0, subslice_mut(&mut rec, 0, 16));
    let mut cnt = 0u8;
    let mut mask = 0u8;
    if is_bndp(&rec, hn) {
        let mut i = 0usize;
        while i < MAX_BP && (cnt as usize) < MAX_BP {
            if api.read_file_at(BP_PATH, (16 + (i << 5)) as u32, &mut rec) >= 32 {
                let fl = byte_at(&rec, 18);
                if (fl & 1) != 0 {
                    let slot = cnt as usize;
                    let dst = unsafe { st.bp_mut().names.get_unchecked_mut(slot) };
                    let _ = copy_bytes(dst, 0, subslice(&rec, 22, 30));
                    if (fl & 2) != 0 {
                        mask |= 1u8 << slot;
                    }
                    cnt += 1;
                }
            }
            i += 1;
        }
    }
    st.bp_mut().tx_mask = mask;
    st.bp_count = cnt;
    if st.bp_sel >= cnt {
        st.bp_sel = 0;
    }
    if enter {
        st.bp_sel = 0;
        st.top_row = 0;
        scroll_adjust(st, 0, cnt, false);
        enter_view(api, st, VIEW_BANDPLANS, b"Bandplans", 16);
    }
}

#[inline(never)]
fn bp_toggle(api: &KrxApiTable, st: &mut SharedState, sel: u8) {
    let raw = st.raw_mut();
    let n = api.read_file(BP_PATH, subslice_mut(raw, 0, 272));
    if !is_bndp(raw, n) || n < 48 {
        return;
    }
    let max_recs = ((n - 16) >> 5).min(MAX_BP);
    let mut seen = 0u8;
    let mut i = 0usize;
    while i < max_recs {
        let off = 16 + (i << 5);
        let fl = byte_at(raw, off + 18);
        if (fl & 1) != 0 {
            if seen == sel {
                set_byte(raw, off + 18, fl ^ 2);
                set_byte(raw, off + 30, 0);
                set_byte(raw, off + 31, 0);
                let _ = api.write_file(BP_PATH, subslice(raw, 0, n));
                let msg: &[u8] = if (fl & 2) == 0 { b"TX Enabled" } else { b"RX Only" };
                api.show_toast(msg, 900);
                break;
            }
            seen += 1;
        }
        i += 1;
    }
    bp_load(api, st, false);
}

#[inline(never)]
fn bp_render(api: &KrxApiTable, st: &mut SharedState) {
    let sy = st.cur_y;
    let count = st.bp_count;
    let sel = st.bp_sel;
    if count == 0 {
        draw_row(api, ROW_START_Y, b"No bandplans", b".bnd", icon::DEVICE as u16, 0);
    } else {
        let bp = unsafe { &*(st.bp() as *const BandplanCache) };
        let mut row = 0u8;
        while row < count {
            let y = ROW_START_Y + (row as i16) * ROW_STEP_Y - sy;
            if y > -ROW_STEP_Y && y < 64 {
                let nm = cstr_slice(unsafe { bp.names.get_unchecked((row as usize).min(MAX_BP - 1)) });
                let lbl = if nm.is_empty() { b"Band" } else { nm };
                let tx = ((bp.tx_mask >> row) & 1) != 0;
                let wf = u8::from(row == sel) | FLAG_TOGGLE | if tx { FLAG_TOGGLE_ON } else { 0 };
                draw_row(api, y, lbl, b"", (wf as u16) << 8, 0);
            }
            row += 1;
        }
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    match cmd as u8 {
        CMD_BP_LOAD => bp_load(api, st, true),
        CMD_BP_RENDER => bp_render(api, st),
        CMD_BP_TOGGLE => bp_toggle(api, st, st.arg0),
        9 => {
            let nav_dst = unsafe { core::slice::from_raw_parts_mut(&mut st.view as *mut u8, 10) };
            let restored = api.ipc_handoff_take(HANDOFF_NAV, nav_dst) >= 10;
            st.hook_count = 0;
            st.hook_win_base = 0;
            st.hook_win_cat = 0xFF;
            st.hook_scan_cat = 0xFF;
            st.hook_scan_off = 0;
            let mut title = b"Settings" as &[u8];
            if restored {
                if st.view == VIEW_CATEGORY {
                    title = nth_packed_slice(CAT_NAMES, st.cat_idx);
                } else if st.view == VIEW_SUBMENU {
                    let mut si = 0usize;
                    while si < SUB_SLICES.len() {
                        let (a, b) = unsafe { *SUB_SLICES.get_unchecked(si) };
                        if a == st.slice_start && b == st.slice_count {
                            title = nth_packed_slice(SUB_TITLES, si as u8);
                            break;
                        }
                        si += 1;
                    }
                }
            }
            set_status_title(api, st, title);
            if st.view != VIEW_HOME {
                return chain_page(PAGE_CHOICES, CMD_CH_HYDRATE, 0);
            }
        }
        _ => {}
    }
    0
}

krx_entry!(page_entry);
