//! Farad Position — Garmin GPSMAP-Inspired Multi-Page GNSS Suite (`/apps/position.pkg`).
//!
//! 0 B internal MCU Flash overhead; consumes live fixes, 12-satellite skyplot, C/N0 bars,
//! and raw NMEA/CASIC shell through the chip-agnostic `SVC_GNSS` (`0x474E`) ServiceRegistry.
//!
//! ## Views (`LEFT`/`RIGHT`/`*`/`#` or Encoder to cycle)
//! 1. **Position** (`page_pos`): Lat/Lon (DD.DDDDD° / DD°MM.MMM'), 6-char Maidenhead grid,
//!    altitude, speed, course, UTC clock, HDOP, and SBAS/3D fix badge.
//! 2. **Skyplot** (`page_sky`): Aspect-compensated ST7565 polar satellite radar (0°/45°/90°
//!    rings, N/E/S/W, locked vs searching sats, live tracked/peak C/N0/HDOP).
//! 3. **SNR Bars** (`page_bars`): 12-bar vertical C/N0 histogram + 6-constellation strip.
//! 4. **Compass** (`page_compass`): Rotating COG compass rose + waypoint save, distance & bearing.
//! 5. **Shell** (`page_shell`): Live NMEA terminal + quick CASIC command deck (1..5, * pause, 0 clear).
//! 6. **Receiver** (`page_diag`): Chip/FW/Mode identity, antenna/cable health verdict, constellation
//!    mode switcher (volatile-only!), update rate (1/5/10 Hz), and Cold Start.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    GNSS_OP_GET_FIX, GNSS_OP_GET_INFO, GNSS_OP_GET_LAST_LINE, GNSS_OP_GET_SATS, GNSS_OP_GET_SKY,
    KRX_EV_ENCODER, KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER,
    KRX_OP_START, KrxApiTable, KrxEvent, Op, gnss, key, krx_entry, nth_packed_slice, prop, sub,
};
use shared::*;

static mut STATE: core::mem::MaybeUninit<State> = core::mem::MaybeUninit::uninit();

#[inline(never)]
fn call_block(api: &KrxApiTable, blk: usize, cmd: u32, st: *mut State) -> u32 {
    let addr = api.call_op(Op::ProcExec, sub::proc_exec::PAGED_FAULT as usize, blk, 0);
    if addr != 0 {
        let f: extern "C" fn(u32, &KrxApiTable, *const ()) -> u32 =
            unsafe { core::mem::transmute(addr) };
        f(cmd, api, st as *const ())
    } else {
        0
    }
}

#[inline(never)]
fn update_title(api: &KrxApiTable, view: u8) {
    let t = nth_packed_slice(
        b"Position\0Skyplot\0Sat SNR\0Compass\0GNSS Shell\0Receiver\0",
        view.min(VIEW_COUNT - 1),
    );
    set_title(api, t);
}

#[inline(never)]
fn poll_gnss(api: &KrxApiTable, st: &mut State) {
    let avail = gnss::available(api);
    st.gnss_avail = u8::from(avail);
    if !avail {
        return;
    }
    let _ = gnss::GNSS.call(api, GNSS_OP_GET_FIX, &mut st.fix as *mut _ as *const ());
    let _ = gnss::GNSS.call(api, GNSS_OP_GET_SATS, &mut st.sats as *mut _ as *const ());
    st.sky_cnt = gnss::GNSS
        .call(api, GNSS_OP_GET_SKY, st.sky.as_mut_ptr() as *const ())
        .unwrap_or(0) as u8;
    if st.info_len == 0 {
        st.info_len = gnss::GNSS
            .call(api, GNSS_OP_GET_INFO, st.info.as_mut_ptr() as *const ())
            .unwrap_or(0) as u8;
    }
    if st.shell_paused == 0 {
        let mut row = st.term_head as usize;
        if row >= TERM_ROWS {
            row = 0;
        }
        let dst = unsafe { st.term.get_unchecked_mut(row) };
        let seq = gnss::GNSS
            .call(
                api,
                GNSS_OP_GET_LAST_LINE,
                st.fmt_buf.as_mut_ptr() as *const (),
            )
            .unwrap_or(0);
        if seq != 0 && seq != st.last_line_seq {
            st.last_line_seq = seq;
            dst[0] = b'$';
            let mut i = 0;
            while i < TERM_COLS - 2 {
                let c = unsafe { *st.fmt_buf.get_unchecked(i) };
                if c == 0 {
                    break;
                }
                unsafe { *dst.get_unchecked_mut(i + 1) = c };
                i += 1;
            }
            unsafe { *dst.get_unchecked_mut(i + 1) = 0 };
            st.term_head = if row + 1 >= TERM_ROWS {
                0
            } else {
                (row + 1) as u8
            };
            if (st.term_cnt as usize) < TERM_ROWS {
                st.term_cnt += 1;
            }
        }
    }
}

#[inline(never)]
fn cycle_view(api: &KrxApiTable, st: &mut State, d: i8) {
    let mut v = st.view as i8 + d;
    if v < 0 {
        v = (VIEW_COUNT - 1) as i8;
    } else if v >= VIEW_COUNT as i8 {
        v = 0;
    }
    st.view = v as u8;
    update_title(api, st.view);
}

#[inline(never)]
fn handle_key(api: &KrxApiTable, st: &mut State, k: u8) -> u32 {
    if k == key::EXIT {
        return 2; // Exit app
    }
    if k == key::STAR {
        cycle_view(api, st, 1);
        return 1;
    }
    let flip = api.prop_get(prop::NAV_LAYOUT) != 0;
    let dir: i8 = if k == key::UP {
        if flip { 1 } else { -1 }
    } else if k == key::DOWN {
        if flip { -1 } else { 1 }
    } else {
        0
    };

    match st.view {
        VIEW_POS => {
            if k == key::MENU || k == key::KEY5 {
                st.coord_fmt ^= 1;
                return 1;
            }
            if dir != 0 {
                cycle_view(api, st, dir);
                return 1;
            }
        }
        VIEW_SKY | VIEW_BARS => {
            if dir != 0 {
                cycle_view(api, st, dir);
                return 1;
            }
        }
        VIEW_COMPASS => {
            if k == key::MENU && st.fix.valid != 0 {
                st.wp_lat_e7 = st.fix.lat_e7;
                st.wp_lon_e7 = st.fix.lon_e7;
                st.wp_valid = 1;
                api.show_toast(b"Waypoint saved", 800);
                return 1;
            }
            if k == key::KEY0 {
                st.wp_valid = 0;
                return 1;
            }
            if dir != 0 {
                cycle_view(api, st, dir);
                return 1;
            }
        }
        VIEW_SHELL | VIEW_DIAG => {
            let cmd = 0x10000 | (((dir as u8) as u32) << 8) | (k as u32);
            return call_block(api, st.view as usize, cmd, st);
        }
        _ => {}
    }
    0
}

fn entry(op: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    let st = unsafe { &mut *(*core::ptr::addr_of_mut!(STATE)).as_mut_ptr() };
    match op {
        KRX_OP_START => {
            let p = st as *mut State as *mut u8;
            let mut i = 0;
            while i < core::mem::size_of::<State>() {
                unsafe { core::ptr::write_volatile(p.add(i), 0) };
                i += 1;
            }
            st.rate_hz = 1;
            st.tick_ctr = 7; // Poll GNSS on the first top-level tick (never nest daemon wake inside START)
            st.fix.hdop_e2 = 9999;
            st.sats.hdop_e2 = 9999;
            update_title(api, VIEW_POS);
            1
        }
        KRX_OP_EVENT => {
            if arg.is_null() {
                return 0;
            }
            let ev = unsafe { &*(arg as *const KrxEvent) };
            match ev.kind {
                KRX_EV_TICK => {
                    st.tick_ctr = st.tick_ctr.wrapping_add(1);
                    st.anim_phase = st.anim_phase.wrapping_add(1);
                    if (st.tick_ctr & 7) == 0 {
                        poll_gnss(api, st);
                    }
                    // Smooth 15 Hz kinetic refresh for animated radar sweep, flowing dither & pulse
                    u32::from((st.tick_ctr & 1) == 0)
                }
                KRX_EV_KEY => {
                    if ev.payload == key::STATE_PRESSED {
                        handle_key(api, st, ev.key)
                    } else {
                        0
                    }
                }
                KRX_EV_ENCODER => {
                    cycle_view(api, st, if (ev.key as i8) < 0 { -1 } else { 1 });
                    1
                }
                _ => 0,
            }
        }
        KRX_OP_RENDER => {
            api.clear();
            call_block(api, (st.view as usize).min(5), 0, st);
            if st.view != VIEW_DIAG {
                draw_page_dots(api, st.view);
            }
            1
        }
        KRX_OP_EXIT => 0,
        _ => 0,
    }
}

krx_entry!(entry);
