//! Farad Flagship Channels, Wizard, Zones, Band Presets & Scan Hits App (`/apps/channels.pkg`).
//! Root Hub navigation, Focus-Expand List with fast hold-scroll, Hero Carousel, 5-Step Wizard,
//! Live Search, On-Radio Batch Filter, and live `os.iconpicker` `.icn` symbol streaming.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_RENDER,
    KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_CONFIRMED, MODAL_RESULT_NUMBER_DONE,
    MODAL_RESULT_SHEET_SELECTED, MODAL_RESULT_TEXT_DONE, key, krx_entry, util::call_paged,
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
    match st.view {
        VIEW_HUB => PAGE_ROOT,
        VIEW_ZONES => PAGE_ZONES,
        VIEW_BANDS => PAGE_BANDS,
        VIEW_HITS => PAGE_HITS,
        VIEW_WIZARD if cmd == CMD_KEY => PAGE_WIZARD_CTRL,
        VIEW_WIZARD => PAGE_WIZARD,
        VIEW_EDIT if cmd == CMD_KEY => PAGE_EDIT_CTRL,
        VIEW_EDIT => PAGE_EDIT,
        VIEW_ICONS => PAGE_ICONS,
        _ if cmd == CMD_KEY => PAGE_LIST_CTRL,
        _ => PAGE_LIST,
    }
}

#[inline(never)]
fn handle_modal(api: &KrxApiTable, st: &mut ChState, ev: &KrxEvent) -> u32 {
    let tag = ev.key;
    let res = ev.flags;
    match tag {
        MODAL_ACTIONS if res == MODAL_RESULT_SHEET_SELECTED => {
            run_root(api, st, PAGE_ACTIONS, CMD_SUB_ACTION, ev.payload as u8)
        }
        MODAL_FILTER if res == MODAL_RESULT_SHEET_SELECTED => {
            run_root(api, st, PAGE_LIST_CTRL, CMD_SUB_ACTION, ev.payload as u8)
        }
        MODAL_BATCH if res == MODAL_RESULT_SHEET_SELECTED => {
            run_root(api, st, PAGE_OPS, CMD_OPS_BATCH, ev.payload as u8)
        }
        MODAL_DEL_CONFIRM if res == MODAL_RESULT_CONFIRMED => {
            st.view = VIEW_LIST; api.set_status_title(b"Channels");
            let _ = run_root(api, st, PAGE_IO, CMD_IO_LOAD_CUR, 0);
            run_root(api, st, PAGE_OPS, CMD_OPS_DELETE, 0)
        }
        MODAL_HITS_CLEAR if res == MODAL_RESULT_CONFIRMED => {
            run_root(api, st, PAGE_HITS, CMD_SUB_ACTION, 0)
        }
        MODAL_RENAME_CH if res == MODAL_RESULT_TEXT_DONE => {
            let n = api.get_modal_text(&mut st.modal_buf).min(16);
            let mut i = 0usize;
            while i < 16 { st.cur.name[i] = if i < n { st.modal_buf[i] } else { 0 }; i += 1; }
            st.edit_dirty = 1;
            1
        }
        MODAL_SEARCH if res == MODAL_RESULT_TEXT_DONE => {
            let n = api.get_modal_text(&mut st.search_buf).min(12);
            st.search_len = n as u8;
            st.sel = 0; st.top = 0; st.view = VIEW_LIST;
            api.set_status_title(b"Search");
            run_root(api, st, PAGE_IO, CMD_IO_SCAN, 0)
        }
        MODAL_FREQ_RX if res == MODAL_RESULT_NUMBER_DONE => {
            let khz = ev.payload;
            if khz >= 18_000 && khz <= 1_300_000 {
                let new_rx = khz * 1_000;
                if st.cur.tx_frequency_hz == st.cur.rx_frequency_hz || st.cur.tx_frequency_hz == 0 {
                    st.cur.tx_frequency_hz = new_rx;
                }
                st.cur.rx_frequency_hz = new_rx;
                st.edit_dirty = 1;
            }
            1
        }
        MODAL_JUMP_CH if res == MODAL_RESULT_NUMBER_DONE => {
            st.modal_val = ev.payload;
            run_root(api, st, PAGE_IO, CMD_IO_JUMP, 0)
        }
        MODAL_ADD_ZONE | MODAL_RENAME_ZONE if res == MODAL_RESULT_TEXT_DONE => {
            let n = api.get_modal_text(&mut st.modal_buf).min(12);
            st.modal_len = n as u8;
            if n > 0 {
                let c = if tag == MODAL_ADD_ZONE { CMD_STO_ADD_ZONE } else { CMD_STO_RENAME_ZONE };
                return run_root(api, st, PAGE_STORE, c, 0);
            }
            1
        }
        _ => 1,
    }
}

fn app_entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let st = st_mut();
    match op {
        KRX_OP_START => {
            st.q_head = 0; st.q_tail = 0; st.view = VIEW_HUB; st.layout = LAYOUT_LIST;
            st.hub_sel = 0; st.hub_top = 0; st.filter = FILTER_ALL; st.menu_latch = 0;
            st.search_len = 0; st.exit_swallow = 0; st.hold_dir = 0; st.edit_dirty = 0; st.slide_q4 = 0;
            let _ = run_root(api, st, PAGE_IO, CMD_IO_SCAN, 0);
            let restored = run_root(api, st, PAGE_ICON_IPC, 3, 0) | run_root(api, st, PAGE_EDIT_CTRL, CMD_SUB_ACTION, 0);
            if restored == 0 && arg as usize == 2 {
                st.view = VIEW_WIZARD; st.wiz_step = 0; st.wiz_sub = 0; st.slide_q4 = 20 << 4;
                let _ = run_root(api, st, PAGE_WIZARD_CTRL, CMD_SUB_ACTION, 0);
                api.set_status_title(b"New Channel");
            }
            1
        }
        KRX_OP_EVENT if !arg.is_null() => {
            let ev = unsafe { &*(arg as *const KrxEvent) };
            match ev.kind {
                KRX_EV_MODAL => handle_modal(api, st, ev),
                KRX_EV_TICK => {
                    st.tick_div = st.tick_div.wrapping_add(1);
                    let mut dirty = 0u32;
                    if st.slide_q4 != 0 {
                        st.slide_q4 /= 2;
                        if st.slide_q4.abs() < 4 { st.slide_q4 = 0; }
                        dirty = 1;
                    }
                    if st.view == VIEW_LIST && st.layout == LAYOUT_CARDS && (st.tick_div & 7) == 0 {
                        dirty = 1;
                    }
                    if st.hold_dir != 0 && (st.tick_div & 1) == 0 {
                        return run_root(api, st, view_page(st, CMD_KEY), CMD_KEY, st.hold_key & 0x3F);
                    }
                    dirty
                }
                KRX_EV_ENCODER => {
                    let d = ev.payload as i32;
                    if d == 0 { return 0; }
                    let k = if d > 0 { key::DOWN } else { key::UP };
                    run_root(api, st, view_page(st, CMD_KEY), CMD_KEY, k & 0x3F)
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
                    let packed = (k & 0x3F) | ((state as u8) << 6);
                    run_root(api, st, view_page(st, CMD_KEY), CMD_KEY, packed)
                }
                _ => 0,
            }
        }
        KRX_OP_RENDER => run_root(api, st, view_page(st, CMD_RENDER), CMD_RENDER, 0),
        _ => 0,
    }
}

krx_entry!(app_entry);
