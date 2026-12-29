//! Farad Animated Home Shell (`/apps/home.pkg`, P1 Paged Root Router).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, MODAL_RESULT_SHEET_SELECTED, Op, key,
    krx_entry, prop, sub,
};
use shared::*;

#[inline(always)]
fn is_nav_key(k: u8) -> bool {
    matches!(
        k,
        key::UP | key::DOWN | key::KEY2 | key::KEY8 | key::KEY4 | key::KEY6 | key::KEY7 | key::KEY9
    )
}

static mut STATE: core::mem::MaybeUninit<State> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn call_block(api: &KrxApiTable, blk: usize, cmd: u32, st: *const State) -> u32 {
    let addr = api.call_op(Op::ProcExec, sub::proc_exec::PAGED_FAULT as usize, blk, 0);
    if addr != 0 && (addr & 0xFFFF_F000) != 0xFFFF_F000 {
        let f: extern "C" fn(u32, &KrxApiTable, *const ()) -> u32 =
            unsafe { core::mem::transmute(addr) };
        f(cmd, api, st as *const ())
    } else {
        0
    }
}

fn sync_config(api: &KrxApiTable, st: &mut State) {
    st.show_nums = u8::from(api.prop_get(prop::SHOW_NUMBERS) != 0);
    st.show_labels = u8::from(api.prop_get(prop::SHOW_LABELS) != 0);
    st.nav_layout = api.prop_get(prop::NAV_LAYOUT);
    st.ui_anim = api.prop_get(prop::UI_ANIMATIONS);
}

#[inline(always)]
fn visible_app_lo(st: &State) -> (u16, u16) {
    match st.active_view {
        VIEW_LIST => (st.top, 4),
        VIEW_CARDS => (st.sel.saturating_sub(1), 3),
        _ => {
            let per_page = grid_per_page(st.cfg.grid_density);
            (grid_page_of(st.sel, st.cfg.grid_density) * per_page, per_page)
        }
    }
}

fn sync_window(api: &KrxApiTable, st: &mut State) {
    let total = total_len(st);
    if st.sel >= total {
        st.sel = total.saturating_sub(1);
    }
    if st.sel < st.top {
        st.top = st.sel;
    } else if st.sel >= st.top + 4 {
        st.top = st.sel - 3;
    }
    let max_top = total.saturating_sub(4);
    if st.top > max_top {
        st.top = max_top;
    }
    st.list_target_y = (st.top as i16) * 13;
    if effective_anim(st) == 0 {
        st.list_scroll_y = st.list_target_y;
    }
    let _ = api.prop_set32(prop::HOME_NAV, (st.sel as u32) | ((st.top as u32) << 16));
    let (app_lo, vis_len) = visible_app_lo(st);
    let win_end = st.win_start.saturating_add(st.win_len as u16);
    let need_end = app_lo.saturating_add(vis_len).min(st.total_apps);
    if st.dirty_scan != 0
        || (st.total_apps > MAX_WIN as u16 && (app_lo < st.win_start || need_end > win_end))
    {
        let max_start = st.total_apps.saturating_sub(MAX_WIN as u16);
        let slack = (MAX_WIN as u16).saturating_sub(vis_len);
        st.win_start = if st.dirty_scan != 0 {
            app_lo.saturating_sub(slack >> 1).min(max_start)
        } else if app_lo < st.win_start {
            // Scrolling UP: place cache slack above `app_lo` so upward scrolling is flash-free
            app_lo.saturating_sub(slack).min(max_start)
        } else {
            // Scrolling DOWN: place cache slack below `app_lo`
            app_lo.min(max_start)
        };
        call_block(api, BLK_SCAN, CMD_SCAN_WIN, st as *const State);
        call_block(api, BLK_HOOKS, CMD_REFRESH_BADGES, st as *const State);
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

fn snap_anim(st: &mut State) {
    let (tx, ty, tw) = target_sel_rect(st);
    st.sel_x_q4 = tx;
    st.sel_y_q4 = ty;
    st.sel_w_q4 = tw;
    st.list_target_y = (st.top as i16) * 13;
    st.list_scroll_y = st.list_target_y;
    st.page_slide_q4 = 0;
    st.drawer_y_q4 = if st.drawer_open != 0 {
        DRAWER_OPEN_Y
    } else {
        DRAWER_HIDDEN_Y
    };
    st.drawer_pill_q4 = (st.drawer_top as i16) * 10;
}

fn tick_animations(api: &KrxApiTable, st: &mut State, dt_ms: u16) -> u32 {
    st.tick = st.tick.wrapping_add(1);
    let mut animating = false;
    let anim = effective_anim(st);

    if st.held_key != 0 {
        let dt = dt_ms.clamp(16, 50);
        if st.repeat_ms > dt {
            st.repeat_ms -= dt;
        } else {
            let k = st.held_key - 1;
            let cmd = CMD_OPS_KEY
                | ((k as u32) << 8)
                | ((key::STATE_PRESSED as u32) << 16)
                | (1 << 24);
            let _ = call_block(api, BLK_OPS, cmd, st as *const State);
            sync_window(api, st);
            update_status_bar(api, st);
            let ri = api.prop_get(prop::REPEAT_RATE).min(3) as usize;
            st.repeat_ms = (unsafe { *prop::options::REPEAT_RATE_MS.get_unchecked(ri) } as u16).max(90);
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
    if (st.tick & 15) == 0
        && call_block(api, BLK_HOOKS, CMD_REFRESH_BADGES, st as *const State) != 0
    {
        animating = true;
    }
    if st.intro_prog < 16 {
        st.intro_prog = st.intro_prog.saturating_add(4).min(16);
        animating = true;
    }

    if st.active_view == VIEW_SETTINGS {
        let d = st.set_target_y - st.set_scroll_y;
        if d != 0 {
            if d.abs() > 52 {
                st.set_scroll_y = st.set_target_y;
            } else {
                st.set_scroll_y += if d > 0 { (d + 3) >> 2 } else { (d - 3) >> 2 };
            }
            animating = true;
        }
    } else if st.active_view == VIEW_LIST {
        let ld = st.list_target_y - st.list_scroll_y;
        if ld != 0 {
            if anim == 0 || ld.abs() > 52 {
                st.list_scroll_y = st.list_target_y;
            } else {
                st.list_scroll_y += if ld > 0 { (ld + 3) >> 2 } else { (ld - 3) >> 2 };
            }
            animating = true;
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

#[inline(never)]
fn update_status_bar(api: &KrxApiTable, st: &State) {
    let mut sb = [0u8; 64];
    sb[0] = kern_sdk::KRX_STATUS_VISIBLE
        | kern_sdk::KRX_STATUS_DIVIDER
        | kern_sdk::KRX_STATUS_CUSTOM_TITLE;
    if st.active_view == VIEW_SETTINGS {
        let _ = copy_bytes(&mut sb, 12, b"Home Settings");
        unsafe { api.set_status_bar(&*(sb.as_ptr() as *const kern_sdk::KrxStatusBar)) };
        return;
    }
    let prefix: &[u8] = if st.drawer_open != 0 {
        b"Quick Controls"
    } else {
        b"Home "
    };
    let mut p = copy_bytes(&mut sb, 12, prefix);
    if st.drawer_open == 0 {
        let total = total_len(st);
        let d = st.cfg.grid_density;
        let per = grid_per_page(d);
        let (a, b) = if st.active_view != VIEW_GRID {
            (st.sel + 1, total)
        } else {
            (
                grid_page_of(st.sel, d) + 1,
                grid_page_of(total + per - 1, d).max(1),
            )
        };
        let mut v = a.min(999);
        let mut pass = 0u8;
        unsafe {
            let sp = sb.as_mut_ptr();
            while pass < 2 {
                let (q, r) = kern_sdk::div_rem_10_u16(v);
                let (h, t) = kern_sdk::div_rem_10_u16(q);
                if h > 0 {
                    *sp.add(p) = b'0' + (h as u8);
                    p += 1;
                }
                if h > 0 || t > 0 {
                    *sp.add(p) = b'0' + t;
                    p += 1;
                }
                *sp.add(p) = b'0' + r;
                p += 1;
                if pass == 0 {
                    *sp.add(p) = b'/';
                    p += 1;
                    v = b.min(999);
                }
                pass += 1;
            }
        }
    }
    unsafe { api.set_status_bar(&*(sb.as_ptr() as *const kern_sdk::KrxStatusBar)) };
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
            // Pre-aim `win_start` to the saved page so `BLK_SCAN` hydrates the right window in
            // one pass (zero duplicate `/apps/` scan when returning to Page 2+).
            st.win_start = visible_app_lo(st).0;
            call_block(api, BLK_SCAN, CMD_SCAN_WIN, st as *const State);
            call_block(api, BLK_HOOKS, CMD_REFRESH_BADGES, st as *const State);
            sync_window(api, st);
            snap_anim(st);
            st.last_page = grid_page_of(st.sel, st.cfg.grid_density);
            update_status_bar(api, st);
            0
        }
        KRX_OP_EVENT => {
            let ev = unsafe { &*(param as *const KrxEvent) };
            match ev.kind {
                KRX_EV_KEY => {
                    let k = ev.key;
                    let kst = (ev.payload & 0xFF) as u32;
                    // Fast zero-fault path: clear repeat on RELEASE and avoid faulting BLK_OPS
                    // unless launching a pressed MENU/KEY5 or handling EXIT.
                    if kst == key::STATE_RELEASED {
                        if st.held_key == k + 1 {
                            st.held_key = 0;
                        }
                        if st.pressed == 0 && k != key::EXIT {
                            return 0;
                        }
                    } else if kst == key::STATE_HELD {
                        if is_nav_key(k) {
                            // Only arm auto-repeat after genuine hardware hold_delay_ms (STATE_HELD),
                            // so light taps NEVER trigger runaway scrolling!
                            st.held_key = k + 1;
                            st.repeat_ms = 0;
                            return 1;
                        }
                    } else if kst == key::STATE_PRESSED {
                        st.held_key = 0;
                    }

                    let cmd = CMD_OPS_KEY | ((k as u32) << 8) | (kst << 16);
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
                    if st.drawer_open != 0 && st.hooks_loaded == 0 {
                        call_block(api, BLK_HOOKS, CMD_SCAN_HOOKS, st as *const State);
                    }
                    if (rc & 1) != 0 {
                        sync_window(api, st);
                        if (rc & 8) != 0 {
                            snap_anim(st);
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
                    st.held_key = 0;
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
            if st.active_view != VIEW_SETTINGS {
                if st.intro_prog < 16 && st.cfg.page_trans != 2 {
                    api.fill_rect_dither(0, 8, 128, 56, 16u8.saturating_sub(st.intro_prog) >> 1);
                }
                if st.drawer_open != 0 || st.drawer_y_q4 < DRAWER_HIDDEN_Y {
                    call_block(api, BLK_DRAWER, CMD_DRAWER_RENDER, st as *const State);
                }
            }
            0
        }
        KRX_OP_EXIT => {
            st.held_key = 0;
            let _ = api.prop_set32(prop::HOME_NAV, (st.sel as u32) | ((st.top as u32) << 16));
            0
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
