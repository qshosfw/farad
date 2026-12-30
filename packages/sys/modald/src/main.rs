//! `modald.dmn` — native Farad UI modal, picker, crash, lock, HUD & widget daemon (`0 B` ROM).
//!
//! Matches Farad's canonical visual language (`src/gfx/src/elements/{frame,row,meter,badge}.rs`):
//! - Full-width `128 px` slide-up sheets with 1 px clear top separator, 1 px rounded outer frame,
//!   and 9 px inverted negated header bar (`FONT_TOMTHUMB`, left-aligned title + right counter).
//! - **Human-language crash & launch-error expansion**: resident firmware passes terse raw tokens
//!   (`F<1..8> <app> [+0x<pc>|OP:0x<op>]` or `L<0..F>`) so barebones ROM drops verbose error prose
//!   (`-684 B` firmware Flash!), while `modald.dmn` expands them into crisp Farad dialogs.
//! - **Option sheets & pickers (`kind == 3`)**: `FONT_MUMATRIX` rows, gliding rounded selection
//!   capsule, 7×7 radio rings (`checked` vs hovered), 7×7 checkboxes (`[x] `/`[ ] `), authentic
//!   14×7 Farad capsule toggle switches (`[+] `/`[-] `), hairline dividers (`--`), marquee scroll,
//!   and `COLOR_DARK_GRAY` track scrollbar.
//! - **Lock / Sleep / Force-Quit (`kind == 4`)**, **`[F]` HUD (`kind == 5`)**, and **reusable
//!   `.pkg` widgets (`MODAL_HOOK_OP_WIDGET = 2`)**.
//! - **Zero passive cost**: `WAIT_MASK = 0` (`0%` CPU, `0 B` stack when idle); single BSS scratch.
#![no_std]
#![no_main]

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_DARK_GRAY, COLOR_FILL, COLOR_LIGHT_GRAY,
    FONT_MUMATRIX, FONT_TOMTHUMB, KRX_OP_EXIT, KRX_OP_START, KrxApiTable, KrxTextReq, Op,
    div_rem_10, hook_id, krx_entry, sub,
};

const SVC_MODAL: u16 = {
    let h = hook_id(b"sys.modal.ui");
    let f = (h ^ (h >> 16)) as u16;
    if f == 0 { 1 } else { f }
};
const MODAL_HOOK_OP_RENDER: u32 = 1;
const MODAL_HOOK_OP_WIDGET: u32 = 2;
const ANIM_MAX: i16 = 32;

/// Compact in-RAM UI literals (0 flash reads for `[F]` drawer, sheets, badges & lock view):
/// `0..5` F-key contexts, `5..13` built-in shortcut labels (`1..=7` + `App`),
/// `13` F-key cap chars (`1..9,0,*,M,S1,S2`), `14..18` badge/lock literals, `18` self KRX path.
/// Rich 3-line crash & launch-error diagnostics are embedded inside `/apps/modald.dmn` (`SEC_BLOCK_MAP` 0xFF, `0 B` SRAM).
static SYS_STRS: &[u8] = b"\
F:Global\0F:VFO\0F:Home\0F:Prefs\0F:App\0\
Torch\0Prefs\0Lock\0Home\0Sleep\0TX Lck\0Color\0App\0\
1234567890*MS1S2\0M\0EXIT\0#\0HOLD\0TO UNLOCK\0/apps/modald.dmn\0";

#[repr(C)]
struct InlineBytes<const N: usize> {
    len: u8,
    buf: [u8; N],
}

#[repr(C)]
struct KernelDialog {
    hold_ms: u16,
    held_ms: u16,
    holding: u8,
    title: InlineBytes<20>,
    msg: InlineBytes<64>,
    ok: InlineBytes<10>,
    cancel: InlineBytes<10>,
}

#[repr(C)]
struct KernelSheet {
    title_len: u8,
    opts_len: u8,
    count: u8,
    selected: u8,
    scroll: u8,
    radio: u8,
    checked: u8,
    buf: [u8; 161],
}

#[repr(C)]
struct KernelLockView {
    y_offset: i8,
    icon_id: u8,
    pct: u8,
    flags: u8,
    title_ptr: u32,
    title_len: u16,
    msg_len: u16,
    msg_ptr: u32,
}

#[repr(C)]
struct KernelCtxRule {
    slot: u8,
    ctx: u8,
    action: u16,
}

/// Exact `#[repr(C)]` mirror of `KeyConfig` (64 B) for zero-copy F-drawer rendering.
#[repr(C)]
struct KernelKeyConfig {
    _hdr: [u8; 10],
    actions: [u16; 19],
    ctx_rules: [KernelCtxRule; 3],
    _crc32: u32,
}

#[repr(C)]
struct ModalWidgetReq {
    x: i16,
    y: i16,
    w: u8,
    h: u8,
    val: u8,
    flags: u8,
    ptr: u32,
    len: u16,
    _pad: u16,
}

#[repr(C)]
struct State {
    last_seq: u8,
    phase: u8,
    open: i16,
    sel_fp: i16,
    last_ms: u32,
}

static mut ST: State = unsafe { core::mem::zeroed() };

#[inline(always)]
fn st() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(always)]
const fn xy(x: i16, y: i16) -> u32 {
    ((x as u16) as u32) | (((y as u16) as u32) << 16)
}

#[inline(always)]
const fn whc(w: u8, h: u8, c: u8) -> u32 {
    (w as u32) | ((h as u32) << 8) | ((c as u32) << 16)
}

#[inline(always)]
const fn lfca(len: usize, font: u8, c: u8, align: i16) -> u32 {
    (len as u32 & 0xFF)
        | ((font as u32) << 8)
        | ((c as u32) << 16)
        | (((align as u8) as u32) << 24)
}

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, whc: u32) {
    api.fill_rect(x, y, (whc & 0xFF) as u8, ((whc >> 8) & 0xFF) as u8, (whc >> 16) as u8);
}

#[inline(never)]
fn nth_cstr(ptr: u32, total_len: usize, idx: u8) -> (u32, usize) {
    let src = ptr as *const u8;
    let mut cur = 0u8;
    let mut i = 0usize;
    while i < total_len {
        let start = i;
        while i < total_len && unsafe { *src.add(i) } != 0 {
            i += 1;
        }
        if cur == idx {
            return (unsafe { src.add(start) as u32 }, i - start);
        }
        cur = cur.wrapping_add(1);
        i += 1;
    }
    (0, 0)
}

#[inline(never)]
fn sys_str(idx: u8) -> (u32, usize) {
    nth_cstr(SYS_STRS.as_ptr() as u32, SYS_STRS.len(), idx)
}

/// Unified sandbox-safe text draw / measure (`pos == 0` measures width in `FONT_TOMTHUMB`).
#[inline(never)]
fn text_op(api: &KrxApiTable, pos: u32, ptr: u32, meta: u32) -> i16 {
    let len = ((meta & 0xFF) as usize).min(32);
    if ptr == 0 || len == 0 {
        return 0;
    }
    let mut tmp = core::mem::MaybeUninit::<[u8; 32]>::uninit();
    let dst = tmp.as_mut_ptr() as *mut u8;
    let src = ptr as *const u8;
    let mut i = 0usize;
    while i < len {
        unsafe { *dst.add(i) = *src.add(i) };
        i += 1;
    }
    let is_meas = pos == 0;
    let req = KrxTextReq {
        text: dst as *const u8,
        x: (pos & 0xFFFF) as i16,
        y: (pos >> 16) as i16,
        len: len as u16,
        arg: (meta >> 24) as u8 as i16,
        font: if is_meas { FONT_TOMTHUMB } else { ((meta >> 8) & 0xFF) as u8 },
        color: ((meta >> 16) & 0xFF) as u8,
        flags: u8::from(is_meas),
        _pad: 0,
    };
    api.call_op(Op::GfxText, &raw const req as usize, 0, 0) as u16 as i16
}

#[inline(always)]
fn draw_raw_text(api: &KrxApiTable, pos: u32, ptr: u32, meta: u32) {
    let _ = text_op(api, pos, ptr, meta);
}

#[inline(always)]
fn measure_raw(api: &KrxApiTable, ptr: u32, len: usize) -> i16 {
    text_op(api, 0, ptr, len as u32)
}

#[inline(never)]
fn draw_tt(api: &KrxApiTable, pos: u32, ptr: u32, len: usize) {
    draw_raw_text(api, pos, ptr, lfca(len, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT));
}

#[inline(never)]
fn capsule(api: &KrxApiTable, x: i16, y: i16, whc_v: u32) {
    rect(api, x, y, whc_v);
    if ((whc_v >> 16) as u8) == COLOR_FILL {
        api.clear_corners(x, y, (whc_v & 0xFF) as u8, ((whc_v >> 8) & 0xFF) as u8);
    }
}

#[inline(never)]
fn draw_farad_sheet(api: &KrxApiTable, yh: u32, tptr: u32, tlen: usize) {
    let sheet_y = (yh & 0xFFFF) as i16;
    let vis_h = (64 - sheet_y).min((yh >> 16) as i16) as u8;
    if sheet_y > 0 {
        rect(api, 0, sheet_y - 1, whc(128, 1, COLOR_CLEAR));
    }
    capsule(api, 0, sheet_y, whc(128, vis_h, COLOR_FILL));
    if vis_h > 10 {
        rect(api, 1, sheet_y + 9, whc(126, vis_h - 10, COLOR_CLEAR));
    }
    draw_raw_text(
        api,
        xy(3, sheet_y + 6),
        tptr,
        lfca(tlen.min(22), FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT),
    );
}

/// Canonical Farad 7 px inverted keycap box (`gfx::elements::draw_key_badge_box` geometry):
/// sharp square corners, `box_w = measure_text(key) + 4`, 1 px top/bottom margin (`baseline = y + 5`).
#[inline(never)]
fn draw_key_badge(api: &KrxApiTable, pos: u32, kptr: u32, klen_fill: u32) -> i16 {
    let x = (pos & 0xFFFF) as i16;
    let y = (pos >> 16) as i16;
    let klen = (klen_fill & 0xFF) as usize;
    let fill = ((klen_fill >> 8) & 0xFF) as u8;
    let bw = (measure_raw(api, kptr, klen) + 4).max(7) as u8;
    rect(api, x, y, whc(bw, 7, fill));
    draw_raw_text(api, xy(x + 2, y + 5), kptr, lfca(klen, FONT_TOMTHUMB, fill ^ 1, ALIGN_LEFT));
    bw as i16
}

#[inline(never)]
fn draw_sys_badge(api: &KrxApiTable, pos: u32, idx: u8) -> i16 {
    let (kp, kl) = sys_str(idx);
    draw_key_badge(api, pos, kp, (kl as u32) | ((COLOR_FILL as u32) << 8))
}

#[inline(never)]
fn draw_counter(api: &KrxApiTable, y: i16, a: u8, b: u8) {
    let mut buf = core::mem::MaybeUninit::<[u8; 8]>::uninit();
    let p = buf.as_mut_ptr() as *mut u8;
    let mut n = 0usize;
    let mut v = a.min(99);
    let mut done = false;
    loop {
        let (q, r) = div_rem_10(v);
        if q != 0 {
            unsafe { *p.add(n) = b'0' + q };
            n += 1;
        }
        unsafe { *p.add(n) = b'0' + r };
        n += 1;
        if done {
            break;
        }
        unsafe { *p.add(n) = b'/' };
        n += 1;
        v = b.min(99);
        done = true;
    }
    draw_raw_text(api, xy(125, y), p as u32, lfca(n, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_RIGHT));
}

#[inline(never)]
fn udiv_u8(api: &KrxApiTable, num: u32, den: u32, cap: u8) -> u8 {
    (api.udivmod(num, den) as u8).min(cap)
}

#[inline(never)]
fn slide_y(sheet_h: u8, open: i16) -> i16 {
    (64 - sheet_h as i16 + (((sheet_h as i16) * (ANIM_MAX - open)) >> 5)).min(64)
}

#[inline(never)]
fn ease(cur: i16, tgt: i16) -> i16 {
    let d = tgt - cur;
    if d == 0 {
        cur
    } else {
        let s = d >> 1;
        cur + if s != 0 { s } else if d > 0 { 1 } else { -1 }
    }
}

#[inline(never)]
fn draw_lines(api: &KrxApiTable, mut ptr: *const u8, len: usize, mut y: i16, max_lines: u8) {
    let end = unsafe { ptr.add(len) };
    let mut ln = 0u8;
    while ptr < end && ln < max_lines {
        let start = ptr;
        let mut n = 0usize;
        while ptr < end && n < 30 {
            let ch = unsafe { *ptr };
            if ch == b'\n' || ch == 0 {
                break;
            }
            ptr = unsafe { ptr.add(1) };
            n += 1;
        }
        draw_tt(api, xy(4, y), start as u32, n);
        if ptr >= end || unsafe { *ptr } == 0 {
            break;
        }
        ptr = unsafe { ptr.add(1) };
        y += 7;
        ln += 1;
    }
}

/// Unified Farad 7 px control: `mode` bits `0..2` (`0=Radio`, `1=Checkbox`, `2=Toggle`),
/// bit `2` = `on`, bits `8..16` = `fg`.
#[inline(never)]
fn draw_control(api: &KrxApiTable, x: i16, y: i16, spec: u32) {
    let mode = spec & 3;
    let on = (spec & 4) != 0;
    let fg = (spec >> 8) as u8;
    let bg = fg ^ 1;
    let is_tog = mode == 2;
    let w: u8 = if is_tog { 14 } else { 7 };
    capsule(api, x, y, whc(w, 7, fg));
    if !is_tog || !on {
        rect(api, x + 1, y + 1, whc(w - 2, 5, bg));
    }
    if is_tog {
        rect(api, x + if on { 9 } else { 2 }, y + 2, whc(3, 3, if on { bg } else { fg }));
    } else if on {
        let is_cb = mode == 1;
        rect(api, x + 2, y + 2 + is_cb as i16, whc(3 - is_cb as u8, 3 - is_cb as u8, fg));
        if is_cb {
            rect(api, x + 4, y + 2, whc(1, 2, fg));
        }
    }
}

/// Canonical Farad 6 px bordered progress bar (`gfx::elements::meter::draw_progress_bar` geometry)
/// with smooth 3x fractional sub-pixel optical grayscale leading edge.
#[inline(never)]
fn draw_pct_bar(api: &KrxApiTable, x: i16, y: i16, w_p_fl: u32) {
    let w = (w_p_fl & 0xFF) as u8;
    let p = (((w_p_fl >> 8) & 0xFF) as u8).min(100) as u32;
    let fl = (w_p_fl >> 16) as u8;
    let fg = if (fl & 0x81) == 0x81 { COLOR_CLEAR } else { COLOR_FILL };
    let span = w - 2;
    rect(api, x, y, whc(w, 6, fg));
    rect(api, x + 1, y + 1, whc(span, 4, fg ^ 1));
    let total_steps = ((span as u32 * 3 * p + 50) * 41) >> 12;
    let full = (((total_steps * 171) >> 9) as u8).min(span);
    let partial = total_steps.wrapping_sub((full as u32) * 3) as u8;
    if full > 0 {
        rect(api, x + 1, y + 1, whc(full, 4, fg));
    }
    if partial > 0 && partial < 3 && full < span {
        let edge = if partial == 2 { COLOR_DARK_GRAY } else { COLOR_LIGHT_GRAY };
        rect(api, x + 1 + full as i16, y + 1, whc(1, 4, edge));
    }
    if (fl & 0x80) != 0 {
        rect(api, x + full as i16, y - 1, whc(3, 8, fg));
    }
}

#[inline(never)]
fn read_self(api: &KrxApiTable, off: u32, dst: &mut [u8]) -> usize {
    let (pp, pl) = sys_str(19);
    api.read_file_at(unsafe { core::slice::from_raw_parts(pp as *const u8, pl) }, off, dst)
}

#[inline(never)]
fn render_dialog(api: &KrxApiTable, d: &KernelDialog, s: &mut State) {
    let is_hold = d.hold_ms > 0;
    let mlen = d.msg.len as usize;
    let mp = d.msg.buf.as_ptr();
    let mut rec = 0xFFu8;
    if mlen >= 2 {
        let (b0, b1) = unsafe { (*mp, *mp.add(1)) };
        if mlen >= 3 && b0 == b'F' && unsafe { *mp.add(2) } == b' ' {
            let f = b1.wrapping_sub(b'1');
            if f < 8 { rec = f; }
        } else if mlen == 2 && b0 == b'L' {
            let l = b1.wrapping_sub(if b1 <= b'9' { b'0' } else { b'A' - 10 });
            if l < 16 { rec = 8 + l; }
        }
    }
    let is_flt = rec < 8;
    let mut exp_uninit = core::mem::MaybeUninit::<[u8; 96]>::uninit();
    let exp = unsafe { &mut *exp_uninit.as_mut_ptr() };
    let has_exp = if rec < 24 && read_self(api, 8, exp) == 96 {
        let p = exp.as_ptr();
        let hdr_len = unsafe { *(p as *const u16) } as u32;
        let psz = unsafe { *(p.add(92) as *const u32) };
        let res_off = (hdr_len + psz + 3) & !3;
        read_self(api, res_off + 16 + ((rec as u32) << 7), exp) > 0 && exp[0] != 0
    } else {
        false
    };

    let sheet_h: u8 = if is_hold || has_exp || mlen > 26 { 46 } else { 34 };
    let sheet_y = slide_y(sheet_h, s.open);
    if sheet_y >= 64 {
        return;
    }

    let (tptr, tlen, body_off) = if has_exp && is_flt {
        let (tp, tl) = nth_cstr(exp.as_ptr() as u32, 96, 0);
        (tp, tl, tl + 1)
    } else {
        (d.title.buf.as_ptr() as u32, d.title.len as usize, 0)
    };
    draw_farad_sheet(api, xy(sheet_y, sheet_h as i16), tptr, tlen);
    if s.open < 14 {
        return;
    }

    let mut dy = sheet_y + 15;
    if has_exp {
        if is_flt {
            draw_tt(api, xy(4, dy), unsafe { mp.add(3) as u32 }, mlen - 3);
            dy += 7;
        }
        draw_lines(api, unsafe { exp.as_ptr().add(body_off) }, 96 - body_off, dy, if is_flt { 2 } else { 3 });
    } else {
        draw_lines(api, mp, mlen, dy, if is_hold { 2 } else { 3 });
    }

    if is_hold && sheet_y + 31 <= 64 {
        draw_pct_bar(api, 4, sheet_y + 25, whc(120, udiv_u8(api, (d.held_ms as u32) * 100, d.hold_ms as u32, 100), 0));
    }

    let by = sheet_y + sheet_h as i16 - 9;
    if by < 64 {
        if d.ok.len > 0 {
            let bw = draw_sys_badge(api, xy(4, by), 14);
            draw_tt(api, xy(4 + bw + 2, by + 5), d.ok.buf.as_ptr() as u32, d.ok.len as usize);
        }
        if d.cancel.len > 0 {
            let clen = d.cancel.len as usize;
            let cptr = d.cancel.buf.as_ptr() as u32;
            let cw = measure_raw(api, cptr, clen);
            let _ = draw_sys_badge(api, xy(124 - 22 - cw, by), 15);
            draw_raw_text(
                api,
                xy(124, by + 5),
                cptr,
                lfca(clen, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT),
            );
        }
    }
}

#[inline(never)]
fn render_sheet(api: &KrxApiTable, sh_in: &KernelSheet, s: &mut State) -> bool {
    let sheet_h: u8 = 12 + sh_in.count.min(3) * 12;
    let sheet_y = slide_y(sheet_h, s.open);
    if sheet_y >= 64 {
        return false;
    }

    let tlen = sh_in.title_len as usize;
    let opts_ptr = unsafe { sh_in.buf.as_ptr().add(tlen) as u32 };
    draw_farad_sheet(api, xy(sheet_y, sheet_h as i16), sh_in.buf.as_ptr() as u32, tlen);

    if sh_in.count > 0 {
        draw_counter(api, sheet_y + 6, sh_in.selected.saturating_add(1), sh_in.count);
    }

    let radio = sh_in.radio != 0;
    let list_top = sheet_y + 11;

    if sh_in.count > 0 {
        let hy = list_top + (s.sel_fp >> 2);
        if hy >= list_top && hy <= 53 {
            capsule(api, 3, hy, whc(119, 11, COLOR_FILL));
        }
    }

    let show_rows = sh_in.count.saturating_sub(sh_in.scroll).min(3);
    let mut need_marquee = false;
    let mut row = 0u8;
    while row < show_rows {
        let idx = sh_in.scroll + row;
        let ry = list_top + (row as i16) * 12;
        if ry <= 54 {
            let is_sel = idx == sh_in.selected;
            let fg = if is_sel { COLOR_CLEAR } else { COLOR_FILL };
            let (optr, olen) = nth_cstr(opts_ptr, sh_in.opts_len as usize, idx);
            if olen > 0 {
                let op = optr as *const u8;
                let b0 = unsafe { *op };
                let b1 = if olen > 1 { unsafe { *op.add(1) } } else { 0 };
                if olen >= 2 && b0 == b'-' && b1 == b'-' {
                    rect(api, 6, ry + 5, whc(113, 1, COLOR_DARK_GRAY));
                } else {
                    let brk = olen >= 4 && b0 == b'[' && unsafe { *op.add(2) } == b']';
                    let is_tog = brk && (b1 == b'+' || b1 == b'-');
                    let is_cb = brk && !is_tog;
                    let (base_off, disp_len) = if brk { (4, olen - 4) } else { (0, olen) };
                    let tx = if is_cb || radio {
                        let on = if is_cb { (b1 | 0x20) == b'x' } else { idx == sh_in.checked };
                        draw_control(
                            api,
                            6,
                            ry + 2,
                            u32::from(is_cb) | (u32::from(on) << 2) | ((fg as u32) << 8),
                        );
                        16
                    } else {
                        if is_sel {
                            rect(api, 6 + ((s.phase >> 3) & 1) as i16, ry + 4, whc(2, 3, fg));
                        }
                        12
                    };
                    if is_tog {
                        draw_control(api, 105, ry + 2, 2 | (u32::from(b1 == b'+') << 2) | ((fg as u32) << 8));
                    }
                    let off = if is_sel && disp_len > 16 {
                        need_marquee = true;
                        ((s.phase >> 3) as usize).min(disp_len - 16)
                    } else {
                        0
                    };
                    draw_raw_text(
                        api,
                        xy(tx, ry + 8),
                        optr + (base_off + off) as u32,
                        lfca(disp_len.min(16), FONT_MUMATRIX, fg, ALIGN_LEFT),
                    );
                }
            }
        }
        row += 1;
    }

    if sh_in.count > 3 && list_top < 56 {
        rect(api, 125, list_top, whc(1, 32, COLOR_DARK_GRAY));
        let off = udiv_u8(api, (sh_in.scroll as u32) * 22, (sh_in.count - 3) as u32, 22);
        rect(api, 124, list_top + off as i16, whc(3, 10, COLOR_FILL));
    }
    need_marquee
}

#[inline(never)]
fn render_widget(api: &KrxApiTable, wkind: u8, req: &ModalWidgetReq) -> u32 {
    let fg = (req.flags & 1) ^ 1;
    match wkind {
        0 => capsule(api, req.x, req.y, whc(req.w, req.h, fg)),
        1 | 2 => draw_pct_bar(api, req.x, req.y, whc(req.w, req.val, if wkind == 2 { 0x80 | (req.flags & 1) } else { 0 })),
        3 | 4 => draw_control(api, req.x, req.y, (if wkind == 3 { 2 } else { ((req.flags >> 1) & 1) as u32 }) | (u32::from(req.val != 0) << 2) | ((fg as u32) << 8)),
        5 => {
            let _ = draw_key_badge(api, xy(req.x, req.y), req.ptr, (req.len as u32) | ((fg as u32) << 8));
        }
        _ => return 0,
    }
    1
}

#[inline(never)]
fn render_f_drawer(api: &KrxApiTable, kc: &KernelKeyConfig, y_ctx: u16) {
    let y_off = (y_ctx & 0xFF) as i8;
    let arg1 = (y_ctx >> 8) as u8;
    let cur_ctx = arg1 & 0x0F;
    let rem_nib = arg1 >> 4;
    let sy = (22 + y_off as i16).min(64);
    if sy >= 64 {
        return;
    }
    let (tp, tl) = sys_str(cur_ctx.min(4));
    draw_farad_sheet(api, xy(sy, 42), tp, tl);
    rect(api, 1, sy + 9, whc(rem_nib << 3, 1, COLOR_DARK_GRAY));
    rect(api, 64, sy + 11, whc(1, 29, COLOR_DARK_GRAY));

    let (fkeys, _) = sys_str(13);
    let mut drawn = 0u8;
    let mut total = 0u8;
    let mut sl = 5usize;
    while sl < 19 {
        let mut id = unsafe { *kc.actions.as_ptr().add(sl) };
        let mut ovr = false;
        let mut r = 0usize;
        while r < 3 {
            let cr = unsafe { &*kc.ctx_rules.as_ptr().add(r) };
            if cr.ctx == cur_ctx && cr.slot as usize == sl {
                id = cr.action;
                ovr = true;
                break;
            }
            r += 1;
        }
        if id != 0 {
            total += 1;
            if drawn < 6 {
                let cx: i16 = if (drawn & 1) == 0 { 4 } else { 67 };
                let cy = sy + 12 + ((drawn >> 1) as i16) * 10;
                if cy < 58 {
                    let two = sl >= 17;
                    let klen = 1 + two as u32;
                    let koff = if two { 12 + ((sl - 17) << 1) } else { sl - 5 };
                    let bw = draw_key_badge(api, xy(cx, cy), fkeys + koff as u32, klen | ((COLOR_FILL as u32) << 8));
                    let mut lx = cx + bw + 2;
                    if ovr {
                        rect(api, lx, cy + 2, whc(2, 3, COLOR_FILL));
                        lx += 3;
                    }
                    let (lp, ll) = sys_str(4 + if id <= 7 { id as u8 } else { 8 });
                    draw_tt(api, xy(lx, cy + 5), lp, ll);
                }
                drawn += 1;
            }
        }
        sl += 1;
    }
    draw_counter(api, sy + 6, drawn, total);
}

#[inline(never)]
fn render_lock_sheet(api: &KrxApiTable, lv: &KernelLockView) {
    let sy = (28 + lv.y_offset as i16).min(64);
    if sy >= 64 {
        return;
    }
    draw_farad_sheet(api, xy(sy, 36), lv.title_ptr, lv.title_len as usize);
    if sy > 46 {
        return;
    }
    let fl = lv.flags;
    if (fl & 1) != 0 {
        // Authentic OG hold sheet (`gfx::views::dialog::draw_lock_sheet`):
        // 8x8 icon + prompt + crisp 120x6 bordered progress bar with 3x optical grayscale edge
        api.draw_icon(6, sy + 11, lv.icon_id, COLOR_FILL);
        draw_tt(api, xy(17, sy + 17), lv.msg_ptr, lv.msg_len as usize);
        draw_pct_bar(api, 4, sy + 23, whc(120, lv.pct, 0));
    } else if (fl & 2) != 0 {
        // Iconic OG centered "HOLD [#] TO UNLOCK" on unified baseline `sy + 23`
        let (hp, hl) = sys_str(17);
        draw_raw_text(api, xy(47, sy + 23), hp, lfca(hl, FONT_TOMTHUMB, COLOR_FILL, ALIGN_RIGHT));
        let bw = draw_sys_badge(api, xy(50, sy + 18), 16);
        let (up, ul) = sys_str(18);
        draw_tt(api, xy(50 + bw + 2, sy + 23), up, ul);
    } else {
        // Mathematically centered icon + message (sandbox-safe stack-bounced width!)
        let mlen = lv.msg_len as usize;
        let sx = (64 - ((11 + measure_raw(api, lv.msg_ptr, mlen)) >> 1)).max(4);
        api.draw_icon(sx, sy + 17, lv.icon_id, COLOR_FILL);
        draw_tt(api, xy(sx + 11, sy + 23), lv.msg_ptr, mlen);
    }
}

unsafe extern "C" fn service(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let api = unsafe { &*api };
    let cmd = op & 0xFF;
    let kind = ((op >> 8) & 0xFF) as u8;
    if cmd == MODAL_HOOK_OP_WIDGET {
        return render_widget(api, kind, unsafe { &*(param as *const ModalWidgetReq) });
    }
    if cmd != MODAL_HOOK_OP_RENDER {
        return 0;
    }

    let seq = ((op >> 16) & 0xFF) as u8;
    let arg1 = ((op >> 24) & 0xFF) as u8;
    let s = st();

    match kind {
        4 => {
            render_lock_sheet(api, unsafe { &*(param as *const KernelLockView) });
            1
        }
        5 => {
            render_f_drawer(
                api,
                unsafe { &*(param as *const KernelKeyConfig) },
                (seq as u16) | ((arg1 as u16) << 8),
            );
            1
        }
        1 | 3 => {
            let anim_en = (arg1 & 1) != 0;
            let now = api.ticks_ms();
            let target_sel_fp = if kind == 3 {
                let sh = unsafe { &*(param as *const KernelSheet) };
                (sh.selected.saturating_sub(sh.scroll) as i16) * 48
            } else {
                0
            };
            if seq != s.last_seq {
                s.last_seq = seq;
                s.open = if anim_en { 4 } else { ANIM_MAX };
                s.sel_fp = target_sel_fp;
                s.phase = 0;
                s.last_ms = now;
            } else if now.wrapping_sub(s.last_ms) >= 16 {
                s.last_ms = now;
                s.phase = s.phase.wrapping_add(1);
                s.open = ease(s.open, ANIM_MAX);
                s.sel_fp = if anim_en { ease(s.sel_fp, target_sel_fp) } else { target_sel_fp };
            }
            let keep_anim = if kind == 1 {
                let d = unsafe { &*(param as *const KernelDialog) };
                render_dialog(api, d, s);
                d.holding != 0 && d.hold_ms > 0
            } else {
                render_sheet(api, unsafe { &*(param as *const KernelSheet) }, s) && anim_en
            };
            if keep_anim || s.open < ANIM_MAX || (kind == 3 && s.sel_fp != target_sel_fp) {
                2
            } else {
                1
            }
        }
        _ => 0,
    }
}

fn entry(op: u32, api: &KrxApiTable, _arg: *const ()) -> u32 {
    match op {
        KRX_OP_START => {
            let _ = api.call_op(Op::ProcCtl, sub::proc_ctl::WAIT_MASK as usize, 0, 0);
            u32::from(!api.register_hook(SVC_MODAL, 1, service))
        }
        KRX_OP_EXIT => {
            let _ = api.release_hook(SVC_MODAL);
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
