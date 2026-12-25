//! `pttid.mod` — Zone A Deep VFO Plugin: Multi-Protocol PTT-ID (`DTMF`/`MDC1200`/`FSK`/`5-Tone`),
//! Side-Beep Ready Cue, Animated Bayer-Dithered `SLOT_CENTER_BAR` Banner & Settings UI.
#![no_std]
#![no_main]

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_EV_KEY, KRX_OP_EVENT,
    KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, Op, SVC_VFO_MENU, SVC_VFO_PTT,
    SVC_VFO_RX, SVC_VFO_SLOT, VFO_MENU_OP_ADJUST, VFO_MENU_OP_COUNT, VFO_MENU_OP_GET_ROW,
    VFO_MENU_OP_OPEN, VFO_PIPE_POST_TX, VFO_PIPE_PRE_TX, VFO_PIPE_RX_OPEN, VFO_SLOT_CENTER_BAR,
    VFO_SLOT_OP_QUERY, VFO_SLOT_OP_RENDER, VfoMenuRow, VfoSlotCtx, key, krx_entry,
    nth_packed_slice, sub, util::copy_bytes,
};

const CFG_PATH: &[u8] = b"/pref/app/pttid.cfg";
const LABELS: &[u8] = b"PTT-ID\0Protocol\0SideBeep\0Tone ms\0ID Code\0";
const MODE_NAMES: &[u8] = b"Off\0BOT\0EOT\0Both\0";
const PROTO_NAMES: &[u8] = b"DTMF\0MDC1200\0FSK-ID\05-Tone\0";
const ONOFF: &[u8] = b"Off\0On\0";
const DUR_NAMES: &[u8] = b"40ms\060ms\080ms\0100ms\0";
const DUR_MS: [u8; 4] = [40, 60, 80, 100];
const ID_PRESETS: &[u8] = b"1234\07388\09901\00042\0";

#[repr(C)]
struct State {
    cfg: [u8; 5], // [mode, proto, side_beep, dur_idx, id_idx]
    sel: u8,
    ui_open: u8,
    banner_ticks: u8,
    banner_kind: u8,
}

static mut ST: State = State {
    cfg: [0, 0, 1, 1, 0],
    sel: 0,
    ui_open: 0,
    banner_ticks: 0,
    banner_kind: 0,
};

#[inline(always)]
fn st() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn dither(api: &KrxApiTable, x0: i16, y0: i16, w: i16, h: i16) {
    let fb = api.framebuffer_ptr();
    if fb.is_null() { return; }
    let mut y = y0.max(0);
    let y1 = (y0 + h).min(64);
    let x1 = (x0 + w).min(128);
    while y < y1 {
        let row = ((y as usize) >> 3) << 7;
        let bit = 1u8 << (y & 7);
        let mut x = x0.max(0);
        while x < x1 {
            if ((x ^ y) & 1) == 0 { unsafe { *fb.add(row + x as usize) |= bit; } }
            x += 1;
        }
        y += 1;
    }
}

#[inline(never)]
fn txt(api: &KrxApiTable, x: i16, y: i16, s: &[u8], col: u8, align: i16) {
    api.draw_text(x, y, s, FONT_TOMTHUMB, col, align);
}

#[inline(never)]
fn nth(tbl: &'static [u8], idx: u8) -> &'static [u8] {
    nth_packed_slice(tbl, idx)
}

#[inline(never)]
fn reg(api: &KrxApiTable, id: u16, p: u16, f: unsafe extern "C" fn(u32, *const KrxApiTable, *const ()) -> u32) {
    let _ = api.register_hook(id, p, f);
}

#[inline(never)]
fn unreg(api: &KrxApiTable, id: u16) {
    let _ = api.release_hook(id);
}

#[inline(never)]
fn val_for(s: &State, idx: u8) -> &'static [u8] {
    match idx {
        0 => nth(MODE_NAMES, s.cfg[0] & 3),
        1 => nth(PROTO_NAMES, s.cfg[1] & 3),
        2 => nth(ONOFF, s.cfg[2] & 1),
        3 => nth(DUR_NAMES, s.cfg[3] & 3),
        _ => nth(ID_PRESETS, s.cfg[4] & 3),
    }
}

#[inline(never)]
fn step_cfg(api: &KrxApiTable, s: &mut State, idx: u8, inc: bool) {
    const MAX: [u8; 5] = [4, 4, 2, 4, 4];
    let i = idx.min(4) as usize;
    let m = MAX[i];
    let c = s.cfg[i];
    s.cfg[i] = if inc { if c + 1 >= m { 0 } else { c + 1 } } else if c == 0 { m - 1 } else { c - 1 };
    let buf = [b'P', b'T', s.cfg[0], s.cfg[1], s.cfg[2], s.cfg[3], s.cfg[4]];
    let _ = api.write_file(CFG_PATH, &buf);
}

#[inline(never)]
fn emit_burst(api: &KrxApiTable, s: &State) {
    let code = nth(ID_PRESETS, s.cfg[4] & 3);
    let dur = DUR_MS[(s.cfg[3] & 3) as usize] as usize;
    for &ch in code {
        if ch >= b'0' && ch <= b'9' {
            let _ = api.call_op(Op::RfTune, sub::rf_tune::DTMF as usize, (ch - b'0') as usize, dur);
        }
    }
    if s.cfg[2] != 0 {
        let _ = api.call_op(Op::RfTune, sub::rf_tune::BURST as usize, 0, 35);
    }
}

unsafe extern "C" fn svc_ptt(op: u32, api: *const KrxApiTable, _param: *const ()) -> u32 {
    let api = unsafe { &*api };
    let s = st();
    let mode = s.cfg[0] & 3;
    let want = if op as u8 == VFO_PIPE_PRE_TX { 1 } else if op as u8 == VFO_PIPE_POST_TX { 2 } else { 0 };
    if want != 0 && (mode == want || mode == 3) {
        emit_burst(api, s);
        s.banner_kind = want;
        s.banner_ticks = 24;
        return 1;
    }
    0
}

unsafe extern "C" fn svc_rx(op: u32, _api: *const KrxApiTable, _param: *const ()) -> u32 {
    let s = st();
    if op as u8 == VFO_PIPE_RX_OPEN && s.cfg[0] != 0 && s.cfg[1] == 1 {
        s.banner_kind = 3;
        s.banner_ticks = 18;
        return 1;
    }
    0
}

unsafe extern "C" fn svc_slot(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() { return 0; }
    let api = unsafe { &*api };
    let ctx = unsafe { &*(param as *const VfoSlotCtx) };
    let s = st();
    if ctx.region_id != VFO_SLOT_CENTER_BAR || s.banner_ticks == 0 { return 0; }
    if op == VFO_SLOT_OP_QUERY { return 1; }
    if op == VFO_SLOT_OP_RENDER {
        s.banner_ticks -= 1;
        let y0 = ctx.y as i16;
        rect(api, 0, y0, 128, ctx.h, COLOR_CLEAR);
        dither(api, 0, y0, (((s.banner_ticks as i16) * 5) + 8).min(128), ctx.h as i16);
        rect(api, 1, y0 + 1, 34, 7, COLOR_FILL);
        txt(api, 3, y0 + 7, nth(PROTO_NAMES, s.cfg[1] & 3), COLOR_CLEAR, ALIGN_LEFT);
        let lbl: &[u8] = if s.banner_kind == 1 { b"BOT TX" } else if s.banner_kind == 2 { b"EOT TX" } else { b"RX ID" };
        txt(api, 40, y0 + 7, lbl, COLOR_FILL, ALIGN_LEFT);
        rect(api, 98, y0 + 1, 28, 7, COLOR_FILL);
        txt(api, 124, y0 + 7, nth(ID_PRESETS, s.cfg[4] & 3), COLOR_CLEAR, ALIGN_RIGHT);
        return 1;
    }
    0
}

unsafe extern "C" fn svc_menu(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    let api = unsafe { &*api };
    let s = st();
    match op {
        VFO_MENU_OP_COUNT => 4,
        VFO_MENU_OP_GET_ROW if !param.is_null() => {
            let row = unsafe { &mut *(param as *mut VfoMenuRow) };
            let idx = (row.item_id as u8).min(3);
            row.label = [0; 12];
            row.value = [0; 12];
            let _ = copy_bytes(&mut row.label, 0, nth(LABELS, idx));
            let _ = copy_bytes(&mut row.value, 0, val_for(s, idx));
            row.flags = 1;
            1
        }
        VFO_MENU_OP_ADJUST | VFO_MENU_OP_OPEN => {
            step_cfg(api, s, (param as usize & 0xFFFF) as u8, op == VFO_MENU_OP_OPEN || ((param as usize) >> 16) != 0);
            1
        }
        _ => 0,
    }
}

fn entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let s = st();
    match op {
        KRX_OP_START => {
            let mut buf = [0u8; 7];
            if api.read_file_at(CFG_PATH, 0, &mut buf) == 7 && buf[0] == b'P' && buf[1] == b'T' {
                let mut i = 0;
                while i < 5 { s.cfg[i] = buf[2 + i]; i += 1; }
            }
            if !arg.is_null() { s.ui_open = 1; return 1; }
            s.ui_open = 0;
            reg(api, SVC_VFO_PTT, 2, svc_ptt);
            reg(api, SVC_VFO_RX, 2, svc_rx);
            reg(api, SVC_VFO_SLOT, 3, svc_slot);
            reg(api, SVC_VFO_MENU, 3, svc_menu);
            0
        }
        KRX_OP_RENDER if s.ui_open != 0 => {
            rect(api, 0, 8, 128, 56, COLOR_CLEAR);
            dither(api, 0, 8, 128, 9);
            rect(api, 2, 9, 60, 7, COLOR_FILL);
            txt(api, 4, 15, b"PTT-ID CFG", COLOR_CLEAR, ALIGN_LEFT);
            let mut i = 0u8;
            while i < 5 {
                let y = 19 + (i as i16) * 9;
                let sel = i == s.sel;
                if sel { rect(api, 2, y, 124, 9, COLOR_FILL); }
                let col = if sel { COLOR_CLEAR } else { COLOR_FILL };
                txt(api, 5, y + 7, nth(LABELS, i), col, ALIGN_LEFT);
                txt(api, 123, y + 7, val_for(s, i), col, ALIGN_RIGHT);
                i += 1;
            }
            api.commit();
            1
        }
        KRX_OP_EVENT if s.ui_open != 0 && !arg.is_null() => {
            let ev = unsafe { &*(arg as *const KrxEvent) };
            if ev.kind == KRX_EV_KEY && ev.payload == key::STATE_PRESSED {
                match ev.key {
                    key::UP => s.sel = if s.sel == 0 { 4 } else { s.sel - 1 },
                    key::DOWN => s.sel = if s.sel >= 4 { 0 } else { s.sel + 1 },
                    key::KEY4 => step_cfg(api, s, s.sel, false),
                    key::KEY6 | key::MENU | key::STAR => step_cfg(api, s, s.sel, true),
                    key::EXIT => return 0,
                    _ => {}
                }
                return 1;
            }
            0
        }
        KRX_OP_EXIT => {
            if s.ui_open == 0 {
                unreg(api, SVC_VFO_PTT);
                unreg(api, SVC_VFO_RX);
                unreg(api, SVC_VFO_SLOT);
                unreg(api, SVC_VFO_MENU);
            }
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
