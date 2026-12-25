//! `liveseek.mod` — Zone A Deep VFO Plugin: Animated Dithered LiveSeek Spectrum + Settings UI.
#![no_std]
#![no_main]

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_EV_KEY, KRX_OP_EVENT,
    KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, SVC_VFO_MENU, SVC_VFO_SLOT,
    SVC_VFO_TUNE, VFO_MENU_OP_ADJUST, VFO_MENU_OP_COUNT, VFO_MENU_OP_GET_ROW, VFO_MENU_OP_OPEN,
    VFO_SLOT_CENTER_BAR, VFO_SLOT_OP_QUERY, VFO_SLOT_OP_RENDER, VFO_SLOT_OPPOSITE_HALF, VfoMenuRow,
    VfoPipeCtx, VfoSlotCtx, key, krx_entry, nth_packed_slice, util::copy_bytes,
};

const CFG_PATH: &[u8] = b"/pref/app/liveseek.cfg";
const LABELS: &[u8] = b"LiveSeek\0Style\0Hold\0PeakHold\0Sql Line\0";
const MODE_NAMES: &[u8] = b"Off\0Auto\0Pin\0Bar\0";
const STYLE_NAMES: &[u8] = b"Bayer\0Solid\0Crest\0";
const HOLD_NAMES: &[u8] = b"0.5s\01.0s\02.0s\04.0s\0";
const ONOFF: &[u8] = b"Off\0On\0";
const HOLD_TICKS: [u8; 4] = [16, 32, 64, 128];

#[repr(C)]
struct State {
    cfg: [u8; 5], // [mode, style, hold_idx, peak_on, sql_on]
    sel: u8,
    ui_open: u8,
    hold_ticks: u8,
    slide_q4: i16,
    head: u8,
    bars: [u8; 32],
    peaks: [u8; 32],
}

static mut ST: State = State {
    cfg: [1, 0, 1, 1, 1],
    sel: 0,
    ui_open: 0,
    hold_ticks: 0,
    slide_q4: 20 << 4,
    head: 0,
    bars: [0; 32],
    peaks: [0; 32],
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
        1 => nth(STYLE_NAMES, s.cfg[1].min(2)),
        2 => nth(HOLD_NAMES, s.cfg[2] & 3),
        3 => nth(ONOFF, s.cfg[3] & 1),
        _ => nth(ONOFF, s.cfg[4] & 1),
    }
}

#[inline(never)]
fn step_cfg(api: &KrxApiTable, s: &mut State, idx: u8, inc: bool) {
    const MAX: [u8; 5] = [4, 3, 4, 2, 2];
    let i = idx.min(4) as usize;
    let m = MAX[i];
    let c = s.cfg[i];
    s.cfg[i] = if inc { if c + 1 >= m { 0 } else { c + 1 } } else if c == 0 { m - 1 } else { c - 1 };
    if i == 0 && s.cfg[0] != 0 {
        s.hold_ticks = HOLD_TICKS[(s.cfg[2] & 3) as usize];
    }
    let buf = [b'L', b'S', s.cfg[0], s.cfg[1], s.cfg[2], s.cfg[3], s.cfg[4]];
    let _ = api.write_file(CFG_PATH, &buf);
}

#[inline(never)]
fn render_spec(api: &KrxApiTable, s: &mut State, ctx: &VfoSlotCtx, is_bar: bool) {
    if s.hold_ticks > 0 && (ctx.flags & 4) == 0 { s.hold_ticks -= 1; }
    let mut y0 = ctx.y as i16;
    let h = ctx.h as i16;
    rect(api, 0, y0, 128, ctx.h, COLOR_CLEAR);
    if !is_bar {
        s.slide_q4 -= (s.slide_q4 + 3) >> 2;
        y0 += s.slide_q4 >> 4;
        dither(api, 2, y0.max(0) as u8, 124, 1);
        if s.cfg[4] != 0 {
            let sh = ((ctx.squelch_lvl.min(9) as i16) * (h - 5)) >> 4;
            dither(api, 0, (y0 + h - 2 - sh).max(0) as u8, 128, 1);
        }
    }
    let cols: usize = if is_bar { 26 } else { 32 };
    let max_h = if is_bar { 7 } else { h - 4 };
    let off = if is_bar { 6 } else { 0 };
    let mut c = 0usize;
    while c < cols {
        let bi = ((s.head as usize) + c + off) & 31;
        let bh = (((s.bars[bi] as i16) * max_h) >> 8).min(max_h);
        let px = (c as i16) << 2;
        if bh > 0 {
            let top = y0 + h - 1 - bh;
            if s.cfg[1] == 0 {
                dither(api, px as u8, (top + 1).max(0) as u8, 3, (bh - 1) as u8);
                rect(api, px, top, 3, 1, COLOR_FILL);
            } else {
                rect(api, px, top, 3, if s.cfg[1] == 2 { bh.min(2) } else { bh } as u8, COLOR_FILL);
            }
        }
        if !is_bar && s.cfg[3] != 0 && s.peaks[bi] > 0 {
            let ph = (((s.peaks[bi] as i16) * max_h) >> 8).min(max_h);
            rect(api, px, y0 + h - 1 - ph, 3, 1, COLOR_FILL);
            if (ctx.tick_div & 3) == 0 && s.peaks[bi] > s.bars[bi] {
                s.peaks[bi] -= 4.min(s.peaks[bi] - s.bars[bi]);
            }
        }
        c += 1;
    }
    let bx = if is_bar { 106 } else { 2 };
    rect(api, bx, y0 + 1, 21, 7, COLOR_FILL);
    txt(api, bx + 2, y0 + 7, b"SEEK", COLOR_CLEAR, ALIGN_LEFT);
}

unsafe extern "C" fn svc_tune(_op: u32, _api: *const KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() { return 0; }
    let ctx = unsafe { &*(param as *const VfoPipeCtx) };
    let s = st();
    if s.cfg[0] != 0 {
        let norm = ((ctx.rssi_dbm as i32 + 127).clamp(0, 84) * 3) as u8;
        let idx = s.head as usize;
        s.bars[idx] = norm;
        if norm > s.peaks[idx] { s.peaks[idx] = norm; }
        s.head = (s.head + 1) & 31;
        if s.hold_ticks == 0 { s.slide_q4 = 20 << 4; }
        s.hold_ticks = HOLD_TICKS[(s.cfg[2] & 3) as usize];
    }
    1
}

unsafe extern "C" fn svc_slot(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() { return 0; }
    let api = unsafe { &*api };
    let ctx = unsafe { &*(param as *const VfoSlotCtx) };
    let s = st();
    if s.cfg[0] == 0 { return 0; }
    let active = s.cfg[0] == 2 || s.hold_ticks > 0 || (ctx.flags & 4) != 0;
    let is_bar = s.cfg[0] == 3;
    let want = if is_bar { VFO_SLOT_CENTER_BAR } else { VFO_SLOT_OPPOSITE_HALF };
    if ctx.region_id != want || !active { return 0; }
    if op == VFO_SLOT_OP_QUERY { return 1; }
    if op == VFO_SLOT_OP_RENDER { render_spec(api, s, ctx, is_bar); return 1; }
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
            if api.read_file_at(CFG_PATH, 0, &mut buf) == 7 && buf[0] == b'L' && buf[1] == b'S' {
                let mut i = 0;
                while i < 5 { s.cfg[i] = buf[2 + i]; i += 1; }
            }
            if !arg.is_null() { s.ui_open = 1; return 1; }
            s.ui_open = 0;
            reg(api, SVC_VFO_TUNE, 1, svc_tune);
            reg(api, SVC_VFO_SLOT, 1, svc_slot);
            reg(api, SVC_VFO_MENU, 1, svc_menu);
            0
        }
        KRX_OP_RENDER if s.ui_open != 0 => {
            rect(api, 0, 8, 128, 56, COLOR_CLEAR);
            dither(api, 0, 8, 128, 9);
            rect(api, 2, 9, 64, 7, COLOR_FILL);
            txt(api, 4, 15, b"LIVESEEK CFG", COLOR_CLEAR, ALIGN_LEFT);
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
                unreg(api, SVC_VFO_TUNE);
                unreg(api, SVC_VFO_SLOT);
                unreg(api, SVC_VFO_MENU);
            }
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
