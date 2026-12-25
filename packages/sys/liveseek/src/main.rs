//! `liveseek.mod` — Zero-Idle-RAM VFO Extension Module: LiveSeek Spectrum Config & Settings Hook.
#![no_std]
#![no_main]

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_OP_EVENT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent,
    icon, key, krx_entry, nth_packed_slice,
};

const CFG_PATH: &[u8] = b"/pref/app/liveseek.cfg";
const SETTINGS_PKG: &[u8] = b"/apps/settings.pkg";
const ROW_SELECTED: u8 = 1 << 0;
const ROW_TOGGLE: u8 = 1 << 3;
const ROW_TOGGLE_ON: u8 = 1 << 4;

const LABELS: &[u8] = b"LiveSeek\0Style\0Hold\0Peak Hold\0Squelch Line\0";
const MODE_NAMES: &[u8] = b"Off\0Auto\0Pin\0Bar\0";
const STYLE_NAMES: &[u8] = b"Bayer\0Solid\0Crest\0";
const HOLD_NAMES: &[u8] = b"0.5s\01.0s\02.0s\04.0s\0";
const ICONS: [u8; 5] = [icon::SIGNAL, icon::DISPLAY, icon::CLOCK, icon::LEVELS, icon::VFO];

#[repr(C)]
struct State {
    cfg: [u8; 5], // [mode, style, hold_idx, peak_on, sql_on]
    sel: u8,
    top: u8,
    from_settings: u8,
}

static mut ST: State = State { cfg: [0, 0, 1, 1, 1], sel: 0, top: 0, from_settings: 0 };

#[inline(always)]
fn st() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(never)]
fn save_cfg(api: &KrxApiTable, s: &State) {
    let mut buf = [b'L', b'S', 0, 0, 0, 0, 0];
    let mut i = 0usize;
    while i < 5 { buf[2 + i] = s.cfg[i]; i += 1; }
    let _ = api.write_file(CFG_PATH, &buf);
}

#[inline(never)]
fn step_cfg(api: &KrxApiTable, s: &mut State, idx: u8, inc: bool) {
    const MAX: [u8; 5] = [4, 3, 4, 2, 2];
    let i = idx.min(4) as usize;
    let m = MAX[i];
    s.cfg[i] = if inc { (s.cfg[i] + 1) % m } else { (s.cfg[i] + m - 1) % m };
    save_cfg(api, s);
}

fn entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let s = st();
    match op {
        KRX_OP_START => {
            s.sel = 0;
            s.top = 0;
            s.from_settings = u8::from(!arg.is_null());
            let mut buf = [0u8; 7];
            if api.read_file_at(CFG_PATH, 0, &mut buf) == 7 && buf[0] == b'L' && buf[1] == b'S' {
                let mut i = 0;
                while i < 5 { s.cfg[i] = buf[2 + i]; i += 1; }
            }
            api.set_status_title(b"LiveSeek");
            1
        }
        KRX_OP_RENDER => {
            api.clear();
            let mut row = 0u8;
            while row < 4 {
                let idx = s.top + row;
                if idx >= 5 { break; }
                let y = 10 + (row as i16) * 13;
                let mut flags = if idx == s.sel { ROW_SELECTED } else { 0 };
                let val: &[u8] = match idx {
                    0 => nth_packed_slice(MODE_NAMES, s.cfg[0] & 3),
                    1 => nth_packed_slice(STYLE_NAMES, s.cfg[1].min(2)),
                    2 => nth_packed_slice(HOLD_NAMES, s.cfg[2] & 3),
                    3 => { flags |= ROW_TOGGLE | if (s.cfg[3] & 1) != 0 { ROW_TOGGLE_ON } else { 0 }; b"" }
                    _ => { flags |= ROW_TOGGLE | if (s.cfg[4] & 1) != 0 { ROW_TOGGLE_ON } else { 0 }; b"" }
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
            let mut k = 0xFFu8;
            if ev.kind == KRX_EV_KEY && ev.payload == key::STATE_PRESSED {
                k = ev.key;
            } else if ev.kind == KRX_EV_ENCODER && ev.payload != 0 {
                k = if (ev.payload as i32) > 0 { key::DOWN } else { key::UP };
            } else {
                return 0;
            }
            match k {
                key::UP | key::KEY2 => s.sel = if s.sel == 0 { 4 } else { s.sel - 1 },
                key::DOWN | key::KEY8 => s.sel = if s.sel >= 4 { 0 } else { s.sel + 1 },
                key::KEY4 => step_cfg(api, s, s.sel, false),
                key::KEY6 | key::MENU | key::STAR => step_cfg(api, s, s.sel, true),
                key::EXIT => {
                    if s.from_settings != 0 {
                        let _ = api.launch_pkg(SETTINGS_PKG);
                        return 1;
                    }
                    return 0;
                }
                _ => return 0,
            }
            if s.sel < s.top { s.top = s.sel; }
            else if s.sel >= s.top + 4 { s.top = s.sel - 3; }
            1
        }
        _ => 0,
    }
}

krx_entry!(entry);
