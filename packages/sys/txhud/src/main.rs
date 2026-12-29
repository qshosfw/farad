//! `txhud.dmn` — Userland Zone A VFO-Exact TX Overlay Daemon (`0 B` resident firmware Flash).
//!
//! Sleeps at `0%` CPU on `wake::RF_RX`. Whenever PTT transmits while any non-VFO app is in
//! the foreground, arms `wake::OVERLAY | wake::TICK` and composites the exact VFO lit-up TX
//! half (`modern_13x16.bin` hero digits, `[A]`/`[B]`/`[C]` badge, `Mode`+`Power`, live mic
//! bar) over a dithered backdrop with a crisp 1 px white border — vanishing instantly on unkey.
#![no_std]
#![no_main]

use kern_sdk::{
    ALIGN_LEFT, ALIGN_RIGHT, COLOR_CLEAR, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB,
    KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KRX_PROC_FLAG_FOREGROUND,
    KrxApiTable, KrxProcInfo, KrxRadioState, Op, div_rem_10, div_rem_10_u16, krx_entry,
    nth_packed_slice, prop, sub,
};

static MODERN_13X12: &[u8; 260] = include_bytes!("../../../core/vfo/assets/modern_13x16.bin");
const MOD_NAMES: &[u8] = b"FM\0AM\0AMB\0USB\0DSB\0CW\0WFM\0PKT\0DIG\0RAW\0BYP\0";

const WAKE_IDLE: usize = sub::wake::RF_RX as usize;
const WAKE_ACTIVE: usize = (sub::wake::RF_RX | sub::wake::TICK | sub::wake::OVERLAY) as usize;

#[repr(C)]
struct State {
    active: u8,
    slot: u8,
    latched: u8,
    modulation: u8,
    pwr_ch: u8,
    mic_bar: u8,
    _pad: u16,
    tx_hz: u32,
}

static mut ST: State = State {
    active: 0,
    slot: 0,
    latched: 0,
    modulation: 0,
    pwr_ch: b'H',
    mic_bar: 4,
    _pad: 0,
    tx_hz: 0,
};

#[inline(always)]
fn st() -> &'static mut State {
    unsafe { &mut *core::ptr::addr_of_mut!(ST) }
}

#[inline(never)]
fn arm(api: &KrxApiTable, mask: usize, period_ms: usize) {
    let _ = api.call_op(
        Op::ProcCtl,
        sub::proc_ctl::WAIT_MASK as usize | (mask << 8),
        period_ms,
        0,
    );
}

#[inline(never)]
fn is_vfo_or_cw_foreground(api: &KrxApiTable) -> bool {
    let mut info_u = core::mem::MaybeUninit::<KrxProcInfo>::uninit();
    let ptr = info_u.as_mut_ptr();
    let mut i = 0usize;
    while i < 8 {
        if api.call_op(Op::ProcCtl, sub::proc_ctl::INFO as usize, i, ptr as usize) != 0 {
            break;
        }
        let info = unsafe { &*ptr };
        if (info.flags & KRX_PROC_FLAG_FOREGROUND) != 0 {
            if info.app_id == 1 {
                return true;
            }
            if info.name[0] == b'C' && info.name[1] == b'W' {
                return true;
            }
            return false;
        }
        i += 1;
    }
    false
}

/// Dither pages `1..8` (`y = 8..64`) in-place: 50% checkerboard on filled pixels + 12.5% stipple.
#[inline(never)]
fn dim_backdrop(fb: *mut u8) {
    if fb.is_null() {
        return;
    }
    let mut page = 1usize;
    while page < 8 {
        let base = page << 7;
        let mut x = 0usize;
        while x < 128 {
            let keep = if (x & 1) == 0 { 0x55u8 } else { 0xAAu8 };
            let dot = match x & 3 {
                0 => 0x11u8,
                2 => 0x44u8,
                _ => 0x00u8,
            };
            unsafe {
                let p = fb.add(base + x);
                *p = (*p & keep) | dot;
            }
            x += 1;
        }
        page += 1;
    }
}

/// Blit one `13×12` VFO Modern digit in `COLOR_CLEAR` (cut out of the lit-up `COLOR_FILL` half).
#[inline(never)]
fn blit_modern_clear(fb: *mut u8, x: i16, y: i16, d: u8) {
    if fb.is_null() || d >= 10 || x < 2 || x > 112 {
        return;
    }
    let off = (d as usize) * 26;
    let p = MODERN_13X12.as_ptr();
    let p0 = (y as usize) >> 3;
    let sh = (y as u32) & 7;
    let clip = 0x0FFFu32 << sh;
    let mut c = 0usize;
    while c < 13 {
        let cx = (x as usize) + c;
        let raw = unsafe { (*p.add(off + c) as u32) | ((*p.add(off + 13 + c) as u32) << 8) };
        let bits = (raw << sh) & clip;
        unsafe {
            *fb.add((p0 << 7) + cx) &= !(bits as u8);
            *fb.add(((p0 + 1) << 7) + cx) &= !((bits >> 8) as u8);
            let hi = (bits >> 16) as u8;
            if hi != 0 {
                *fb.add(((p0 + 2) << 7) + cx) &= !hi;
            }
        }
        c += 1;
    }
}

#[inline(never)]
fn split3(v: u16, out: *mut u8) {
    let (q, r) = div_rem_10_u16(v);
    let (d2, d1) = div_rem_10(q as u8);
    unsafe {
        *out = d2;
        *out.add(1) = d1;
        *out.add(2) = r;
    }
}

#[inline(never)]
fn sync_tx(api: &KrxApiTable, s: &mut State) {
    let mut rs_u = core::mem::MaybeUninit::<KrxRadioState>::uninit();
    let rptr = rs_u.as_mut_ptr();
    if api.call_op(Op::RfVfo, sub::rf_vfo::STATE as usize, rptr as usize, 0) != 0 {
        return;
    }
    let rs = unsafe { &*rptr };
    if rs.ptt_active != 0 && !is_vfo_or_cw_foreground(api) {
        let slot = rs.active_vfo.min(2);
        s.slot = slot;
        s.latched = u8::from((rs._reserved & (1 << 6)) != 0);
        let mut ch_buf = core::mem::MaybeUninit::<[u8; 64]>::uninit();
        let cptr = ch_buf.as_mut_ptr() as *mut u8;
        if api.call_op(Op::RfVfo, sub::rf_vfo::GET_CHANNEL as usize, slot as usize, cptr as usize) <= 0xFFFF_0000 {
            let rx = unsafe { core::ptr::read_unaligned(cptr as *const u32) };
            let tx = unsafe { core::ptr::read_unaligned(cptr.add(4) as *const u32) };
            let md = unsafe { *cptr.add(12) };
            let mw = unsafe { core::ptr::read_unaligned(cptr.add(22) as *const u16) };
            s.tx_hz = if tx >= 18_000_000 { tx } else { rx };
            s.modulation = md.min(10);
            s.pwr_ch = if mw >= 4000 { b'H' } else if mw >= 1500 { b'M' } else { b'L' };
        }
        let mic = (api.prop_get32(prop::AUD_MIC_LEVEL) & 0x7F).min(64) as u16;
        s.mic_bar = ((mic * 82) >> 6).max(3) as u8;
        if s.active == 0 {
            s.active = 1;
            arm(api, WAKE_ACTIVE, 32);
        }
    } else if s.active != 0 {
        s.active = 0;
        arm(api, WAKE_IDLE, 0);
    }
}

#[inline(never)]
fn render_tx(api: &KrxApiTable, s: &State) {
    if s.active == 0 {
        return;
    }
    let fb = api.framebuffer_ptr();
    dim_backdrop(fb);

    // 1 px crisp white outer border + exact inverted lit-up VFO half (y = 19..45)
    api.fill_rect(1, 18, 126, 28, COLOR_CLEAR);
    api.clear_corners(1, 18, 126, 28);
    api.fill_rect(2, 19, 124, 26, COLOR_FILL);
    api.clear_corners(2, 19, 124, 26);

    // Exact VFO [A]/[B]/[C] inverted badge at top-left
    let tag = [b'A' + s.slot.min(2)];
    api.fill_rect(4, 21, 11, 9, COLOR_CLEAR);
    api.clear_corners(4, 21, 11, 9);
    api.draw_text(7, 28, &tag, FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);

    // TX / TX* tag at bottom-left
    api.draw_text(4, 42, if s.latched != 0 { b"TX*" } else { b"TX" }, FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_LEFT);

    // Big VFO Modern 13x12 hero digits (MMM.KKK) in COLOR_CLEAR on lit-up COLOR_FILL half
    let mut rem = 0u32;
    let m = api.udivmod_rem(s.tx_hz, 1_000_000, &mut rem) as u16;
    let mut r2 = 0u32;
    let k = api.udivmod_rem(rem, 1_000, &mut r2) as u16;
    let tens = div_rem_10_u16(r2 as u16).0 as u8;
    let mut d_u = core::mem::MaybeUninit::<[u8; 6]>::uninit();
    let digs = unsafe { &mut *d_u.as_mut_ptr() };
    split3(m, digs.as_mut_ptr());
    split3(k, unsafe { digs.as_mut_ptr().add(3) });

    let mut x = 18i16;
    let mut i = 0usize;
    while i < 6 {
        if i == 3 {
            api.fill_rect(x + 1, 31, 2, 2, COLOR_CLEAR);
            x += 4;
        }
        if !(i == 0 && digs[0] == 0) {
            blit_modern_clear(fb, x, 21, digs[i]);
        }
        x += 13;
        i += 1;
    }

    // Right column: Mode + Power at top-right, trailing 2 digits below
    let m_s = nth_packed_slice(MOD_NAMES, s.modulation);
    let mut mp_u = core::mem::MaybeUninit::<[u8; 6]>::uninit();
    let mp = unsafe { &mut *mp_u.as_mut_ptr() };
    let mut ml = 0usize;
    while ml < m_s.len() && ml < 3 {
        mp[ml] = m_s[ml];
        ml += 1;
    }
    mp[ml] = b' ';
    ml += 1;
    mp[ml] = s.pwr_ch;
    ml += 1;
    api.draw_text(124, 25, &mp[..ml], FONT_TOMTHUMB, COLOR_CLEAR, ALIGN_RIGHT);

    let (t1, t0) = div_rem_10(tens);
    let tail = [b'0' + t1, b'0' + t0];
    api.draw_text(124, 34, &tail, FONT_MUMATRIX, COLOR_CLEAR, ALIGN_RIGHT);

    // Live mic/voice modulation bar along bottom of lit-up VFO half
    api.draw_rect(22, 37, 84, 5, COLOR_CLEAR);
    api.fill_rect(23, 38, s.mic_bar, 3, COLOR_CLEAR);
}

fn entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let s = st();
    match op {
        KRX_OP_START => {
            s.active = 0;
            arm(api, WAKE_IDLE, 0);
            1
        }
        KRX_OP_EVENT if !arg.is_null() => {
            let ev = unsafe { &*(arg as *const kern_sdk::KrxEvent) };
            if ev.kind == KRX_EV_TICK {
                sync_tx(api, s);
            }
            u32::from(s.active != 0)
        }
        KRX_OP_RENDER => {
            render_tx(api, s);
            1
        }
        KRX_OP_EXIT => {
            s.active = 0;
            arm(api, 0, 0);
            1
        }
        _ => 0,
    }
}

krx_entry!(entry);
