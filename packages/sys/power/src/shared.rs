//! Shared State & Helpers for `power.mod` (Battery Hub, Settings, Diagnostics & Calibration).
#![allow(dead_code, unused_imports)]

use kern_sdk::{ALIGN_LEFT, COLOR_FILL, FONT_MUMATRIX, FONT_TOMTHUMB, KrxApiTable};
pub use kern_sdk::util::{
    byte_at, call_paged, copy_bytes, draw_key_badge, draw_key_badge_box, draw_key_badge_right,
    push_fixed2, push_signed_fixed1, push_u16_dec, set_byte, set_status_title as set_title,
    subslice, udiv32,
};

pub const PAGE_LIVE: u8 = 0;  // Scrollable Battery Hub (Hero + Settings + Tools)
pub const PAGE_GRAPH: u8 = 1; // Full-screen zoomable Voltage/Current/Power graph
pub const PAGE_LAB: u8 = 2;   // Cell Load-Sag Test & Session Log
pub const PAGE_STATS: u8 = 3; // Deep Power Diagnostics subview
pub const PAGE_CALIB: u8 = 4; // Multimeter Auto-Calibration subview
pub const PAGE_PREFS: u8 = 5; // Battery Preferences, OptionSheets & /pref/battery.cfg I/O

pub const VIEW_HOME: u8 = 0;
pub const VIEW_GRAPH: u8 = 1;
pub const VIEW_TEST: u8 = 2;
pub const VIEW_STATS: u8 = 3;
pub const VIEW_CALIB: u8 = 4;

pub const HOME_ITEMS: u8 = 12;
pub const HERO_H: i16 = 34;
pub const ROW_START_Y: i16 = 10 + HERO_H; // 44
pub const ROW_STEP_Y: i16 = 13;
pub const MAX_SCROLL_Y: i16 = ROW_START_Y + (HOME_ITEMS as i16) * ROW_STEP_Y - 62; // 138

pub const MODAL_CAPACITY: u8 = 10;
pub const MODAL_BATT_FMT: u8 = 11;
pub const MODAL_AUTO_OFF: u8 = 12;
pub const MODAL_PWR_PROF: u8 = 13;

pub const FLAG_SELECTED: u8 = 1 << 0;
pub const FLAG_CHEVRON: u8 = 1 << 1;
pub const FLAG_OUTLINE: u8 = 1 << 2;
pub const FLAG_TOGGLE: u8 = 1 << 3;
pub const FLAG_TOGGLE_ON: u8 = 1 << 4;
pub const FLAG_ARROW_LEFT: u8 = 1 << 5;
pub const FLAG_ARROW_RIGHT: u8 = 1 << 6;

pub const RING_CAP: usize = 64;

/// 16-byte power-of-two snapshot record appended to `/user/battery.hst`.
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct PowerLogRecord {
    pub uptime_s: u32,
    pub v_mv: u16,
    pub i_ma: i16,
    pub temp_dc: i16,
    pub r_int_mohm: u16,
    pub pct: u8,
    pub flags: u8,
    pub _pad: u16,
}

const _: () = assert!(core::mem::size_of::<PowerLogRecord>() == 16);

#[repr(C, align(4))]
pub struct PowerState {
    pub uptime_s: u32,
    pub sample_ms: u32,
    pub mah_uamp_s: u32,
    pub v_mv: u16,
    pub v_min: u16,
    pub v_max: u16,
    pub v_ripple_mv: u16,
    pub adc_raw: u16,
    pub i_ma: u16,
    pub temp_dc: i16,
    pub dv_dt_mv_min: i16,
    // Load-sag internal resistance test
    pub sag_v0: u16,
    pub sag_i0: u16,
    pub sag_v1: u16,
    pub sag_i1: u16,
    pub sag_r_mohm: u16,
    pub sag_load_mw: u16,
    // Calibration & voltage thresholds (/pref/battery.cfg)
    pub cal_ref_mv: u16,
    pub cal_tweak_mv: i16,
    pub warn_mv: u16,
    pub shut_mv: u16,
    pub cap_mah: u16,
    // Kinetic scroll
    pub cur_y: i16,
    pub target_y: i16,
    pub repeat_ms: u16,
    pub held_key: u8,
    pub repeat_steps: u8,
    pub sag_ticks: u8,
    pub sag_active: u8,
    pub sag_saved_torch: u8,
    pub load_mode: u8,
    pub pct: u8,
    pub view: u8,
    pub home_sel: u8,
    pub is_k1: u8,
    pub editing: u8,
    pub dirty: u8,
    pub modal_tag: u8,
    pub modal_pick: u8,
    pub graph_metric: u8,
    pub graph_span: u8,
    pub cal_mode: u8, // 0 = Internal Auto (VREFINT), 1 = Multimeter Trim
    pub ring_head: u8,
    pub ring_len: u8,
    pub log_count: u8,
    pub v_ring: [u16; RING_CAP],
    pub i_ring: [u16; RING_CAP],
    pub fmt_buf: [u8; 28],
    pub sheet_title: [u8; 16],
    pub sheet_buf: [u8; 64],
    pub choice_vals: [u8; 48],
}

impl PowerState {
    pub const fn new() -> Self {
        Self {
            uptime_s: 0,
            sample_ms: 0,
            mah_uamp_s: 0,
            v_mv: 0,
            v_min: 0xFFFF,
            v_max: 0,
            v_ripple_mv: 0,
            adc_raw: 0,
            i_ma: 0,
            temp_dc: 0,
            dv_dt_mv_min: 0,
            sag_v0: 0,
            sag_i0: 0,
            sag_v1: 0,
            sag_i1: 0,
            sag_r_mohm: 0,
            sag_load_mw: 0,
            cal_ref_mv: 7800,
            cal_tweak_mv: 0,
            warn_mv: 6800,
            shut_mv: 6300,
            cap_mah: 1500,
            cur_y: 0,
            target_y: 0,
            repeat_ms: 0,
            held_key: 0,
            repeat_steps: 0,
            sag_ticks: 0,
            sag_active: 0,
            sag_saved_torch: 0,
            load_mode: 0,
            pct: 0,
            view: VIEW_HOME,
            home_sel: 0,
            is_k1: 1,
            editing: 0,
            dirty: 0,
            modal_tag: 0,
            modal_pick: 0,
            graph_metric: 0,
            graph_span: 0,
            cal_mode: 0,
            ring_head: 0,
            ring_len: 0,
            log_count: 0,
            v_ring: [0; RING_CAP],
            i_ring: [0; RING_CAP],
            fmt_buf: [0; 28],
            sheet_title: [0; 16],
            sheet_buf: [0; 64],
            choice_vals: [0; 48],
        }
    }
}

#[inline(always)]
pub const fn clamp_i16(v: i16, lo: i16, hi: i16) -> i16 {
    if v < lo { lo } else if v > hi { hi } else { v }
}

#[inline(always)]
pub fn call_page(api: &KrxApiTable, page_id: u8, st: &mut PowerState, cmd: u8) -> u32 {
    call_paged(api, page_id, st, cmd)
}

#[inline(always)]
pub fn pack_capacity_mah(batt_type: u8) -> u16 {
    const CAPS: [u16; 7] = [1600, 2200, 3500, 1500, 2500, 0, 2600];
    unsafe { *CAPS.get_unchecked((batt_type as usize).min(5)) }
}

#[inline(always)]
pub fn draw_kv(api: &KrxApiTable, x: i16, y: i16, k: &[u8], v: &[u8]) {
    api.draw_text(x, y, k, FONT_TOMTHUMB, COLOR_FILL, ALIGN_LEFT);
    api.draw_text(x + 28, y, v, FONT_MUMATRIX, COLOR_FILL, ALIGN_LEFT);
}
