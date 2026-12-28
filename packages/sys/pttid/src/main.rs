//! `pttid.mod` — Zero-Idle-RAM VFO Extension Module: Multi-Protocol PTT-ID Config & Settings Hook.
#![no_std]
#![no_main]

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_RENDER, KRX_OP_START,
    KrxApiTable, KrxEvent, icon, key, krx_entry,
    nav::{
        KeyRepeat, ROW_ARROW_LEFT, ROW_ARROW_RIGHT, ROW_OUTLINE, ROW_SELECTED, ROW_TOGGLE,
        ROW_TOGGLE_ON, nav_dir,
    },
    nth_packed_slice, prop,
};

const CFG_PATH: &[u8] = b"/pref/app/pttid.cfg";
const LABELS: &[u8] = b"PTT-ID\0Protocol\0Side Beep\0Tone ms\0ID Code\0";
const MODE_NAMES: &[u8] = b"Off\0BOT\0EOT\0Both\0";
const PROTO_NAMES: &[u8] = b"DTMF\0MDC1200\0FSK-ID\05-Tone\0";
const DUR_NAMES: &[u8] = b"40ms\060ms\080ms\0100ms\0";
const ID_PRESETS: &[u8] = b"1234\07388\09901\00042\0";
const ICONS: [u8; 5] = [icon::BELL, icon::VFO, icon::AUDIO, icon::CLOCK, icon::KEY];

#[repr(C)]
struct State {
    cfg: [u8; 5],
    sel: u8,
    top: u8,
    editing: u8,
    rep: KeyRepeat,
}

static mut ST: State = State {
    cfg: [0, 0, 1, 1, 0],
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
    let mut buf = [b'P', b'I', 0, 0, 0, 0, 0];
    let mut i = 0usize;
    while i < 5 {
        buf[2 + i] = s.cfg[i];
        i += 1;
    }
    let _ = api.write_file(CFG_PATH, &buf);
}

#[inline(never)]
fn step_cfg(api: &KrxApiTable, s: &mut State, idx: u8, inc: bool) {
    const MAX: [u8; 5] = [4, 4, 2, 4, 4];
    let i = idx.min(4) as usize;
    let m = MAX[i];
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
            step_cfg(api, s, s.sel, d > 0);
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
            if s.sel == 2 {
                step_cfg(api, s, s.sel, true);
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
            let mut buf = [0u8; 7];
            if api.read_file_at(CFG_PATH, 0, &mut buf) == 7 && buf[0] == b'P' && buf[1] == b'I' {
                let mut i = 0;
                while i < 5 {
                    s.cfg[i] = buf[2 + i];
                    i += 1;
                }
            }
            api.set_status_title(b"PTT-ID");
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
                let val: &[u8] = match idx {
                    0 => nth_packed_slice(MODE_NAMES, s.cfg[0] & 3),
                    1 => nth_packed_slice(PROTO_NAMES, s.cfg[1] & 3),
                    2 => {
                        flags |= ROW_TOGGLE | if (s.cfg[2] & 1) != 0 { ROW_TOGGLE_ON } else { 0 };
                        b""
                    }
                    3 => nth_packed_slice(DUR_NAMES, s.cfg[3] & 3),
                    _ => nth_packed_slice(ID_PRESETS, s.cfg[4] & 3),
                };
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
