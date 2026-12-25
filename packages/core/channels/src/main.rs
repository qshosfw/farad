//! Farad Core Channels & Zones Manager (`/apps/channels.pkg`, `P1 v2` Paged).
//! Direct $O(1)$ Flash Streaming over canonical `64 B` `CHAN` & `32 B` `ZONE` tables (`0 B` heap).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_RENDER, KRX_OP_START,
    KrxApiTable, KrxEvent, key, krx_entry, util::call_paged,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<ChState> = core::mem::MaybeUninit::uninit();

#[inline(always)]
fn st_mut() -> &'static mut ChState {
    unsafe { &mut *(*core::ptr::addr_of_mut!(STATE)).as_mut_ptr() }
}

#[inline(never)]
fn run_root(api: &KrxApiTable, st: &mut ChState, blk: u8, cmd: u8, arg: u8) -> u32 {
    st.op_arg = arg;
    let mut rc = call_paged(api, blk, st, cmd);
    let mut guard = 0u8;
    while st.q_head != st.q_tail && guard < 8 {
        let item = st.q[(st.q_head & 7) as usize];
        st.q_head = (st.q_head + 1) & 7;
        st.op_arg = item[2];
        let sub_rc = call_paged(api, item[0], st, item[1]);
        if sub_rc != 0 {
            rc |= 1;
        }
        guard += 1;
    }
    rc
}

#[inline(always)]
fn view_page(v: u8) -> u8 {
    match v {
        VIEW_EDIT => PAGE_EDIT,
        VIEW_ZONES => PAGE_ZONES,
        _ => PAGE_LIST,
    }
}

fn app_entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let st = st_mut();
    match op {
        KRX_OP_START => {
            st.q_head = 0;
            st.q_tail = 0;
            st.view = VIEW_LIST;
            st.exit_swallow = 0;
            st.hold_dir = 0;
            let sa = arg as usize;
            let _ = run_root(api, st, PAGE_IO, CMD_IO_SCAN, 0);
            if sa == 2 {
                let _ = run_root(api, st, PAGE_IO, CMD_IO_ADD_VFO, 0);
            }
            1
        }
        KRX_OP_EVENT if !arg.is_null() => {
            let ev = unsafe { &*(arg as *const KrxEvent) };
            match ev.kind {
                KRX_EV_TICK => {
                    st.tick_div = st.tick_div.wrapping_add(1);
                    if st.hold_dir != 0 && (st.tick_div & 1) == 0 {
                        return run_root(api, st, view_page(st.view), CMD_KEY, st.hold_key & 0x3F);
                    }
                    0
                }
                KRX_EV_ENCODER => {
                    let d = ev.payload as i32;
                    if d == 0 { return 0; }
                    let k = if d > 0 { key::DOWN } else { key::UP };
                    run_root(api, st, view_page(st.view), CMD_KEY, k & 0x3F)
                }
                KRX_EV_KEY => {
                    let k = ev.key;
                    let state = ev.payload;
                    if k == key::EXIT && st.exit_swallow != 0 {
                        if state == key::STATE_RELEASED { st.exit_swallow = 0; }
                        return 1;
                    }
                    if state == key::STATE_RELEASED {
                        st.hold_dir = 0;
                        st.hold_key = 0;
                        return 0;
                    }
                    let packed = (k & 0x3F) | ((state as u8) << 6);
                    run_root(api, st, view_page(st.view), CMD_KEY, packed)
                }
                _ => 0,
            }
        }
        KRX_OP_RENDER => run_root(api, st, view_page(st.view), CMD_RENDER, 0),
        _ => 0,
    }
}

krx_entry!(app_entry);
