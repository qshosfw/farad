//! Shared State, Extended 256 B Calibration Schema & Silicon Helpers for `calib.mod`.
#![allow(dead_code, unused_imports)]

pub use kern_sdk::util::{
    byte_at, call_paged, copy_bytes, draw_key_badge, draw_key_badge_right, fill_bytes,
    push_fixed2, push_signed_fixed1, push_u16_dec, set_byte, set_status_title as set_title,
    subslice, udiv32,
};
use kern_sdk::{ALIGN_LEFT, ALIGN_RIGHT, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, Op, sub};

pub const PAGE_HOME: u8 = 0;
pub const PAGE_AUTOSQL: u8 = 1;
pub const PAGE_XTAL: u8 = 2;
pub const PAGE_TXPA: u8 = 3;
pub const PAGE_AUDIO: u8 = 4;
pub const PAGE_THERMAL: u8 = 5;
pub const PAGE_OPS: u8 = 6;
pub const PAGE_BATTERY: u8 = 7;
pub const PAGE_AUDIT: u8 = 8;

pub const VIEW_HOME: u8 = 0;
pub const VIEW_AUTOSQL: u8 = 1;
pub const VIEW_XTAL: u8 = 2;
pub const VIEW_TXPA: u8 = 3;
pub const VIEW_AUDIO: u8 = 4;
pub const VIEW_THERMAL: u8 = 5;
pub const VIEW_BATTERY: u8 = 6;
pub const VIEW_AUDIT: u8 = 7;

pub const HOME_ITEMS: u8 = 7;
pub const ROW_START_Y: i16 = 10;
pub const ROW_STEP_Y: i16 = 13;
pub const MAX_HOME_SCROLL: i16 = ROW_START_Y + (HOME_ITEMS as i16) * ROW_STEP_Y - 62;

pub const MODAL_CALIB_ACT: u8 = 60;

pub const SAFE_PA_MAX: u8 = 175;
pub const EXT_IDENT: [u8; 4] = *b"CEXT";
pub const EXT_PATH: &[u8] = b"/pref/app/calib.dat";

// Self-calibration completion bitmask (`CalibExt::self_cal_flags`)
pub const SC_SQL_VHF: u16 = 1 << 0;
pub const SC_SQL_UHF: u16 = 1 << 1;
pub const SC_AFC_XTAL: u16 = 1 << 2;
pub const SC_AUTO_VOX: u16 = 1 << 3;
pub const SC_THERMAL: u16 = 1 << 4;
pub const SC_BATT_FIT: u16 = 1 << 5;

pub const FLAG_SELECTED: u8 = 1 << 0;
pub const FLAG_CHEVRON: u8 = 1 << 1;
pub const FLAG_OUTLINE: u8 = 1 << 2;
pub const FLAG_ARROW_LEFT: u8 = 1 << 5;
pub const FLAG_ARROW_RIGHT: u8 = 1 << 6;

/// 256-byte (`2^8`) Extended Calibration record stored at `/pref/app/calib.dat`.
/// Holds values beyond the 512 B factory sector: thermal observer, 8-point XTAL
/// temperature LUT, FM deviation, subaudible/DTMF gains, AGC/RSSI/VOP/VDDA trims.
#[repr(C, align(4))]
#[derive(Clone, Copy)]
pub struct CalibExt {
    pub ident: [u8; 4],        // 0..4:   b"CEXT"
    pub version: u8,           // 4:      1
    pub lut_count: u8,         // 5:      0..=8
    pub self_cal_flags: u16,   // 6..8:   SC_* bitmask
    pub t_amb_ref_dc: i16,     // 8..10:  Room ambient ref (0.1 C, default 250)
    pub theta_cpu_dc: i16,     // 10..12: CPU self-heating delta (0.1 C, default 45)
    pub theta_pa_dc: i16,      // 12..14: PA thermal rise coeff (0.1 C/W, default 35)
    pub temp_offset_dc: i16,   // 14..16: Die sensor zero offset (0.1 C)
    pub fm_dev_wide: u16,      // 16..18: BK4829 REG_40 Wide 25 kHz dev (default 0x1470 = 5232? reg value 0..4095 -> 1200)
    pub fm_dev_narrow: u16,    // 18..20: BK4829 REG_40 Narrow 12.5 kHz dev (default 900)
    pub ctcss_tx_gain: u8,     // 20:     REG_51 subaudible TX gain (0..127, default 74)
    pub dtmf_tx_gain: u8,      // 21:     REG_70 DTMF/tone TX gain (0..127, default 80)
    pub rssi_offset_db: i8,    // 22:     Global S-meter offset (-20..+20 dB)
    pub agc_target_trim: i8,   // 23:     REG_49 AGC target trim (-16..+16)
    pub af_comp_th: u8,        // 24:     REG_28/29 compander threshold (0..63, default 24)
    pub lcd_vop_trim: i8,      // 25:     LCD VOP/contrast fine offset (-15..+15)
    pub vdda_ref_mv: u16,      // 26..28: Precision VDDA / VREFINT ref (2800..3600 mV, default 3300)
    pub bat_ref_mv: u16,       // 28..30: Multimeter ref for 6-pt battery anchor (default 7600)
    pub _rsvd0: u16,           // 30..32
    pub xtal_lut_temp: [i16; 8], // 32..48: Die temp (0.1 C) for each XTAL LUT anchor
    pub xtal_lut_trim: [i16; 8], // 48..64: Measured xtal_freq_low at that temp
    pub _pad: [u8; 188],       // 64..252
    pub crc32: u32,            // 252..256
}

const _: () = assert!(core::mem::size_of::<CalibExt>() == 256);

impl CalibExt {
    pub fn reset_defaults(&mut self) {
        let raw = unsafe { core::slice::from_raw_parts_mut(self as *mut Self as *mut u8, 256) };
        fill_bytes(raw, 0);
        self.ident = EXT_IDENT;
        self.version = 1;
        self.t_amb_ref_dc = 250;
        self.theta_cpu_dc = 45;
        self.theta_pa_dc = 35;
        self.fm_dev_wide = 1200;
        self.fm_dev_narrow = 880;
        self.ctcss_tx_gain = 74;
        self.dtmf_tx_gain = 80;
        self.af_comp_th = 24;
        self.vdda_ref_mv = 3300;
        self.bat_ref_mv = 7600;
    }
}

#[repr(C, align(4))]
pub struct CalibState {
    pub raw: [u8; 512],
    pub ext: CalibExt,
    // Live telemetry snapshot
    pub rssi_dbm: i16,
    pub rssi_raw: u16,
    pub afc_raw: i16,
    pub mic_lvl: u16,
    pub batt_adc: u16,
    pub batt_mv: u16,
    pub temp_dc: i16,
    pub prev_temp_dc: i16,
    pub freq_hz: u32,
    pub noise: u8,
    pub glitch: u8,
    pub carrier: u8,
    pub temp_stable: u8,
    // Navigation & editing
    pub cur_y: i16,
    pub target_y: i16,
    pub sample_ms: u16,
    pub view: u8,
    pub home_sel: u8,
    pub sub_sel: u8,
    pub sub_top: u8,
    pub editing: u8,
    pub band_idx: u8,   // 0..6 for TX PA, 0=VHF/1=UHF for Auto-SQL
    pub pwr_idx: u8,    // 0=Low, 1=Mid, 2=High
    pub sql_lvl: u8,    // 1..=9 for Auto-SQL inspector
    pub loaded: u8,
    pub dirty_fac: u8,
    pub dirty_ext: u8,
    pub audit_mask: u8, // bitmask of detected issues in 512 B block
    pub adj_dir: i8,
    // Non-blocking self-calibration capture buffers
    pub cap_mode: u8,   // 0=idle, 1=AutoSQL, 2=AfcXtal, 3=AutoVox
    pub cap_cnt: u8,
    pub cap_rssi: [u16; 24],
    pub cap_noise: [u8; 24],
    pub cap_glitch: [u8; 24],
    pub cap_afc: [i16; 12],
    pub fmt_buf: [u8; 32],
    pub sheet_buf: [u8; 128],
}

#[inline(always)]
pub const fn clamp_i16(v: i16, lo: i16, hi: i16) -> i16 {
    if v < lo { lo } else if v > hi { hi } else { v }
}

#[inline(always)]
pub const fn clamp_i32(v: i32, lo: i32, hi: i32) -> i32 {
    if v < lo { lo } else if v > hi { hi } else { v }
}

#[inline(always)]
pub fn rd_u16(b: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([byte_at(b, off), byte_at(b, off + 1)])
}

#[inline(always)]
pub fn wr_u16(b: &mut [u8], off: usize, v: u16) {
    let le = v.to_le_bytes();
    set_byte(b, off, le[0]);
    set_byte(b, off + 1, le[1]);
}

#[inline(always)]
pub fn call_page(api: &KrxApiTable, page_id: u8, st: &mut CalibState, cmd: u8) -> u32 {
    call_paged(api, page_id, st, cmd)
}

#[inline(always)]
pub fn rf_reg_read(api: &KrxApiTable, reg: u8) -> u16 {
    api.call_op(Op::IoBus, sub::io_bus::RF_RD as usize, reg as usize, 0) as u16
}

#[inline(always)]
pub fn rf_reg_write(api: &KrxApiTable, reg: u8, val: u16) {
    let _ = api.call_op(Op::IoBus, sub::io_bus::RF_WR as usize, reg as usize, val as usize);
}

#[inline(never)]
pub fn draw_bar(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, val: u32, max: u32) {
    api.draw_rect(x, y, w, h, COLOR_FILL);
    let inner = (w as u32).saturating_sub(2);
    let fw = if max > 0 { udiv32(api, val.min(max) * inner, max) as u8 } else { 0 };
    if fw > 0 && h > 2 {
        api.fill_rect(x + 1, y + 1, fw, h - 2, COLOR_FILL);
    }
}

#[inline(never)]
pub fn sort_u16(a: &mut [u16]) {
    let mut i = 1usize;
    while i < a.len() {
        let key = unsafe { *a.get_unchecked(i) };
        let mut j = i;
        while j > 0 && unsafe { *a.get_unchecked(j - 1) } > key {
            unsafe { *a.get_unchecked_mut(j) = *a.get_unchecked(j - 1) };
            j -= 1;
        }
        unsafe { *a.get_unchecked_mut(j) = key };
        i += 1;
    }
}

#[inline(never)]
pub fn sort_u8(a: &mut [u8]) {
    let mut i = 1usize;
    while i < a.len() {
        let key = unsafe { *a.get_unchecked(i) };
        let mut j = i;
        while j > 0 && unsafe { *a.get_unchecked(j - 1) } > key {
            unsafe { *a.get_unchecked_mut(j) = *a.get_unchecked(j - 1) };
            j -= 1;
        }
        unsafe { *a.get_unchecked_mut(j) = key };
        i += 1;
    }
}

#[inline(never)]
pub fn push_signed_i16(buf: &mut [u8], mut p: usize, v: i16) -> usize {
    let mag = if v < 0 {
        set_byte(buf, p, b'-');
        p += 1;
        v.unsigned_abs()
    } else {
        set_byte(buf, p, b'+');
        p += 1;
        v as u16
    };
    push_u16_dec(buf, p, mag, 1)
}
