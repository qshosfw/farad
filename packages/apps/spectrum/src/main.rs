//! Farad High-Refresh SDR Spectrum Analyzer, Dithered Waterfall & Baseband Scope (`spectrum.pkg`).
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
fn call_block(api: &KrxApiTable, blk: usize, cmd: u32, st: *mut State) -> u32 {
    let addr = api.call_op(Op::ProcExec, sub::proc_exec::PAGED_FAULT as usize, blk, 0);
    if addr != 0 {
        let f: extern "C" fn(u32, &KrxApiTable, *const ()) -> u32 =
            unsafe { core::mem::transmute(addr) };
        f(cmd, api, st as *const ())
    } else {
        0
    }
}

#[inline(never)]
fn sync_band(api: &KrxApiTable, st: *mut State, cmd: u32) {
    call_block(api, BLK_BAND, cmd, st);
    call_block(api, BLK_CHAN, CMD_BAND_SYNC, st);
}

#[inline(never)]
fn update_status_bar(api: &KrxApiTable, st: *mut State) {
    call_block(api, BLK_STATUS, CMD_STATUS_BAR, st);
}

#[inline(never)]
fn apply_refresh_override(api: &KrxApiTable, st: &State) {
    // Caller-scoped live override: boosts LCD refresh up to 83 Hz for silky FRC ghosting
    // without touching user prefs or slowing down other apps (auto-reverted on exit!).
    if st.cfg.lcd_refresh > 0 {
        let _ = api.prop_set(prop::REFRESH_RATE, st.cfg.lcd_refresh & 3);
    }
}

#[inline(never)]
fn set_view(api: &KrxApiTable, st: &mut State, next_view: u8) {
    let prev = st.active_view;
    st.active_view = next_view.min(VIEW_HITS);
    if st.active_view < VIEW_SETTINGS {
        st.cfg.view_mode = st.active_view;
        st.prev_view = st.active_view;
    }
    if prev == VIEW_SCOPE && st.active_view != VIEW_SCOPE {
        call_block(api, BLK_SCOPE, CMD_SCOPE_STOP, st);
        sync_band(api, st, CMD_BAND_SYNC);
        call_block(api, BLK_SWEEP, CMD_SET_MONITOR, st);
    } else if prev != VIEW_SCOPE && st.active_view == VIEW_SCOPE {
        call_block(api, BLK_SWEEP, CMD_SET_MONITOR | (2 << 8), st);
        call_block(api, BLK_SCOPE, CMD_SCOPE_START, st);
    }
}

#[inline(never)]
fn dispatch_key_cmd(api: &KrxApiTable, st: &mut State, blk: usize, cmd: u32) -> u32 {
    let rc = call_block(api, blk, cmd, st);
    let action = rc >> 8;
    const ACT_TBL: [(u8, u8, u8, u8); 24] = [
        (4, BLK_SWEEP as u8, CMD_SET_MONITOR as u8, 1),
        (5, BLK_SWEEP as u8, CMD_SET_MONITOR as u8, 0),
        (6, BLK_CFG as u8, CMD_SHIFT_CENTER as u8, 1),
        (7, BLK_CFG as u8, CMD_SHIFT_CENTER as u8, 2),
        (8, BLK_MENU as u8, CMD_PEAK_NEXT as u8, 0),
        (9, BLK_STATUS as u8, CMD_LOG_HIT as u8, 0),
        (10, BLK_CFG as u8, CMD_STEP_MENU as u8, 2),
        (11, BLK_CFG as u8, CMD_STEP_MENU as u8, 1),
        (12, BLK_CFG as u8, CMD_STEP_SETTINGS as u8, 2),
        (13, BLK_CFG as u8, CMD_STEP_SETTINGS as u8, 1),
        (18, BLK_HITS as u8, CMD_HITS_ACT as u8, 2),
        (19, BLK_HITS as u8, CMD_HITS_ACT as u8, 1),
        (21, BLK_HITS as u8, CMD_HITS_ACT as u8, 4),
        (22, BLK_SWEEP as u8, CMD_SET_MONITOR as u8, 2),
        (23, BLK_HITS as u8, CMD_HITS_ACT as u8, 5),
        (24, BLK_HITS as u8, CMD_HITS_ACT as u8, 6),
        (25, BLK_HITS as u8, CMD_HITS_ACT as u8, 7),
        (26, BLK_CFG as u8, CMD_MENU_BAND as u8, 0xFF),
        (27, BLK_CFG as u8, CMD_REF_CAPTURE as u8, 0),
        (29, BLK_BAND as u8, CMD_BAND_SYNC as u8, 0),
        (30, BLK_CHAN as u8, CMD_BAND_CUR as u8, 0),
        (31, BLK_BAND as u8, CMD_BAND_SYNC as u8, 1), // Zoom In centered on cursor
        (32, BLK_BAND as u8, CMD_BAND_SYNC as u8, 2), // Zoom Out
        (33, BLK_BAND as u8, CMD_BAND_SYNC as u8, 3), // Cycle Scan Mode (Free/Band/MemCh)
    ];
    let mut handled = false;
    let mut ti = 0usize;
    while ti < ACT_TBL.len() {
        let (aid, blk, op, arg) = ACT_TBL[ti];
        if action == aid as u32 {
            let c = (op as u32) | ((arg as u32) << 8);
            if blk == BLK_BAND as u8 {
                sync_band(api, st, c);
            } else {
                call_block(api, blk as usize, c, st);
            }
            handled = true;
            break;
        }
        ti += 1;
    }
    if !handled {
        match action {
        1 => set_view(api, st, (st.active_view + 1) & 3),
        2 => set_view(api, st, st.prev_view.min(VIEW_SCOPE)),
        3 => set_view(api, st, VIEW_SETTINGS),
        14 | 15 => {
            let dir = if action == 15 { 2u32 } else { 1u32 };
            let prev_v = st.active_view;
            let mr = call_block(api, BLK_CFG, CMD_MENU_ACT | (dir << 8), st);
            if mr == 3 || mr == 6 {
                st.menu_open = 0;
                st.menu_x_q4 = 128 << 4;
                if mr == 3 {
                    st.set_cat = CAT_HUB;
                    st.set_sel = 0;
                    st.set_scroll_y = 0;
                    st.set_target_y = 0;
                    set_view(api, st, VIEW_SETTINGS);
                } else {
                    st.set_target_y = (st.hit_top as i16) * 11;
                    st.set_scroll_y = st.set_target_y;
                    set_view(api, st, VIEW_HITS);
                }
            } else if mr == 4 {
                call_block(api, BLK_STATUS, CMD_LOG_HIT, st);
            } else if mr == 5 {
                call_block(api, BLK_CFG, CMD_REF_CAPTURE, st);
            } else if mr == 7 {
                sync_band(api, st, CMD_BAND_SYNC);
            } else if st.cfg.view_mode != prev_v {
                set_view(api, st, st.cfg.view_mode);
            }
            apply_refresh_override(api, st);
        }
        16 | 17 => {
            let dir = if action == 17 { 2u32 } else { 1u32 };
            let b = if st.set_cat >= CAT_SIGNAL {
                BLK_SHEETS2
            } else {
                BLK_SHEETS
            };
            let sr = call_block(api, b, CMD_SET_ACT | (dir << 8), st);
            if sr == 2 || sr == 3 {
                call_block(
                    api,
                    BLK_IO,
                    if sr == 2 { CMD_MENU_SAVE } else { CMD_SET_RESET },
                    st,
                );
                apply_refresh_override(api, st);
            }
        }
        20 => {
            if call_block(api, BLK_HITS, CMD_HITS_ACT | (3 << 8), st) == 2 {
                set_view(api, st, st.prev_view.min(VIEW_WF));
                call_block(api, BLK_SWEEP, CMD_SET_MONITOR | (1 << 8), st);
            }
        }
        28 => {
            st.set_target_y = (st.hit_top as i16) * 11;
            st.set_scroll_y = st.set_target_y;
            set_view(api, st, VIEW_HITS);
        }
        _ => {}
        }
    }
    if (rc & 1) != 0 {
        update_status_bar(api, st);
        1
    } else {
        0
    }
}

#[inline(never)]
fn on_tick(api: &KrxApiTable, st: &mut State, dt_ms: u16) -> u32 {
    st.tick = st.tick.wrapping_add(1);
    st.frame = st.frame.wrapping_add(1);
    if st.freq_edit != 0 {
        return u32::from((st.frame & 7) == 0);
    }

    let mut repeated = false;
    if st.held_key != 0 {
        let dt = dt_ms.max(1);
        if st.repeat_ms > dt {
            st.repeat_ms -= dt;
        } else {
            let k = st.held_key - 1;
            let cmd = CMD_INPUT_KEY
                | ((k as u32) << 8)
                | ((kern_sdk::key::STATE_PRESSED as u32) << 16)
                | (1 << 24);
            let _ = dispatch_key_cmd(api, st, BLK_INPUT, cmd);
            let ri = api.prop_get(prop::REPEAT_RATE).min(3) as usize;
            let mut ms = unsafe { *prop::options::REPEAT_RATE_MS.get_unchecked(ri) } as u16;
            if api.prop_get(prop::FAST_SCROLL) != 0 && st.sweep_cnt >= 4 {
                ms = (ms >> 1).max(35);
            }
            st.sweep_cnt = st.sweep_cnt.saturating_add(1);
            st.repeat_ms = ms;
            repeated = true;
        }
    }

    if st.active_view == VIEW_SETTINGS || st.active_view == VIEW_HITS {
        let d = st.set_target_y - st.set_scroll_y;
        if d != 0 {
            st.set_scroll_y += if d > 0 { (d + 1) >> 1 } else { (d - 1) >> 1 };
            return 1;
        }
        return u32::from(repeated);
    }

    // Smooth Q4 cursor, hysteresis-gliding tag pill, split-ratio resize & sidebar slide
    let cx_px = (st.cur_bin as i16) * 2 + 1;
    let tgt_cx = cx_px << 4;
    if cx_px > 82 {
        st.pill_side = 1;
    } else if cx_px < 46 {
        st.pill_side = 0;
    }
    let tgt_px = (if st.pill_side != 0 {
        (cx_px - 38).max(2)
    } else {
        (cx_px + 5).min(90)
    }) << 4;
    let tgt_sy = split_target_y(st) << 4;
    let tgt_mx = if st.menu_open == 1 { 46 << 4 } else { 128 << 4 };
    st.cur_x_q4 = ease_q4(st.cur_x_q4, tgt_cx, st.ui_anim);
    st.pill_x_q4 = ease_q4(st.pill_x_q4, tgt_px, st.ui_anim);
    st.split_y_q4 = ease_q4(st.split_y_q4, tgt_sy, st.ui_anim);
    st.menu_x_q4 = ease_q4(st.menu_x_q4, tgt_mx, st.ui_anim);
    let mut dirty =
        repeated || st.menu_x_q4 != tgt_mx || st.cur_x_q4 != tgt_cx || st.pill_x_q4 != tgt_px;

    // Pause RF sweep slice while navigating sidebar or repeating keys so UI stays 0-lag.
    let live = st.frozen == 0 && st.menu_open == 0 && !repeated;
    if live {
        if st.active_view == VIEW_SCOPE {
            dirty |= call_block(api, BLK_SCOPE, CMD_SCOPE_TICK, st) != 0;
        } else if st.monitoring != 0 {
            call_block(api, BLK_SWEEP, CMD_MONITOR_TICK, st);
            dirty |= (st.tick & 1) == 0;
        } else {
            call_block(api, BLK_SWEEP, CMD_SWEEP_SLICE, st);
            dirty |= st.sweep_pos == 0;
        }
    }

    if (st.tick & 15) == 0 && dirty {
        update_status_bar(api, st);
    }
    u32::from(dirty)
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(*core::ptr::addr_of_mut!(STATE)).as_mut_ptr() };
    match op {
        KRX_OP_START => {
            unsafe {
                core::ptr::write_bytes(
                    st as *mut State as *mut u8,
                    0,
                    core::mem::size_of::<State>(),
                );
            }
            call_block(api, BLK_IO, CMD_MENU_LOAD, st);
            sync_band(api, st, CMD_BAND_SYNC);
            apply_refresh_override(api, st);
            let vm = st.cfg.view_mode.min(VIEW_SCOPE);
            st.prev_view = vm;
            if ((param as usize) & 0xFF) == 1 {
                st.launched_from_hook = 1;
                st.active_view = VIEW_SETTINGS;
            } else {
                set_view(api, st, vm);
            }
            update_status_bar(api, st);
            0
        }
        KRX_OP_EVENT => {
            let ev = unsafe { &*(param as *const KrxEvent) };
            match ev.kind {
                KRX_EV_KEY => {
                    let kp = ((ev.key as u32) << 8) | ((ev.payload & 0xFF) << 16);
                    let (blk, op) = if st.freq_edit != 0 {
                        (BLK_FREQ, CMD_FREQ_KEY)
                    } else {
                        (BLK_INPUT, CMD_INPUT_KEY)
                    };
                    dispatch_key_cmd(api, st, blk, op | kp)
                }
                KRX_EV_ENCODER => {
                    let d = (ev.payload as i32).clamp(-4, 4) as i16;
                    if d != 0 {
                        let dir = if d > 0 { 1u32 } else { 2u32 };
                        let steps = d.unsigned_abs();
                        if st.active_view == VIEW_HITS
                            || st.active_view == VIEW_SETTINGS
                            || st.menu_open != 0
                        {
                            let (blk, scmd) = if st.active_view == VIEW_HITS {
                                (BLK_HITS, CMD_HITS_ACT | (dir << 8))
                            } else if st.active_view == VIEW_SETTINGS {
                                (BLK_CFG, CMD_STEP_SETTINGS | (dir << 8))
                            } else {
                                (BLK_CFG, CMD_STEP_MENU | (dir << 8))
                            };
                            for _ in 0..steps {
                                call_block(api, blk, scmd, st);
                            }
                        } else {
                            let k = if st.active_view == VIEW_SCOPE {
                                if d > 0 { kern_sdk::key::UP } else { kern_sdk::key::DOWN }
                            } else if d > 0 {
                                kern_sdk::key::KEY6
                            } else {
                                kern_sdk::key::KEY4
                            };
                            for _ in 0..steps {
                                let _ = dispatch_key_cmd(
                                    api,
                                    st,
                                    BLK_INPUT,
                                    CMD_INPUT_KEY | ((k as u32) << 8),
                                );
                            }
                        }
                        update_status_bar(api, st);
                        1
                    } else {
                        0
                    }
                }
                KRX_EV_MODAL => {
                    st.held_key = 0;
                    let res = (ev.payload & 0xFF) as u8;
                    let tag = ev.key;
                    if res == MODAL_RESULT_SHEET_SELECTED {
                        let sel = ((ev.payload >> 8) & 0xFF) as u32;
                        if tag == MODAL_BAND {
                            sync_band(api, st, CMD_BAND_APPLY | (sel << 8));
                        } else {
                            let packed = ((tag as u32) << 8) | (sel << 16);
                            if call_block(api, BLK_SHEETS2, CMD_SET_SHEET | packed, st) == 2 {
                                call_block(api, BLK_IO, CMD_MENU_SAVE, st);
                                sync_band(api, st, CMD_BAND_SYNC);
                                apply_refresh_override(api, st);
                            }
                            if st.active_view != VIEW_SETTINGS && st.cfg.view_mode != st.active_view
                            {
                                set_view(api, st, st.cfg.view_mode);
                            }
                        }
                    }
                    update_status_bar(api, st);
                    1
                }
                KRX_EV_TICK => on_tick(api, st, ev.payload as u16),
                _ => 0,
            }
        }
        KRX_OP_RENDER => {
            match st.active_view {
                VIEW_HITS => {
                    call_block(api, BLK_HITS, CMD_RENDER, st);
                }
                VIEW_SETTINGS => {
                    let b = if st.set_cat >= CAT_SIGNAL {
                        BLK_SETTINGS2
                    } else {
                        BLK_SETTINGS
                    };
                    call_block(api, b, CMD_SET_RENDER, st);
                }
                VIEW_WF => {
                    call_block(api, BLK_WATERFALL, CMD_RENDER, st);
                    call_block(api, BLK_BAR, CMD_RENDER, st);
                }
                VIEW_SCOPE => {
                    let b = if st.cfg.scope_fft != 0 {
                        BLK_FFT
                    } else {
                        BLK_SCOPE
                    };
                    call_block(api, b, CMD_RENDER, st);
                }
                _ => {
                    call_block(api, BLK_SPEC, CMD_RENDER, st);
                    call_block(api, BLK_HUD, CMD_RENDER, st);
                    call_block(api, BLK_BAR, CMD_RENDER, st);
                }
            }
            if st.active_view < VIEW_SETTINGS {
                let ov = if st.freq_edit != 0 {
                    BLK_FREQ
                } else if st.menu_open != 0 || (st.menu_x_q4 >> 4) < 127 {
                    BLK_MENU
                } else {
                    0
                };
                if ov != 0 {
                    call_block(api, ov, CMD_RENDER, st);
                }
            }
            0
        }
        KRX_OP_EXIT => {
            if st.dma_active != 0 {
                call_block(api, BLK_SCOPE, CMD_SCOPE_STOP, st);
            }
            if st.monitoring != 0 {
                let _ = api.prop_set(prop::RF_MONITOR, 0);
            }
            let _ = api.prop_set(prop::RF_MODULATION, st.saved_mod);
            let _ = api.call_op(
                Op::RfTune,
                st.saved_freq_hz as usize,
                st.saved_bw_code as usize,
                12_500,
            );
            0
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
