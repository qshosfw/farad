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
    GNSS_CONST_BEIDOU, GNSS_CONST_GLONASS, GNSS_CONST_GPS, GNSS_CONST_SBAS, KRX_EV_ENCODER,
    KRX_EV_KEY, KRX_EV_TICK, KRX_OP_EVENT, KRX_OP_EXIT, KRX_OP_RENDER, KRX_OP_START, KrxApiTable,
    KrxEvent, Op, gnss, key, krx_entry, nth_packed_slice, prop, sub,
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
    st.gnss_avail = u8::from(gnss::available(api));
    if st.gnss_avail == 0 {
        return;
    }
    if let Some(f) = gnss::get_fix(api) {
        st.fix = f;
        if f.valid != 0 {
            let _ = gnss::maidenhead_6_hw(api, f.lat_e7, f.lon_e7, &mut st.grid);
            if st.wp_valid != 0 {
                let dlat = st.wp_lat_e7 - f.lat_e7;
                let dlon = st.wp_lon_e7 - f.lon_e7;
                let dy_u = udiv(api, dlat.unsigned_abs(), 90);
                let dx_u = udiv(api, dlon.unsigned_abs(), 110);
                let (hi, lo) = if dx_u > dy_u {
                    (dx_u, dy_u)
                } else {
                    (dy_u, dx_u)
                };
                st.wp_dist_m = hi.saturating_add((lo.saturating_mul(3)) >> 3);
                let oct = if dx_u * 12 < dy_u * 5 {
                    0u8
                } else if dx_u * 5 > dy_u * 12 {
                    4
                } else if dx_u < dy_u {
                    1
                } else {
                    3
                };
                st.wp_brg_sec = match (dlon >= 0, dlat >= 0) {
                    (true, true) => oct,
                    (true, false) => 8 - oct,
                    (false, false) => (8 + oct) & 15,
                    (false, true) => (16 - oct) & 15,
                };
            }
        } else {
            st.grid = *b"------";
        }
    }
    if let Some(s) = gnss::get_sats(api) {
        st.sats = s;
    }
    st.sky_cnt = gnss::get_sky(api, &mut st.sky) as u8;
    if st.info_len == 0 {
        st.info_len = gnss::get_info(api, &mut st.info) as u8;
    }
    if st.shell_paused == 0 {
        let mut line = [0u8; 64];
        let seq = gnss::get_last_line(api, &mut line);
        if seq != 0 && seq != st.last_line_seq {
            st.last_line_seq = seq;
            push_term_line(st, b'$', &line);
        }
    }
}

#[inline(never)]
fn send_shell_cmd(api: &KrxApiTable, st: &mut State, idx: u8) {
    let raw = nth_packed_slice(
        b"PCAS04,3\0PCAS04,7\0PCAS15,4,7FFFF\0PCAS06,1\0PCAS10,2\0",
        idx.min(4),
    );
    let n = put_str(&mut st.fmt_buf, 0, raw);
    let _ = put_b(&mut st.fmt_buf, n, 0);
    if gnss::send_raw(api, &st.fmt_buf) {
        push_term_line(st, b'>', raw);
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
    if k == key::STAR && st.view != VIEW_SHELL {
        cycle_view(api, st, -1);
        return 1;
    }
    if k == key::HASH {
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
        VIEW_SHELL => {
            if k == key::STAR {
                st.shell_paused ^= 1;
                return 1;
            }
            if k == key::KEY0 {
                st.term_cnt = 0;
                st.term_head = 0;
                return 1;
            }
            if k >= key::KEY1 && k <= key::KEY5 {
                send_shell_cmd(api, st, k - key::KEY1);
                return 1;
            }
            if dir != 0 {
                let mut s = st.shell_sel as i8 + dir;
                if s < 0 {
                    s = 4;
                } else if s > 4 {
                    s = 0;
                }
                st.shell_sel = s as u8;
                return 1;
            }
            if k == key::MENU {
                send_shell_cmd(api, st, st.shell_sel);
                return 1;
            }
        }
        VIEW_DIAG => {
            if dir != 0 {
                let mut s = st.diag_sel as i8 + dir;
                if s < 0 {
                    s = 3;
                } else if s > 3 {
                    s = 0;
                }
                st.diag_sel = s as u8;
                return 1;
            }
            if k == key::MENU {
                match st.diag_sel {
                    0 => {
                        let next = if (st.sats.active_mask & GNSS_CONST_GLONASS) != 0 {
                            GNSS_CONST_GPS | GNSS_CONST_BEIDOU | GNSS_CONST_SBAS
                        } else {
                            GNSS_CONST_GPS
                                | GNSS_CONST_BEIDOU
                                | GNSS_CONST_GLONASS
                                | GNSS_CONST_SBAS
                        };
                        let _ = gnss::set_constellations(api, next);
                    }
                    1 => {
                        let next = st.sats.active_mask ^ GNSS_CONST_SBAS;
                        let _ = gnss::set_constellations(api, next);
                    }
                    2 => {
                        st.rate_hz = match st.rate_hz {
                            1 => 5,
                            5 => 10,
                            _ => 1,
                        };
                        let _ = gnss::set_rate_hz(api, st.rate_hz);
                    }
                    _ => {
                        let _ = gnss::cold_start(api);
                        api.show_toast(b"GNSS cold start", 800);
                    }
                }
                return 1;
            }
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
                unsafe { *p.add(i) = 0 };
                i += 1;
            }
            st.rate_hz = 1;
            st.fix.hdop_e2 = 9999;
            st.sats.hdop_e2 = 9999;
            poll_gnss(api, st);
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
                    if ev.flags == 0 {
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
            let blk = match st.view {
                VIEW_POS => BLK_POS,
                VIEW_SKY => BLK_SKY,
                VIEW_BARS => BLK_BARS,
                VIEW_COMPASS => BLK_COMPASS,
                VIEW_SHELL => BLK_SHELL,
                _ => BLK_DIAG,
            };
            call_block(api, blk, 0, st);
            draw_page_dots(api, st.view, 64, 59);
            1
        }
        KRX_OP_EXIT => 0,
        _ => 0,
    }
}

krx_entry!(entry);
