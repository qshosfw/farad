//! Farad Settings — Ultra-Lean `P1 v2` Resident Root (`<= 2,048 B` incl. `SharedState`).
//!
//! Leaves `4,096 B` (`2 × 2,048 B` SRAM cache ways) in Zone B for 12-cycle `.data.ramfunc`
//! domain-block execution, with 0 page faults on Home and 0-I/O kinetic scrolling everywhere.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_MODAL, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT,
    KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, Op, key, krx_entry, prop, sub,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<SharedState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn cur_count(st: &SharedState) -> u8 {
    match st.view {
        VIEW_HOME => st.visible_cats(),
        VIEW_CATEGORY => st.slice_count + st.hook_count,
        VIEW_SUBMENU => st.slice_count,
        VIEW_SHORTCUTS => 21,
        VIEW_BANDPLANS => st.bp_count,
        VIEW_SC_PICK => st.sc_target_count,
        VIEW_RGB => 13,
        VIEW_RGB_CUSTOM => 2,
        VIEW_EQ => 6,
        VIEW_EQ_CUSTOM => 4,
        _ => 0,
    }
}

#[inline(never)]
fn key_dir(k: u8, nav: u8, editing: bool) -> i8 {
    // Left / Right (nav == 0, UV-K1): UP=◀ (-1), DOWN=▶ (+1) for both lists and editing.
    // Up / Down (nav != 0, UV-K5): UP=▲ (-1 in list, +1 when editing), DOWN=▼ (+1 in list, -1 when editing).
    let mut d: i8 = if k == key::UP || k == key::KEY2 || k == key::KEY4 || k == key::VM {
        -1
    } else if k == key::DOWN || k == key::KEY8 || k == key::KEY6 || k == key::AB {
        1
    } else {
        0
    };
    if ((k == key::UP || k == key::DOWN) && nav != 0 && editing)
        || ((k == key::KEY2 || k == key::KEY8) && editing)
    {
        d = -d;
    }
    d
}

#[inline(never)]
fn step_dir(api: &KrxApiTable, st: &mut SharedState, dir: i8) {
    if st.editing != 0 {
        if run_page(api, PAGE_CAT_OPS, st, CMD_OPS_ADJUST, dir as u8) != 0 {
            st.dirty = 1;
        }
        return;
    }
    let total = cur_count(st);
    if total == 0 {
        return;
    }
    let anim = api.prop_get(prop::UI_ANIMATIONS) != 0;
    let s = if st.view == VIEW_BANDPLANS { &mut st.bp_sel } else { &mut st.sel };
    let wrap = st.repeat_steps == 0;
    let next = if dir < 0 {
        if *s == 0 { if wrap { total - 1 } else { 0 } } else { *s - 1 }
    } else if *s + 1 >= total {
        if wrap { 0 } else { total - 1 }
    } else {
        *s + 1
    };
    *s = next;
    scroll_adjust(st, next, total, anim);
    if st.view == VIEW_RGB || st.view == VIEW_EQ {
        let pg = if st.view == VIEW_EQ { PAGE_EQ } else { PAGE_RGB };
        run_page(api, pg, st, CMD_RGB_PREVIEW, 0);
    }
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut SharedState, ev: &KrxEvent) -> u32 {
    match ev.kind {
        KRX_EV_TICK => {
            st.tick_ctr = st.tick_ctr.wrapping_add(1);
            let mut redraw = false;
            let diff = st.target_y - st.cur_y;
            if diff != 0 {
                st.cur_y += if diff > 0 { (diff + 3) >> 2 } else { (diff - 3) >> 2 };
                redraw = true;
            }
            if st.slide_x != 0 {
                let s = st.slide_x;
                st.slide_x -= if s > 0 { (s + 3) >> 2 } else { (s - 3) >> 2 };
                redraw = true;
            }
            if st.held_key != 0 {
                let dt = (ev.payload as u16).max(16);
                if st.repeat_ms > dt {
                    st.repeat_ms -= dt;
                } else {
                    let d = key_dir(st.held_key - 1, api.prop_get(prop::NAV_LAYOUT), st.editing != 0);
                    if d != 0 {
                        step_dir(api, st, d);
                        redraw = true;
                    }
                    let ri = api.prop_get(prop::REPEAT_RATE).min(3) as usize;
                    let mut ms = (unsafe { *prop::options::REPEAT_RATE_MS.get_unchecked(ri) } as u16).max(70);
                    if api.prop_get(prop::FAST_SCROLL) != 0 && st.repeat_steps >= 5 {
                        ms = (ms >> 1).max(50);
                    }
                    st.repeat_steps = st.repeat_steps.saturating_add(1);
                    st.repeat_ms = ms;
                }
            }
            if st.roger_len != 0 {
                let dt = (ev.payload as u16).max(16);
                if st.roger_rem_ms > dt {
                    st.roger_rem_ms -= dt;
                } else {
                    st.roger_idx = st.roger_idx.wrapping_add(1);
                    if st.roger_idx < st.roger_len {
                        let p = unsafe { *st.roger_notes.get_unchecked(st.roger_idx as usize) };
                        let f = (p & 0xFFFF) as usize;
                        let d = ((p >> 16) as u16).max(16);
                        if f > 0 {
                            let _ = api.call_op(Op::Aud, (sub::aud::TONE as usize) | (f << 8), d as usize, 0);
                        }
                        st.roger_rem_ms = d;
                    } else {
                        st.roger_len = 0;
                    }
                }
            }
            if st.view == VIEW_CATEGORY && st.hook_win_cat != st.cat_idx {
                // Gradual per-category hook discovery (0 scan on Home); repaint only when rows
                // appear or discovery completes, never mid-scan with a partial window.
                redraw |= run_page(api, PAGE_HOOKS, st, CMD_HOOK_SCAN, 0) != 0;
            }
            if (st.tick_ctr & 7) == 0 && api.prop_get(prop::UI_ANIMATIONS) != 0 {
                redraw = true;
            }
            u32::from(redraw)
        }
        KRX_EV_ENCODER => {
            step_dir(api, st, if (ev.payload as i32) < 0 { -1 } else { 1 });
            1
        }
        KRX_EV_KEY => {
            if ev.payload == key::STATE_RELEASED {
                st.held_key = 0;
                if ev.key == key::EXIT {
                    return run_page(api, PAGE_CAT_OPS, st, CMD_OPS_BACK, 0);
                }
                return 0;
            }
            if ev.payload != key::STATE_PRESSED {
                return 0;
            }
            st.slide_x = 0;
            let k = ev.key;
            if k == key::EXIT {
                return u32::from(st.view != VIEW_HOME || st.editing != 0);
            }
            if k == key::MENU || k == key::KEY5 {
                if (st.view == VIEW_CATEGORY || st.view == VIEW_SUBMENU) && st.editing == 0 {
                    let row = st.sel;
                    let pg = if st.view == VIEW_SUBMENU { PAGE_SUB_RENDER } else { PAGE_CAT_RENDER };
                    run_page(api, pg, st, CMD_CAT_LOAD_SEL, row);
                }
                run_page(api, PAGE_CAT_OPS, st, CMD_OPS_CONFIRM, 0);
                return 1;
            }
            let dir = key_dir(k, api.prop_get(prop::NAV_LAYOUT), st.editing != 0);
            if dir != 0 {
                st.held_key = k.wrapping_add(1);
                st.repeat_steps = 0;
                let hd = api.prop_get(prop::HOLD_DELAY).min(3) as usize;
                st.repeat_ms = (unsafe { *prop::options::HOLD_DELAY_CS.get_unchecked(hd) } as u16) * 10;
                step_dir(api, st, dir);
                return 1;
            }
            0
        }
        KRX_EV_MODAL => {
            st.modal_tag = ev.key;
            st.modal_res = ev.flags;
            run_page(api, PAGE_CAT_OPS, st, CMD_OPS_MODAL, ev.payload as u8);
            1
        }
        _ => 0,
    }
}

#[inline(never)]
fn render(api: &KrxApiTable, st: &mut SharedState) {
    api.clear();
    st.anim_tick = if api.prop_get(prop::UI_ANIMATIONS) != 0 {
        (((st.tick_ctr >> 2) as u16) << 1) | 1
    } else {
        0
    };
    let v = st.view;
    // Table-driven view render dispatch `(page_id, cmd)` for all 10 views (`0 = VIEW_HOME`).
    const VIEW_PAGES: [(u8, u8); 10] = [
        (PAGE_HOME, 0),
        (PAGE_CAT_RENDER, CMD_CAT_RENDER),
        (PAGE_SUB_RENDER, CMD_CAT_RENDER),
        (PAGE_SC_RENDER, CMD_SC_RENDER),
        (PAGE_BANDPLANS, CMD_BP_RENDER),
        (PAGE_SC_OPS, CMD_SC_PICK_RENDER),
        (PAGE_RGB, CMD_RGB_RENDER),
        (PAGE_RGB, CMD_RGB_RENDER_CUSTOM),
        (PAGE_EQ, CMD_EQ_RENDER),
        (PAGE_EQ, CMD_EQ_RENDER_CUSTOM),
    ];
    let (pg, cmd) = unsafe { *VIEW_PAGES.get_unchecked((v as usize).min(9)) };
    if v == VIEW_CATEGORY && st.hook_win_cat == st.cat_idx && st.hook_count > HOOK_WIN as u8 {
        let h_slot = if st.cat_idx == 6 {
            st.top_row
        } else {
            st.top_row.saturating_sub(st.slice_count)
        };
        let new_base = h_slot.min(st.hook_count - HOOK_WIN as u8);
        if new_base != st.hook_win_base {
            run_page(api, PAGE_HOOKS, st, 0, new_base);
        }
    }
    run_page(api, pg, st, cmd, 0);
    if v != VIEW_EQ_CUSTOM {
        run_page(api, PAGE_SUB_RENDER, st, 3, cur_count(st));
    }
    if st.slide_x != 0 {
        api.scroll_x(st.slide_x as i8, 0);
    }
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    match op {
        KRX_OP_START => {
            let raw = unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut SharedState as *mut u8,
                    core::mem::size_of::<SharedState>(),
                )
            };
            fill_bytes(raw, 0);
            st.sec_status = api.sec_status();
            run_page(api, PAGE_BOOT, st, CMD_ASSETS_BOOT, 0);
            scroll_adjust(st, st.sel, cur_count(st).max(st.sel.saturating_add(1)), false);
            1
        }
        KRX_OP_EVENT => {
            if param.is_null() { 0 } else { on_event(api, st, unsafe { &*(param as *const KrxEvent) }) }
        }
        KRX_OP_RENDER => {
            render(api, st);
            1
        }
        KRX_OP_EXIT => {
            let _ = api.flush();
            st.dirty = 0;
            1
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
