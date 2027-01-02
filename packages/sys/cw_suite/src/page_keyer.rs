//! P1 v2 Block 2 (`PAGE_KEYER`): Straight/Iambic A/B/Ultimatic/Bug Keyer, Safe USB D+/D-
//! Paddle Poller, A1A/F2A/FSK/Practice TX Engine, Macros & Beacon.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, krx_entry, nth_packed_slice, prop, sub};
use shared::*;

#[inline(never)]
fn morse_encode(ch: u8) -> u8 {
    const AZ: [u8; 26] = [
        0x60, 0x88, 0xA8, 0x90, 0x40, 0x28, 0xD0, 0x08, 0x20, 0x78, 0xB0, 0x48, 0xE0,
        0xA0, 0xF0, 0x68, 0xD8, 0x50, 0x10, 0xC0, 0x30, 0x18, 0x70, 0x98, 0xB8, 0xC8,
    ];
    const NUM: [u8; 10] = [0xFC, 0x7C, 0x3C, 0x1C, 0x0C, 0x04, 0x84, 0xC4, 0xE4, 0xF4];
    match ch {
        b'A'..=b'Z' => AZ[(ch - b'A') as usize],
        b'0'..=b'9' => NUM[(ch - b'0') as usize],
        b'?' => 0x32,
        b'/' => 0x94,
        _ => 0,
    }
}

#[inline(never)]
fn set_key(api: &KrxApiTable, s: &mut CwState, down: bool) {
    if down == (s.key_down != 0) {
        return;
    }
    s.key_down = u8::from(down);
    let pitch = s.pitch_hz() as usize;
    let mode = s.cfg[3];
    if down {
        const QSK_MS: [u16; 4] = [200, 400, 700, 1000];
        s.qsk_ms = QSK_MS[(s.cfg[5] & 3) as usize];
        if mode != TX_PRACTICE && s.rf_tx_on == 0 {
            let _ = api.prop_set(prop::RF_MIC_MUTE, 1);
            let _ = api.prop_set(prop::RF_TX, 1);
            s.rf_tx_on = 1;
        }
        if mode == TX_FSK && s.base_freq_hz >= 18_000_000 {
            let _ = api.call_op(Op::RfTune, (s.base_freq_hz + pitch as u32) as usize, 0, 12500);
        }
        let _ = api.call_op(Op::Aud, (sub::aud::TONE as usize) | (pitch << 8), 180, 0);
    } else {
        let _ = api.call_op(Op::Aud, sub::aud::TONE as usize, 0, 0);
        if mode == TX_FSK && s.base_freq_hz >= 18_000_000 {
            let _ = api.call_op(Op::RfTune, s.base_freq_hz as usize, 0, 12500);
        }
        if mode == TX_CARRIER && s.rf_tx_on != 0 {
            let _ = api.prop_set(prop::RF_TX, 0);
            s.rf_tx_on = 0;
        }
    }
}

#[inline(never)]
fn stop_all_tx(api: &KrxApiTable, s: &mut CwState) {
    set_key(api, s, false);
    if s.rf_tx_on != 0 {
        let _ = api.prop_set(prop::RF_TX, 0);
        let _ = api.prop_set(prop::RF_MIC_MUTE, 0);
        s.rf_tx_on = 0;
    }
    s.macro_idx = 0xFF;
    s.macro_bits = 0;
    s.elem_ms = 0;
    s.qsk_ms = 0;
}

#[inline(never)]
fn poll_usb_paddles(api: &KrxApiTable, s: &mut CwState) -> (bool, bool) {
    let busy = api.call_op(Op::IoBus, sub::io_bus::GPIO_GET as usize, 7, 0) != 0;
    s.usb_busy = u8::from(busy);
    if busy || s.cfg[4] == 2 {
        return (false, false);
    }
    let tip = api.call_op(Op::IoBus, sub::io_bus::GPIO_GET as usize, 6, 0) == 0;
    let ring = api.call_op(Op::IoBus, sub::io_bus::GPIO_GET as usize, 5, 0) == 0;
    if s.cfg[4] == 1 { (ring, tip) } else { (tip, ring) }
}

#[inline(never)]
fn tick_keyer(api: &KrxApiTable, s: &mut CwState, dt: u16) -> u32 {
    let mut dirty = false;
    let unit = s.unit_ms();
    let (u_dit, u_dah) = poll_usb_paddles(api, s);
    let dit = (s.pad_dit != 0) || u_dit;
    let dah = (s.pad_dah != 0) || u_dah;

    if s.cfg[7] != 0 && s.macro_idx == 0xFF && !dit && !dah {
        if s.beacon_ms > dt {
            s.beacon_ms -= dt;
        } else {
            const BCN_MS: [u16; 4] = [0, 5000, 15000, 30000];
            s.beacon_ms = BCN_MS[(s.cfg[7] & 3) as usize];
            s.macro_idx = 5;
            s.macro_pos = 0;
            s.macro_bits = 0;
        }
    }

    if s.elem_ms > dt {
        s.elem_ms -= dt;
        if s.cfg[0] == KEYER_IAMBIC_B && s.key_down != 0 {
            if s.last_elem == 1 && dah { s.mem_elem = 2; }
            else if s.last_elem == 2 && dit { s.mem_elem = 1; }
        }
        return 0;
    }
    if s.elem_ms > 0 {
        s.elem_ms = 0;
        if s.key_down != 0 {
            set_key(api, s, false);
            s.elem_ms = unit;
            return 1;
        }
    }

    if s.macro_idx != 0xFF {
        if s.macro_bits <= 0x80 && s.macro_bits != 0 {
            s.macro_bits = 0;
            s.elem_ms = unit << 1;
            return 0;
        }
        if s.macro_bits == 0 {
            let m = nth_packed_slice(MACROS, s.macro_idx.min(5));
            if (s.macro_pos as usize) >= m.len() {
                s.macro_idx = 0xFF;
                return 1;
            }
            let ch = m[s.macro_pos as usize];
            s.macro_pos += 1;
            push_line(&mut s.tx_line, ch);
            if ch == b' ' {
                s.elem_ms = unit << 2;
                return 1;
            }
            s.macro_bits = morse_encode(ch);
            if s.macro_bits == 0 { return 1; }
        }
        let is_dah = (s.macro_bits & 0x80) != 0;
        s.macro_bits <<= 1;
        set_key(api, s, true);
        s.elem_ms = if is_dah { unit * 3 } else { unit };
        return 1;
    }

    let kmode = s.cfg[0];
    if kmode == KEYER_STRAIGHT {
        let want = dit || dah;
        if want != (s.key_down != 0) {
            set_key(api, s, want);
            dirty = true;
        }
    } else if kmode == KEYER_BUG && dah && !dit {
        if s.key_down == 0 { set_key(api, s, true); dirty = true; }
    } else {
        if kmode == KEYER_BUG && s.key_down != 0 && !dah {
            set_key(api, s, false);
            dirty = true;
        }
        let next = if s.mem_elem != 0 {
            let m = s.mem_elem; s.mem_elem = 0; m
        } else if dit && dah {
            if kmode == KEYER_ULTIMATIC {
                if s.last_elem == 0 { 1 } else { s.last_elem }
            } else if s.last_elem == 1 { 2 } else { 1 }
        } else if dit { 1 } else if dah { 2 } else { 0 };
        if next != 0 {
            s.last_elem = next;
            set_key(api, s, true);
            s.elem_ms = if next == 2 { unit * 3 } else { unit };
            dirty = true;
        } else {
            s.last_elem = 0;
        }
    }

    if s.key_down == 0 && s.rf_tx_on != 0 {
        if s.qsk_ms > dt {
            s.qsk_ms -= dt;
        } else {
            let _ = api.prop_set(prop::RF_TX, 0);
            let _ = api.prop_set(prop::RF_MIC_MUTE, 0);
            s.rf_tx_on = 0;
            dirty = true;
        }
    }
    u32::from(dirty)
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let s = unsafe { &mut *(arg as *mut CwState) };
    if cmd == 0 {
        tick_keyer(api, s, s.op_arg)
    } else {
        stop_all_tx(api, s);
        1
    }
}

krx_entry!(entry);
