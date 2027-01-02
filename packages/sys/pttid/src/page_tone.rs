//! P1 v2 Block 0 (`PAGE_TONE`): Non-Blocking Authentic SelCall (ZVEI-1/2, CCIR-1/2, DTMF),
//! 12 Dynamic `/user/rogers/*.ton` (`KT\x01`) Provisioner & Live Preview Sequencer.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KrxApiTable, Op, icon, krx_entry,
    nav::{ROW_ARROW_LEFT, ROW_ARROW_RIGHT, ROW_OUTLINE, ROW_SELECTED, ROW_TOGGLE, ROW_TOGGLE_ON},
    nth_packed_slice, sub,
};
use shared::*;

const ROW_COUNT: u8 = 8;
const LABELS: &[u8] =
    b"PTT-ID\0SelCall\0Roger/Ring\0Side Beep\0Tone ms\0ID Code\0Test SelCall\0Test Roger\0";
const ALL_VALS: &[u8] = b"\
Off\0BOT\0EOT\0Both\0\
ZVEI-1\0ZVEI-2\0CCIR-1\0CCIR-2\0DTMF\0MDC1200\0FSK-ID\0\
Off\0Classic\0MotoTRBO\0APX TPT\0Cobra\0UV-5RC\0Police\0Quindar\0T40\0TLKR80\0Tiny\0Ring 1\0Ring 2\0\
40ms\060ms\070ms\0100ms\0\
12345\073880\099001\000420\055512\0\
Play\0Run\0";
const VAL_BASE: [u8; 6] = [0, 4, 11, 0, 24, 28];
const VAL_MAX: [u8; 6] = [3, 6, 12, 0, 3, 4];
const ICONS: [u8; 8] = [
    icon::BELL, icon::VFO, icon::AUDIO, icon::AUDIO, icon::CLOCK, icon::KEY, icon::PLAY, icon::PLAY,
];

// Exact ZVEI-1/2 (0..10), CCIR-1/2 (10..20), DTMF (20..30) tone frequency table in Hz
const SELCALL_HZ: [u16; 30] = [
    2400, 1060, 1160, 1270, 1400, 1530, 1670, 1830, 2000, 2200,
    1981, 1124, 1197, 1275, 1358, 1446, 1540, 1640, 1747, 1860,
     941,  697,  770,  852, 1209, 1336, 1477, 1633, 1209, 1477,
];
const ID_CODES: &[u8] = b"12345\073880\099001\000420\055512\0";

#[inline(never)]
fn tick_seq(api: &KrxApiTable, s: &mut PttState) -> u32 {
    if s.seq_kind == 0 {
        return 0;
    }
    if s.seq_rem_ms > s.seq_dt {
        s.seq_rem_ms -= s.seq_dt;
        return 0;
    }
    if s.seq_kind == 1 {
        let code = nth_packed_slice(ID_CODES, s.cfg[5].min(4));
        let idx = s.seq_step as usize;
        if idx >= code.len() {
            s.seq_kind = 0;
            let _ = api.call_op(Op::Aud, sub::aud::TONE as usize, 0, 0);
            return 1;
        }
        let d = (code[idx].wrapping_sub(b'0')).min(9);
        let is_rep = idx > 0 && code[idx] == code[idx - 1];
        let std = s.cfg[1];
        let hz: u16 = if is_rep && std < 4 {
            if std == 0 { 2600 } else if std == 1 { 970 } else { 2110 }
        } else {
            let base: usize = if std < 2 { 0 } else if std < 4 { 10 } else { 20 };
            SELCALL_HZ[base + (d as usize)]
        };
        const DURS: [u16; 4] = [40, 60, 70, 100];
        let dur = DURS[(s.cfg[4] & 3) as usize];
        let _ = api.call_op(Op::Aud, (sub::aud::TONE as usize) | ((hz as usize) << 8), dur as usize, 0);
        s.seq_rem_ms = dur;
        s.seq_step += 1;
        return 1;
    }
    let preset = if s.cfg[2] == 0 { 1 } else { s.cfg[2].min(12) };
    let (hz, dur) = roger_note(preset, s.seq_step);
    if dur == 0 {
        s.seq_kind = 0;
        let _ = api.call_op(Op::Aud, sub::aud::TONE as usize, 0, 0);
        return 1;
    }
    let _ = api.call_op(Op::Aud, sub::aud::TONE as usize, hz as usize, dur as usize);
    s.seq_rem_ms = dur;
    s.seq_step += 1;
    1
}

#[inline(never)]
fn render(api: &KrxApiTable, s: &PttState) {
    api.clear();
    let mut row = 0u8;
    while row < 4 {
        let idx = s.top + row;
        if idx >= ROW_COUNT { break; }
        let sel = idx == s.sel;
        let ed = sel && s.editing != 0;
        let mut fl = if sel { ROW_SELECTED } else { 0 };
        if idx == 3 {
            fl |= ROW_TOGGLE | if s.cfg[3] != 0 { ROW_TOGGLE_ON } else { 0 };
        } else if ed {
            fl |= ROW_OUTLINE | ROW_ARROW_LEFT | ROW_ARROW_RIGHT;
        }
        let val: &[u8] = if idx == 3 {
            b""
        } else if idx < 6 {
            let vi = VAL_BASE[idx as usize] + s.cfg[idx as usize].min(VAL_MAX[idx as usize]);
            nth_packed_slice(ALL_VALS, vi)
        } else {
            let running = (idx == 6 && s.seq_kind == 1) || (idx == 7 && s.seq_kind == 2);
            nth_packed_slice(ALL_VALS, 33 + u8::from(running))
        };
        api.draw_menu_item(10 + (row as i16) * 13, nth_packed_slice(LABELS, idx), val, ICONS[idx as usize], fl);
        row += 1;
    }
    api.draw_scrollbar(125, 10, 52, s.top as u16, ROW_COUNT as u16, 4);
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let s = unsafe { &mut *(arg as *mut PttState) };
    if cmd == 1 {
        render(api, s);
        1
    } else {
        tick_seq(api, s)
    }
}

krx_entry!(entry);
