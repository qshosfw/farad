//! `notifyd.dmn` — animated push-notification & alert service (`0 B` resident Flash).
//!
//! Publishes [`SVC_NOTIFY`] on the `ServiceRegistry`. Apps, modules, firmware events (USB plug-in,
//! host enumeration, RigWire handshake, charging, toasts), and host tools post a 64 B [`KrxNotify`].
//!
//! Supports 4 animated styles encoded in `flags & 0x03`:
//! - `0` (**Banner**): Top-edge slide-down card with rounded bottom corners, icon/USB hero,
//!   title, body, optional progress bar, and expandable action badges.
//! - `1` (**Center**): Animated pop-in centered modal card with all 4 rounded corners, crisp
//!   outer halo, centered/icon layout, optional progress bar, and action badges.
//! - `2` (**Pill**): Sleek animated floating capsule pill rising from the bottom edge with all
//!   4 rounded corners for quick status toasts.
//! - `3` (**Alert**): High-contrast inverted center card (light interior + 2 px dark rounded
//!   frame) for urgent warnings and errors.
//!
//! - Keys while visible: `MENU` runs action, `DOWN` expands & pins, `UP`/`EXIT` dismisses.
//! - Idle cost is zero: wake mask stays `0` until a notification arrives.
#![no_std]
#![no_main]

use kern_sdk::types::{
    HANDOFF_NOTIFY, KrxNotify, NOTIFY_FLAG_ACTION, NOTIFY_FLAG_BIG_ICON, NOTIFY_FLAG_CHIME,
    NOTIFY_FLAG_PROGRESS, NOTIFY_FLAG_STICKY, NOTIFY_FLAG_WAKE, NOTIFY_OP_DISMISS, NOTIFY_OP_POST,
    SVC_NOTIFY,
};
use kern_sdk::util::{byte_at, subslice};
use kern_sdk::{
    ALIGN_CENTER, ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB, KRX_EV_KEY,
    KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable, KrxEvent, Op,
    div_rem_10, key, krx_entry, prop, sub,
};

const STYLE_BANNER: u8 = 0;
const STYLE_CENTER: u8 = 1;
const STYLE_PILL: u8 = 2;
const STYLE_ALERT: u8 = 3;

const X: i16 = 2;
const W: u8 = 124;
const PAD: i16 = 4;
const H_SHORT: i16 = 20;
const H_PROG: i16 = 26;
const H_LONG: i16 = 30;
const ANIM_MAX: i16 = 32;
const FRAME_MS: usize = 30;
const IDLE_CHECK_MS: usize = 250;
const DEFAULT_MS: u32 = 3500;
const WAKE_STATIC: usize = (sub::wake::OVERLAY | sub::wake::OVERLAY_KEY) as usize;
const WAKE_ACTIVE: usize = (sub::wake::TICK | sub::wake::OVERLAY | sub::wake::OVERLAY_KEY) as usize;

/// Crisp 14×14 USB trident hero emblem as `(dx, dy, w, h)` rects (36 B total).
const USB_HERO: [[u8; 4]; 9] = [
    [6, 0, 2, 1],
    [5, 1, 4, 1],
    [6, 2, 2, 10],
    [5, 11, 4, 3],
    [2, 4, 2, 2],
    [2, 6, 1, 3],
    [3, 8, 3, 1],
    [10, 3, 3, 3],
    [8, 7, 4, 1],
];

const NOTIFY_OP_BADGE_SET: u32 = 3;
const NOTIFY_OP_BADGE_GET: u32 = 4;
const MAX_BADGES: usize = 8;

#[repr(C)]
#[derive(Clone, Copy)]
struct BadgeSlot {
    hash: u16,
    val: u8,
    _pad: u8,
}

#[repr(C)]
struct State {
    cur: KrxNotify,
    deadline: u32,
    anim: i16,
    shown: bool,
    expanded: bool,
    eat: u8,
    disp_pct: u8,
    path: [u8; 22],
    badges: [BadgeSlot; MAX_BADGES],
}

static mut ST: State = unsafe { core::mem::zeroed() };

#[inline(always)]
fn st() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(never)]
fn arm_period(api: &KrxApiTable, mask: usize, period_ms: usize) {
    let _ = api.call_op(
        Op::ProcCtl,
        sub::proc_ctl::WAIT_MASK as usize | (mask << 8),
        period_ms,
        0,
    );
}

#[inline(always)]
fn arm(api: &KrxApiTable, mask: usize) {
    arm_period(api, mask, FRAME_MS);
}

#[inline(never)]
fn rect(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, c: u8) {
    api.fill_rect(x, y, w, h, c);
}

#[inline(never)]
fn str_len(b: &[u8]) -> usize {
    let mut n = 0;
    while n < b.len() && byte_at(b, n) != 0 {
        n += 1;
    }
    n
}

#[inline(never)]
fn text_c(api: &KrxApiTable, x: i16, y: i16, b: &[u8], c: u8, align: i16) {
    let n = str_len(b);
    if n > 0 {
        api.draw_text(x, y, subslice(b, 0, n), FONT_TOMTHUMB, c, align);
    }
}

/// Draw a filled rectangle with 3 px rounded corners (`both_ends`: top+bottom; else bottom only).
#[inline(never)]
fn rounded_box(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, fill: u8, both_ends: bool) {
    let corner_c = fill ^ 1;
    rect(api, x, y, w, h, fill);
    let (r, b) = (x + w as i16 - 1, y + h as i16 - 1);
    let mut row = 0i16;
    while row < 3 {
        let cw: u8 = if row == 0 { 3 } else { 1 };
        let rx = r - cw as i16 + 1;
        rect(api, x, b - row, cw, 1, corner_c);
        rect(api, rx, b - row, cw, 1, corner_c);
        if both_ends {
            rect(api, x, y + row, cw, 1, corner_c);
            rect(api, rx, y + row, cw, 1, corner_c);
        }
        row += 1;
    }
}

#[inline(never)]
fn draw_actions(api: &KrxApiTable, n: &KrxNotify, x_l: i16, x_r: i16, by: i16, fg: u8) {
    let bg = fg ^ 1;
    if n.flags & NOTIFY_FLAG_ACTION != 0 {
        badge(api, x_l, by, b"MENU", b"Open", fg, bg);
    }
    badge(api, x_r - 40, by, b"EXIT", b"Close", fg, bg);
}

#[inline(never)]
fn draw_body(api: &KrxApiTable, n: &KrxNotify, x: i16, y_icon: i16, y_t: i16, y_b: i16, fg: u8, center_no_icon: bool) {
    let (tx, align) = if n.flags & NOTIFY_FLAG_BIG_ICON != 0 {
        draw_usb_hero(api, x, y_icon - 2, fg);
        (x + 18, ALIGN_LEFT)
    } else if n.icon_id != 0 && n.icon_id != 0xFF {
        api.draw_icon(x, y_icon, n.icon_id, fg);
        (x + 12, ALIGN_LEFT)
    } else if center_no_icon {
        (64, ALIGN_CENTER)
    } else {
        (x, ALIGN_LEFT)
    };
    text_c(api, tx, y_t, &n.title, fg, align);
    text_c(api, tx, y_b, &n.body, fg, align);
}

#[inline(never)]
fn copy_raw(dst: *mut u8, src: *const u8, len: usize) -> usize {
    let mut i = 0;
    while i < len {
        unsafe { *dst.add(i) = *src.add(i) };
        i += 1;
    }
    len
}

#[inline(never)]
fn hash_stem(b: &[u8]) -> u16 {
    let mut h: u16 = 0x811C;
    let mut i = 0;
    while i < b.len() {
        let mut c = byte_at(b, i);
        if c == 0 || c == b'.' {
            break;
        }
        if c >= b'A' && c <= b'Z' {
            c += 32;
        }
        h = (h ^ (c as u16)).wrapping_mul(0x0193);
        i += 1;
    }
    if h == 0 { 1 } else { h }
}

#[inline(never)]
fn set_badge_hash(s: &mut State, hash: u16, val: u8) {
    if hash == 0 {
        return;
    }
    let mut free = MAX_BADGES;
    let mut i = 0;
    while i < MAX_BADGES {
        if s.badges[i].hash == hash {
            s.badges[i].val = val;
            if val == 0 {
                s.badges[i].hash = 0;
            }
            return;
        }
        if s.badges[i].hash == 0 && free == MAX_BADGES {
            free = i;
        }
        i += 1;
    }
    if val != 0 && free < MAX_BADGES {
        s.badges[free] = BadgeSlot { hash, val, _pad: 0 };
    }
}

#[inline(never)]
fn get_badge_hash(s: &State, hash: u16) -> u8 {
    if hash == 0 {
        return 0;
    }
    let mut i = 0;
    while i < MAX_BADGES {
        if s.badges[i].hash == hash {
            return s.badges[i].val;
        }
        i += 1;
    }
    0
}

#[inline(never)]
fn post(api: &KrxApiTable, n: *const u8) -> u32 {
    let s = st();
    let same = s.shown && s.cur.tag_id != 0 && unsafe { *(n as *const u16) } == s.cur.tag_id;
    copy_raw(&raw mut s.cur as *mut u8, n, 64);
    let t = s.cur.timeout_ms as u32;
    s.deadline = api
        .ticks_ms()
        .wrapping_add(if t == 0 { DEFAULT_MS } else { t });
    if !same {
        s.shown = true;
        s.expanded = false;
        s.disp_pct = byte_at(&s.cur.action_arg, 0).min(100);
        if byte_at(&s.cur.action_pkg, 0) != 0 {
            let h = hash_stem(&s.cur.action_pkg);
            let cur_b = get_badge_hash(s, h);
            let next_b = if cur_b < 99 { cur_b + 1 } else { cur_b };
            set_badge_hash(s, h, next_b);
        }
        let f = s.cur.flags;
        // Start progress cards immediately visible on frame 1 so fast USB transfers show live progress
        if f & NOTIFY_FLAG_PROGRESS != 0 && s.anim < 24 {
            s.anim = 24;
        }
        if f & NOTIFY_FLAG_WAKE != 0 {
            let _ = api.prop_set(prop::BL_WAKE, 1);
        }
        if f & NOTIFY_FLAG_CHIME != 0 {
            api.play_beep(3);
        }
    }
    // Always re-arm 30 ms animation tick on post/update (e.g. progress bar or sticky->timed)
    // so the toast eases smoothly, then parks itself at 0 Hz once stationary.
    arm(api, WAKE_ACTIVE);
    0
}

unsafe extern "C" fn service(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    let api = unsafe { &*api };
    match op {
        NOTIFY_OP_POST if !param.is_null() => post(api, param as *const u8),
        NOTIFY_OP_DISMISS => {
            let s = st();
            let tag = param as usize as u16;
            if tag == 0 || tag == s.cur.tag_id {
                s.shown = false;
                arm(api, WAKE_ACTIVE);
            }
            0
        }
        NOTIFY_OP_BADGE_SET => {
            let p = param as usize;
            set_badge_hash(st(), (p & 0xFFFF) as u16, ((p >> 16) & 0xFF) as u8);
            0
        }
        NOTIFY_OP_BADGE_GET => get_badge_hash(st(), (param as usize & 0xFFFF) as u16) as u32,
        _ => 1,
    }
}

#[inline(always)]
fn banner_height(s: &State) -> i16 {
    if s.expanded {
        H_LONG
    } else if s.cur.flags & NOTIFY_FLAG_PROGRESS != 0 {
        H_PROG
    } else {
        H_SHORT
    }
}

#[inline(never)]
fn tick(api: &KrxApiTable, s: &mut State) {
    let mut animating = false;
    if s.cur.flags & NOTIFY_FLAG_PROGRESS != 0 {
        let tgt = byte_at(&s.cur.action_arg, 0).min(100);
        if s.disp_pct != tgt {
            s.disp_pct = if s.disp_pct < tgt {
                (((s.disp_pct as u16) + (tgt as u16) + 1) >> 1) as u8
            } else {
                tgt
            };
            animating = true;
        }
    }
    let target = if s.shown { ANIM_MAX } else { 0 };
    let d = target - s.anim;
    if d != 0 {
        let step = d >> 1;
        s.anim += if step != 0 {
            step
        } else if d > 0 {
            1
        } else {
            -1
        };
        animating = true;
    } else if s.shown {
        let sticky =
            s.expanded || s.cur.flags & NOTIFY_FLAG_STICKY != 0 || s.cur.timeout_ms == 0xFFFF;
        if !sticky && api.ticks_ms().wrapping_sub(s.deadline) as i32 >= 0 {
            s.shown = false;
            arm(api, WAKE_ACTIVE);
            return;
        }
        if !animating {
            // Stationary toast: 0 Hz when sticky (0% CPU), 4 Hz expiry poll when timed.
            if sticky {
                arm_period(api, WAKE_STATIC, 0);
            } else {
                arm_period(api, WAKE_ACTIVE, IDLE_CHECK_MS);
            }
        }
    } else {
        arm(api, 0);
    }
}

#[inline(never)]
fn on_key(api: &KrxApiTable, s: &mut State, k: u8, state: u32) -> u32 {
    if state != key::STATE_PRESSED {
        let eaten = s.eat == k && k != 0;
        if eaten && state == key::STATE_RELEASED {
            s.eat = 0;
        }
        return eaten as u32;
    }
    if !s.shown {
        return 0;
    }
    match k {
        key::MENU if s.cur.flags & NOTIFY_FLAG_ACTION != 0 => {
            let p = s.path.as_mut_ptr();
            let mut n = copy_raw(p, b"/apps/".as_ptr(), 6);
            let mut slen = 0;
            while slen < 12 && byte_at(&s.cur.action_pkg, slen) != 0 {
                slen += 1;
            }
            n += copy_raw(unsafe { p.add(n) }, s.cur.action_pkg.as_ptr(), slen);
            n += copy_raw(unsafe { p.add(n) }, b".pkg".as_ptr(), 4);
            let a = &s.cur.action_arg;
            let _ = api.ipc_handoff_put(HANDOFF_NOTIFY, a);
            let arg = byte_at(a, 0) as usize | (byte_at(a, 1) as usize) << 8;
            let _ = api.launch_pkg_arg(subslice(&s.path, 0, n), arg);
            s.shown = false;
            arm(api, WAKE_ACTIVE);
        }
        key::DOWN => s.expanded = true,
        key::UP | key::EXIT => {
            s.shown = false;
            arm(api, WAKE_ACTIVE);
        }
        _ => return 0,
    }
    s.eat = k;
    1
}

#[inline(never)]
fn badge(api: &KrxApiTable, x: i16, y: i16, k: &[u8], lbl: &[u8], fg: u8, bg: u8) {
    let kw = (k.len() as i16) * 4 + 3;
    rect(api, x, y, kw as u8, 7, fg);
    api.draw_text(x + 2, y + 5, k, FONT_TOMTHUMB, bg, ALIGN_LEFT);
    api.draw_text(x + kw + 3, y + 5, lbl, FONT_TOMTHUMB, fg, ALIGN_LEFT);
}

#[inline(never)]
fn draw_usb_hero(api: &KrxApiTable, ix: i16, iy: i16, c: u8) {
    let ptr = USB_HERO.as_ptr();
    let mut i = 0;
    while i < USB_HERO.len() {
        let p = unsafe { *ptr.add(i) };
        rect(api, ix + p[0] as i16, iy + p[1] as i16, p[2], p[3], c);
        i += 1;
    }
}

#[inline(never)]
fn draw_progress(api: &KrxApiTable, s: &State, x: i16, y_pct: i16, y_bar: i16, bw: u8, fg: u8) {
    let rem = byte_at(&s.cur.action_arg, 0).min(100);
    let mut pb = [b'O', b'K', b'%'];
    let plen = if rem >= 100 {
        2
    } else {
        let (q, r10) = div_rem_10(rem);
        if q > 0 {
            pb[0] = b'0' + q;
            pb[1] = b'0' + r10;
            3
        } else {
            pb[0] = b'0' + r10;
            pb[1] = b'%';
            2
        }
    };
    api.draw_text(
        x + bw as i16,
        y_pct,
        subslice(&pb, 0, plen),
        FONT_TOMTHUMB,
        fg,
        ALIGN_RIGHT,
    );
    let fill = (((bw as u32) * (s.disp_pct as u32) * 41) >> 12).min(bw as u32) as u8;
    rect(api, x, y_bar + 1, bw, 1, fg);
    if fill > 0 {
        rect(api, x, y_bar, fill, 2, fg);
    }
}

#[inline(never)]
fn render_banner(api: &KrxApiTable, s: &State) {
    let h = banner_height(s);
    let y = (h * s.anim) >> 5;
    if y <= 0 {
        return;
    }
    let top = y - h;
    let r = X + W as i16 - 1;
    rect(api, 0, 0, 128, (y + 1) as u8, COLOR_CLEAR);
    rounded_box(api, X, top, W, (y - top) as u8, COLOR_FILL, false);

    let n = &s.cur;
    draw_body(api, n, X + PAD, top + 5, top + 8, top + 15, COLOR_CLEAR, false);

    if !s.expanded && (n.flags & NOTIFY_FLAG_PROGRESS) != 0 {
        draw_progress(api, s, X + PAD, top + 8, top + 20, (W as i16 - PAD * 2) as u8, COLOR_CLEAR);
    } else if s.expanded {
        draw_actions(api, n, X + PAD, r - PAD, top + 19, COLOR_CLEAR);
    }
}

#[inline(never)]
fn render_pill(api: &KrxApiTable, s: &State) {
    let n = &s.cur;
    let tlen = str_len(&n.title);
    let blen = str_len(&n.body);
    let has_icon = n.icon_id != 0 && n.icon_id != 0xFF;
    let both = tlen > 0 && blen > 0 && (tlen + blen) <= 22;
    let chars = if both {
        tlen + 1 + blen
    } else if blen > 0 {
        blen
    } else {
        tlen
    };
    let icon_w: usize = if has_icon { 11 } else { 0 };
    let pw = ((chars * 4 + icon_w + 12).clamp(42, 118)) as u8;
    let ph: u8 = 13;
    let px = (128 - pw as i16) >> 1;
    let py = 64 - ((18 * s.anim) >> 5);
    if py >= 64 {
        return;
    }
    rect(api, px - 1, py - 1, pw + 2, ph + 2, COLOR_CLEAR);
    rounded_box(api, px, py, pw, ph, COLOR_FILL, true);

    let mut tx = px + 6;
    if has_icon {
        api.draw_icon(tx, py + 2, n.icon_id, COLOR_CLEAR);
        tx += 11;
    }
    if both {
        text_c(api, tx, py + 9, &n.title, COLOR_CLEAR, ALIGN_LEFT);
        text_c(api, tx + (tlen as i16) * 4 + 4, py + 9, &n.body, COLOR_CLEAR, ALIGN_LEFT);
    } else {
        text_c(api, tx, py + 9, if blen > 0 { &n.body } else { &n.title }, COLOR_CLEAR, ALIGN_LEFT);
    }
}

#[inline(never)]
fn render_center(api: &KrxApiTable, s: &State, alert: bool) {
    let n = &s.cur;
    let has_act = s.expanded || (n.flags & NOTIFY_FLAG_ACTION != 0);
    let has_prog = !s.expanded && (n.flags & NOTIFY_FLAG_PROGRESS != 0);
    let target_h: i16 = if has_act { 38 } else if has_prog { 34 } else { 28 };
    let ch = (((target_h * s.anim) >> 5).max(8)) as u8;
    let cw = (44 + ((64 * s.anim) >> 5)) as u8;
    let cx = (128 - cw as i16) >> 1;
    let cy = (64 - ch as i16) >> 1;

    rect(api, cx - 1, cy - 1, cw + 2, ch + 2, COLOR_CLEAR);
    rounded_box(api, cx, cy, cw, ch, COLOR_FILL, true);
    if alert && cw > 6 && ch > 6 {
        rounded_box(api, cx + 2, cy + 2, cw - 4, ch - 4, COLOR_CLEAR, true);
    }
    if s.anim < 24 {
        return;
    }

    let fg = if alert { COLOR_FILL } else { COLOR_CLEAR };
    let pad = if alert { 6 } else { 5 };
    draw_body(api, n, cx + pad, cy + 8, cy + 12, cy + 20, fg, true);

    if has_prog {
        draw_progress(api, s, cx + pad, cy + 12, cy + ch as i16 - 7, (cw as i16 - pad * 2) as u8, fg);
    } else if has_act {
        draw_actions(api, n, cx + pad, cx + cw as i16 - pad, cy + ch as i16 - 11, fg);
    }
}

#[inline(never)]
fn render(api: &KrxApiTable, s: &State) {
    if s.anim <= 0 {
        return;
    }
    match s.cur.flags & 0x03 {
        STYLE_CENTER => render_center(api, s, false),
        STYLE_PILL => render_pill(api, s),
        STYLE_ALERT => render_center(api, s, true),
        _ => render_banner(api, s),
    }
}

fn entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let s = st();
    match op {
        KRX_OP_START => {
            arm(api, 0);
            u32::from(!api.register_hook(SVC_NOTIFY, 1, service))
        }
        KRX_OP_EVENT if !arg.is_null() => {
            let ev = unsafe { &*(arg as *const KrxEvent) };
            if ev.kind == KRX_EV_TICK {
                tick(api, s);
            } else if ev.kind == KRX_EV_KEY {
                return on_key(api, s, ev.key, ev.payload);
            }
            0
        }
        KRX_OP_RENDER => {
            render(api, s);
            0
        }
        KRX_OP_EXIT => {
            let _ = api.release_hook(SVC_NOTIFY);
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
