//! Block 8: Home Shell `modald` App Action Menu & Persistent App Reordering (`/pref/app/home.ord`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

fn fnv16_ci(name: &[u8]) -> u16 {
    let mut h = 0x811Cu16;
    let mut i = 0usize;
    while i < name.len() {
        let c = unsafe { *name.as_ptr().add(i) } | 32;
        h = (h ^ (c as u16)).wrapping_mul(0x0101);
        i += 1;
    }
    h | 1
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    let act = ((cmd >> 16) & 0xFF) as u8;
    let Some(it) = item_at(st, st.sel).copied() else {
        return 0;
    };
    if act == 0 {
        let mut pbuf = [0u8; 32];
        let p = copy_bytes(&mut pbuf, 0, b"/apps/");
        let end = copy_bytes(&mut pbuf, p, cstr(&it.file));
        api.launch_pkg(subslice(&pbuf, 0, end));
        return 1;
    }
    if act == 4 {
        api.launch_pkg_arg(b"/apps/pkgman.mod", (it.dir_off as usize) | 0x8000_0000);
        return 1;
    }

    const MAX_ORD: usize = 24;
    let mut ord = [0u16; MAX_ORD];
    let mut raw = [0u8; MAX_ORD * 2];
    let mut n = (api.read_file(ORD_PATH, &mut raw) >> 1).min(MAX_ORD);
    let mut i = 0usize;
    while i < n {
        unsafe {
            *ord.get_unchecked_mut(i) = u16::from_le_bytes([
                *raw.get_unchecked(i << 1),
                *raw.get_unchecked((i << 1) + 1),
            ]);
        }
        i += 1;
    }
    let h = fnv16_ci(cstr(&it.file));
    let mut pos = n;
    i = 0;
    while i < n {
        if unsafe { *ord.get_unchecked(i) } == h {
            pos = i;
            break;
        }
        i += 1;
    }
    if pos == n && n < MAX_ORD {
        unsafe { *ord.get_unchecked_mut(n) = h; }
        n += 1;
    }
    if act == 1 && pos > 0 {
        unsafe {
            let tmp = *ord.get_unchecked(pos - 1);
            *ord.get_unchecked_mut(pos - 1) = h;
            *ord.get_unchecked_mut(pos) = tmp;
        }
        st.sel = st.sel.saturating_sub(1);
    } else if act == 2 && pos + 1 < n {
        unsafe {
            let tmp = *ord.get_unchecked(pos + 1);
            *ord.get_unchecked_mut(pos + 1) = h;
            *ord.get_unchecked_mut(pos) = tmp;
        }
        st.sel = (st.sel + 1).min(st.total_apps.saturating_sub(1));
    } else if act == 3 && pos > 0 {
        let mut k = pos;
        while k > 0 {
            unsafe { *ord.get_unchecked_mut(k) = *ord.get_unchecked(k - 1); }
            k -= 1;
        }
        unsafe { *ord.get_unchecked_mut(0) = h; }
        st.sel = 0;
    }
    i = 0;
    while i < n {
        let b = unsafe { *ord.get_unchecked(i) }.to_le_bytes();
        unsafe {
            *raw.get_unchecked_mut(i << 1) = b[0];
            *raw.get_unchecked_mut((i << 1) + 1) = b[1];
        }
        i += 1;
    }
    let _ = api.write_file(ORD_PATH, subslice(&raw, 0, n << 1));
    st.dirty_scan = 1;
    1
}

krx_entry!(block_entry);
