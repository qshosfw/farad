//! `cw_suite.mod` — P1 v2 Full CW Suite Root Router (Keyer, USB Paddle, Live Decoder & Setup).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER,
    KRX_OP_START, KrxApiTable, KrxEvent, key, krx_entry, nav::KeyRepeat, prop, util::call_paged,
};
use shared::*;

static mut ST: CwState = CwState {
    cfg: [KEYER_IAMBIC_B, 18, 6, TX_TONE_FM, 0, 1, 1, 0],
    view: VIEW_HUD,
    sel: 0,
    top: 0,
    editing: 0,
    rep: KeyRepeat::new(),
    key_down: 0,
    rf_tx_on: 0,
    pad_dit: 0,
    pad_dah: 0,
    last_elem: 0,
    mem_elem: 0,
    elem_ms: 0,
    qsk_ms: 0,
    beacon_ms: 0,
    macro_idx: 0xFF,
    macro_pos: 0,
    macro_bits: 0,
    usb_busy: 0,
    rx_noise_q8: 0,
    rx_dot_ms: 67,
    rx_state_ms: 0,
    rx_mark: 0,
    rx_tree: 1,
    rx_rssi: -120,
    rx_sig_bar: 0,
    tx_line: [b' '; 20],
    rx_line: [b' '; 20],
    base_freq_hz: 0,
    op_arg: 0,
};

#[inline(always)]
fn st() -> &'static mut CwState {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(never)]
fn on_start(api: &KrxApiTable, s: &mut CwState) {
    s.view = VIEW_HUD;
    s.sel = 0; s.top = 0; s.editing = 0;
    s.rep.clear();
    s.base_freq_hz = api.prop_get(prop::RF_FREQ) as u32;
    s.rx_noise_q8 = 0;
    s.rx_tree = 1;
    s.rx_dot_ms = s.unit_ms();
    let mut buf = [0u8; 10];
    if api.read_file_at(CFG_PATH, 0, &mut buf) == 10 && buf[0] == b'C' && buf[1] == b'W' {
        let mut i = 0usize;
        while i < 8 { s.cfg[i] = buf[2 + i]; i += 1; }
    }
    api.set_status_title(b"CW Keyer");
}

#[inline(never)]
fn handle_hud_key(api: &KrxApiTable, s: &mut CwState, k: u8, pressed: bool) -> u32 {
    if k == key::PTT || k == key::SIDE1 {
        s.pad_dit = u8::from(pressed);
        if pressed { s.macro_idx = 0xFF; }
        return 1;
    }
    if k == key::SIDE2 {
        s.pad_dah = u8::from(pressed);
        if pressed { s.macro_idx = 0xFF; }
        return 1;
    }
    if !pressed {
        s.rep.clear();
        return 0;
    }
    match k {
        key::UP | key::DOWN => {
            if !s.rep.is_active() { s.rep.arm(api, k); }
            s.cfg[1] = if k == key::UP { (s.cfg[1] + 1).min(45) } else { s.cfg[1].saturating_sub(1).max(5) };
            1
        }
        key::KEY1..=key::KEY6 => {
            s.macro_idx = k - key::KEY1;
            s.macro_pos = 0;
            s.macro_bits = 0;
            1
        }
        key::STAR => {
            s.cfg[3] = if s.cfg[3] >= 3 { 0 } else { s.cfg[3] + 1 };
            1
        }
        key::MENU | key::HASH => {
            s.view = VIEW_CFG;
            s.editing = 0;
            api.set_status_title(b"CW Setup");
            2
        }
        key::EXIT => 3,
        _ => 1,
    }
}

fn entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let s = st();
    match op {
        KRX_OP_START => {
            on_start(api, s);
            1
        }
        KRX_OP_EVENT if !arg.is_null() => {
            let ev = unsafe { &*(arg as *const KrxEvent) };
            match ev.kind {
                KRX_EV_KEY => {
                    let pressed = ev.payload == key::STATE_PRESSED;
                    if ev.payload != key::STATE_PRESSED && ev.payload != key::STATE_RELEASED {
                        return 0;
                    }
                    if s.view == VIEW_CFG {
                        if !pressed { s.rep.clear(); return 0; }
                        s.op_arg = ev.key as u16;
                        call_paged(api, PAGE_CFG, s, 1)
                    } else {
                        let rc = handle_hud_key(api, s, ev.key, pressed);
                        if rc >= 2 {
                            let _ = call_paged(api, PAGE_KEYER, s, 1);
                            return u32::from(rc == 2);
                        }
                        rc
                    }
                }
                KRX_EV_ENCODER => {
                    let k = if (ev.payload as i32) < 0 { key::UP } else { key::DOWN };
                    let rc = if s.view == VIEW_CFG {
                        s.op_arg = k as u16;
                        call_paged(api, PAGE_CFG, s, 1)
                    } else {
                        handle_hud_key(api, s, k, true)
                    };
                    s.rep.clear();
                    rc
                }
                KRX_EV_TICK => {
                    let dt = (ev.payload as u16).max(16);
                    let mut dirty = false;
                    if let Some(rk) = s.rep.tick(api, dt) {
                        if s.view == VIEW_CFG {
                            s.op_arg = rk as u16;
                            let _ = call_paged(api, PAGE_CFG, s, 1);
                        } else {
                            let _ = handle_hud_key(api, s, rk, true);
                        }
                        dirty = true;
                    }
                    if s.view == VIEW_HUD {
                        s.op_arg = dt;
                        dirty |= call_paged(api, PAGE_KEYER, s, 0) != 0;
                        let _ = call_paged(api, PAGE_HUD, s, 1);
                        dirty = true;
                    }
                    u32::from(dirty)
                }
                _ => 0,
            }
        }
        KRX_OP_RENDER => {
            api.clear();
            let _ = call_paged(api, if s.view == VIEW_CFG { PAGE_CFG } else { PAGE_HUD }, s, 0);
            1
        }
        KRX_OP_EXIT => {
            let _ = call_paged(api, PAGE_KEYER, s, 1);
            1
        }
        _ => 0,
    }
}

krx_entry!(entry);
