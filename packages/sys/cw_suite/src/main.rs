//! `cw_suite.mod` — Zero-Idle-RAM VFO Extension Module: CW Keyer, Pitch, Mode & Macro Config.
#![no_std]
#![no_main]

use kern_sdk::{
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_OP_EVENT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent,
    Op, icon, key, krx_entry, nth_packed_slice, sub,
};

const CFG_PATH: &[u8] = b"/pref/app/cw.cfg";
const SETTINGS_PKG: &[u8] = b"/apps/settings.pkg";
const ROW_SELECTED: u8 = 1 << 0;

const LABELS: &[u8] = b"CW Keyer\0Speed\0Pitch\0TX Mode\0Test Macro\0";
const VALS: &[u8] = b"Off\0Str\0IambA\0IambB\0Ulti\0Bug\010W\014W\018W\022W\026W\032W\0500Hz\0600Hz\0700Hz\0800Hz\0Carrier\0ToneFM\0Pract\0CQ\0DE\0RST599\073 TU\0";
const VAL_BASE: [u8; 5] = [0, 6, 12, 16, 19];
const VAL_MAX: [u8; 5] = [6, 6, 4, 3, 4];
const ICONS: [u8; 5] = [icon::VFO, icon::CLOCK, icon::AUDIO, icon::SIGNAL, icon::PLAY];

#[repr(C)]
struct State {
    cfg: [u8; 6], // [keyer, wpm_idx, pitch_idx, tx_mode, macro_idx, pinned]
    sel: u8,
    top: u8,
    from_settings: u8,
}

static mut ST: State = State { cfg: [0, 2, 2, 0, 0, 0], sel: 0, top: 0, from_settings: 0 };

#[inline(always)]
fn st() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(never)]
fn save_cfg(api: &KrxApiTable, s: &State) {
    let mut buf = [b'C', b'W', 0, 0, 0, 0, 0, 0];
    let mut i = 0usize;
    while i < 6 { buf[2 + i] = s.cfg[i]; i += 1; }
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
            let mut buf = [0u8; 8];
            if api.read_file_at(CFG_PATH, 0, &mut buf) == 8 && buf[0] == b'C' && buf[1] == b'W' {
                let mut i = 0;
                while i < 6 { s.cfg[i] = buf[2 + i]; i += 1; }
            }
            api.set_status_title(b"CW Suite");
            1
        }
        KRX_OP_RENDER => {
            api.clear();
            let mut row = 0u8;
            while row < 4 {
                let idx = s.top + row;
                if idx >= 5 { break; }
                let y = 10 + (row as i16) * 13;
                let flags = if idx == s.sel { ROW_SELECTED } else { 0 };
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
                key::KEY4 => step_cfg(api, s, s.sel, false, false),
                key::KEY6 | key::STAR => step_cfg(api, s, s.sel, true, false),
                key::MENU => step_cfg(api, s, s.sel, true, s.sel == 4),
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
