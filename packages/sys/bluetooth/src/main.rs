//! Farad Bluetooth Coprocessor Module (`/apps/bluetooth.mod`, P1 v2 Paged).
//!
//! Platform- and protocol-agnostic Bluetooth manager (`Connection`, `Services`, `About`),
//! editable advertising name (`os.textinput`), persisted `/pref/app/bluetooth.cfg` settings,
//! and capability-gated controls for standard and enhanced Bluetooth coprocessors.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER,
    KRX_OP_START, KrxApiTable, KrxEvent, key, krx_entry, nav::nav_dir, nth_packed_slice, prop,
};
use shared::*;

const TOASTS: &[u8] = b"Bluetooth Off\0Bluetooth On\0No Input\0Turn On BT\0Update Active\0Advertising\0Update Off\0Update On\0Stats Cleared\0Name Saved\0";

static mut STATE: core::mem::MaybeUninit<BtState> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn ble(api: &KrxApiTable, st: &mut BtState, cmd: u8) -> u32 {
    call_paged(api, PAGE_BLE, st, cmd)
}

#[inline(never)]
fn toast(api: &KrxApiTable, idx: u8) {
    api.show_toast(nth_packed_slice(TOASTS, idx), 750);
}

#[inline(never)]
fn enter_view(api: &KrxApiTable, st: &mut BtState, view: u8, sel: u8) {
    st.view = view;
    st.sel = sel;
    st.top_row = 0;
    scroll_adjust(st, sel, false);
    set_view_title(api, view);
}

#[inline(never)]
fn step_sel(api: &KrxApiTable, st: &mut BtState, dir: i8) {
    let rows = view_row_count(st.view);
    let next = if dir < 0 {
        if st.sel == 0 { rows - 1 } else { st.sel - 1 }
    } else if st.sel + 1 >= rows {
        0
    } else {
        st.sel + 1
    };
    st.sel = next;
    scroll_adjust(st, next, api.prop_get(prop::UI_ANIMATIONS) != 0);
}

#[inline(never)]
fn toggle_flag(api: &KrxApiTable, st: &mut BtState, mask: u8) {
    st.cfg_flags ^= mask;
    let _ = ble(api, st, BLE_CMD_SAVE_CFG);
}

#[inline(never)]
fn cycle_u8(api: &KrxApiTable, st: &mut BtState, field: u8, max_val: u8) {
    let idx = (field & 3) as usize;
    let cur = byte_at(&st.opts, idx);
    set_byte(&mut st.opts, idx, if cur >= max_val { 0 } else { cur + 1 });
    let _ = ble(api, st, BLE_CMD_SAVE_CFG);
}

#[inline(never)]
fn on_confirm(api: &KrxApiTable, st: &mut BtState) {
    match st.view {
        VIEW_MAIN => match st.sel {
            0 => {
                let _ = ble(api, st, BLE_CMD_POWER);
                toast(api, st.powered & 1);
            }
            2 => {
                if call_paged(api, PAGE_EDIT, st, EDIT_CMD_LAUNCH_NAME) == 0 {
                    toast(api, 2);
                }
            }
            3 => {
                toggle_flag(api, st, CFG_DISCOVERABLE);
                if st.powered != 0 && (st.cfg_flags & CFG_DISCOVERABLE) != 0 {
                    let _ = ble(api, st, BLE_CMD_SYNC_NAME);
                }
            }
            4..=6 => {
                st.main_sel = st.sel;
                enter_view(api, st, st.sel - 3, 0);
            }
            _ => {}
        },
        VIEW_CONN => {
            if st.sel == 1 {
                if st.powered == 0 {
                    toast(api, 3);
                } else if (st.cfg_flags & CFG_UPDATE_HOLD) != 0 {
                    toast(api, 4);
                } else {
                    let _ = ble(api, st, BLE_CMD_SYNC_NAME);
                    toast(api, 5);
                }
            } else if st.sel == 2 || st.sel == 6 {
                toggle_flag(api, st, if st.sel == 2 { CFG_AUTO_ENABLE } else { CFG_FLOW_CTL });
            } else if st.sel >= 3 && st.sel <= 5 {
                cycle_u8(api, st, st.sel - 3, if st.sel == 3 { LINK_MODE_LEGACY } else { 3 });
            }
        }
        VIEW_SERVICES => {
            if st.sel == 1 {
                let max_audio = if st.cap_enhanced != 0 { AUDIO_ULAW } else { AUDIO_ADPCM };
                cycle_u8(api, st, 3, max_audio);
            } else if st.sel >= 2 && st.sel <= 4 {
                toggle_flag(api, st, 1u8 << (st.sel + 2));
            } else if st.sel == 5 {
                toggle_flag(api, st, CFG_UPDATE_HOLD);
                toast(api, 6 + u8::from((st.cfg_flags & CFG_UPDATE_HOLD) != 0));
            }
        }
        VIEW_INFO => {
            if st.sel == 5 {
                st.rx_frames = 0;
                st.tx_frames = 0;
                toast(api, 8);
            }
        }
        _ => {}
    }
}

#[inline(never)]
fn try_nav(api: &KrxApiTable, st: &mut BtState, k: u8) -> bool {
    let d = nav_dir(k, api.prop_get(prop::NAV_LAYOUT), false);
    if d != 0 {
        step_sel(api, st, d);
        true
    } else {
        false
    }
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut BtState, ev: &KrxEvent) -> u32 {
    match ev.kind {
        KRX_EV_TICK => {
            st.tick_ctr = st.tick_ctr.wrapping_add(1);
            let mut redraw = false;
            let diff = st.target_y - st.cur_y;
            if diff != 0 {
                st.cur_y += if diff > 0 { (diff + 3) >> 2 } else { (diff - 3) >> 2 };
                redraw = true;
            }
            if st.powered != 0 && (st.tick_ctr & 1) == 0 {
                redraw |= ble(api, st, BLE_CMD_POLL) != 0;
            }
            if st.has_bt != 0
                && let Some(rk) = st.rep.tick(api, ev.payload as u16)
            {
                redraw |= try_nav(api, st, rk);
            }
            u32::from(redraw)
        }
        KRX_EV_ENCODER if st.has_bt != 0 => {
            step_sel(api, st, if (ev.payload as i32) < 0 { -1 } else { 1 });
            1
        }
        KRX_EV_KEY => {
            if ev.payload == key::STATE_RELEASED {
                st.rep.clear();
                if ev.key == key::EXIT && st.view != VIEW_MAIN {
                    let back = st.main_sel;
                    enter_view(api, st, VIEW_MAIN, back);
                    return 1;
                }
                return 0;
            }
            if ev.payload != key::STATE_PRESSED {
                return 0;
            }
            if ev.key == key::EXIT {
                return u32::from(st.view != VIEW_MAIN);
            }
            if st.has_bt == 0 {
                return 1;
            }
            if try_nav(api, st, ev.key) {
                st.rep.arm(api, ev.key);
                return 1;
            }
            if matches!(ev.key, key::MENU | key::KEY5 | key::KEY4 | key::KEY6) {
                on_confirm(api, st);
            }
            1
        }
        _ => 0,
    }
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    match op {
        KRX_OP_START => {
            fill_bytes(
                unsafe {
                    core::slice::from_raw_parts_mut(
                        st as *mut BtState as *mut u8,
                        core::mem::size_of::<BtState>(),
                    )
                },
                0,
            );
            let _ = ble(api, st, BLE_CMD_INIT);
            if call_paged(api, PAGE_EDIT, st, EDIT_CMD_TAKE_NAME) != 0 {
                let _ = ble(api, st, BLE_CMD_SAVE_CFG);
                if st.powered != 0 {
                    let _ = ble(api, st, BLE_CMD_SYNC_NAME);
                }
                toast(api, 9);
            }
            enter_view(api, st, VIEW_MAIN, 0);
            1
        }
        KRX_OP_EVENT => {
            if param.is_null() {
                0
            } else {
                on_event(api, st, unsafe { &*(param as *const KrxEvent) })
            }
        }
        KRX_OP_RENDER => {
            api.clear();
            st.anim_tick = if api.prop_get(prop::UI_ANIMATIONS) != 0 {
                (((st.tick_ctr >> 2) as u16) << 1) | 1
            } else {
                0
            };
            let _ = call_paged(api, PAGE_UI, st, 0);
            1
        }
        KRX_OP_EXIT => 1,
        _ => 0,
    }
}

krx_entry!(app_entry);
