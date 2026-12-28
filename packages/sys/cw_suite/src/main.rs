//! `cw_suite.mod` — Zero-Idle-RAM VFO Extension Module: CW Keyer, Pitch, Mode & Macro Config.
#![no_std]
#![no_main]

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_RENDER, KRX_OP_START,
    KrxApiTable, KrxEvent, Op, icon, key, krx_entry,
    nav::{KeyRepeat, ROW_ARROW_LEFT, ROW_ARROW_RIGHT, ROW_OUTLINE, ROW_SELECTED, nav_dir},
    nth_packed_slice, prop, sub,
};

const CFG_PATH: &[u8] = b"/pref/app/cw.cfg";
const LABELS: &[u8] = b"CW Keyer\0Speed\0Pitch\0TX Mode\0Test Macro\0";
const VALS: &[u8] = b"Off\0Str\0IambA\0IambB\0Ulti\0Bug\010W\014W\018W\022W\026W\032W\0500Hz\0600Hz\0700Hz\0800Hz\0Carrier\0ToneFM\0Pract\0CQ\0DE\0RST599\073 TU\0";
const VAL_BASE: [u8; 5] = [0, 6, 12, 16, 19];
const VAL_MAX: [u8; 5] = [6, 6, 4, 3, 4];
const ICONS: [u8; 5] = [icon::VFO, icon::CLOCK, icon::AUDIO, icon::SIGNAL, icon::PLAY];

#[repr(C)]
struct State {
    cfg: [u8; 6],
    sel: u8,
    top: u8,
    editing: u8,
    rep: KeyRepeat,
}

static mut ST: State = State {
    cfg: [0, 2, 2, 0, 0, 0],
    sel: 0,
    top: 0,
    editing: 0,
    rep: KeyRepeat::new(),
};

#[inline(always)]
fn st() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(always)]
fn save_cfg(api: &KrxApiTable, s: &State) {
    let mut buf = [b'C', b'W', 0, 0, 0, 0, 0, 0];
    let mut i = 0usize;
    while i < 6 {
        buf[2 + i] = s.cfg[i];
        i += 1;
    }
    let _ = api.write_file(CFG_PATH, &buf);
}

#[inline(never)]
fn step_cfg(api: &KrxApiTable, s: &mut State, idx: u8, inc: bool, fire_macro: bool) {
    let i = idx.min(4) as usize;
    if fire_macro && i == 4 {
        let hz: usize = 500 + (s.cfg[2].min(3) as usize) * 100;
        let _ = api.call_op(Op::Aud, sub::aud::TONE as usize, hz, 80);
        return;
    }
    let m = VAL_MAX[i];
    let c = s.cfg[i];
    s.cfg[i] = if inc { if c + 1 >= m { 0 } else { c + 1 } } else if c == 0 { m - 1 } else { c - 1 };
    save_cfg(api, s);
}

#[inline(never)]
fn handle_key(api: &KrxApiTable, s: &mut State, k: u8) -> u32 {
    let d = nav_dir(k, api.prop_get(prop::NAV_LAYOUT), s.editing != 0);
    if d != 0 {
        if !s.rep.is_active() {
            s.rep.arm(api, k);
        }
        if s.editing != 0 || k == key::KEY4 || k == key::KEY6 {
            step_cfg(api, s, s.sel, d > 0, false);
        } else {
            s.sel = if d < 0 {
                if s.sel == 0 { 4 } else { s.sel - 1 }
            } else if s.sel >= 4 {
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
            if s.sel == 4 && s.editing == 0 {
                step_cfg(api, s, 4, true, true);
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
            s.sel = 0;
            s.top = 0;
            s.editing = 0;
            s.rep.clear();
            let mut buf = [0u8; 8];
            if api.read_file_at(CFG_PATH, 0, &mut buf) == 8 && buf[0] == b'C' && buf[1] == b'W' {
                let mut i = 0;
                while i < 6 {
                    s.cfg[i] = buf[2 + i];
                    i += 1;
                }
            }
            api.set_status_title(b"CW Suite");
            1
        }
        KRX_OP_RENDER => {
            api.clear();
            let mut row = 0u8;
            while row < 4 {
                let idx = s.top + row;
                if idx >= 5 {
                    break;
                }
                let y = 10 + (row as i16) * 13;
                let is_sel = idx == s.sel;
                let mut flags = if is_sel { ROW_SELECTED } else { 0 };
                if is_sel && s.editing != 0 {
                    flags |= ROW_OUTLINE | ROW_ARROW_LEFT | ROW_ARROW_RIGHT;
                }
                let val = nth_packed_slice(VALS, VAL_BASE[idx as usize] + s.cfg[idx as usize]);
                api.draw_menu_item(y, nth_packed_slice(LABELS, idx), val, ICONS[idx as usize], flags);
                row += 1;
            }
            api.draw_scrollbar(125, 10, 52, s.top as u16, 5, 4);
            api.commit();
            1
        }
        KRX_OP_EVENT if !arg.is_null() => {
            let ev = unsafe { &*(arg as *const KrxEvent) };
            match ev.kind {
                KRX_EV_TICK => {
                    if let Some(rk) = s.rep.tick(api, ev.payload as u16) {
                        handle_key(api, s, rk)
                    } else {
                        0
                    }
                }
                KRX_EV_ENCODER if ev.payload != 0 => {
                    handle_key(api, s, if (ev.payload as i32) > 0 { key::DOWN } else { key::UP })
                }
                KRX_EV_KEY => {
                    if ev.payload == key::STATE_RELEASED {
                        s.rep.clear();
                        return 0;
                    }
                    if ev.payload == key::STATE_PRESSED {
                        handle_key(api, s, ev.key)
                    } else {
                        0
                    }
                }
                _ => 0,
            }
        }
        _ => 0,
    }
}

krx_entry!(entry);
