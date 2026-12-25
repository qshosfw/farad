//! `cw_suite.mod` — Zone A Deep VFO Plugin: CW Keyer (`Str`/`IambA`/`IambB`/`Ulti`/`Bug`),
//! Adaptive Live Morse Decoder Tape, Animated Q4 Zero-Beat Bar, QSO Macros & Settings UI.
#![no_std]
#![no_main]

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_EV_KEY, KRX_OP_EVENT,
    KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, Op, SVC_VFO_MENU, SVC_VFO_RX,
    SVC_VFO_SLOT, VFO_MENU_OP_ADJUST, VFO_MENU_OP_COUNT, VFO_MENU_OP_GET_ROW, VFO_MENU_OP_OPEN,
    VFO_PIPE_RX_CLOSE, VFO_PIPE_RX_OPEN, VFO_PIPE_RX_TICK, VFO_SLOT_CENTER_BAR, VFO_SLOT_OP_QUERY,
    VFO_SLOT_OP_RENDER, VFO_SLOT_OPPOSITE_HALF, VfoMenuRow, VfoPipeCtx, VfoSlotCtx, key, krx_entry,
    nth_packed_slice, sub, util::copy_bytes,
};

const CFG_PATH: &[u8] = b"/pref/app/cw.cfg";
const LABELS: &[u8] = b"CW Keyer\0CW WPM\0CW Pitch\0CW Mode\0CW Macro\0";
const VALS: &[u8] =
    b"Off\0Str\0IambA\0IambB\0Ulti\0Bug\010W\014W\018W\022W\026W\032W\0500Hz\0600Hz\0700Hz\0800Hz\0Carrier\0ToneFM\0Pract\0CQ\0DE\0RST599\073 TU\0";
const VAL_BASE: [u8; 5] = [0, 6, 12, 16, 19];
const MORSE_TREE: &[u8; 64] = b"  ETIANMSURWDKGOHVF L PJBXCYZQ  54 3   2       16       7   8 90";

#[repr(C)]
struct State {
    cfg: [u8; 6], // [keyer, wpm_idx, pitch_idx, tx_mode, macro_idx, pinned]
    sel: u8,
    ui_open: u8,
    morse_node: u8,
    mark_ticks: u8,
    space_ticks: u8,
    afc_q4: i16,
    dec_len: u8,
    dec_buf: [u8; 16],
}

static mut ST: State = State {
    cfg: [2, 2, 2, 0, 0, 0],
    sel: 0,
    ui_open: 0,
    morse_node: 1,
    mark_ticks: 0,
    space_ticks: 0,
    afc_q4: 0,
    dec_len: 0,
    dec_buf: [b' '; 16],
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
fn dither(api: &KrxApiTable, x0: u8, y0: u8, w: u8, h: u8) {
    let fb = api.framebuffer_ptr();
    if fb.is_null() { return; }
    let mut y = y0;
    let y1 = y0.saturating_add(h).min(64);
    let x1 = x0.saturating_add(w).min(128);
    while y < y1 {
        let row = ((y as usize) >> 3) << 7;
        let bit = 1u8 << (y & 7);
        let mut x = x0;
        while x < x1 {
            if ((x ^ y) & 1) == 0 { unsafe { *fb.add(row + x as usize) |= bit; } }
            x += 1;
        }
        y += 1;
    }
}

#[inline(never)]
fn flush_sym(s: &mut State) {
    let n = s.morse_node as usize;
    if n > 1 && n < 64 && MORSE_TREE[n] != b' ' {
        push_char(s, MORSE_TREE[n]);
    }
    s.morse_node = 1;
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
fn val_for(s: &State, idx: u8) -> &'static [u8] {
    let i = idx.min(4) as usize;
    nth(VALS, VAL_BASE[i] + s.cfg[i])
}

#[inline(never)]
fn step_cfg(api: &KrxApiTable, s: &mut State, idx: u8, inc: bool, fire: bool) {
    let i = idx.min(4) as usize;
    if i == 4 && fire {
        let m = val_for(s, 4);
        s.dec_len = copy_bytes(&mut s.dec_buf, 0, m) as u8;
        let _ = api.call_op(Op::RfTune, sub::rf_tune::BURST as usize, 0, 80);
        return;
    }
    const MAX: [u8; 5] = [6, 6, 4, 3, 4];
    let m = MAX[i];
    let c = s.cfg[i];
    s.cfg[i] = if inc { if c + 1 >= m { 0 } else { c + 1 } } else if c == 0 { m - 1 } else { c - 1 };
    if i == 0 { s.cfg[5] = u8::from(s.cfg[0] != 0); }
    let buf = [b'C', b'W', s.cfg[0], s.cfg[1], s.cfg[2], s.cfg[3], s.cfg[4], s.cfg[5]];
    let _ = api.write_file(CFG_PATH, &buf);
}

#[inline(never)]
fn push_char(s: &mut State, ch: u8) {
    if s.dec_len < 16 {
        s.dec_buf[s.dec_len as usize] = ch;
        s.dec_len += 1;
    } else {
        let mut i = 0usize;
        while i < 15 { s.dec_buf[i] = s.dec_buf[i + 1]; i += 1; }
        s.dec_buf[15] = ch;
    }
}

unsafe extern "C" fn svc_rx(op: u32, _api: *const KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() { return 0; }
    let ctx = unsafe { &*(param as *const VfoPipeCtx) };
    let s = st();
    if s.cfg[0] == 0 || (ctx.mod_mode != 5 && s.cfg[5] == 0) { return 0; }
    match op as u8 {
        VFO_PIPE_RX_OPEN => {
            if s.space_ticks >= 5 {
                flush_sym(s);
                if s.space_ticks >= 12 { push_char(s, b' '); }
            }
            s.mark_ticks = 1;
            s.space_ticks = 0;
        }
        VFO_PIPE_RX_TICK => s.mark_ticks = s.mark_ticks.saturating_add(1),
        VFO_PIPE_RX_CLOSE => {
            let next = s.morse_node.saturating_mul(2).saturating_add(u8::from(s.mark_ticks >= 3));
            s.morse_node = if next < 64 { next } else { 1 };
            s.mark_ticks = 0;
            s.space_ticks = 1;
        }
        _ => {}
    }
    1
}

unsafe extern "C" fn svc_slot(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() { return 0; }
    let api = unsafe { &*api };
    let ctx = unsafe { &*(param as *const VfoSlotCtx) };
    let s = st();
    if s.cfg[0] == 0 || (ctx.mod_mode != 5 && s.cfg[5] == 0) { return 0; }
    if ctx.region_id != VFO_SLOT_CENTER_BAR && ctx.region_id != VFO_SLOT_OPPOSITE_HALF { return 0; }
    if op == VFO_SLOT_OP_QUERY { return 1; }
    if op == VFO_SLOT_OP_RENDER {
        let y0 = ctx.y as i16;
        rect(api, 0, y0, 128, ctx.h, COLOR_CLEAR);
        if ctx.region_id == VFO_SLOT_CENTER_BAR {
            let tgt = ((ctx.afc_raw >> 4).clamp(-34, 34)) << 4;
            s.afc_q4 += (tgt - s.afc_q4) >> 2;
            rect(api, 1, y0 + 1, 18, 7, COLOR_FILL);
            txt(api, 3, y0 + 7, val_for(s, 1), COLOR_CLEAR, ALIGN_LEFT);
            dither(api, 56, ctx.y + 1, 17, 6);
            rect(api, 24, y0 + 4, 74, 1, COLOR_FILL);
            rect(api, 63 + (s.afc_q4 >> 4), y0 + 2, 3, 5, COLOR_FILL);
            txt(api, 126, y0 + 7, val_for(s, 0), COLOR_FILL, ALIGN_RIGHT);
        } else {
            if s.space_ticks > 0 && (ctx.flags & 2) == 0 {
                s.space_ticks = s.space_ticks.saturating_add(1);
                if s.space_ticks == 5 { flush_sym(s); }
            }
            dither(api, 0, ctx.y + 1, 128, 9);
            rect(api, 2, y0 + 2, 26, 7, COLOR_FILL);
            txt(api, 4, y0 + 8, if s.cfg[3] == 2 { b"PRAC" } else { b"CW RX" }, COLOR_CLEAR, ALIGN_LEFT);
            txt(api, 126, y0 + 8, val_for(s, 2), COLOR_FILL, ALIGN_RIGHT);
            let msg: &[u8] = if s.dec_len == 0 { b"CQ DE FARAD ..." } else { &s.dec_buf[..s.dec_len as usize] };
            txt(api, 4, y0 + 20, msg, COLOR_FILL, ALIGN_LEFT);
        }
        return 1;
    }
    0
}

unsafe extern "C" fn svc_menu(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    let api = unsafe { &*api };
    let s = st();
    match op {
        VFO_MENU_OP_COUNT => 5,
        VFO_MENU_OP_GET_ROW if !param.is_null() => {
            let row = unsafe { &mut *(param as *mut VfoMenuRow) };
            let idx = (row.item_id as u8).min(4);
            row.label = [0; 12];
            row.value = [0; 12];
            let _ = copy_bytes(&mut row.label, 0, nth(LABELS, idx));
            let _ = copy_bytes(&mut row.value, 0, val_for(s, idx));
            row.flags = 1;
            1
        }
        VFO_MENU_OP_ADJUST | VFO_MENU_OP_OPEN => {
            let idx = (param as usize & 0xFFFF) as u8;
            step_cfg(api, s, idx, op == VFO_MENU_OP_OPEN || ((param as usize) >> 16) != 0, op == VFO_MENU_OP_OPEN && idx == 4);
            1
        }
        _ => 0,
    }
}

fn entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let s = st();
    match op {
        KRX_OP_START => {
            let mut buf = [0u8; 8];
            if api.read_file_at(CFG_PATH, 0, &mut buf) == 8 && buf[0] == b'C' && buf[1] == b'W' {
                let mut i = 0;
                while i < 6 { s.cfg[i] = buf[2 + i]; i += 1; }
            }
            if !arg.is_null() { s.ui_open = 1; return 1; }
            s.ui_open = 0;
            let _ = api.register_hook(SVC_VFO_SLOT, 2, svc_slot);
            let _ = api.register_hook(SVC_VFO_RX, 1, svc_rx);
            let _ = api.register_hook(SVC_VFO_MENU, 2, svc_menu);
            0
        }
        KRX_OP_RENDER if s.ui_open != 0 => {
            rect(api, 0, 8, 128, 56, COLOR_CLEAR);
            dither(api, 0, 8, 128, 9);
            rect(api, 2, 9, 64, 7, COLOR_FILL);
            txt(api, 4, 15, b"CW SUITE CFG", COLOR_CLEAR, ALIGN_LEFT);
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
                    key::KEY4 => step_cfg(api, s, s.sel, false, false),
                    key::KEY6 | key::STAR => step_cfg(api, s, s.sel, true, false),
                    key::MENU => step_cfg(api, s, s.sel, true, s.sel == 4),
                    key::EXIT => return 0,
                    _ => {}
                }
                return 1;
            }
            0
        }
        KRX_OP_EXIT => {
            if s.ui_open == 0 {
                let _ = api.release_hook(SVC_VFO_SLOT);
                let _ = api.release_hook(SVC_VFO_RX);
                let _ = api.release_hook(SVC_VFO_MENU);
            }
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
