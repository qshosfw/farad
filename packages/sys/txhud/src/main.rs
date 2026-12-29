//! `txhud.dmn` — Lean Userland Zone A VFO TX Half Overlay (`0 B` resident firmware Flash).
//!
//! Sleeps at `0%` CPU on `wake::RF_RX`. When PTT keys up outside VFO/CW, reads `/pref/app/vfo.cfg`
//! and mirrors the user's exact VFO design choices (`tx_style` Invert/Border/Clean, `ch_display_mode`
//! Name vs Freq, `lo_offset_khz`, custom `KIT\x01` channel icon, and VFO Modern hero digits)
//! over a dithered backdrop with a crisp 1 px white border — vanishing instantly on unkey.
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
const VFO_CFG_PATH: &[u8] = b"/pref/app/vfo.cfg";
const KIT_PACK_PATH: &[u8] = b"/sys/icons/farad_kit.icn";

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
    tx_style: u8,       // 0=Invert, 1=Border, 2=Clean (from /pref/app/vfo.cfg)
    ch_disp: u8,        // ch_display_mode & 7 (from /pref/app/vfo.cfg)
    has_icon: u8,
    name_len: u8,
    _pad: u16,
    tx_hz: u32,
    lo_offset_khz: i32,
    name: [u8; 16],
    icon_bits: [u8; 8],
}

static mut ST: State = State {
    active: 0,
    slot: 0,
    latched: 0,
    modulation: 0,
    pwr_ch: b'H',
    mic_bar: 4,
    tx_style: 0,
    ch_disp: 0,
    has_icon: 0,
    name_len: 0,
    _pad: 0,
    tx_hz: 0,
    lo_offset_khz: 0,
    name: [0; 16],
    icon_bits: [0; 8],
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
            return info.app_id == 1 || (info.name[0] == b'C' && info.name[1] == b'W');
        }
        i += 1;
    }
    false
}

/// Dither pages `1..8` (`y = 8..64`): 50% checkerboard on filled pixels + 12.5% stipple.
#[inline(never)]
fn dim_backdrop(fb: *mut u8) {
    if fb.is_null() { return; }
    let mut page = 1usize;
    while page < 8 {
        let base = page << 7;
        let mut x = 0usize;
        while x < 128 {
            let keep = if (x & 1) == 0 { 0x55u8 } else { 0xAAu8 };
            let dot = match x & 3 { 0 => 0x11u8, 2 => 0x44u8, _ => 0x00u8 };
            unsafe {
                let p = fb.add(base + x);
                *p = (*p & keep) | dot;
            }
            x += 1;
        }
        page += 1;
    }
}

/// Blit one `13×12` VFO Modern digit in `fg` (`COLOR_CLEAR` when inverted, `COLOR_FILL` otherwise).
#[inline(never)]
fn blit_modern(fb: *mut u8, x: i16, y: i16, d: u8, clear: bool) {
    if fb.is_null() || d >= 10 || x < 2 || x > 112 { return; }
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
        let b0 = bits as u8;
        let b1 = (bits >> 8) as u8;
        let b2 = (bits >> 16) as u8;
        unsafe {
            let q0 = fb.add((p0 << 7) + cx);
            let q1 = fb.add(((p0 + 1) << 7) + cx);
            if clear {
                *q0 &= !b0;
                *q1 &= !b1;
                if b2 != 0 { *fb.add(((p0 + 2) << 7) + cx) &= !b2; }
            } else {
                *q0 |= b0;
                *q1 |= b1;
                if b2 != 0 { *fb.add(((p0 + 2) << 7) + cx) |= b2; }
            }
        }
        c += 1;
    }
}

#[inline(never)]
fn split3(v: u16, out: *mut u8) {
    let (q, r) = div_rem_10_u16(v);
    let (d2, d1) = div_rem_10(q as u8);
    unsafe { *out = d2; *out.add(1) = d1; *out.add(2) = r; }
}

#[inline(never)]
fn load_vfo_prefs(api: &KrxApiTable, s: &mut State) {
    let mut cfg_u = core::mem::MaybeUninit::<[u8; 64]>::uninit();
    let cfg = unsafe { &mut *cfg_u.as_mut_ptr() };
    if api.read_file_at(VFO_CFG_PATH, 0, cfg) == 64 && &cfg[0..4] == b"VFOC" {
        s.lo_offset_khz = i32::from_le_bytes([cfg[8], cfg[9], cfg[10], cfg[11]]);
        s.ch_disp = cfg[17] & 7;
        s.tx_style = cfg[57].min(2);
    } else {
        s.lo_offset_khz = 0;
        s.ch_disp = 0;
        s.tx_style = 0;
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
        if s.active == 0 {
            load_vfo_prefs(api, s);
        }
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
            let mut nl = 0usize;
            while nl < 16 {
                let b = unsafe { *cptr.add(38 + nl) };
                if b == 0 { break; }
                s.name[nl] = b;
                nl += 1;
            }
            while nl > 0 && s.name[nl - 1] == b' ' { nl -= 1; }
            s.name_len = nl as u8;
            // Custom KIT\x01 channel icon at user_tag offset 54..62
            s.has_icon = 0;
            let t0 = unsafe { *cptr.add(54) };
            let t1 = unsafe { *cptr.add(55) };
            let t2 = unsafe { *cptr.add(56) };
            let t3 = unsafe { *cptr.add(57) };
            if t0 == b'K' && t1 == b'I' && t2 == b'T' && t3 == 1 {
                let idx = unsafe { *cptr.add(58) };
                if api.read_file_at(KIT_PACK_PATH, 16u32 + ((idx as u32) << 3), &mut s.icon_bits) == 8 {
                    s.has_icon = 1;
                }
            }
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
    if s.active == 0 { return; }
    let fb = api.framebuffer_ptr();
    dim_backdrop(fb);

    let inv = s.tx_style == 0;
    let bg = if inv { COLOR_FILL } else { COLOR_CLEAR };
    let fg = if inv { COLOR_CLEAR } else { COLOR_FILL };

    // Crisp 1 px white outer border halo + exact VFO half card
    api.fill_rect(1, 18, 126, 28, COLOR_CLEAR);
    api.clear_corners(1, 18, 126, 28);
    api.fill_rect(2, 19, 124, 26, bg);
    if s.tx_style == 1 {
        api.draw_rect(2, 19, 124, 26, COLOR_FILL);
    }
    api.clear_corners(2, 19, 124, 26);

    // Exact VFO [A]/[B]/[C] badge at top-left
    let tag = [b'A' + s.slot.min(2)];
    api.fill_rect(4, 21, 11, 9, fg);
    api.clear_corners(4, 21, 11, 9);
    api.draw_text(7, 28, &tag, FONT_MUMATRIX, bg, ALIGN_LEFT);
    api.draw_text(4, 42, if s.latched != 0 { b"TX*" } else { b"TX" }, FONT_TOMTHUMB, fg, ALIGN_LEFT);

    let disp_hz = s.tx_hz.saturating_sub((s.lo_offset_khz.max(0) as u32) * 1_000);
    let mut rem = 0u32;
    let m = api.udivmod_rem(disp_hz, 1_000_000, &mut rem) as u16;
    let mut r2 = 0u32;
    let k = api.udivmod_rem(rem, 1_000, &mut r2) as u16;
    let tens = div_rem_10_u16(r2 as u16).0 as u8;
    let mut d_u = core::mem::MaybeUninit::<[u8; 6]>::uninit();
    let digs = unsafe { &mut *d_u.as_mut_ptr() };
    split3(m, digs.as_mut_ptr());
    split3(k, unsafe { digs.as_mut_ptr().add(3) });

    let use_name = s.name_len > 0 && s.ch_disp != 0 && s.ch_disp != 3;
    if use_name {
        let tx = if s.has_icon != 0 {
            api.draw_bitmap_color(18, 22, 8, 8, &s.icon_bits, fg);
            28
        } else {
            18
        };
        api.draw_text(tx, 29, &s.name[..(s.name_len as usize).min(12)], FONT_MUMATRIX, fg, ALIGN_LEFT);
        let mut f_u = core::mem::MaybeUninit::<[u8; 7]>::uninit();
        let f = unsafe { &mut *f_u.as_mut_ptr() };
        f[0] = b'0' + digs[0]; f[1] = b'0' + digs[1]; f[2] = b'0' + digs[2];
        f[3] = b'.';
        f[4] = b'0' + digs[3]; f[5] = b'0' + digs[4]; f[6] = b'0' + digs[5];
        let fs = usize::from(digs[0] == 0);
        api.draw_text(tx, 35, &f[fs..7], FONT_TOMTHUMB, fg, ALIGN_LEFT);
    } else {
        if s.has_icon != 0 {
            api.draw_bitmap_color(16, 23, 8, 8, &s.icon_bits, fg);
        }
        let mut x = 18i16;
        let mut i = 0usize;
        while i < 6 {
            if i == 3 {
                api.fill_rect(x + 1, 31, 2, 2, fg);
                x += 4;
            }
            if !(i == 0 && digs[0] == 0) {
                blit_modern(fb, x, 21, digs[i], inv);
            }
            x += 13;
            i += 1;
        }
    }

    // Right column: Mode + Power & trailing digits
    let m_s = nth_packed_slice(MOD_NAMES, s.modulation);
    let mut mp_u = core::mem::MaybeUninit::<[u8; 6]>::uninit();
    let mp = unsafe { &mut *mp_u.as_mut_ptr() };
    let mut ml = 0usize;
    while ml < m_s.len() && ml < 3 { mp[ml] = m_s[ml]; ml += 1; }
    mp[ml] = b' '; ml += 1;
    mp[ml] = s.pwr_ch; ml += 1;
    api.draw_text(124, 25, &mp[..ml], FONT_TOMTHUMB, fg, ALIGN_RIGHT);

    let (t1, t0) = div_rem_10(tens);
    let tail = [b'0' + t1, b'0' + t0];
    api.draw_text(124, 34, &tail, FONT_MUMATRIX, fg, ALIGN_RIGHT);

    // Live mic/voice modulation bar
    api.draw_rect(22, 37, 84, 5, fg);
    api.fill_rect(23, 38, s.mic_bar, 3, fg);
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
            if ev.kind == KRX_EV_TICK { sync_tx(api, s); }
            u32::from(s.active != 0)
        }
        KRX_OP_RENDER => { render_tx(api, s); 1 }
        KRX_OP_EXIT => { s.active = 0; arm(api, 0, 0); 1 }
        _ => 0,
    }
}

krx_entry!(entry);
