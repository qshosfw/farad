//! P1 v2 Block 6 (`page_storage`): Matoz Font Locator, CRC-32 Config & Bearing CSV Logger.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

fn cfg_bytes_mut(cfg: &mut HuntCfg) -> &mut [u8] {
    unsafe { core::slice::from_raw_parts_mut(cfg as *mut HuntCfg as *mut u8, 32) }
}

fn cfg_bytes(cfg: &HuntCfg) -> &[u8] {
    unsafe { core::slice::from_raw_parts(cfg as *const HuntCfg as *const u8, 32) }
}

fn cfg_defaults(cfg: &mut HuntCfg) {
    fill_bytes(cfg_bytes_mut(cfg), 0);
    cfg.fourcc = CFG_FOURCC;
    cfg.ver = CFG_VER;
    cfg.audio_mode = 0; // Geiger
    cfg.tone_mode = 0; // Rate + Pitch
    cfg.smooth_mode = 1; // Balanced
    cfg.agc_lock = 0; // Smart Auto-ATT (full sensitivity + auto hardware attenuation when close)
    cfg.unit_dbm = 0; // S-Unit
    cfg.span_idx = 1; // 30s
    cfg.gate_dbm = -105; // Silence floor safely above BK4829 noise floor
    cfg.rgb_grad = 1; // Smooth thermal RGB backlight gradient enabled by default on RGB HW
    cfg.wake_close = 1; // Wake backlight on close approach
    cfg.pinpoint_zoom = 1; // Auto-zoom relative pinpoint bar when close or attenuated
}

#[inline(never)]
fn cfg_save(api: &KrxApiTable, st: &mut State) {
    st.cfg.fourcc = CFG_FOURCC;
    st.cfg.ver = CFG_VER;
    st.cfg.crc32 = api.crc32(subslice(cfg_bytes(&st.cfg), 0, 28));
    let _ = api.write_file(CFG_PATH, cfg_bytes(&st.cfg));
}

#[inline(never)]
fn locate_font_asset(api: &KrxApiTable, st: &mut State) {
    let mut raw = core::mem::MaybeUninit::<[u8; 64]>::uninit();
    let buf = unsafe { raw.assume_init_mut() };
    let mut base = 0u32;
    while base < 768 {
        let n = api.read_file_at(PKG_PATH, base, buf);
        if n < 4 {
            break;
        }
        let mut i = 0usize;
        while i + 3 < n {
            let b0 = unsafe { core::ptr::read_volatile(buf.as_ptr().add(i)) };
            if b0 == 16
                && byte_at(buf, i + 1) == 11
                && byte_at(buf, i + 2) == 12
                && byte_at(buf, i + 3) == 240
            {
                st.font_off = (base as usize + i + 4) as u16;
                return;
            }
            i += 1;
        }
        base += 60;
    }
}

fn cfg_load(api: &KrxApiTable, st: &mut State) {
    locate_font_asset(api, st);
    fill_bytes(cfg_bytes_mut(&mut st.cfg), 0);
    let n = api.read_file(CFG_PATH, cfg_bytes_mut(&mut st.cfg));
    let ok = n == 32
        && st.cfg.fourcc == CFG_FOURCC
        && st.cfg.ver == CFG_VER
        && st.cfg.crc32 == api.crc32(subslice(cfg_bytes(&st.cfg), 0, 28));
    if ok {
        if st.cfg.audio_mode > 2 {
            st.cfg.audio_mode = 0;
        }
        if st.cfg.tone_mode > 3 {
            st.cfg.tone_mode = 0;
        }
        if st.cfg.smooth_mode > 2 {
            st.cfg.smooth_mode = 1;
        }
        if st.cfg.agc_lock > 6 {
            st.cfg.agc_lock = 0;
        }
        if st.cfg.ant_type > 4 {
            st.cfg.ant_type = 0;
        }
        st.cfg.ant_offset_idx &= 3;
        st.cfg.rgb_grad &= 1;
        st.cfg.wake_close &= 1;
        st.cfg.pinpoint_zoom &= 1;
        st.cfg.unit_dbm &= 1;
        st.cfg.peak_decay &= 1;
        st.cfg.auto_sweep &= 1;
        if st.cfg.span_idx > 3 {
            st.cfg.span_idx = 1;
        }
        st.cfg.gate_dbm = st.cfg.gate_dbm.clamp(-125, -65);
    } else {
        cfg_defaults(&mut st.cfg);
    }
}

fn log_bearing(api: &KrxApiTable, st: &mut State) {
    st.log_seq = st.log_seq.saturating_add(1);
    let head = if (st.log_head as usize) < BEARING_MAX {
        st.log_head as usize
    } else {
        0
    };
    let slot = unsafe { st.logs.get_unchecked_mut(head) };
    slot.deg = st.heading_deg;
    slot.dbm = st.cur_dbm;
    slot.seq = st.log_seq;
    slot.snr = st.snr;
    slot.noise = st.noise;
    st.log_head = if head + 1 >= BEARING_MAX {
        0
    } else {
        (head + 1) as u8
    };
    if (st.log_cnt as usize) < BEARING_MAX {
        st.log_cnt += 1;
    }

    // Compact 16 B header + 32 B power-of-two binary record (/user/foxhunt.fhl)
    // Fits 127 records per 4 KB KernFS sector with zero sector straddling.
    let mut info_raw = core::mem::MaybeUninit::<kern_sdk::KrxSysInfo>::uninit();
    let has_gnss = u8::from(
        api.sys_info(unsafe { info_raw.assume_init_mut() })
            && (unsafe { info_raw.assume_init_ref().flags } & kern_sdk::KRX_SYS_INFO_FLAG_HAS_GNSS)
                != 0,
    );

    if st.log_seq == 1 {
        let mut hdr = HuntLogHeader {
            fourcc: LOG_FOURCC,
            ver: LOG_VER,
            flags: has_gnss,
            count: 0,
            freq_hz: st.freq_hz,
            crc32: 0,
        };
        let hb = unsafe {
            core::slice::from_raw_parts_mut(&mut hdr as *mut HuntLogHeader as *mut u8, 16)
        };
        hdr.crc32 = api.crc32(subslice(hb, 0, 12));
        let _ = api.write_file(LOG_PATH, unsafe {
            core::slice::from_raw_parts(&hdr as *const HuntLogHeader as *const u8, 16)
        });
    }

    // Geo-tag bearing record via 0-Flash SVC_GNSS daemon when a valid fix is available.
    let (lat_e6, lon_e6) = match kern_sdk::gnss::get_fix(api) {
        Some(fix) if fix.valid != 0 => (
            api.call_op(
                kern_sdk::Op::SysDiv,
                fix.lat_e7.unsigned_abs() as usize,
                10,
                0,
            ) as i32
                * if fix.lat_e7 < 0 { -1 } else { 1 },
            api.call_op(
                kern_sdk::Op::SysDiv,
                fix.lon_e7.unsigned_abs() as usize,
                10,
                0,
            ) as i32
                * if fix.lon_e7 < 0 { -1 } else { 1 },
        ),
        _ => (0, 0),
    };

    let mut rec = HuntLogRecord {
        seq: st.log_seq,
        deg: st.heading_deg,
        freq_hz: st.freq_hz,
        dbm_x2: st.cur_dbm << 1,
        snr: st.snr,
        noise: st.noise,
        ant_cfg: (st.cfg.ant_type & 0x0F) | ((st.cfg.ant_offset_idx & 0x03) << 4) | (has_gnss << 7),
        agc_lock: st.cfg.agc_lock.min(5),
        flags: (st.carrier & 1) | (u8::from(st.cur_dbm >= -62) << 1),
        _res: 0,
        lat_e6,
        lon_e6,
        ts_ms: api.ticks_ms(),
        crc32: 0,
    };
    let rb = unsafe { core::slice::from_raw_parts(&rec as *const HuntLogRecord as *const u8, 32) };
    rec.crc32 = api.crc32(subslice(rb, 0, 28));
    let _ = api.append_file(LOG_PATH, unsafe {
        core::slice::from_raw_parts(&rec as *const HuntLogRecord as *const u8, 32)
    });
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut State) };
    match cmd {
        STO_LOAD => {
            cfg_load(api, st);
            1
        }
        STO_SAVE_CFG => {
            cfg_save(api, st);
            1
        }
        STO_LOG_BEARING => {
            log_bearing(api, st);
            1
        }
        STO_CLEAR_LOGS => {
            unsafe {
                core::ptr::write_volatile(&mut st.log_head, 0);
                core::ptr::write_volatile(&mut st.log_cnt, 0);
                core::ptr::write_volatile(&mut st.log_scroll, 0);
                core::ptr::write_volatile(&mut st.log_seq, 0);
            }
            let _ = api.remove_file(LOG_PATH);
            1
        }
        STO_OPEN_FREQ => {
            const FREQ_OPTS: &[u8] =
                b"144.800 APRS\0145.500 2m\0145.800 ISS\0433.500 70cm\0446.006 PMR1\0446.093 PMR8\0Fine Tune\0";
            api.show_sheet(MODAL_FREQ, b"Hunt Frequency", FREQ_OPTS, 0, true);
            1
        }
        STO_APPLY_FREQ => {
            const FREQS: [u32; 6] = [
                144_800_000, 145_500_000, 145_800_000, 433_500_000, 446_006_250, 446_093_750,
            ];
            let idx = (st.set_sel as usize).min(6);
            if idx < 6 {
                let hz = unsafe { *FREQS.get_unchecked(idx) };
                let _ = api.call_op(kern_sdk::Op::RfTune, hz as usize, 0, 12_500);
                st.freq_hz = hz;
                st.base_freq_hz = hz;
                st.detune_mode = 0;
                api.show_toast(b"Frequency Set", 800);
                1
            } else {
                2
            }
        }
        STO_CYCLE_GAIN => {
            st.cfg.agc_lock = if st.cfg.agc_lock >= 6 { 0 } else { st.cfg.agc_lock + 1 };
            cfg_save(api, st);
            api.show_toast(kern_sdk::nth_packed_slice(GAIN_LABELS, st.cfg.agc_lock), 800);
            1
        }
        STO_TOGGLE_ZOOM => {
            st.cfg.pinpoint_zoom ^= 1;
            cfg_save(api, st);
            api.show_toast(
                if st.cfg.pinpoint_zoom != 0 { b"Pinpoint Zoom On" } else { b"Full Scale" },
                800,
            );
            1
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
