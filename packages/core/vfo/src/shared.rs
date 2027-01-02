//! Shared `#[repr(C, align(4))]` State, Binary Schemas, Constants & Helpers for Flagship `vfo.pkg`.
#![allow(dead_code)]

use kern_sdk::{
    HANDOFF_VFO, KrxApiTable, KrxHookEntry, KrxRadioState, Op, SVC_RF_TUNER, SVC_VFO_MENU,
    SVC_VFO_PTT, SVC_VFO_RX, SVC_VFO_SLOT, SVC_VFO_TUNE, hook_id, prop, sub, svc::Service,
};

pub const PKG_PATH: &[u8] = b"/apps/vfo.pkg";
pub const CFG_PATH: &[u8] = b"/pref/app/vfo.cfg";
pub const CH_PATH: &[u8] = b"/user/channels.ch";
pub const ZONE_PATH: &[u8] = b"/user/zones.zn";
pub const CONTACT_PATH: &[u8] = b"/user/contacts.ct";
pub const BAND_PATH: &[u8] = b"/user/bandplans.bnd";
pub const KIT_PACK_PATH: &[u8] = b"/sys/icons/symbols.icn";
pub const VFO_PATH_TPL: &[u8; 15] = b"/user/vfo_a.vfo";

pub const MIN_FREQ_HZ: u32 = 18_000_000;
pub const MAX_FREQ_HZ: u32 = 1_300_000_000;

// ── P1 v2 Block Indices ──────────────────────────────────────────────────────
pub const PAGE_HUD: u8 = 0;
pub const PAGE_ALT_HUD: u8 = 1;
pub const PAGE_FLOAT_MENU: u8 = 2;
pub const PAGE_SETTINGS: u8 = 3;
pub const PAGE_TUNING: u8 = 4;
pub const PAGE_STORAGE: u8 = 5;
pub const PAGE_OPS: u8 = 6;
pub const PAGE_CTRL: u8 = 7;
pub const PAGE_BAR: u8 = 8;
pub const PAGE_POPOVER: u8 = 9;
pub const PAGE_MENU_OPS: u8 = 10;
pub const PAGE_FONTS: u8 = 11;
pub const PAGE_MEMORY: u8 = 12;
pub const PAGE_TICK: u8 = 13;
pub const PAGE_STANDBY: u8 = 14;
pub const PAGE_EXTRA_FONTS: u8 = 15;
pub const PAGE_TONE_DCS: u8 = 16;
pub const PAGE_DSP: u8 = 17;
pub const PAGE_BOOT: u8 = 18;
pub const PAGE_POP_KEY: u8 = 19;
pub const PAGE_SEED: u8 = 20;
pub const PAGE_MONO_HUD: u8 = 21;
pub const PAGE_SCOPE_HUD: u8 = 22;
pub const PAGE_MONO_BAR: u8 = 23;
pub const PAGE_MEM_HUD: u8 = 24;
pub const PAGE_SCAN: u8 = 25;
pub const PAGE_PTT: u8 = 26;

pub const CMD_CTRL_TICK: u8 = 0;
pub const CMD_CTRL_KEY: u8 = 1;
pub const CMD_CTRL_START: u8 = 2;

// ── Zone A Deep Plugin Services ──────────────────────────────────────────────
pub const SVC_SLOT: Service = Service(SVC_VFO_SLOT);
pub const SVC_MENU: Service = Service(SVC_VFO_MENU);
pub const SVC_TUNE: Service = Service(SVC_VFO_TUNE);
pub const SVC_PTT: Service = Service(SVC_VFO_PTT);
pub const SVC_RX: Service = Service(SVC_VFO_RX);
pub const SVC_TUNER: Service = Service(SVC_RF_TUNER);

// ── Layouts, Digit Fonts & Bar Modes ─────────────────────────────────────────
pub const LAYOUT_PRO_DUAL: u8 = 0;
pub const LAYOUT_MONO: u8 = 1;
pub const LAYOUT_TRIPLE: u8 = 2;
pub const LAYOUT_SPLIT_SCOPE: u8 = 3;
pub const LAYOUT_DX_COCKPIT: u8 = 4;
pub const LAYOUT_COUNT: u8 = 5;

pub const CH_DISP_COUNT: u8 = 6;
pub const CH_ALIGN_CENTER: u8 = 0;
pub const CH_ALIGN_LEFT: u8 = 1;
pub const CH_ALIGN_RIGHT: u8 = 2;
pub const CH_ALIGN_COUNT: u8 = 3;

pub const NAME_STYLE_NORMAL: u8 = 0;
pub const NAME_STYLE_BOLD: u8 = 1;
pub const NAME_STYLE_COUNT: u8 = 2;

#[inline(always)]
pub const fn ch_disp(m: u8) -> u8 {
    let v = m & 0x07;
    if v < CH_DISP_COUNT { v } else { 2 }
}

#[inline(always)]
pub const fn ch_align(m: u8) -> u8 {
    let a = (m >> 4) & 0x03;
    if a < CH_ALIGN_COUNT { a } else { CH_ALIGN_CENTER }
}

#[inline(always)]
pub const fn pack_ch_disp(disp: u8, align: u8) -> u8 {
    (disp & 0x07) | ((align & 0x03) << 4)
}

pub const FONT_MODERN: u8 = 0;
pub const FONT_CLASSIC: u8 = 1;
pub const FONT_SLASHED: u8 = 2;
pub const FONT_HEAVY: u8 = 3;
pub const FONT_NARROW: u8 = 4;
pub const FONT_COMPACT: u8 = 5;
pub const FONT_TERMINUS: u8 = 6;
pub const FONT_ROUNDED: u8 = 7;
pub const FONT_7SEG: u8 = 8;
pub const FONT_COUNT: u8 = 9;

pub const METER_SEGMENTS: u8 = 0;
pub const METER_ASCENDING: u8 = 1;
pub const METER_SOLID: u8 = 2;
pub const METER_COMPACT: u8 = 3;
pub const METER_COUNT: u8 = 4;

pub const TX_STYLE_INVERT: u8 = 0;
pub const TX_STYLE_BORDER: u8 = 1;
pub const TX_STYLE_CLEAN: u8 = 2;
pub const TX_STYLE_COUNT: u8 = 3;

pub const RX_STYLE_BORDER: u8 = 0;
pub const RX_STYLE_DITHER: u8 = 1;
pub const RX_STYLE_INVERT: u8 = 2;
pub const RX_STYLE_CLEAN: u8 = 3;
pub const RX_STYLE_COUNT: u8 = 4;

pub const ANIM_ROLL: u8 = 0;
pub const ANIM_SLIDE: u8 = 1;
pub const ANIM_NONE: u8 = 2;
pub const ANIM_COUNT: u8 = 3;

pub const CFG_FLAG_HALO: u16 = 1 << 0;
pub const CFG_FLAG_SQL_CARET: u16 = 1 << 1;
pub const CFG_FLAG_AFC_PIP: u16 = 1 << 2;
pub const CFG_FLAG_AUTO_DX: u16 = 1 << 3;
pub const CFG_FLAG_LIVE_TONE: u16 = 1 << 4;

// ── UI Modes ─────────────────────────────────────────────────────────────────
pub const UI_VFO: u8 = 0;
pub const UI_FLOAT_MENU: u8 = 1;
pub const UI_POPOVER: u8 = 2;
pub const UI_SETTINGS: u8 = 3;
pub const UI_TONE_DCS: u8 = 4;
pub const UI_DSP: u8 = 5;

pub const POP_TONE: u8 = 0;
pub const POP_SLIDER: u8 = 1;
pub const POP_OFFSET: u8 = 2;
pub const POP_FONT: u8 = 3;
pub const POP_SAVE_CH: u8 = 4;
pub const POP_MIC_GAIN: u8 = 5;
pub const POP_RF_AFC: u8 = 6;
pub const POP_ZONE: u8 = 7;
pub const POP_CONTACT: u8 = 8;

pub const DIRTY_HUD: u8 = 1 << 0;
pub const DIRTY_BAR: u8 = 1 << 1;
pub const DIRTY_STANDBY: u8 = 1 << 2;
pub const DIRTY_ALL: u8 = DIRTY_HUD | DIRTY_BAR | DIRTY_STANDBY;

pub const SUBAUDIBLE_DCS_FLAG: u16 = 0x8000;
pub const SUBAUDIBLE_DCS_INV_FLAG: u16 = 0x4000;

// ── Page Sub-Commands ────────────────────────────────────────────────────────
pub const CMD_TUN_STEP: u8 = 0;
pub const CMD_TUN_DIGIT: u8 = 1;
pub const CMD_TUN_COMMIT_DIG: u8 = 2;
pub const CMD_TUN_BAND: u8 = 3;
pub const CMD_TUN_VERNIER: u8 = 4;
pub const CMD_TUN_SWAP_LAST: u8 = 5;
pub const CMD_TUN_MODE_CYCLE: u8 = 6;

pub const CMD_STO_BOOT: u8 = 0;
pub const CMD_STO_FLUSH_VFO: u8 = 1;
pub const CMD_STO_SAVE_CFG: u8 = 2;
pub const CMD_STO_START: u8 = 3;
pub const CMD_STO_LOAD_FONT: u8 = 3;
pub const CMD_STO_STEP_CH: u8 = 4;
pub const CMD_STO_SAVE_CH: u8 = 5;
pub const CMD_STO_TOGGLE_VM: u8 = 6;
pub const CMD_STO_CALL_CT: u8 = 7;
pub const CMD_STO_SEED_CH: u8 = 8;
pub const CMD_STO_JUMP_CH: u8 = 9;

pub const CMD_OPS_SCAN_TICK: u8 = 0;
pub const CMD_OPS_SNIFF_TONE: u8 = 1;
pub const CMD_OPS_BURST: u8 = 2;
pub const CMD_OPS_DTMF: u8 = 3;
pub const CMD_OPS_DISCOVER: u8 = 4;
pub const CMD_OPS_SCOPE_STEP: u8 = 5;
pub const CMD_OPS_SYNC_SB: u8 = 6;
pub const CMD_OPS_APPLY_PROF: u8 = 7;

pub const CMD_MENU_RENDER: u8 = 0;
pub const CMD_MENU_KEY: u8 = 1;
pub const CMD_MENU_OPEN: u8 = 2;
pub const CMD_MENU_APPLY_SHIFT: u8 = 9;

pub const CMD_SET_RENDER: u8 = 0;
pub const CMD_SET_KEY: u8 = 1;
pub const CMD_SET_OPEN: u8 = 2;

/// 16 industry-standard tuning steps (in 10 Hz units; 833 = exact 3-phase 8.33 kHz).
pub const STEPS_10HZ: [u16; 16] = [
    1, 5, 10, 25, 50, 100, 250, 500, 625, 833, 900, 1000, 1250, 2000, 2500, 5000,
];

pub const STEP_NAMES: &[u8] =
    b"10Hz\050Hz\0100Hz\0250Hz\0500Hz\01k\02.5k\05k\06.25k\08.33k\09k\010k\012.5k\020k\025k\050k\0";
pub const MOD_NAMES: &[u8] =
    b"FM\0AM\0AMB\0USB\0DSB\0CW\0WFM\0PKT\0DIG\0RAW\0BYP\0";
pub const BW_COUNT: u8 = 15;
/// Bandwidths in 200 Hz units (`>> 2` of `bandwidth_50hz`): exact 15-byte table, zero division!
pub const BW_200HZ: [u8; 15] = [22, 27, 31, 35, 41, 45, 50, 62, 70, 85, 100, 115, 125, 130, 200];
pub const BW_NAMES: &[u8] = b"WIDE\0NAR\0VNAR\0OPEN\0";
pub const BW_15_NAMES: &[u8] =
    b"4.5k\05.5k\06.25\07k\08.33\09k\010k\012.5\014k\017k\020k\023k\025k\026k\0OPEN\0";
pub const PWR_NAMES: &[u8] = b"LOW\0MID\0HIGH\0";
pub const WATCH_NAMES: &[u8] = b"Off\0Dual\0Prio\0Adap\0Trip\0";
pub const LAYOUT_NAMES: &[u8] = b"Dual\0Mono\0Triple\0Scope\0DX/CW\0";
pub const FONT_NAMES: &[u8] =
    b"Modern\0Classic\0Slashed\0Heavy\0Narrow\0Compact\0Terminus\0Rounded\07-Seg\0";
pub const METER_NAMES: &[u8] = b"Segments\0Blocks\0Solid\0Slim\0";
pub const TX_STYLE_NAMES: &[u8] = b"Invert\0Border\0Clean\0";
pub const RX_STYLE_NAMES: &[u8] = b"Border\0Dither\0Invert\0Clean\0";
pub const ANIM_STYLE_NAMES: &[u8] = b"Roll\0Slide\0Off\0";
pub const CH_DISP_NAMES: &[u8] = b"Freq\0Name\0Name+Frq\0Frq+Name\0Name+Ch\0";
pub const CH_ALIGN_NAMES: &[u8] = b"Center\0Left\0Right\0";
pub const TEXT_FONT_NAMES: &[u8] = b"Normal\0Compact\0";

/// 64-byte canonical ChannelRecord mirror (`size == 64`, `align == 4`, zero-copy with `Op::RfVfo`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ChannelRec {
    pub rx_frequency_hz: u32,
    pub tx_frequency_hz: u32,
    pub step_hz_x10: u16,
    pub bandwidth_50hz: u16,
    pub modulation: u8,
    pub squelch_level: u8,
    pub rx_subaudible: u16,
    pub tx_subaudible: u16,
    pub zone_mask: u16,
    pub flags: u16,
    pub power_mw: u16,
    pub proto_ref: u16,
    pub uid: u16,
    pub proto: u8,
    pub scram_mode: u8,
    pub scram_param: u8,
    pub scram_hop: u8,
    pub compand: u8,
    pub mic_gain: u8,
    pub ste: u8,
    pub roger: u8,
    pub tx_limit: u8,
    pub audio_flags: u8,
    pub name: [u8; 16],
    pub user_tag: [u8; 8],
    pub record_crc: u16,
}

const _: () = assert!(core::mem::size_of::<ChannelRec>() == 64);

pub const CH_FLAG_BCLO: u16 = 1 << 0;
pub const CH_FLAG_SKIP: u16 = 1 << 1;
pub const CH_FLAG_REVERSE: u16 = 1 << 2;
pub const CH_FLAG_TX_INHIBIT: u16 = 1 << 5;
pub const CH_FLAG_TALKAROUND: u16 = 1 << 9;
pub const CH_FLAG_FAVORITE: u16 = 1 << 10;
pub const CH_FLAG_WIDE: u16 = 1 << 13;

/// 64-byte Persistent VFO Preferences (`/pref/app/vfo.cfg`, FourCC `"VFOC"`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct VfoCfg {
    pub ident: u32,
    pub version: u16,
    pub flags: u16,
    pub lo_offset_khz: i32,
    pub layout_id: u8,
    pub meter_style: u8,
    pub tx_bar_mode: u8,
    pub digit_font_id: u8,
    pub text_font_id: u8,
    pub ch_display_mode: u8,
    pub watch_mode: u8,
    pub dw_tx_policy: u8,
    pub watch_hang_100ms: u8,
    pub pinned_slot_cfg: u8,
    pub telem_cells: [u8; 4],
    pub digit_font_file: [u8; 16],
    pub text_font_file: [u8; 14],
    pub rx_style: u8,
    pub tx_style: u8,
    pub anim_style: u8,
    pub ptt_mode: u8, // 0 = Normal (P1), 1 = Toggle (PT), 2 = Side-Key Dual/Tri PTT (P2/P3)
    pub crc32: u32,
}

const _: () = assert!(core::mem::size_of::<VfoCfg>() == 64);

pub const VFOC_IDENT: u32 = u32::from_be_bytes(*b"VFOC");

/// Shared VFO runtime state in `.bss` (zero-initialized in `.pkg` image).
#[repr(C, align(4))]
pub struct VfoState {
    pub initialized: u8,
    pub ui_mode: u8,
    pub return_to_settings: u8,
    pub active_slot: u8,
    pub op_modes: [u8; 3], // 0=VFO, 1=Memory, 2=Zone
    pub zone_total: u8,
    pub mem_idx: [u16; 3],
    pub ch_total: u16,
    pub ct_total: u16,
    pub step_idx: [u8; 3],
    pub air_phase: u8,
    pub fine_dhz: [i16; 3],
    pub rit_hz: i16,
    pub last_freq_hz: u32,
    pub shadow_freqs: [u32; 3],
    pub channels: [ChannelRec; 3],
    pub cfg: VfoCfg,
    pub radio: KrxRadioState,

    // Digit entry & Vernier cursor
    pub entry_digits: [u8; 7],
    pub entry_len: u8,
    pub cursor_pos: u8, // 0 = off, 1..=10 = active digit column
    pub dirty_vfo_ticks: u16,
    pub tick_div: u16,
    pub hold_dir: i8,
    pub hold_key: u8,
    pub exit_swallow: u8,
    pub f_mod: u8,
    pub nav_prev: u8,
    pub menu_expanded: u8,
    pub menu_editing: u8,
    pub nav_layout: u8,
    pub pending_num: u8,
    pub tick_dt: u16,
    pub rep: kern_sdk::nav::KeyRepeat,
    pub digit_roll_dir: i8,
    pub digit_roll: [u8; 8],
    pub scanning: u8,
    pub scan_hang: u8,
    pub scan_dir: u8, // 0 = forward/up, 1 = reverse/down
    pub sniffing_tone: u8,
    pub sniffed_ctcss: u16,

    // Kinetic animation state (Q4 fixed-point springs, zero floats)
    pub menu_x_q4: i16,
    pub menu_target_x_q4: i16,
    pub sel_y_q4: i16,
    pub vfo_slide_q4: i16,
    pub s_bar_q4: u16,
    pub s_peak: u8,
    pub s_peak_hold: u8,
    pub mic_q4: u16,
    pub mic_peak: u8,
    pub mic_peak_hold: u8,
    pub center_wipe: u8,
    pub half_wipe: u8,
    pub marquee_px: u16,
    pub anim_speed: u8,
    pub prev_ptt: u8,
    pub prev_rx: u8,

    // Floating menu, popover & Settings view state
    pub menu_sel: u8,
    pub menu_top: u8,
    pub pop_kind: u8,
    pub pop_val: i32,
    pub set_sel: u8,
    pub set_top: u8,
    pub op_arg: u8,
    pub dirty_mask: u8,
    pub dsp_sel: u8,
    pub dsp_top: u8,
    pub tone_target: u8, // 0=Both, 1=RX, 2=TX
    pub tone_kind: u8,   // 0=Off, 1=CTCSS, 2=DCS-N, 3=DCS-I
    pub tone_idx: u8,    // 0..49 CTCSS or 0..103 DCS
    pub save_slot: u16,
    pub tx_ticks: u16,

    // Cached digit font bitmaps in SRAM (0 SPI reads per frame!)
    pub loaded_font_id: u8,
    pub hero_w: u8,
    pub hero_h: u8,
    pub hero_stride: u8,
    pub hero_fmt: u8, // 0=page-major 13x16, 1=row-major 11x12
    pub hero_digits: [u8; 286],
    pub ptt_latched: u8,

    // Built-in 64-bin inline Split-Scope ring
    pub scope_idx: u8,
    pub scope_bins: [u8; 64],
    pub active_zone: [u8; 3],
    pub zone_name: [u8; 12],

    // Cached declarative hooks (`vfo.menu` / `vfo.slot`)
    pub hook_count: u8,
    pub hook_scanned: u8,
    pub plugin_menu_count: u8,
    pub has_slot_plugin: u8,
    pub hooks: [KrxHookEntry; 3],
    pub start_arg: usize,
    // Root-trampoline deferred P1 v2 ring queue (100% cache-eviction safe with cache_blocks = 1)
    pub q_head: u8,
    pub q_tail: u8,
    pub q: [[u8; 3]; 8],
    pub scan_dirty: u8,
    pub roger_phase: u8,
    // Shared 4-byte-aligned 160 B .bss scratch buffer:
    // [0..112] general I/O, [112..128] PTT/Roger meta & Sniff debounce, [128..160] 8×u32 roger notes
    pub io_buf: [u8; 160],
    // Per-slot last-flushed CRC-32 for 0-read wear-leveled VFO persistence
    pub last_vfo_crc: [u32; 3],
    // Per-slot cached 8x8 channel icon (.icn / built-in, 0 SPI reads per frame!)
    pub ch_icons: [[u8; 8]; 3],
    pub ch_icon_ok: [u8; 3],
}

const _: () = assert!(core::mem::offset_of!(VfoState, io_buf) % 4 == 0);

#[inline(always)]
pub fn active_ch(st: &VfoState) -> &ChannelRec {
    unsafe { st.channels.get_unchecked((st.active_slot & 3).min(2) as usize) }
}

#[inline(always)]
pub fn active_ch_mut(st: &mut VfoState) -> &mut ChannelRec {
    let i = (st.active_slot & 3).min(2) as usize;
    unsafe { st.channels.get_unchecked_mut(i) }
}

/// Compact 4-tier HUD bandwidth tag (`0=WIDE, 1=NAR, 2=VNAR, 3=OPEN`).
#[inline(always)]
pub fn ch_bw_tier(ch: &ChannelRec) -> u8 {
    if ch.bandwidth_50hz >= 700 { 3 }
    else if ch.bandwidth_50hz == 125 { 2 }
    else { u8::from((ch.flags & CH_FLAG_WIDE) == 0) }
}

pub fn ch_bw_idx(ch: &ChannelRec) -> u8 {
    if ch.bandwidth_50hz == 0 {
        return if (ch.flags & CH_FLAG_WIDE) != 0 { 12 } else { 7 };
    }
    let q = (ch.bandwidth_50hz >> 2).min(255) as u8;
    let mut i = 0usize;
    while i < 14 && q > unsafe { *BW_200HZ.get_unchecked(i) } + 2 {
        i += 1;
    }
    i as u8
}

pub fn set_ch_bw(ch: &mut ChannelRec, idx: u8) {
    let i = (idx as usize).min(14);
    let bw = (unsafe { *BW_200HZ.get_unchecked(i) } as u16) << 2;
    ch.bandwidth_50hz = bw;
    if bw >= 280 {
        ch.flags |= CH_FLAG_WIDE;
    } else {
        ch.flags &= !CH_FLAG_WIDE;
    }
}

#[inline(always)]
pub fn step_hz_for(idx: u8) -> u32 {
    let x10 = unsafe { *STEPS_10HZ.get_unchecked((idx as usize).min(15)) };
    (x10 as u32) * 10
}

#[inline(always)]
pub fn push_channel_to_radio(api: &KrxApiTable, st: &VfoState, slot: u8) {
    let s = (slot & 3).min(2);
    let mem = if st.op_modes[s as usize] != 0 {
        (st.mem_idx[s as usize] as usize) + 1
    } else {
        0
    };
    let a1 = (s as usize) | (mem << 8);
    let ptr = unsafe { st.channels.as_ptr().add(s as usize) } as usize;
    let _ = api.call_op(Op::RfVfo, sub::rf_vfo::SET_CHANNEL as usize, a1, ptr);
}

#[inline(always)]
pub fn pull_channel_from_radio(api: &KrxApiTable, st: &mut VfoState, slot: u8) -> u16 {
    let s = (slot & 3).min(2);
    let ptr = unsafe { st.channels.as_mut_ptr().add(s as usize) } as usize;
    let rc = api.call_op(Op::RfVfo, sub::rf_vfo::GET_CHANNEL as usize, s as usize, ptr);
    if rc != 1 {
        let mem_raw = (rc >> 8) as u16;
        if mem_raw > 0 {
            st.mem_idx[s as usize] = mem_raw - 1;
        }
        mem_raw
    } else {
        0
    }
}

#[inline(always)]
pub fn queue_blk(st: &mut VfoState, blk: u8, cmd: u8, arg: u8) {
    let next = (st.q_tail + 1) & 7;
    if next != (st.q_head & 7) {
        st.q[(st.q_tail & 7) as usize] = [blk, cmd, arg];
        st.q_tail = next;
    }
}

#[inline(always)]
pub const fn chain_page(blk: u8, cmd: u8, arg: u8) -> u32 {
    0x8000_0000 | ((blk as u32) << 16) | ((cmd as u32) << 8) | (arg as u32)
}

#[inline(always)]
pub fn spring_step(cur: i16, target: i16, speed: u8) -> i16 {
    if speed == 0 {
        return target;
    }
    let diff = target - cur;
    if diff == 0 {
        return cur;
    }
    let shift = match speed {
        1 => 1, // Fast
        2 => 2, // Normal
        _ => 3, // Smooth
    };
    let step = if diff > 0 {
        ((diff + (1 << shift) - 1) >> shift).max(1)
    } else {
        -((( -diff + (1 << shift) - 1) >> shift).max(1))
    };
    cur + step
}

#[inline(always)]
pub fn settings_radio_hook() -> u32 {
    hook_id(b"settings.radio")
}

#[inline(always)]
pub fn settings_display_hook() -> u32 {
    hook_id(b"settings.display")
}

#[inline(always)]
pub fn is_handoff_valid(api: &KrxApiTable, buf: &mut [u8; 64]) -> bool {
    api.ipc_handoff_take(HANDOFF_VFO, buf) == 64
        && buf[0] == b'V'
        && buf[1] == b'F'
        && buf[2] == b'O'
        && buf[3] == b'H'
}

#[inline(always)]
pub const fn effective_watch(layout_id: u8, watch_mode: u8) -> u8 {
    if layout_id == LAYOUT_TRIPLE && watch_mode != 0 {
        4
    } else {
        watch_mode
    }
}

#[inline(always)]
pub fn select_vfo_watch(api: &KrxApiTable, slot: u8, watch_mode: u8) {
    let packed = (slot as u32) | ((watch_mode as u32) << 8) | (0xFFu32 << 16) | (0xFFu32 << 24);
    let _ = api.prop_set32(prop::RF_WATCH_MODE, packed);
}
