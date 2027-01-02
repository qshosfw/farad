//! Farad System Module: App-Agnostic `.icn` (`ICN1`) Icon & Symbol Picker (`iconpicker.mod`).
//! Hooks `"os.iconpicker"` via zero-wear volatile SRAM handoff (`HANDOFF_REQ` / `HANDOFF_RES`).
//! Streams 8x8 glyphs directly from any `.icn` pack on KernFS (`/sys/icons/symbols.icn`,
//! `/sys/icons.icn`, or custom user packs) in $O(1)$ with `0 B` heap.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_RENDER, KRX_OP_START,
    KrxApiTable, KrxEvent, iconpicker, key, krx_entry, nav::KeyRepeat, util::call_paged,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<PickerState> = core::mem::MaybeUninit::uninit();

#[inline(always)]
fn st_mut() -> &'static mut PickerState {
    unsafe { &mut *(*core::ptr::addr_of_mut!(STATE)).as_mut_ptr() }
}

#[inline(never)]
fn finish(api: &KrxApiTable, st: &PickerState, confirmed: bool) -> u32 {
    let res = [st.tag, u8::from(confirmed), st.base_id.wrapping_add(st.sel)];
    let _ = api.ipc_handoff_put(iconpicker::HANDOFF_RES, &res);
    if st.ret_len > 0 {
        let _ = api.launch_pkg(&st.ret_path[..st.ret_len as usize]);
        return 1;
    }
    0
}

#[inline(never)]
fn load_pack(api: &KrxApiTable, st: &mut PickerState) {
    let mut hdr = [0u8; 16];
    let p = &st.pack_path[..st.pack_len as usize];
    let ok = p.len() > 0 && api.read_file_at(p, 0, &mut hdr) == 16 && &hdr[0..4] == b"ICN1" && hdr[8] == 8;
    if !ok {
        let fb = iconpicker::SYS_PACK_PATH;
        let mut i = 0usize;
        while i < fb.len() { st.pack_path[i] = fb[i]; i += 1; }
        st.pack_len = fb.len() as u8;
        if api.read_file_at(fb, 0, &mut hdr) != 16 || &hdr[0..4] != b"ICN1" {
            st.count = 0;
            return;
        }
    }
    st.count = u16::from_le_bytes([hdr[6], hdr[7]]).min(255) as u8;
    st.base_id = u16::from_le_bytes([hdr[12], hdr[13]]).min(255) as u8;
    if st.count > 0 && st.sel >= st.count {
        st.sel = 0;
    }
}

#[inline(never)]
fn on_start(api: &KrxApiTable, st: &mut PickerState) {
    st.tag = 0;
    st.sel = 0;
    st.ret_len = 0;
    st.pack_len = 0;
    st.exit_armed = 0;
    st.rep = KeyRepeat::new();
    let mut buf = [0u8; 128];
    let n = api.ipc_handoff_take(iconpicker::HANDOFF_REQ, &mut buf);
    if n >= 6 {
        st.tag = buf[0];
        let init_id = buf[1];
        let t_len = (buf[3] as usize).min(16);
        let p_len = (buf[4] as usize).min(40);
        let r_len = (buf[5] as usize).min(32);
        let mut pos = 6usize;
        if pos + t_len <= n && t_len > 0 {
            api.set_status_title(&buf[pos..pos + t_len]);
        } else {
            api.set_status_title(b"Pick Symbol");
        }
        pos += t_len;
        if pos + p_len <= n {
            let mut i = 0usize;
            while i < p_len { st.pack_path[i] = buf[pos + i]; i += 1; }
            st.pack_len = p_len as u8;
        }
        pos += p_len;
        if pos + r_len <= n {
            let mut i = 0usize;
            while i < r_len { st.ret_path[i] = buf[pos + i]; i += 1; }
            st.ret_len = r_len as u8;
        }
        load_pack(api, st);
        st.sel = init_id.saturating_sub(st.base_id);
        if st.count > 0 && st.sel >= st.count { st.sel = 0; }
    } else {
        api.set_status_title(b"Symbol Pack");
        let dp = iconpicker::DEFAULT_PACK_PATH;
        let mut i = 0usize;
        while i < dp.len() { st.pack_path[i] = dp[i]; i += 1; }
        st.pack_len = dp.len() as u8;
        load_pack(api, st);
    }
}

#[inline(never)]
fn step_nav(st: &mut PickerState, k: u8) -> bool {
    if st.count == 0 {
        return false;
    }
    match k {
        key::UP | key::KEY4 => st.sel = if st.sel == 0 { st.count - 1 } else { st.sel - 1 },
        key::DOWN | key::KEY6 => st.sel = if st.sel + 1 >= st.count { 0 } else { st.sel + 1 },
        key::KEY2 => st.sel = if st.sel >= COLS { st.sel - COLS } else { st.count - 1 },
        key::KEY8 => st.sel = if st.sel + COLS < st.count { st.sel + COLS } else { 0 },
        key::STAR => st.sel = st.sel.saturating_sub(PER_PAGE),
        key::HASH => st.sel = (st.sel + PER_PAGE).min(st.count - 1),
        _ => return false,
    }
    true
}

fn app_entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let st = st_mut();
    match op {
        KRX_OP_START => { on_start(api, st); 1 }
        KRX_OP_EVENT if !arg.is_null() => {
            let ev = unsafe { &*(arg as *const KrxEvent) };
            match ev.kind {
                KRX_EV_TICK => {
                    let dt = (ev.payload as u16).max(16);
                    if let Some(rk) = st.rep.tick(api, dt) {
                        return u32::from(step_nav(st, rk));
                    }
                    0
                }
                KRX_EV_ENCODER => {
                    let d = ev.payload as i32;
                    if d == 0 { return 0; }
                    let k = if d > 0 { key::DOWN } else { key::UP };
                    let mut n = d.unsigned_abs().min(4);
                    while n > 0 {
                        let _ = step_nav(st, k);
                        n -= 1;
                    }
                    st.rep.clear();
                    1
                }
                KRX_EV_KEY => {
                    if ev.payload == key::STATE_RELEASED {
                        st.rep.clear();
                        if ev.key == key::EXIT && st.exit_armed != 0 {
                            st.exit_armed = 0;
                            return finish(api, st, false);
                        }
                        return 0;
                    }
                    if ev.payload != key::STATE_PRESSED {
                        return 0;
                    }
                    if ev.key == key::EXIT {
                        st.exit_armed = 1;
                        return 1;
                    }
                    if ev.key == key::MENU {
                        return finish(api, st, true);
                    }
                    if step_nav(st, ev.key) {
                        st.rep.arm(api, ev.key);
                        return 1;
                    }
                    1
                }
                _ => 0,
            }
        }
        KRX_OP_RENDER => call_paged(api, 0, st, 0),
        _ => 0,
    }
}

krx_entry!(app_entry);
