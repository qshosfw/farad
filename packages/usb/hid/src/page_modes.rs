//! P1 v2 Block 2 (`PAGE_MODES`): Cold Mode Report Builders (`MED`, `NUM`, `PAD`)
//! and Callable `usb.hid.*` IPC Hook Decoder.
//!
//! Dispatch via `cmd: u8`:
//! - `PCMD_MEDIA` (1): rebuild Consumer Control + System Control + arrows/F5 from `st.held_mask`
//! - `PCMD_BRIDGE` (2): rebuild 6KRO numpad report from `st.held_mask`
//! - `PCMD_PAD` (4): rebuild Gamepad 12-btn + X/Y report from `st.held_mask`
//! - `PCMD_IPC` (5): decode callable `usb.hid.*` hook payload from `HANDOFF_HID_CMD`
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry};
use shared::*;

#[inline(always)]
fn held(mask: u32, k: u8) -> bool {
    (mask & (1u32 << k)) != 0
}

#[inline(never)]
fn build_media(st: &mut HidState) {
    let m = st.held_mask;
    let usage = if held(m, key::MENU) || held(m, key::KEY5) {
        0x00CD
    } else if held(m, key::UP) {
        0x00B5
    } else if held(m, key::DOWN) {
        0x00B6
    } else if held(m, key::KEY1) {
        0x00E2
    } else if held(m, key::KEY2) {
        0x00E9
    } else if held(m, key::KEY8) {
        0x00EA
    } else {
        0
    };
    if usage != st.last_media {
        st.last_media = usage;
        let _ = ring_push(st, &[2, usage as u8, (usage >> 8) as u8]);
    }
    let sys = if held(m, key::KEY9) { 0x02 } else { 0 }; // Sleep
    if sys != st.last_sys {
        st.last_sys = sys;
        let _ = ring_push(st, &[4, sys]);
    }
    let kc = if held(m, key::KEY4) {
        0x50
    } else if held(m, key::KEY6) {
        0x4F
    } else if held(m, key::KEY3) {
        0x3E
    } else {
        0
    };
    if kc != st.last_kbd0 {
        st.last_kbd0 = kc;
        let _ = ring_push(st, &[1, 0, 0, kc, 0, 0, 0, 0, 0]);
    }
}

#[inline(never)]
fn build_bridge(st: &mut HidState) {
    let m = st.held_mask;
    let mut rep = [0u8; 9];
    set_byte(&mut rep, 0, 1);
    let mut n = 0usize;
    if held(m, key::PTT) {
        set_byte(&mut rep, 3 + n, 0x68);
        n += 1;
    }
    if held(m, key::HASH) {
        set_byte(&mut rep, 3 + n, 0x28);
        n += 1;
    }
    let mut d = 0u8;
    while d <= 9 && n < 6 {
        if held(m, key::KEY0 + d) {
            set_byte(&mut rep, 3 + n, if d == 0 { 0x62 } else { 0x58 + d });
            n += 1;
        }
        d += 1;
    }
    let _ = ring_push(st, &rep);
}

#[inline(never)]
fn build_pad(st: &mut HidState) {
    let m = st.held_mask;
    let mut x = 0i8;
    let mut y = 0i8;
    let mut d = 0u8;
    if held(m, key::KEY1) || held(m, key::KEY4) || held(m, key::KEY7) {
        x = -127;
        d |= 1;
    } else if held(m, key::KEY3) || held(m, key::KEY6) || held(m, key::KEY9) {
        x = 127;
        d |= 2;
    }
    if held(m, key::UP) || held(m, key::KEY1) || held(m, key::KEY2) || held(m, key::KEY3) {
        y = -127;
        d |= 4;
    } else if held(m, key::DOWN) || held(m, key::KEY7) || held(m, key::KEY8) || held(m, key::KEY9) {
        y = 127;
        d |= 8;
    }
    st.last_dir = d;
    st.dir_flash = if d != 0 { 6 } else { 0 };
    let mut b = 0u16;
    if held(m, key::MENU) || held(m, key::KEY5) { b |= 1 << 0; }
    if held(m, key::PTT) { b |= 1 << 1; }
    if held(m, key::SIDE1) { b |= 1 << 2; }
    if held(m, key::SIDE2) { b |= 1 << 3; }
    if held(m, key::KEY0) { b |= 1 << 4; }
    if held(m, key::HASH) { b |= 1 << 5; }
    let _ = ring_push(st, &[5, b as u8, (b >> 8) as u8, x as u8, y as u8]);
}

#[inline(never)]
fn handle_ipc_hook(api: &KrxApiTable, st: &mut HidState) {
    let mut buf = [0u8; MACRO_LEN];
    let n = api.ipc_handoff_take(HANDOFF_HID_CMD, &mut buf);
    if n == 0 {
        return;
    }
    match st.ipc_hook {
        HOOK_KBD => {
            let mut rep = [0u8; 9];
            set_byte(&mut rep, 0, 1);
            let mut i = 0usize;
            while i < 7 && i < n {
                set_byte(&mut rep, if i == 0 { 1 } else { 2 + i }, byte_at(&buf, i));
                i += 1;
            }
            let _ = ring_push(st, &rep);
            if n >= 8 && (byte_at(&buf, 7) & 1) != 0 {
                let _ = ring_push(st, &[1, 0, 0, 0, 0, 0, 0, 0, 0]);
            }
        }
        HOOK_MOUSE => {
            let mut rep = [0u8; 6];
            set_byte(&mut rep, 0, 3);
            let mut i = 0usize;
            while i < 5 && i < n {
                set_byte(&mut rep, 1 + i, byte_at(&buf, i));
                i += 1;
            }
            let _ = ring_push(st, &rep);
        }
        HOOK_MEDIA if n >= 2 => {
            let _ = ring_push(st, &[2, byte_at(&buf, 0), byte_at(&buf, 1)]);
            if n >= 3 && (byte_at(&buf, 2) & 1) != 0 {
                let _ = ring_push(st, &[2, 0, 0]);
            }
        }
        HOOK_SYS => {
            let _ = ring_push(st, &[4, byte_at(&buf, 0) & 0x07]);
            if n >= 2 && (byte_at(&buf, 1) & 1) != 0 {
                let _ = ring_push(st, &[4, 0]);
            }
        }
        HOOK_PAD if n >= 4 => {
            let _ = ring_push(st, &[5, byte_at(&buf, 0), byte_at(&buf, 1), byte_at(&buf, 2), byte_at(&buf, 3)]);
        }
        HOOK_REPORT => {
            let _ = ring_push(st, subslice(&buf, 0, n.min(TX_SLOT_LEN)));
        }
        HOOK_TYPE => {
            fill_bytes(&mut st.type_buf, 0);
            let _ = copy_bytes(&mut st.type_buf, 0, subslice(&buf, 0, n.min(MACRO_LEN - 1)));
            st.type_pos = 0;
            st.type_release = 0;
            st.type_wait_ms = 0;
            st.mode = MODE_MACRO;
            st.typing = 1;
        }
        HOOK_MACRO => {
            st.type_pos = byte_at(&buf, 0);
            st.mode = MODE_MACRO;
        }
        _ => {}
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut HidState) };
    match (cmd & 0xFF) as u8 {
        PCMD_MEDIA => build_media(st),
        PCMD_BRIDGE => build_bridge(st),
        PCMD_PAD => build_pad(st),
        PCMD_IPC => handle_ipc_hook(api, st),
        _ => return 0,
    }
    1
}

krx_entry!(page_entry);
