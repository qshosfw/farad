//! Farad Flagship Channels, Wizard, Zones, Band Presets & Scan Hits App (`/apps/channels.pkg`).
//! Root Hub navigation, Focus-Expand List with fast hold-scroll, Hero Carousel, 5-Step Wizard,
//! Live Search, On-Radio Batch Filter, and live `os.iconpicker` `.icn` symbol streaming.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_RENDER,
    KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_CONFIRMED, MODAL_RESULT_SHEET_SELECTED,
    key, krx_entry, prop, util::call_paged,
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
        if sub_rc != 0 { rc |= 1; }
        guard += 1;
    }
    rc
}

#[inline(always)]
fn view_page(st: &ChState, cmd: u8) -> u8 {
    const MAP: [u8; 20] = [
        PAGE_ROOT, PAGE_LIST, PAGE_ZONES, PAGE_BANDS, PAGE_HITS,
        PAGE_EDIT, PAGE_ICONS, PAGE_WIZARD, PAGE_FREQ, PAGE_TONE,
        PAGE_ROOT, PAGE_LIST_CTRL, PAGE_ZONES, PAGE_BANDS, PAGE_HITS,
        PAGE_EDIT_CTRL, PAGE_ICONS, PAGE_WIZARD_CTRL, PAGE_FREQ_CTRL, PAGE_TONE,
    ];
    let i = (st.view as usize).min(9) + if cmd == CMD_KEY { 10 } else { 0 };
    unsafe { *MAP.get_unchecked(i) }
}

#[inline(never)]
fn dispatch_key(api: &KrxApiTable, st: &mut ChState, packed: u8) -> u32 {
    run_root(api, st, view_page(st, CMD_KEY), CMD_KEY, packed)
}

#[inline(never)]
fn handle_modal(api: &KrxApiTable, st: &mut ChState, ev: &KrxEvent) -> u32 {
    let tag = ev.key;
    let res = ev.flags;
    let pay = ev.payload as u8;
    if res == MODAL_RESULT_SHEET_SELECTED {
        let (blk, cmd, arg) = match tag {
            MODAL_ACTIONS => (PAGE_ACTIONS, CMD_SUB_ACTION, pay),
            MODAL_MANAGE => (PAGE_ACTIONS, CMD_SUB_ACTION, 0x80 | pay),
            MODAL_FILTER => (PAGE_LIST_CTRL, CMD_SUB_ACTION, pay),
            MODAL_BATCH => (PAGE_OPS, CMD_OPS_BATCH, pay),
            t if t >= MODAL_PICK_OFFSET => (PAGE_PICKER, 1, ((t - MODAL_PICK_OFFSET) << 4) | (pay & 15)),
            _ => return 1,
        };
        return run_root(api, st, blk, cmd, arg);
    }
    if res == MODAL_RESULT_CONFIRMED {
        if tag == MODAL_DEL_CONFIRM {
            st.view = VIEW_LIST; api.set_status_title(b"Channels");
            let _ = run_root(api, st, PAGE_IO, CMD_IO_LOAD_CUR, 0);
            return run_root(api, st, PAGE_OPS, CMD_OPS_DELETE, 0);
        }
        if tag == MODAL_HITS_CLEAR {
            return run_root(api, st, PAGE_HITS, CMD_SUB_ACTION, 0);
        }
    }
    1
}

fn app_entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let st = st_mut();
    match op {
        KRX_OP_START => {
            let _ = run_root(api, st, PAGE_IO, CMD_IO_SCAN, 0);
            let restored = run_root(api, st, PAGE_ICON_IPC, 3, 0) | run_root(api, st, PAGE_TEXT_IPC, 3, 0);
            if restored == 0 && arg as usize == 2 {
                st.view = VIEW_WIZARD; st.slide_q4 = 12;
                let _ = run_root(api, st, PAGE_WIZARD_CTRL, CMD_SUB_ACTION, 0);
                api.set_status_title(b"New Channel");
            } else if restored == 0 {
                api.set_status_title(b"Memories");
            }
            1
        }
        KRX_OP_EVENT if !arg.is_null() => {
            let ev = unsafe { &*(arg as *const KrxEvent) };
            match ev.kind {
                KRX_EV_MODAL => {
                    st.hold_dir = 0; st.hold_key = 0; st.menu_latch = 0;
                    handle_modal(api, st, ev)
                }
                KRX_EV_TICK => {
                    let mut dirty = 0u32;
                    let anim = api.prop_get(prop::UI_ANIMATIONS) != 0;
                    if st.slide_q4 != 0 {
                        if !anim {
                            st.slide_q4 = 0;
                        } else {
                            let s = st.slide_q4;
                            st.slide_q4 -= if s > 0 { (s + 3) >> 2 } else { (s - 3) >> 2 };
                        }
                        dirty = 1;
                    }
                    let dy = st.target_y - st.cur_y;
                    if dy != 0 {
                        if !anim || dy.abs() > 52 {
                            st.cur_y = st.target_y;
                        } else {
                            st.cur_y += if dy > 0 { (dy + 3) >> 2 } else { (dy - 3) >> 2 };
                        }
                        dirty = 1;
                    }
                    if st.hold_dir != 0 {
                        let dt = (ev.payload as u16).max(16);
                        if st.tick_div > dt {
                            st.tick_div -= dt;
                        } else {
                            let ri = api.prop_get(prop::REPEAT_RATE).min(3) as usize;
                            let mut ms = (unsafe { *prop::options::REPEAT_RATE_MS.get_unchecked(ri) } as u16).max(70);
                            if api.prop_get(prop::FAST_SCROLL) != 0 && st.hold_dir >= 5 {
                                ms = (ms >> 1).max(50);
                            }
                            st.tick_div = ms;
                            if st.hold_dir < 8 { st.hold_dir += 1; }
                            let _ = dispatch_key(api, st, st.hold_key & 0x3F);
                            dirty = 1;
                        }
                    }
                    dirty
                }
                KRX_EV_ENCODER => {
                    let d = ev.payload as i32;
                    if d == 0 { return 0; }
                    let flip = api.prop_get(prop::NAV_LAYOUT) != 0;
                    let k = if (d > 0) ^ flip { key::DOWN } else { key::UP };
                    let prev_hold = st.hold_dir;
                    st.hold_dir = 1;
                    let _ = dispatch_key(api, st, k & 0x3F);
                    st.hold_dir = prev_hold;
                    1
                }
                KRX_EV_KEY => {
                    let k = ev.key;
                    let state = ev.payload;
                    if k == key::EXIT && st.exit_swallow != 0 {
                        if state == key::STATE_RELEASED { st.exit_swallow = 0; }
                        return 1;
                    }
                    if state == key::STATE_RELEASED {
                        let was_hold = st.hold_dir != 0;
                        st.hold_dir = 0; st.hold_key = 0;
                        if k == key::MENU && st.view == VIEW_LIST {
                            let packed = (k & 0x3F) | ((state as u8) << 6);
                            return run_root(api, st, PAGE_LIST_CTRL, CMD_KEY, packed);
                        }
                        st.menu_latch = 0;
                        return u32::from(was_hold);
                    }
                    if state == key::STATE_HELD
                        && (k == key::UP
                            || k == key::DOWN
                            || (st.view >= VIEW_ZONES && (k == key::KEY2 || k == key::KEY8)))
                    {
                        st.hold_key = k;
                        st.hold_dir = 1;
                        st.tick_div = 90;
                        return dispatch_key(api, st, k & 0x3F);
                    }
                    let packed = (k & 0x3F) | ((state as u8) << 6);
                    dispatch_key(api, st, packed)
                }
                _ => 0,
            }
        }
        KRX_OP_RENDER => {
            api.clear();
            let rc = run_root(api, st, view_page(st, CMD_RENDER), CMD_RENDER, 0);
            if st.slide_q4 != 0 {
                api.scroll_x(st.slide_q4 as i8, 0);
            }
            rc
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
