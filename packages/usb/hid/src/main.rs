//! `usb_hid.mod` — Full 5-in-1 Composite USB HID Engine
//! (Smooth-Gliding Mouse + 2D Scroll, Media, Macro Deck, 6KRO Numpad + Host LEDs, Gamepad, Callable Hooks).
#![no_std]
#![no_main]

mod shared;

use core::mem::MaybeUninit;
use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_IPC, KRX_EV_KEY, KRX_EV_TICK, KRX_IPC_ACTION_FLAG, KRX_OP_EVENT,
    KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, key, krx_entry,
};
use shared::*;

const GEAR_TAP: [i8; 3] = [2, 3, 5];
const GEAR_BASE: [u8; 3] = [24, 32, 64];
const GEAR_MAX: [u16; 3] = [40, 144, 288];
const GEAR_SH: [u8; 3] = [4, 2, 1];

static mut STATE: MaybeUninit<HidState> = MaybeUninit::uninit();

#[inline(always)]
fn bit(k: u8) -> u32 {
    if k < 32 { 1u32 << k } else { 0 }
}

#[inline(always)]
fn is_held(mask: u32, k: u8) -> bool {
    (mask & bit(k)) != 0
}

#[inline(always)]
fn clamp_i16(v: i16, lim: i16) -> i16 {
    if v > lim {
        lim
    } else if v < -lim {
        -lim
    } else {
        v
    }
}

#[inline(always)]
fn wrap_macro(sel: i16, count: u8) -> u8 {
    let c = count as i16;
    if c <= 0 {
        0
    } else if sel < 0 {
        (sel + c) as u8
    } else if sel >= c {
        (sel - c) as u8
    } else {
        sel as u8
    }
}

fn mouse_dir(mask: u32) -> (i8, i8) {
    let vx = i8::from((mask & (bit(key::KEY3) | bit(key::KEY6) | bit(key::KEY9))) != 0)
        - i8::from((mask & (bit(key::KEY1) | bit(key::KEY4) | bit(key::KEY7))) != 0);
    let vy = i8::from((mask & (bit(key::DOWN) | bit(key::KEY7) | bit(key::KEY8) | bit(key::KEY9))) != 0)
        - i8::from((mask & (bit(key::UP) | bit(key::KEY1) | bit(key::KEY2) | bit(key::KEY3))) != 0);
    (vx, vy)
}

#[inline(never)]
fn flush_ring(api: &KrxApiTable, st: &mut HidState) -> bool {
    if st.tx_tail == st.tx_head {
        return false;
    }
    let idx = st.tx_tail as usize;
    let len = unsafe { *st.tx_len.get_unchecked(idx) } as usize;
    let slot = unsafe { st.tx_ring.get_unchecked_mut(idx) };
    if api.usb_ep_io(4, true, slot.as_mut_ptr(), len) > 0 {
        st.tx_tail = st.tx_tail.wrapping_add(1) & (TX_RING_MASK as u8);
        st.tx_count = st.tx_count.wrapping_add(1);
    }
    st.tx_tail != st.tx_head
}

#[inline(never)]
fn flush_mouse(api: &KrxApiTable, st: &mut HidState) -> bool {
    if st.tx_tail != st.tx_head {
        return true;
    }
    if st.pend_dx == 0
        && st.pend_dy == 0
        && st.pend_wh == 0
        && st.pend_pan == 0
        && st.mouse_btn == st.btn_sent
    {
        return false;
    }
    let dx = clamp_i16(st.pend_dx, 127) as i8;
    let dy = clamp_i16(st.pend_dy, 127) as i8;
    let mut rep = [3u8, st.mouse_btn, dx as u8, dy as u8, st.pend_wh as u8, st.pend_pan as u8];
    if api.usb_ep_io(4, true, rep.as_mut_ptr(), 6) > 0 {
        st.pend_dx -= dx as i16;
        st.pend_dy -= dy as i16;
        st.pend_wh = 0;
        st.pend_pan = 0;
        st.btn_sent = st.mouse_btn;
        st.tx_count = st.tx_count.wrapping_add(1);
    }
    st.pend_dx != 0
        || st.pend_dy != 0
        || st.pend_wh != 0
        || st.pend_pan != 0
        || st.mouse_btn != st.btn_sent
}

#[inline(always)]
fn stop_motion(st: &mut HidState) {
    st.move_ms = 0;
    st.scroll_ms = 0;
    st.sub_x = 0;
    st.sub_y = 0;
}

#[inline(never)]
fn release_all(api: &KrxApiTable, st: &mut HidState) {
    stop_motion(st);
    st.typing = 0;
    st.type_release = 0;
    st.type_wait_ms = 0;
    st.mouse_btn = 0;
    st.last_media = 0;
    st.last_sys = 0;
    st.last_kbd0 = 0;
    let _ = ring_push(st, &[1, 0, 0, 0, 0, 0, 0, 0, 0]);
    let _ = ring_push(st, &[2, 0, 0]);
    let _ = ring_push(st, &[4, 0]);
    let _ = ring_push(st, &[5, 0, 0, 0, 0]);
    let _ = flush_ring(api, st);
    let _ = flush_mouse(api, st);
}

#[inline(never)]
fn accum_axis(sub: &mut i16, pend: &mut i16, dir: i8, step: i32) {
    if dir != 0 {
        let s = sub.saturating_add((dir as i32 * step) as i16);
        let d = s >> 4;
        *sub = s - (d << 4);
        *pend = clamp_i16(pend.saturating_add(d), 512);
    }
}

#[inline(never)]
fn pack_dir(vx: i8, vy: i8, scr: bool) -> u8 {
    let mut b = 0u8;
    if vx < 0 { b |= 1; }
    if vx > 0 { b |= 2; }
    if vy < 0 { b |= 4; }
    if vy > 0 { b |= 8; }
    if scr { b |= 16; }
    b
}

#[inline(never)]
fn step_pointer(st: &mut HidState, dt: u16) -> bool {
    let m = st.held_mask;
    let (vx, vy) = mouse_dir(m);
    let scr = is_held(m, key::KEY0);
    let d_bits = pack_dir(vx, vy, scr);
    if d_bits != 0 {
        st.last_dir = d_bits;
        st.dir_flash = 6;
    }
    if scr {
        st.move_ms = 0;
        st.sub_x = 0;
        st.sub_y = 0;
        if vx == 0 && vy == 0 {
            st.scroll_ms = 0;
            return false;
        }
        st.scroll_ms = st.scroll_ms.saturating_add(dt);
        if st.scroll_ms >= SCROLL_REPEAT_MS {
            st.scroll_ms -= SCROLL_REPEAT_MS;
            st.pend_wh = st.pend_wh.saturating_add(-vy);
            st.pend_pan = st.pend_pan.saturating_add(vx);
        }
        return true;
    }
    st.scroll_ms = 0;
    if vx == 0 && vy == 0 {
        stop_motion(st);
        return false;
    }
    let ms = st.move_ms.saturating_add(dt).min(2000);
    st.move_ms = ms;
    if ms < TAP_GRACE_MS {
        return true;
    }
    let g = (st.speed_gear as usize).min(2);
    let ramp = ((ms - TAP_GRACE_MS) as i32) >> unsafe { *GEAR_SH.get_unchecked(g) };
    let max_add = unsafe { *GEAR_MAX.get_unchecked(g) } as i32;
    let mut spd = unsafe { *GEAR_BASE.get_unchecked(g) } as i32 + ramp.min(max_add);
    if vx != 0 && vy != 0 {
        spd = (spd * 181) >> 8;
    }
    let step = (spd * (dt as i32)) >> 4;
    accum_axis(&mut st.sub_x, &mut st.pend_dx, vx, step);
    accum_axis(&mut st.sub_y, &mut st.pend_dy, vy, step);
    true
}

#[inline(never)]
fn pump_hid(api: &KrxApiTable, st: &mut HidState, dt: u16) -> bool {
    let mut setup_u = MaybeUninit::<[u8; 8]>::uninit();
    let setup = unsafe { setup_u.assume_init_mut() };
    while api.usb_poll_setup(setup) {
        let req = byte_at(setup, 1);
        if req == 0x01 {
            let mut z_u = MaybeUninit::<[u8; 9]>::uninit();
            let z = unsafe { z_u.assume_init_mut() };
            fill_bytes(z, 0);
            set_byte(z, 0, 1);
            api.usb_ep0_reply(z.as_ptr(), 9);
        } else if req == 0x09 || req == 0x0A || req == 0x0B {
            api.usb_ep0_reply(core::ptr::null(), 0);
        } else {
            api.usb_ep0_reply(1 as *const u8, 0);
        }
    }

    // Non-blocking EP5 OUT poll for Host LED output reports (ID 1: Num/Caps/Scroll Lock).
    let mut out_u = MaybeUninit::<[u8; 8]>::uninit();
    let out = unsafe { out_u.assume_init_mut() };
    let on = api.usb_ep_io(5, false, out.as_mut_ptr(), 8);
    let mut led_changed = false;
    if on >= 2 && byte_at(out, 0) == 1 {
        let leds = byte_at(out, 1) & 0x1F;
        led_changed = leds != st.host_leds;
        st.host_leds = leds;
    }

    let active = st.mode == MODE_MOUSE && step_pointer(st, dt);
    let flashing = st.dir_flash != 0;
    if flashing {
        st.dir_flash -= 1;
    }
    if active || flashing || st.typing != 0 {
        st.anim_phase = st.anim_phase.wrapping_add(1);
    }
    if flush_ring(api, st) {
        return true;
    }
    if st.typing != 0 {
        if st.type_wait_ms > 0 {
            st.type_wait_ms = st.type_wait_ms.saturating_sub(dt);
            return true;
        }
        if st.type_release != 0 {
            let _ = ring_push(st, &[1, 0, 0, 0, 0, 0, 0, 0, 0]);
            st.type_release = 0;
        } else {
            let code = call_paged(api, 3, st, PCMD_NEXT_STEP);
            if code != 0 {
                if (code & STEP_DELAY_FLAG) != 0 {
                    st.type_wait_ms = (code & 0xFFFF) as u16;
                } else {
                    let _ = ring_push(st, &[1, (code >> 8) as u8, 0, code as u8, 0, 0, 0, 0, 0]);
                    st.type_release = 1;
                }
            }
        }
        let _ = flush_ring(api, st);
        return true;
    }
    let more = flush_mouse(api, st);
    active || more || led_changed || flashing
}

#[inline(never)]
fn dispatch_paged_ring(api: &KrxApiTable, st: &mut HidState, page: u8, cmd: u8) {
    let _ = call_paged(api, page, st, cmd);
    let _ = flush_ring(api, st);
}

#[inline(never)]
fn on_event(api: &KrxApiTable, st: &mut HidState, ev: &KrxEvent) -> u32 {
    if ev.kind == KRX_EV_TICK {
        return u32::from(pump_hid(api, st, (ev.payload as u16).clamp(1, 50)));
    }
    if ev.kind == KRX_EV_IPC && ev.flags == KRX_IPC_ACTION_FLAG {
        let hook = ev.payload;
        if hook == HOOK_OPEN {
            return 1;
        }
        if hook == HOOK_STOP {
            release_all(api, st);
            return 1;
        }
        st.ipc_hook = hook;
        dispatch_paged_ring(api, st, 2, PCMD_IPC);
        if hook == HOOK_MACRO {
            dispatch_paged_ring(api, st, 0, PCMD_MACRO);
        }
        return 1;
    }
    if ev.kind == KRX_EV_ENCODER {
        let d = if (ev.payload as i32) < 0 { -1i8 } else { 1i8 };
        match st.mode {
            MODE_MOUSE => {
                st.pend_wh = st.pend_wh.saturating_add(-d * 2);
                st.last_dir = if d < 0 { 0x14 } else { 0x18 };
                st.dir_flash = 6;
                let _ = flush_mouse(api, st);
            }
            MODE_MEDIA => {
                let u = if d > 0 { 0x00E9u16 } else { 0x00EAu16 };
                let _ = ring_push(st, &[2, u as u8, (u >> 8) as u8]);
                let _ = ring_push(st, &[2, 0, 0]);
                let _ = flush_ring(api, st);
            }
            MODE_MACRO => st.macro_sel = wrap_macro(st.macro_sel as i16 + d as i16, st.macro_count),
            _ => {}
        }
        return 1;
    }
    if ev.kind != KRX_EV_KEY {
        return 0;
    }
    let k = ev.key;
    let state = ev.payload;
    if k == key::EXIT {
        if state == key::STATE_RELEASED {
            api.usb_detach();
        }
        return 0;
    }
    if state == key::STATE_HELD {
        return 1;
    }
    let prev = st.held_mask;
    let rel = state == key::STATE_RELEASED;
    if rel {
        st.held_mask &= !bit(k);
    } else {
        st.held_mask |= bit(k);
    }
    if !rel && k == key::STAR {
        release_all(api, st);
        st.mode = if st.mode + 1 >= MODE_COUNT { 0 } else { st.mode + 1 };
        return 1;
    }
    if !rel && k == key::F {
        release_all(api, st);
        let _ = call_paged(api, 5, st, PCMD_T9_TYPE);
        return 1;
    }
    match st.mode {
        MODE_MOUSE => {
            if !rel && k == key::HASH {
                st.speed_gear = if st.speed_gear >= 2 { 0 } else { st.speed_gear + 1 };
                return 1;
            }
            let m = st.held_mask;
            let (pvx, pvy) = mouse_dir(prev);
            let (vx, vy) = mouse_dir(m);
            st.mouse_btn = u8::from((m & (bit(key::MENU) | bit(key::KEY5) | bit(key::PTT))) != 0)
                | (u8::from(is_held(m, key::SIDE1)) << 1)
                | (u8::from(is_held(m, key::SIDE2)) << 2);
            let scr = is_held(m, key::KEY0);
            if !rel && scr && (vx != 0 || vy != 0) && (pvx != vx || pvy != vy || !is_held(prev, key::KEY0)) {
                st.scroll_ms = 0;
                st.pend_wh = st.pend_wh.saturating_add(-vy);
                st.pend_pan = st.pend_pan.saturating_add(vx);
            } else if !rel && !scr && (vx != 0 || vy != 0) && pvx == 0 && pvy == 0 {
                let tap = unsafe { *GEAR_TAP.get_unchecked((st.speed_gear as usize).min(2)) } as i16;
                stop_motion(st);
                st.pend_dx = st.pend_dx.saturating_add((vx as i16) * tap);
                st.pend_dy = st.pend_dy.saturating_add((vy as i16) * tap);
            } else if vx == 0 && vy == 0 {
                stop_motion(st);
            }
            let _ = flush_mouse(api, st);
        }
        MODE_MEDIA | MODE_BRIDGE | MODE_PAD => {
            let cmd = if st.mode == MODE_MEDIA {
                PCMD_MEDIA
            } else if st.mode == MODE_BRIDGE {
                PCMD_BRIDGE
            } else {
                PCMD_PAD
            };
            dispatch_paged_ring(api, st, 2, cmd);
        }
        _ if !rel => {
            if k == key::UP {
                st.macro_sel = wrap_macro(st.macro_sel as i16 - 1, st.macro_count);
            } else if k == key::DOWN {
                st.macro_sel = wrap_macro(st.macro_sel as i16 + 1, st.macro_count);
            } else if k == key::KEY0 {
                let _ = call_paged(api, 5, st, PCMD_T9_TYPE);
            } else if k == key::KEY9 {
                let _ = call_paged(api, 5, st, PCMD_T9_EDIT);
            } else {
                let slot = if k == key::MENU || k == key::KEY5 {
                    st.macro_sel
                } else if k >= key::KEY1 && k <= key::KEY8 {
                    k - key::KEY1
                } else {
                    return 1;
                };
                st.type_pos = slot;
                dispatch_paged_ring(api, st, 0, PCMD_MACRO);
            }
        }
        _ => {}
    }
    1
}

fn app_entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { (*core::ptr::addr_of_mut!(STATE)).assume_init_mut() };
    match op {
        KRX_OP_START => {
            let raw = unsafe {
                core::slice::from_raw_parts_mut(
                    st as *mut HidState as *mut u8,
                    core::mem::size_of::<HidState>(),
                )
            };
            fill_bytes(raw, 0);
            let _ = call_paged(api, 0, st, PCMD_INIT);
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
            let p = if st.mode == MODE_MOUSE || st.mode == MODE_PAD { 4 } else { 1 };
            let _ = call_paged(api, p, st, 0);
            1
        }
        KRX_OP_EXIT => {
            release_all(api, st);
            api.usb_detach();
            1
        }
        _ => 0,
    }
}

krx_entry!(app_entry);
