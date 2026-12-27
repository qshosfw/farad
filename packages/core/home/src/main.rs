//! Farad Animated Home Shell (`/apps/home.pkg`, P1 Paged Root Router).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_SHEET_SELECTED, Op,
    krx_entry, prop, sub,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<State> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn call_block(api: &KrxApiTable, blk: usize, cmd: u32, st: *const State) -> u32 {
    let addr = api.call_op(Op::ProcExec, sub::proc_exec::PAGED_FAULT as usize, blk, 0);
    if addr != 0 {
        let f: extern "C" fn(u32, &KrxApiTable, *const ()) -> u32 =
            unsafe { core::mem::transmute(addr) };
        f(cmd, api, st as *const ())
    } else {
        0
    }
}

fn sync_config(api: &KrxApiTable, st: &mut State) {
    call_block(api, BLK_SETTINGS, 0x21, st as *const State);
}

fn sync_window(api: &KrxApiTable, st: &mut State) {
    if call_block(api, BLK_SETTINGS, 0x22, st as *const State) != 0 {
        call_block(api, BLK_SCAN, CMD_SCAN_WIN, st as *const State);
    }
}

fn target_sel_rect(st: &State) -> (i16, i16, i16) {
    if st.active_view == VIEW_LIST {
        let row = st.sel.saturating_sub(st.top).min(3) as i16;
        (2 << 4, (9 + row * 13) << 4, 122 << 4)
    } else {
        let (gx, gy, gw) = grid_tile_rect(st, st.sel);
        (gx << 4, gy << 4, gw << 4)
    }
}

fn snap_anim(api: &KrxApiTable, st: &mut State) {
    call_block(api, BLK_LIST, 0x23, st as *const State);
}

fn tick_animations(api: &KrxApiTable, st: &mut State, dt_ms: u16) -> u32 {
    st.tick = st.tick.wrapping_add(1);
    let mut animating = false;
    let anim = effective_anim(st);

    if st.held_key != 0 {
        let dt = dt_ms.max(16);
        if st.repeat_ms > dt {
            st.repeat_ms -= dt;
        } else {
            let k = st.held_key - 1;
            let cmd = CMD_OPS_KEY
                | ((k as u32) << 8)
                | ((kern_sdk::key::STATE_PRESSED as u32) << 16)
                | (1 << 24);
            let _ = call_block(api, BLK_OPS, cmd, st as *const State);
            sync_window(api, st);
            update_status_bar(api, st);
            let ri = api.prop_get(prop::REPEAT_RATE).min(3) as usize;
            st.repeat_ms = unsafe { *prop::options::REPEAT_RATE_MS.get_unchecked(ri) } as u16;
        }
        animating = true;
    }

    if (st.tick & 7) == 0 {
        let rf = u8::from(api.prop_get(prop::RF_CARRIER) != 0);
        if rf != st.rf_active {
            st.rf_active = rf;
            animating = true;
        }
    }
    if st.intro_prog < 16 {
        st.intro_prog = st.intro_prog.saturating_add(4).min(16);
        animating = true;
    }

    if st.active_view == VIEW_SETTINGS {
        let d = st.set_target_y - st.set_scroll_y;
        if d != 0 {
            st.set_scroll_y += if d > 0 { (d + 1) >> 1 } else { (d - 1) >> 1 };
            animating = true;
        }
    } else if st.active_view == VIEW_LIST {
        let ld = st.list_target_y - st.list_scroll_y;
        if ld != 0 {
            if anim == 0 {
                st.list_scroll_y = st.list_target_y;
            } else {
                st.list_scroll_y += if ld > 0 { (ld + 1) >> 1 } else { (ld - 1) >> 1 };
                animating = true;
            }
        }
    } else {
        let (tx, ty, tw) = target_sel_rect(st);
        let nx = ease_q4(st.sel_x_q4, tx, anim);
        let ny = ease_q4(st.sel_y_q4, ty, anim);
        let nw = ease_q4(st.sel_w_q4, tw, anim);
        if nx != st.sel_x_q4 || ny != st.sel_y_q4 || nw != st.sel_w_q4 {
            st.sel_x_q4 = nx;
            st.sel_y_q4 = ny;
            st.sel_w_q4 = nw;
            animating = true;
        }
        if st.page_slide_q4 != 0 {
            st.page_slide_q4 = ease_q4(st.page_slide_q4, 0, anim);
            animating = true;
        }
    }

    let tgt_dy = if st.drawer_open != 0 {
        DRAWER_OPEN_Y
    } else {
        DRAWER_HIDDEN_Y
    };
    let ndy = ease_q4(st.drawer_y_q4, tgt_dy, anim);
    if ndy != st.drawer_y_q4 {
        st.drawer_y_q4 = ndy;
        animating = true;
    }
    let tgt_dp = (st.drawer_top as i16) * 10;
    let dpd = tgt_dp - st.drawer_pill_q4;
    if dpd != 0 {
        st.drawer_pill_q4 = if anim == 0 {
            tgt_dp
        } else {
            st.drawer_pill_q4 + if dpd > 0 { (dpd + 1) >> 1 } else { (dpd - 1) >> 1 }
        };
        animating = true;
    }

    if animating
        || (anim != 0 && st.cfg.icon_bob != 0 && (st.tick & 15) == 0 && st.active_view != VIEW_LIST)
    {
        1
    } else {
        0
    }
}

fn update_status_bar(api: &KrxApiTable, st: &State) {
    call_block(api, BLK_HOOKS, 0x20, st as *const State);
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(*core::ptr::addr_of_mut!(STATE)).as_mut_ptr() };
    match op {
        KRX_OP_START => {
            kern_sdk::util::fill_bytes(
                unsafe {
                    core::slice::from_raw_parts_mut(
                        st as *mut State as *mut u8,
                        core::mem::size_of::<State>(),
                    )
                },
                0,
            );
            sync_config(api, st);
            call_block(api, BLK_HOOKS, CMD_SET_LOAD, st as *const State);
            st.dirty_scan = 1;
            st.drawer_y_q4 = DRAWER_HIDDEN_Y;
            if ((param as usize) & 0xFF) == 1 {
                st.launched_from_hook = 1;
                st.active_view = VIEW_SETTINGS;
                st.prev_view = st.cfg.view_mode.min(VIEW_CARDS);
            } else {
                st.launched_from_hook = 0;
                st.active_view = st.cfg.view_mode.min(VIEW_CARDS);
                st.prev_view = st.active_view;
            }
            st.intro_prog = if effective_anim(st) != 0 { 0 } else { 16 };
            let saved_nav = api.prop_get32(prop::HOME_NAV);
            st.sel = (saved_nav & 0xFFFF) as u16;
            st.top = (saved_nav >> 16) as u16;
            // Populate `st.total_apps` before `sync_window` clamps and saves `HOME_NAV`;
            // otherwise `total_len` is 3 and any app at index >= 3 gets clamped to 2.
            call_block(api, BLK_SCAN, CMD_SCAN_WIN, st as *const State);
            sync_window(api, st);
            snap_anim(api, st);
            st.list_scroll_y = st.list_target_y;
            st.last_page = grid_page_of(st.sel, st.cfg.grid_density);
            update_status_bar(api, st);
            0
        }
        KRX_OP_EVENT => {
            let ev = unsafe { &*(param as *const KrxEvent) };
            match ev.kind {
                KRX_EV_KEY => {
                    let cmd = CMD_OPS_KEY | ((ev.key as u32) << 8) | ((ev.payload & 0xFF) << 16);
                    let rc = call_block(api, BLK_OPS, cmd, st as *const State);
                    if (rc & 2) != 0 {
                        let sr = call_block(api, BLK_SETTINGS, CMD_SET_ACT, st as *const State);
                        if sr == 2 {
                            call_block(api, BLK_HOOKS, CMD_SET_SAVE, st as *const State);
                        } else if sr == 3 {
                            call_block(api, BLK_HOOKS, CMD_SET_RESET, st as *const State);
                        }
                        sync_config(api, st);
                    } else if (rc & 4) != 0 {
                        let dir = (rc >> 8) & 3;
                        let dr = call_block(
                            api,
                            BLK_DRAWER,
                            CMD_DRAWER_ACT | (dir << 8),
                            st as *const State,
                        );
                        if dr == 2 {
                            st.drawer_open = 0;
                            st.prev_view = st.active_view;
                            st.active_view = VIEW_SETTINGS;
                        }
                        sync_config(api, st);
                    }
                    if (rc & 1) != 0 {
                        sync_window(api, st);
                        if (rc & 8) != 0 {
                            snap_anim(api, st);
                        }
                        update_status_bar(api, st);
                        1
                    } else {
                        0
                    }
                }
                KRX_EV_ENCODER => {
                    let raw = (ev.payload as i32).clamp(-6, 6);
                    if raw != 0 {
                        let cmd = CMD_OPS_ENC | (((raw as i8) as u8 as u32) << 8);
                        let _ = call_block(api, BLK_OPS, cmd, st as *const State);
                        sync_window(api, st);
                        update_status_bar(api, st);
                        1
                    } else {
                        0
                    }
                }
                KRX_EV_MODAL => {
                    if (ev.payload & 0xFF) as u8 == MODAL_RESULT_SHEET_SELECTED {
                        let packed = ((ev.key as u32) << 8) | (((ev.payload >> 8) & 0xFF) << 16);
                        if call_block(
                            api,
                            BLK_SETTINGS,
                            CMD_SET_SHEET | packed,
                            st as *const State,
                        ) == 2
                        {
                            call_block(api, BLK_HOOKS, CMD_SET_SAVE, st as *const State);
                        }
                        st.prev_view = st.cfg.view_mode.min(VIEW_CARDS);
                        sync_config(api, st);
                        sync_window(api, st);
                        update_status_bar(api, st);
                    }
                    // Always consume modal dismissal so EXIT never cascades out of Home
                    1
                }
                KRX_EV_TICK => tick_animations(api, st, ev.payload as u16),
                _ => 0,
            }
        }
        KRX_OP_RENDER => {
            let blk = match st.active_view {
                VIEW_LIST => BLK_LIST,
                VIEW_CARDS => BLK_SPOTLIGHT,
                VIEW_SETTINGS => BLK_SETTINGS,
                _ => BLK_GRID,
            };
            call_block(
                api,
                blk,
                if blk == BLK_SETTINGS {
                    CMD_SET_RENDER
                } else {
                    CMD_RENDER
                },
                st as *const State,
            );
            if st.active_view != VIEW_SETTINGS
                && (st.drawer_open != 0 || st.drawer_y_q4 < DRAWER_HIDDEN_Y)
            {
                call_block(api, BLK_DRAWER, CMD_DRAWER_RENDER, st as *const State);
            }
            0
        }
        KRX_OP_EXIT => {
            let _ = api.prop_set32(prop::HOME_NAV, (st.sel as u32) | ((st.top as u32) << 16));
            0
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
