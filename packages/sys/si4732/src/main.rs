//! Farad Zone A Resident Si4732-A10 All-Band AM/FM/SW/LW/SSB/RDS Driver (`/apps/si4732.drv`).
//!
//! Zero internal MCU Flash overhead, tiny static SRAM state (`~56 B`), zero heap!
//! Publishes the chip-agnostic `SVC_RF_TUNER` (`0x5246`, v2) service so generic apps like
//! `fmradio.pkg` work seamlessly alongside `bk1080.drv`, while exposing the full Si4732-A10
//! control surface (`kern_sdk::si4732`, ops `0x10..=0x1B`):
//! - FM (64..108 MHz with de-emphasis, stereo/mono blend, soft mute, hardware RDS/RBDS FIFO)
//! - AM/LW/MW/SW (150..30000 kHz with 7 bandwidths, power-line filter, AVC, antenna cap)
//! - LSB/USB/CW (AN332 SSB patch from `/sys/si4732_ssb.pat` or any custom KernFS patch,
//!   6 SSB filters, sideband cutoff, BFO ±16 kHz, DSP AFC toggle)
//! - Manual AGC + attenuation, arbitrary `SET_PROPERTY`/`GET_PROPERTY`, full `RSQ` telemetry,
//!   and CTS-gated raw I2C passthrough.
#![no_std]
#![no_main]

use kern_sdk::{
    I2C_FLAG_NO_RESTART, KRX_OP_EXIT, KRX_OP_START, KrxApiTable, KrxBusReq, KrxTunerCfg,
    KrxTunerStatus, Op, SVC_RF_TUNER, TUNER_BAND_US_EU, TUNER_CFG_MONO, TUNER_OP_CLOSE,
    TUNER_OP_GET_STATUS, TUNER_OP_OPEN, TUNER_OP_SCAN_STEP, TUNER_OP_SEEK, TUNER_OP_SET_CFG,
    TUNER_OP_TUNE, TUNER_ST_AFC_RAIL, TUNER_ST_PILOT, TUNER_ST_READY, TUNER_ST_STEREO,
    krx_entry, prop,
    si4732::{
        BW_FLAG_AFC_DIS, BW_FLAG_SBCUTFLT, MODE_AM, MODE_FM, MODE_LSB, MODE_USB, SI_OP_GET_PROP,
        SI_OP_GET_RSQ, SI_OP_LOAD_PATCH, SI_OP_RAW_IO, SI_OP_RDS_POLL, SI_OP_SET_AGC,
        SI_OP_SET_ANT_CAP, SI_OP_SET_AVC, SI_OP_SET_BFO, SI_OP_SET_BW, SI_OP_SET_MODE,
        SI_OP_SET_PROP, SiPatchPath, SiRawIo, SiRdsGroup, SiRsqStatus,
    },
    sub, svc, types,
};

const SI4732_ADDR: u32 = 0x11;
const SI4732_READ_ADDR: u32 = SI4732_ADDR | I2C_FLAG_NO_RESTART | (0xFF << 8);
const DEFAULT_SSB_PATCH: &[u8] = b"/sys/si4732_ssb.pat";

/// Band selector extensions in `KrxTunerCfg.band` (`0..=4` = FM, `5` = AM/SW, `6` = USB, `7` = LSB).
const BAND_AM_SW: u8 = 5;
const BAND_USB: u8 = 6;
const BAND_LSB: u8 = 7;

static FM_BAND_MIN: [u8; 5] = [175, 152, 152, 128, 128]; // * 50 = 10 kHz
static FM_BAND_MAX: [u8; 5] = [216, 216, 180, 152, 216];

#[inline(never)]
fn fm_lim(band: u8) -> (u16, u16) {
    let bi = (band as usize).min(4);
    (FM_BAND_MIN[bi] as u16 * 50, FM_BAND_MAX[bi] as u16 * 50)
}

#[repr(C)]
struct Si4732State {
    open: u8,
    mode: u8, // MODE_*
    ssb_loaded: u8,
    detected: u8,
    bw_idx: u8,
    bw_flags: u8, // bit 0 = SBCUTFLT, bit 1 = AMPLFLT / AFC_DIS
    agc_dis: u8,
    agc_atten: u8,
    avc_max_db: u8,
    smute_max_db: u8,
    freq_val: u16, // FM: 10 kHz (6400..10800); AM/SSB: 1 kHz (150..30000)
    chip_id: u16,
    bfo_hz: i16,
    ant_cap: u16,
    cfg: KrxTunerCfg,
}

static mut STATE: Si4732State = Si4732State {
    open: 0,
    mode: MODE_FM,
    ssb_loaded: 0,
    detected: 0,
    bw_idx: 2,
    bw_flags: 2, // DSP_AFC_DIS on by default for clean SSB tuning
    agc_dis: 0,
    agc_atten: 0,
    avc_max_db: 48,
    smute_max_db: 0,
    freq_val: 9800,
    chip_id: 0,
    bfo_hz: 0,
    ant_cap: 0,
    cfg: KrxTunerCfg {
        volume: 15,
        mute: 0,
        band: TUNER_BAND_US_EU,
        step_10khz: 10,
        deemph_us: 50,
        flags: 0,
        soft_mute_rate: 1,
        soft_mute_atten: 1,
        seek_rssi_th: 14,
        seek_snr_th: 3,
        reserved: [0; 6],
    },
};

#[inline(always)]
fn st_mut() -> &'static mut Si4732State {
    unsafe { &mut *core::ptr::addr_of_mut!(STATE) }
}

#[inline(always)]
fn delay_ms(api: &KrxApiTable, ms: usize) {
    let _ = api.call_op(Op::SysCtl, sub::sys_ctl::DELAY_MS as usize, ms, 0);
}

#[inline(never)]
fn si_read(api: &KrxApiTable, buf: &mut [u8]) -> bool {
    let req = KrxBusReq {
        addr: SI4732_READ_ADDR,
        tx: core::ptr::null(),
        rx: buf.as_mut_ptr(),
        tx_len: 0,
        rx_len: buf.len() as u16,
    };
    api.call_op(Op::IoBus, sub::io_bus::I2C as usize, &req as *const _ as usize, 0) == 0
}

#[inline(never)]
fn si_wait_cts(api: &KrxApiTable, timeout_ms: u16, check_err: bool) -> bool {
    let mut st = [0u8; 1];
    let mut i = 0u16;
    while i <= timeout_ms {
        if !si_read(api, &mut st) {
            if i >= 4 {
                return false;
            }
        } else if (st[0] & 0x80) != 0 {
            return !check_err || (st[0] & 0x40) == 0;
        }
        delay_ms(api, 1);
        i += 1;
    }
    false
}

#[inline(never)]
fn si_cmd(api: &KrxApiTable, cmd: &[u8], cts_ms: u16) -> bool {
    if cmd.is_empty() || !si_wait_cts(api, 20, false) {
        return false;
    }
    let req = KrxBusReq {
        addr: SI4732_ADDR | ((cmd[0] as u32) << 8),
        tx: if cmd.len() > 1 { unsafe { cmd.as_ptr().add(1) } } else { core::ptr::null() },
        rx: core::ptr::null_mut(),
        tx_len: (cmd.len() - 1) as u16,
        rx_len: 0,
    };
    if api.call_op(Op::IoBus, sub::io_bus::I2C as usize, &req as *const _ as usize, 0) != 0 {
        return false;
    }
    si_wait_cts(api, cts_ms, true)
}

#[inline(never)]
fn si_set_prop(api: &KrxApiTable, prop_id: u16, val: u16) -> bool {
    let c = [
        0x12,
        0x00,
        (prop_id >> 8) as u8,
        prop_id as u8,
        (val >> 8) as u8,
        val as u8,
    ];
    si_cmd(api, &c, 20)
}

#[inline(never)]
fn si_get_prop(api: &KrxApiTable, prop_id: u16) -> u32 {
    let c = [0x13, 0x00, (prop_id >> 8) as u8, prop_id as u8];
    let mut r = [0u8; 4];
    if si_cmd(api, &c, 20) && si_read(api, &mut r) {
        (((r[2] as u32) << 8) | (r[3] as u32)) & 0xFFFF
    } else {
        u32::MAX
    }
}

#[inline(never)]
fn load_patch_file(api: &KrxApiTable, path: &[u8]) -> bool {
    let mut chunk = [0u8; 8];
    let mut off = 0u32;
    while api.read_file_at(path, off, &mut chunk) == 8 {
        if !si_cmd(api, &chunk, 20) {
            return false;
        }
        off += 8;
    }
    off >= 64 && si_wait_cts(api, 50, true)
}

#[inline(never)]
fn apply_cfg_hw(api: &KrxApiTable, st: &Si4732State) {
    let v = st.cfg.volume.min(15) as u16;
    let vol: u16 = if st.cfg.mute != 0 { 0 } else { (v << 2) + (v >> 2) };
    let _ = si_set_prop(api, 0x4000, vol);
    let _ = si_cmd(api, &[0x80, 0x04], 20); // GPO_CTL: enable GPO2 output
    let _ = si_cmd(api, &[0x81, if st.mode != MODE_FM { 0x04 } else { 0x00 }], 20);
    if st.mode == MODE_FM {
        let (bmin, bmax) = fm_lim(st.cfg.band);
        let _ = si_set_prop(api, 0x1100, if st.cfg.deemph_us <= 50 { 1 } else { 2 });
        let mono = (st.cfg.flags & TUNER_CFG_MONO) != 0;
        let _ = si_set_prop(api, 0x1105, if mono { 127 } else { 49 });
        let _ = si_set_prop(api, 0x1106, if mono { 127 } else { 30 });
        let _ = si_set_prop(api, 0x1302, (st.cfg.soft_mute_atten.min(3) as u16) << 3);
        let _ = si_set_prop(api, 0x1400, bmin);
        let _ = si_set_prop(api, 0x1401, bmax);
        let _ = si_set_prop(api, 0x1402, st.cfg.step_10khz.clamp(5, 20) as u16);
        let _ = si_set_prop(api, 0x1403, st.cfg.seek_snr_th as u16);
        let _ = si_set_prop(api, 0x1404, st.cfg.seek_rssi_th as u16);
    } else {
        let _ = si_set_prop(api, 0x3302, st.smute_max_db.min(32) as u16);
        let _ = si_set_prop(api, 0x3103, (st.avc_max_db.clamp(12, 127) as u16) << 8);
        let _ = si_set_prop(api, 0x3403, st.cfg.seek_snr_th as u16);
        let _ = si_set_prop(api, 0x3404, st.cfg.seek_rssi_th as u16);
    }
}

#[inline(never)]
fn apply_bw_and_agc(api: &KrxApiTable, st: &Si4732State) {
    if st.mode == MODE_FM {
        let _ = si_cmd(api, &[0x27, st.agc_dis & 1, st.agc_atten.min(26)], 20);
        return;
    }
    if st.ssb_loaded != 0 {
        let bw = (st.bw_idx.min(5) as u16)
            | (u16::from((st.bw_flags & 1) != 0) << 4)
            | (u16::from((st.bw_flags & 2) != 0) << 12);
        let _ = si_set_prop(api, 0x0101, bw);
        let _ = si_set_prop(api, 0x0100, st.bfo_hz as u16);
    } else {
        let bw = (st.bw_idx.min(6) as u16) | (u16::from((st.bw_flags & 2) != 0) << 8);
        let _ = si_set_prop(api, 0x3102, bw);
    }
    let _ = si_cmd(api, &[0x47, st.agc_dis & 1, st.agc_atten.min(37)], 20);
}

#[inline(never)]
fn hw_power_up(api: &KrxApiTable, st: &mut Si4732State, mode: u8, patch_path: &[u8]) -> bool {
    if st.open != 0 {
        let _ = si_cmd(api, &[0x11], 20);
        delay_ms(api, 10);
    }
    st.mode = mode;
    st.ssb_loaded = 0;
    let is_ssb = mode >= MODE_LSB;
    let arg1 = if is_ssb {
        0x31 // AM + PATCH
    } else if mode == MODE_AM {
        0x11 // AM/SW/LW + XOSCEN
    } else {
        0x10 // FM + XOSCEN
    };
    if !si_cmd(api, &[0x01, arg1, 0x05], 800) {
        return false;
    }
    if st.detected == 0 {
        let mut rev = [0u8; 9];
        if !si_cmd(api, &[0x10], 50) || !si_read(api, &mut rev) || rev[1] != 0x20 {
            let _ = si_cmd(api, &[0x11], 20);
            return false;
        }
        st.chip_id = 0x4732;
        st.detected = 1;
    }
    if is_ssb {
        if load_patch_file(api, patch_path) {
            st.ssb_loaded = 1;
        } else {
            let _ = si_cmd(api, &[0x11], 20);
            delay_ms(api, 10);
            st.mode = MODE_AM;
            if !si_cmd(api, &[0x01, 0x11, 0x05], 800) {
                return false;
            }
        }
    }
    let _ = si_set_prop(api, 0x0201, 32_768);
    if st.mode == MODE_FM {
        // Enable hardware FM RDS/RBDS FIFO (BLE <= 2 errors, RDSEN=1)
        let _ = si_set_prop(api, 0x1500, 0x0001); // FM_RDS_INT_SOURCE
        let _ = si_set_prop(api, 0x1501, 0x0001); // FM_RDS_INT_FIFO_COUNT
        let _ = si_set_prop(api, 0x1502, 0xAA01); // FM_RDS_CONFIG
    }
    apply_cfg_hw(api, st);
    apply_bw_and_agc(api, st);
    st.open = 1;
    true
}

#[inline(never)]
fn hw_tune(api: &KrxApiTable, st: &mut Si4732State, raw_freq: u16) -> bool {
    if st.mode == MODE_FM {
        let (bmin, bmax) = fm_lim(st.cfg.band);
        let f = raw_freq.clamp(bmin, bmax);
        st.freq_val = f;
        let cap = st.ant_cap.min(191) as u8;
        si_cmd(api, &[0x20, 0x01, (f >> 8) as u8, f as u8, cap], 100)
    } else {
        let f = raw_freq.clamp(150, 30_000);
        st.freq_val = f;
        let arg1 = if st.ssb_loaded != 0 {
            if st.mode == MODE_LSB { 0x40 } else { 0x80 }
        } else {
            0x01
        };
        let cap = st.ant_cap.min(6143);
        si_cmd(api, &[0x40, arg1, (f >> 8) as u8, f as u8, (cap >> 8) as u8, cap as u8], 100)
    }
}

#[inline(never)]
fn hw_close(api: &KrxApiTable, st: &mut Si4732State) {
    if st.open == 0 {
        return;
    }
    let _ = si_cmd(api, &[0x81, 0x00], 20);
    let _ = si_cmd(api, &[0x11], 20);
    let _ = api.prop_set(prop::AUD_PATH, 0);
    st.open = 0;
}

#[inline(always)]
fn mode_from_band(band: u8) -> u8 {
    match band {
        BAND_AM_SW => MODE_AM,
        BAND_LSB => MODE_LSB,
        BAND_USB => MODE_USB,
        _ => MODE_FM,
    }
}

#[inline(never)]
fn read_rsq(api: &KrxApiTable, st: &Si4732State, r: &mut [u8; 8]) -> bool {
    let rsq_op = if st.mode == MODE_FM { 0x23 } else { 0x43 };
    st.open != 0 && si_cmd(api, &[rsq_op, 0x01], 20) && si_read(api, r)
}

extern "C" fn svc_handler(op: u32, api: *const KrxApiTable, param: *const ()) -> u32 {
    let api = unsafe { &*api };
    let st = st_mut();
    match op {
        types::SVC_OP_PROBE => 2,
        TUNER_OP_OPEN => {
            let _ = api.prop_set(prop::RF_AF_MODE, 0);
            let _ = api.prop_set(prop::AUD_PATH, 1);
            if !hw_power_up(api, st, mode_from_band(st.cfg.band), DEFAULT_SSB_PATCH) {
                let _ = api.prop_set(prop::AUD_PATH, 0);
                return 1;
            }
            let _ = hw_tune(api, st, st.freq_val);
            0
        }
        TUNER_OP_CLOSE => {
            hw_close(api, st);
            0
        }
        TUNER_OP_TUNE => {
            let f = param as usize as u16;
            if st.open == 0 {
                let _ = hw_power_up(api, st, mode_from_band(st.cfg.band), DEFAULT_SSB_PATCH);
            }
            u32::from(!hw_tune(api, st, f))
        }
        TUNER_OP_SEEK => {
            let up = (param as usize) & 1;
            let wrap = usize::from(((param as usize) & 2) == 0);
            let flags = ((up << 3) | (wrap << 2)) as u8;
            let op_byte = if st.mode == MODE_FM { 0x21 } else { 0x41 };
            if !si_cmd(api, &[op_byte, flags], 250) {
                return 0;
            }
            let mut r = [0u8; 8];
            let st_op = if st.mode == MODE_FM { 0x22 } else { 0x42 };
            if si_cmd(api, &[st_op, 0x01], 50) && si_read(api, &mut r) {
                let f = ((r[2] as u16) << 8) | (r[3] as u16);
                st.freq_val = f;
                f as u32
            } else {
                0
            }
        }
        TUNER_OP_SCAN_STEP => {
            let f = param as usize as u16;
            if !hw_tune(api, st, f) {
                return 0;
            }
            delay_ms(api, 12);
            let mut r = [0u8; 8];
            if read_rsq(api, st, &mut r) {
                u32::from(r[4] >= st.cfg.seek_rssi_th.max(12) && r[5] >= st.cfg.seek_snr_th.max(2))
            } else {
                0
            }
        }
        TUNER_OP_SET_CFG => {
            let mut i = 0usize;
            let dst = &mut st.cfg as *mut KrxTunerCfg as *mut u8;
            while i < 16 {
                unsafe { *dst.add(i) = *(param as *const u8).add(i) };
                i += 1;
            }
            if st.open != 0 {
                apply_cfg_hw(api, st);
            }
            0
        }
        TUNER_OP_GET_STATUS => {
            let out = unsafe { &mut *(param as *mut KrxTunerStatus) };
            let mut r = [0u8; 8];
            let ok = read_rsq(api, st, &mut r);
            let (bmin, bmax) = if st.mode == MODE_FM { fm_lim(st.cfg.band) } else { (150, 30_000) };
            out.freq_10khz = st.freq_val;
            out.band_min_10khz = bmin;
            out.band_max_10khz = bmax;
            out.chip_id = st.chip_id;
            out.dev_raw = if st.mode == MODE_FM { (r[7] as i8) as i16 as u16 } else { st.bfo_hz as u16 };
            out.rssi = if ok { r[4] } else { 0 };
            out.snr = if ok { r[5] } else { 0 };
            out.flags = (if st.open != 0 { TUNER_ST_READY } else { 0 })
                | (if ok && st.mode == MODE_FM && (r[3] & 0x80) != 0 { TUNER_ST_PILOT } else { 0 })
                | (if ok && st.mode == MODE_FM && (r[3] & 0x7F) > 10 { TUNER_ST_STEREO } else { 0 })
                | (if ok && (r[2] & 0x02) != 0 { TUNER_ST_AFC_RAIL } else { 0 })
                | (if st.ssb_loaded != 0 { 1 << 5 } else { 0 });
            out.reserved[0] = st.mode;
            out.reserved[1] = st.bw_idx;
            out.reserved[2] = st.agc_atten | (st.agc_dis << 7);
            0
        }
        SI_OP_SET_MODE => {
            let m = (param as usize as u8).min(4);
            let ok = hw_power_up(api, st, m, DEFAULT_SSB_PATCH);
            if ok {
                let _ = hw_tune(api, st, st.freq_val);
            }
            u32::from(!ok)
        }
        SI_OP_SET_BFO => {
            st.bfo_hz = (param as usize as i16).clamp(-16_000, 16_000);
            if st.open != 0 && st.ssb_loaded != 0 {
                u32::from(!si_set_prop(api, 0x0100, st.bfo_hz as u16))
            } else {
                0
            }
        }
        SI_OP_SET_BW => {
            let p = param as usize as u32;
            st.bw_idx = (p & 0x0F) as u8;
            st.bw_flags = u8::from((p & BW_FLAG_SBCUTFLT) != 0)
                | (u8::from((p & BW_FLAG_AFC_DIS) != 0) << 1);
            if st.open != 0 {
                apply_bw_and_agc(api, st);
            }
            0
        }
        SI_OP_SET_AGC => {
            let p = param as usize;
            st.agc_dis = ((p >> 8) & 1) as u8;
            st.agc_atten = (p & 0x3F) as u8;
            if st.open != 0 {
                apply_bw_and_agc(api, st);
            }
            0
        }
        SI_OP_SET_PROP => {
            let p = param as usize as u32;
            u32::from(!si_set_prop(api, (p >> 16) as u16, (p & 0xFFFF) as u16))
        }
        SI_OP_GET_PROP => si_get_prop(api, param as usize as u16),
        SI_OP_SET_AVC => {
            let p = param as usize;
            let avc = (p & 0xFF) as u8;
            if avc >= 12 {
                st.avc_max_db = avc.min(127);
            }
            st.smute_max_db = ((p >> 8) & 0x3F) as u8;
            if st.open != 0 && st.mode != MODE_FM {
                let _ = si_set_prop(api, 0x3103, (st.avc_max_db as u16) << 8);
                let _ = si_set_prop(api, 0x3302, st.smute_max_db.min(32) as u16);
            }
            0
        }
        SI_OP_SET_ANT_CAP => {
            st.ant_cap = (param as usize as u16).min(6143);
            if st.open != 0 {
                let _ = hw_tune(api, st, st.freq_val);
            }
            0
        }
        SI_OP_RDS_POLL => {
            if param.is_null() || st.open == 0 || st.mode != MODE_FM {
                return 0;
            }
            let mut r = [0u8; 13];
            if !si_cmd(api, &[0x24, 0x01], 20) || !si_read(api, &mut r) || r[3] == 0 {
                return 0;
            }
            let out = unsafe { &mut *(param as *mut SiRdsGroup) };
            out.status = r[0];
            out.sync_flags = r[2];
            out.fifo_used = r[3];
            out.block_a = ((r[4] as u16) << 8) | (r[5] as u16);
            out.block_b = ((r[6] as u16) << 8) | (r[7] as u16);
            out.block_c = ((r[8] as u16) << 8) | (r[9] as u16);
            out.block_d = ((r[10] as u16) << 8) | (r[11] as u16);
            out.ble_errors = r[12];
            1
        }
        SI_OP_GET_RSQ => {
            if param.is_null() {
                return 1;
            }
            let mut r = [0u8; 8];
            let ok = read_rsq(api, st, &mut r);
            let out = unsafe { &mut *(param as *mut SiRsqStatus) };
            out.bfo_hz = st.bfo_hz;
            out.ant_cap = st.ant_cap;
            out.rssi = if ok { r[4] } else { 0 };
            out.snr = if ok { r[5] } else { 0 };
            out.multipath = if ok && st.mode == MODE_FM { r[6] } else { 0 };
            out.blend = if ok && st.mode == MODE_FM { r[3] } else { 0 };
            out.freq_off = if ok { r[7] as i8 } else { 0 };
            out.rsq_flags = (if ok { r[2] & 0x0B } else { 0 })
                | (if st.ssb_loaded != 0 { 1 << 5 } else { 0 });
            out.mode = st.mode;
            out.bw_idx = st.bw_idx;
            out.agc_atten = st.agc_atten | (st.agc_dis << 7);
            out.avc_max_db = st.avc_max_db;
            0
        }
        SI_OP_LOAD_PATCH => {
            let path: &[u8] = if param.is_null() {
                DEFAULT_SSB_PATCH
            } else {
                let r = unsafe { &*(param as *const SiPatchPath) };
                if r.ptr.is_null() || r.len == 0 {
                    DEFAULT_SSB_PATCH
                } else {
                    unsafe { core::slice::from_raw_parts(r.ptr, (r.len as usize).min(31)) }
                }
            };
            let ok = hw_power_up(api, st, if st.mode >= MODE_LSB { st.mode } else { MODE_USB }, path);
            u32::from(!(ok && st.ssb_loaded != 0))
        }
        SI_OP_RAW_IO => {
            if param.is_null() {
                return 1;
            }
            let r = unsafe { &*(param as *const SiRawIo) };
            if r.cmd.is_null() || r.cmd_len == 0 {
                return 1;
            }
            let c = unsafe { core::slice::from_raw_parts(r.cmd, (r.cmd_len as usize).min(16)) };
            if !si_cmd(api, c, r.cts_ms.max(20)) {
                return 1;
            }
            if r.resp_len > 0 && !r.resp.is_null() {
                let dst = unsafe { core::slice::from_raw_parts_mut(r.resp, (r.resp_len as usize).min(16)) };
                return u32::from(!si_read(api, dst));
            }
            0
        }
        _ => u32::MAX,
    }
}

fn entry(op: u32, api: &KrxApiTable, _param: *const ()) -> u32 {
    match op {
        KRX_OP_START => {
            let _ = svc::publish(api, SVC_RF_TUNER, 2, svc_handler);
            let _ = api.call_op(Op::ProcCtl, sub::proc_ctl::WAIT_MASK as usize, sub::wake::IPC as usize, 0);
            1
        }
        KRX_OP_EXIT => {
            hw_close(api, st_mut());
            0
        }
        _ => 0,
    }
}

krx_entry!(entry);
