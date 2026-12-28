//! P1 v2 Block 1 (`PAGE_CFG`): Standardized Settings-Style CW Suite Configuration Menu.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, div_rem_10, icon, key, krx_entry,
    nav::{ROW_ARROW_LEFT, ROW_ARROW_RIGHT, ROW_OUTLINE, ROW_SELECTED, ROW_TOGGLE, ROW_TOGGLE_ON, nav_dir},
    nth_packed_slice, prop,
};
use shared::*;

const LABELS: &[u8] = b"Keyer\0Speed\0Pitch\0TX Mode\0USB Paddle\0QSK Hang\0RX Decode\0Beacon\0";
const KEYER_NAMES: &[u8] = b"Straight\0Iambic A\0Iambic B\0Ultimatic\0Bug\0";
const TX_NAMES: &[u8] = b"Carrier A1A\0Tone FM\0FSK Shift\0Practice\0";
const USB_NAMES: &[u8] = b"Auto\0Reverse\0Off\0";
const QSK_NAMES: &[u8] = b"200ms\0400ms\0700ms\01000ms\0";
const BCN_NAMES: &[u8] = b"Off\05s\015s\030s\0";
const ICONS: [u8; 8] = [
    icon::VFO, icon::CLOCK, icon::AUDIO, icon::SIGNAL, icon::DEVICE, icon::CLOCK, icon::SPECTRUM, icon::PLAY,
];

#[inline(never)]
fn save_cfg(api: &KrxApiTable, st: &CwState) {
    let mut buf = [b'C', b'W', 0, 0, 0, 0, 0, 0, 0, 0];
    let mut i = 0usize;
    while i < 8 {
        buf[2 + i] = st.cfg[i];
        i += 1;
    }
    let _ = api.write_file(CFG_PATH, &buf);
}

#[inline(never)]
fn wrap(cur: u8, inc: bool, max: u8) -> u8 {
    if inc { if cur + 1 >= max { 0 } else { cur + 1 } } else if cur == 0 { max - 1 } else { cur - 1 }
}

#[inline(never)]
fn step_cfg(api: &KrxApiTable, st: &mut CwState, inc: bool) {
    let idx = st.sel.min(CFG_COUNT - 1) as usize;
    match idx {
        0 => st.cfg[0] = wrap(st.cfg[0], inc, 5),
        1 => st.cfg[1] = if inc { (st.cfg[1] + 1).min(45) } else { st.cfg[1].saturating_sub(1).max(5) },
        2 => st.cfg[2] = wrap(st.cfg[2], inc, 11),
        3 => st.cfg[3] = wrap(st.cfg[3], inc, 4),
        4 => st.cfg[4] = wrap(st.cfg[4], inc, 3),
        5 => st.cfg[5] = wrap(st.cfg[5], inc, 4),
        6 => st.cfg[6] ^= 1,
        7 => st.cfg[7] = wrap(st.cfg[7], inc, 4),
        _ => {}
    }
    save_cfg(api, st);
}

#[inline(never)]
fn render_cfg(api: &KrxApiTable, st: &CwState) {
    let mut row = 0u8;
    while row < 4 {
        let idx = st.top + row;
        if idx >= CFG_COUNT { break; }
        let sel = idx == st.sel;
        let ed = sel && st.editing != 0;
        let mut fl = if sel { ROW_SELECTED } else { 0 };
        if idx == 6 {
            fl |= ROW_TOGGLE | if st.cfg[6] != 0 { ROW_TOGGLE_ON } else { 0 };
        } else if ed {
            fl |= ROW_OUTLINE | ROW_ARROW_LEFT | ROW_ARROW_RIGHT;
        }
        let mut nbuf = [b' '; 6];
        let val: &[u8] = match idx {
            0 => nth_packed_slice(KEYER_NAMES, st.cfg[0].min(4)),
            1 => {
                let (d, r) = div_rem_10(st.cfg[1]);
                nbuf[0] = if d > 0 { b'0' + d } else { b' ' };
                nbuf[1] = b'0' + r;
                nbuf[2] = b' ';
                nbuf[3] = b'W';
                if d > 0 { &nbuf[0..4] } else { &nbuf[1..4] }
            }
            2 => {
                // 400 + i * 50 Hz -> i = 0..10
                let i = st.cfg[2].min(10);
                let h = 4 + (i >> 1);
                let t = if (i & 1) != 0 { b'5' } else { b'0' };
                nbuf[0] = b'0' + h;
                nbuf[1] = t;
                nbuf[2] = b'0';
                nbuf[3] = b'H';
                nbuf[4] = b'z';
                &nbuf[0..5]
            }
            3 => nth_packed_slice(TX_NAMES, st.cfg[3].min(3)),
            4 => nth_packed_slice(USB_NAMES, st.cfg[4].min(2)),
            5 => nth_packed_slice(QSK_NAMES, st.cfg[5].min(3)),
            6 => b"",
            _ => nth_packed_slice(BCN_NAMES, st.cfg[7].min(3)),
        };
        api.draw_menu_item(10 + (row as i16) * 13, nth_packed_slice(LABELS, idx), val, ICONS[idx as usize], fl);
        row += 1;
    }
    api.draw_scrollbar(125, 10, 52, st.top as u16, CFG_COUNT as u16, 4);
}

#[inline(never)]
fn on_key(api: &KrxApiTable, st: &mut CwState, k: u8) -> u32 {
    let d = nav_dir(k, api.prop_get(prop::NAV_LAYOUT), st.editing != 0);
    if d != 0 {
        if !st.rep.is_active() {
            st.rep.arm(api, k);
        }
        if st.editing != 0 || k == key::KEY4 || k == key::KEY6 {
            step_cfg(api, st, d > 0);
        } else {
            st.sel = wrap(st.sel, d > 0, CFG_COUNT);
            if st.sel < st.top { st.top = st.sel; }
            else if st.sel >= st.top + 4 { st.top = st.sel - 3; }
        }
        return 1;
    }
    match k {
        key::MENU => {
            if st.sel == 6 {
                step_cfg(api, st, true);
            } else {
                st.editing ^= 1;
            }
            1
        }
        key::EXIT | key::HASH => {
            if st.editing != 0 {
                st.editing = 0;
            } else {
                st.view = VIEW_HUD;
                api.set_status_title(b"CW Keyer");
            }
            1
        }
        _ => 1,
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut CwState) };
    if cmd == 0 {
        render_cfg(api, st);
        1
    } else {
        on_key(api, st, st.op_arg as u8)
    }
}

krx_entry!(entry);
