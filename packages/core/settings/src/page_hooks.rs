//! P1 v2 Block 11 (`PAGE_HOOKS`): Unbounded Streaming Extension Hook Window (`scope::HOOK`).
//!
//! Zero artificial hook limit: one resumable scanner (`scan_hooks_step`) serves every hook query.
//! `CMD_HOOK_SCAN` discovers a category's hooks gradually (3 `/apps` entries per UI tick, headers
//! read by inode — no path resolution), cmd 0 slides the 4-slot viewport past 4 hooks.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, hook_id, krx_entry, scan_hooks_step};
use shared::*;

const CAT_HOOK_IDS: [u32; 16] = [
    hook_id(b"settings.display"),
    hook_id(b"settings.audio"),
    hook_id(b"settings.buttons"),
    hook_id(b"settings.battery"),
    hook_id(b"settings.storage"),
    hook_id(b"settings.device"),
    hook_id(b"settings.apps"),
    hook_id(b"settings.language"),
    hook_id(b"settings.calibration"),
    hook_id(b"settings.system"),
    hook_id(b"settings.security"),
    hook_id(b"settings.info"),
    hook_id(b"settings.usb"),
    hook_id(b"settings.time"),
    hook_id(b"settings.bluetooth"),
    hook_id(b"settings.radio"),
];

#[inline(always)]
fn cat_hook_id(idx: u8) -> u32 {
    unsafe { *CAT_HOOK_IDS.get_unchecked((idx & 15) as usize) }
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };

    if cmd == 2 || cmd == 3 {
        // 2: open category `arg0`'s first hook; 3: invoke hook row `sel_meta` of `cat_idx`.
        let (cid, slot) = if cmd == 2 { (st.arg0 & 15, 0) } else { (st.cat_idx, st.sel_meta) };
        let rel = slot.wrapping_sub(st.hook_win_base);
        let hit_idx = if cmd == 3 && st.hook_win_cat == cid && rel < HOOK_WIN as u8 {
            Some(rel as usize)
        } else {
            st.hook_win_cat = 0xFF;
            if scan_hooks_step(
                api,
                cat_hook_id(cid),
                slot as usize,
                core::slice::from_mut(&mut st.hook_win[0]),
                &mut st.sheet_buf,
                true,
                0,
                255,
            )
            .0 > 0
            {
                Some(0)
            } else {
                None
            }
        };
        if let Some(i) = hit_idx {
            save_nav_frame(api, st);
            if unsafe { st.hook_win.get_unchecked(i) }.invoke(api) {
                return 0;
            }
        } else if cid == CAT_LANGUAGE {
            return chain_page(PAGE_ASSETS, CMD_ASSET_OPEN, ASSET_LANG);
        }
        api.show_toast(b"Not installed", 1200);
        return 0;
    }

    // cmd == 4: resolve `os.textinput`; CMD_HOOK_SCAN: gradual 1-page tick; cmd == 0: slide viewport.
    let gradual = cmd == CMD_HOOK_SCAN as u32;
    let is_ti = cmd == 4;
    if is_ti {
        st.hook_win_cat = 0xFF;
    } else if gradual && st.hook_scan_cat != st.cat_idx {
        st.hook_scan_cat = st.cat_idx;
        st.hook_scan_off = 0;
        st.hook_count = 0;
        st.hook_win_base = 0;
    }
    let (want, skip, filled, start, pages) = if is_ti {
        (hook_id(kern_sdk::textinput::HOOK_POINT), 0, 0, 0u32, 255u8)
    } else if gradual {
        (cat_hook_id(st.cat_idx), 0, (st.hook_count as usize).min(HOOK_WIN), st.hook_scan_off as u32, 1u8)
    } else {
        st.hook_count = 0;
        (cat_hook_id(st.cat_idx), st.arg0 as usize, 0, 0u32, 255u8)
    };
    let out_slice = if is_ti {
        core::slice::from_mut(&mut st.hook_win[0])
    } else {
        unsafe { st.hook_win.get_unchecked_mut(filled..) }
    };
    let (found, total, next, done) = scan_hooks_step(
        api,
        want,
        skip,
        out_slice,
        &mut st.sheet_buf,
        is_ti,
        start,
        pages,
    );
    if is_ti {
        if found > 0 {
            return chain_page(PAGE_DEVICE, CMD_DEV_TEXT_PROMPT, st.arg0);
        }
        api.show_toast(b"Install TextInput", 1200);
        return 0;
    }
    st.hook_count = st.hook_count.saturating_add(total as u8);
    st.hook_scan_off = next as u16;
    if done {
        st.hook_scan_cat = 0xFF;
        st.hook_win_base = skip as u8;
        st.hook_win_cat = st.cat_idx;
        if gradual && st.cat_idx < 2 {
            let (_, sp_tot, _, _) = scan_hooks_step(
                api,
                hook_id(b"settings.splash"),
                0,
                &mut [],
                &mut st.sheet_buf,
                false,
                0,
                255,
            );
            st.slice_count = (if st.cat_idx == 1 { 11 } else { 5 }) + u8::from(sp_tot > 0);
        }
        let tot = st.slice_count.saturating_add(st.hook_count);
        if tot > 0 {
            st.sel = st.sel.min(tot - 1);
            scroll_adjust(st, st.sel, tot, false);
        }
    }
    u32::from(total != 0 || done)
}

krx_entry!(page_entry);
