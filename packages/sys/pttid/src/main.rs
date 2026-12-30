//! `pttid.mod` — P1 v2 SelCall (ZVEI-1/2, CCIR-1/2, DTMF, MDC1200, FSK-ID), PTT-ID &
//! Authentic Roger Beep / Ringtone Suite with Live Preview.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER,
    KRX_OP_START, KrxApiTable, KrxEvent, Op, key, krx_entry,
    nav::{KeyRepeat, nav_dir},
    prop, sub, util::call_paged,
};
use shared::*;

const ROW_COUNT: u8 = 8;

static mut ST: PttState = PttState {
    cfg: [0, 0, 2, 1, 2, 0],
    sel: 0,
    top: 0,
    editing: 0,
    rep: KeyRepeat::new(),
    seq_kind: 0,
    seq_step: 0,
    seq_rem_ms: 0,
    seq_dt: 16,
};

#[inline(always)]
fn st() -> &'static mut PttState {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(never)]
fn stop_tone(api: &KrxApiTable, s: &mut PttState) {
    s.seq_kind = 0;
    let _ = api.call_op(Op::Aud, sub::aud::TONE as usize, 0, 0);
}

#[inline(never)]
fn on_start(api: &KrxApiTable, s: &mut PttState) {
    s.sel = 0; s.top = 0; s.editing = 0; s.seq_kind = 0;
    s.rep.clear();
    let mut buf = [0u8; 8];
    if api.read_file_at(CFG_PATH, 0, &mut buf) == 8 && buf[0] == b'P' && buf[1] == b'I' {
        let mut i = 0usize;
        while i < 6 { s.cfg[i] = buf[2 + i]; i += 1; }
    }
    api.set_status_title(b"SelCall & Tone");
}

#[inline(never)]
fn save_cfg(api: &KrxApiTable, s: &PttState) {
    let mut buf = [b'P', b'I', 0, 0, 0, 0, 0, 0];
    let mut i = 0usize;
    while i < 6 {
        buf[2 + i] = s.cfg[i];
        i += 1;
    }
    let _ = api.write_file(CFG_PATH, &buf);
}

#[inline(never)]
fn step_cfg(api: &KrxApiTable, s: &mut PttState, idx: u8, inc: bool) {
    const MAX: [u8; 6] = [4, 7, 13, 2, 4, 5];
    let i = idx.min(5) as usize;
    let m = MAX[i];
    let c = s.cfg[i];
    s.cfg[i] = if inc { if c + 1 >= m { 0 } else { c + 1 } } else if c == 0 { m - 1 } else { c - 1 };
    save_cfg(api, s);
    if i == 2 {
        let _ = call_paged(api, PAGE_ROGER_FS, s, 1);
    }
}

#[inline(never)]
fn handle_key(api: &KrxApiTable, s: &mut PttState, k: u8) -> u32 {
    let d = nav_dir(k, api.prop_get(prop::NAV_LAYOUT), s.editing != 0);
    if d != 0 {
        if !s.rep.is_active() {
            s.rep.arm(api, k);
        }
        if (s.editing != 0 || k == key::KEY4 || k == key::KEY6) && s.sel < 6 {
            step_cfg(api, s, s.sel, d > 0);
        } else {
            s.sel = if d < 0 {
                if s.sel == 0 { ROW_COUNT - 1 } else { s.sel - 1 }
            } else if s.sel + 1 >= ROW_COUNT {
                0
            } else {
                s.sel + 1
            };
            if s.sel < s.top {
                s.top = s.sel;
            } else if s.sel >= s.top + 4 {
                s.top = s.sel - 3;
            }
        }
        return 1;
    }
    match k {
        key::MENU => {
            if s.sel == 3 {
                step_cfg(api, s, 3, true);
            } else if s.sel == 6 || s.sel == 7 {
                s.seq_kind = if s.sel == 6 { 1 } else { 2 };
                s.seq_step = 0;
                s.seq_rem_ms = 0;
            } else {
                s.editing ^= 1;
            }
            1
        }
        key::EXIT => {
            if s.editing != 0 {
                s.editing = 0;
                1
            } else {
                stop_tone(api, s);
                0
            }
        }
        _ => 0,
    }
}

fn entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let s = st();
    match op {
        KRX_OP_START => {
            on_start(api, s);
            let _ = call_paged(api, PAGE_ROGER_FS, s, 0);
            1
        }
        KRX_OP_EVENT if !arg.is_null() => {
            let ev = unsafe { &*(arg as *const KrxEvent) };
            match ev.kind {
                KRX_EV_KEY => {
                    if ev.payload == key::STATE_RELEASED {
                        s.rep.clear();
                        return 0;
                    }
                    if ev.payload != key::STATE_PRESSED { return 0; }
                    handle_key(api, s, ev.key)
                }
                KRX_EV_ENCODER => {
                    let rc = handle_key(api, s, if (ev.payload as i32) < 0 { key::UP } else { key::DOWN });
                    s.rep.clear();
                    rc
                }
                KRX_EV_TICK => {
                    let dt = (ev.payload as u16).max(16);
                    let mut dirty = false;
                    if let Some(rk) = s.rep.tick(api, dt) {
                        let _ = handle_key(api, s, rk);
                        dirty = true;
                    }
                    if s.seq_kind != 0 {
                        s.seq_dt = dt;
                        dirty |= call_paged(api, PAGE_TONE, s, 0) != 0;
                    }
                    u32::from(dirty)
                }
                _ => 0,
            }
        }
        KRX_OP_RENDER => {
            let _ = call_paged(api, PAGE_TONE, s, 1);
            1
        }
        KRX_OP_EXIT => {
            stop_tone(api, s);
            1
        }
        _ => 0,
    }
}

krx_entry!(entry);
