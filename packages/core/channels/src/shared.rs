//! Shared `#[repr(C, align(4))]` State & Canonical Farad `abi::tables` (`CHAN` 64 B / `ZONE` 32 B)
//! Zero-Copy Record Layouts + Dynamic Custom Icon Tag (`user_tag`) for `/apps/channels.pkg`.
#![allow(dead_code)]

pub const CH_PATH: &[u8] = b"/user/channels.ch";
pub const CH_TMP_PATH: &[u8] = b"/user/channels.tmp";
pub const ZONE_PATH: &[u8] = b"/user/zones.zn";
pub const ZONE_TMP_PATH: &[u8] = b"/user/zones.tmp";
pub const RNG_PATH: &[u8] = b"/user/ranges.rng";
pub const RNG_TMP_PATH: &[u8] = b"/user/ranges.tmp";
pub const HIT_PATH: &[u8] = b"/user/scanner.hit";
pub const HIT_TMP_PATH: &[u8] = b"/user/scanner.tmp";
pub const VFO_PKG: &[u8] = b"/apps/vfo.pkg";

pub const PAGE_IO: u8 = 0;
pub const PAGE_OPS: u8 = 1;
pub const PAGE_STORE: u8 = 2;
pub const PAGE_ICONS: u8 = 3;
pub const PAGE_LIST: u8 = 4;
pub const PAGE_LIST_HUD: u8 = 5;
pub const PAGE_LIST_CTRL: u8 = 6;
pub const PAGE_EDIT: u8 = 7;
pub const PAGE_EDIT_CTRL: u8 = 8;
pub const PAGE_ZONES: u8 = 9;
pub const PAGE_BANDS: u8 = 10;
pub const PAGE_HITS: u8 = 11;
pub const PAGE_ACTIONS: u8 = 12;

pub const VIEW_LIST: u8 = 0;
pub const VIEW_ZONES: u8 = 1;
pub const VIEW_BANDS: u8 = 2;
pub const VIEW_HITS: u8 = 3;
pub const VIEW_EDIT: u8 = 4;
pub const VIEW_ICONS: u8 = 5;

pub const CMD_IO_SCAN: u8 = 0;
pub const CMD_IO_TUNE: u8 = 1;
pub const CMD_IO_LOAD_CUR: u8 = 2;
pub const CMD_IO_JUMP: u8 = 3;

pub const CMD_OPS_SAVE_CUR: u8 = 0;
pub const CMD_OPS_DELETE: u8 = 1;
pub const CMD_OPS_DUP: u8 = 2;
pub const CMD_OPS_TOGGLE_FAV: u8 = 3;
pub const CMD_OPS_TOGGLE_SKIP: u8 = 4;
pub const CMD_OPS_MOVE: u8 = 5;
pub const CMD_OPS_SET_ICON: u8 = 6;
pub const CMD_OPS_BATCH: u8 = 7;

pub const CMD_STO_ADD_VFO: u8 = 0;
pub const CMD_STO_ADD_ZONE: u8 = 1;
pub const CMD_STO_RENAME_ZONE: u8 = 2;
pub const CMD_STO_SEED_BANDS: u8 = 3;
pub const CMD_STO_ADD_BAND_VFO: u8 = 4;
pub const CMD_STO_PROMOTE_HIT: u8 = 5;

pub const CMD_RENDER: u8 = 0;
pub const CMD_KEY: u8 = 1;
pub const CMD_SUB_ACTION: u8 = 2;

/// Active filter modes (`st.filter`):
/// - `0`: All channels
/// - `1`: Starred Favorites (`FAV_FLAG_STAR`)
/// - `2..=17`: Zone 1..=16 (`zone_mask & (1 << (filter - 2))`)
pub const FILTER_ALL: u8 = 0;
pub const FILTER_FAVS: u8 = 1;
pub const FILTER_ZONE_BASE: u8 = 2;

/// Canonical `user_tag` ident for Farad channel visual metadata (`[b'I', b'C', b'O', 1]`).
pub const USER_TAG_IDENT: [u8; 4] = [b'I', b'C', b'O', 1];
pub const FAV_FLAG_STAR: u8 = 1 << 0;
pub const FAV_FLAG_ALERT: u8 = 1 << 1;

pub const ICON_AUTO: u8 = 0;
pub const ICON_COUNT: u8 = 16;

pub const MODAL_ACTIONS: u8 = 1;
pub const MODAL_DEL_CONFIRM: u8 = 2;
pub const MODAL_RENAME_CH: u8 = 3;
pub const MODAL_JUMP_CH: u8 = 4;
pub const MODAL_FREQ_RX: u8 = 5;
pub const MODAL_ADD_ZONE: u8 = 6;
pub const MODAL_RENAME_ZONE: u8 = 7;
pub const MODAL_BATCH: u8 = 8;
pub const MODAL_HITS_CLEAR: u8 = 9;

pub const CH_FLAG_BCLO: u16 = 1 << 0;
pub const CH_FLAG_SKIP: u16 = 1 << 1;
pub const CH_FLAG_REVERSE: u16 = 1 << 2;
pub const CH_FLAG_TX_INHIBIT: u16 = 1 << 5;
pub const CH_FLAG_WIDE: u16 = 1 << 13;

pub const MOD_NAMES: &[u8] = b"FM\0AM\0AMB\0USB\0DSB\0CW\0WFM\0PKT\0DIG\0RAW\0BYP\0";
pub const BW_NAMES: &[u8] = b"25k\012.5\06.25\0OPEN\0";
pub const PWR_NAMES: &[u8] = b"LOW\0MID\0HIGH\0";
pub const COMP_NAMES: &[u8] = b"Off\0TX\0RX\0RX+TX\0";

/// Canonical 64-byte `ChannelRecord` (`abi::tables`, zero-copy with `/user/channels.ch` & `Op::RfVfo`).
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

/// Canonical 32-byte `ZoneRecord` (`abi::tables`, zero-copy with `/user/zones.zn`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ZoneRec {
    pub zone_id: u16,
    pub flags: u16,
    pub home_uid: u16,
    pub pri1_uid: u16,
    pub pri2_uid: u16,
    pub list_head: u16,
    pub resume_mode: u8,
    pub dwell_100ms: u8,
    pub name: [u8; 16],
    pub record_crc: u16,
}

const _: () = assert!(core::mem::size_of::<ZoneRec>() == 32);

/// Canonical 32-byte `RangePresetRecord` (`abi::tables`, zero-copy with `/user/ranges.rng`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct RangeRec {
    pub start_freq_hz: u32,
    pub end_freq_hz: u32,
    pub step_x10: u16,
    pub skip_list_head: u16,
    pub modulation: u8,
    pub bw_50hz_div2: u8,
    pub resume_mode: u8,
    pub flags: u8,
    pub name: [u8; 14],
    pub record_crc: u16,
}

const _: () = assert!(core::mem::size_of::<RangeRec>() == 32);

/// Canonical 32-byte `ScanHitRecord` (`abi::tables`, zero-copy with `/user/scanner.hit`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HitRec {
    pub freq_hz: u32,
    pub last_seen_sec: u32,
    pub subaudible: u16,
    pub hit_count: u16,
    pub active_duration_sec: u16,
    pub flags: u16,
    pub peak_rssi_dbm: i8,
    pub noise_floor: u8,
    pub modulation: u8,
    pub bandwidth: u8,
    pub matched_contact: u16,
    pub label: [u8; 10],
}

const _: () = assert!(core::mem::size_of::<HitRec>() == 32);

pub const HIT_FLAG_LOCKED_OUT: u16 = 1 << 1;
pub const HIT_FLAG_SAVED_TO_CH: u16 = 1 << 5;

#[repr(C, align(4))]
pub struct ChState {
    pub view: u8,
    pub filter: u8,        // 0 = All, 1 = Favs, 2..=17 = Zone 1..=16
    pub disp_mode: u8,     // 0 = Name/Freq, 1 = Freq only, 2 = Compact Name+Freq
    pub zone_count: u8,
    pub zone_sel: u8,
    pub zone_top: u8,
    pub band_count: u8,
    pub band_sel: u8,
    pub band_top: u8,
    pub hit_count: u8,
    pub hit_sel: u8,
    pub hit_top: u8,
    pub edit_sel: u8,
    pub edit_top: u8,
    pub edit_dirty: u8,
    pub icon_sel: u8,
    pub icon_ret_view: u8,
    pub exit_swallow: u8,
    pub hold_dir: i8,
    pub hold_key: u8,
    pub op_arg: u8,
    pub _pad0: u8,
    pub ch_total: u16,     // total physical records in /user/channels.ch
    pub view_total: u16,   // filtered records count for active filter
    pub fav_count: u16,
    pub sel: u16,          // selected index inside filtered view
    pub top: u16,          // top visible index inside filtered view
    pub cur_phys: u16,     // resolved physical index in /user/channels.ch for `sel`
    pub tick_div: u16,
    pub zone_counts: [u16; 16],
    pub cur: ChannelRec,
    pub zone_names: [[u8; 12]; 16],
    pub modal_buf: [u8; 24],
    pub modal_len: u8,
    pub modal_val: u32,
    pub q_head: u8,
    pub q_tail: u8,
    pub q: [[u8; 3]; 8],
}

#[inline(always)]
pub fn has_user_tag(rec: &ChannelRec) -> bool {
    rec.user_tag[0] == USER_TAG_IDENT[0]
        && rec.user_tag[1] == USER_TAG_IDENT[1]
        && rec.user_tag[2] == USER_TAG_IDENT[2]
        && rec.user_tag[3] == USER_TAG_IDENT[3]
}

#[inline(always)]
pub fn ensure_user_tag(rec: &mut ChannelRec) {
    if !has_user_tag(rec) {
        let mut i = 0usize;
        while i < 4 {
            rec.user_tag[i] = USER_TAG_IDENT[i];
            rec.user_tag[4 + i] = 0;
            i += 1;
        }
    }
}

#[inline(always)]
pub fn rec_icon_raw(rec: &ChannelRec) -> u8 {
    if has_user_tag(rec) { rec.user_tag[4] & 0x0F } else { ICON_AUTO }
}

#[inline(always)]
pub fn rec_is_fav(rec: &ChannelRec) -> bool {
    has_user_tag(rec) && (rec.user_tag[5] & FAV_FLAG_STAR) != 0
}

#[inline(always)]
pub fn rec_set_icon(rec: &mut ChannelRec, icon_id: u8) {
    ensure_user_tag(rec);
    rec.user_tag[4] = icon_id & 0x0F;
}

#[inline(always)]
pub fn rec_toggle_fav(rec: &mut ChannelRec) {
    ensure_user_tag(rec);
    rec.user_tag[5] ^= FAV_FLAG_STAR;
}

#[inline(always)]
pub fn rec_matches_filter(rec: &ChannelRec, filter: u8) -> bool {
    if filter == FILTER_ALL {
        true
    } else if filter == FILTER_FAVS {
        rec_is_fav(rec)
    } else {
        let zbit = 1u16 << ((filter - FILTER_ZONE_BASE) & 15);
        (rec.zone_mask & zbit) != 0
    }
}

/// Dynamic auto-icon resolver (used when `user_tag` icon is `0` / Auto).
/// Pure integer checks — zero Flash bloat, instant on Cortex-M0+.
#[inline(always)]
pub fn resolve_auto_icon(rec: &ChannelRec) -> u8 {
    let f = rec.rx_frequency_hz;
    if (rec.flags & CH_FLAG_TX_INHIBIT) != 0 {
        return 14; // Lock
    }
    if rec.tx_frequency_hz != 0 && rec.tx_frequency_hz != f {
        return 1; // Repeater Tower
    }
    if (rec.modulation == 1 || rec.modulation == 2) && f >= 108_000_000 && f < 138_000_000 {
        return 2; // Airband Plane
    }
    if f >= 162_400_000 && f <= 162_550_000 {
        return 7; // Weather Cloud
    }
    if f >= 156_000_000 && f < 163_000_000 {
        return 3; // Marine Anchor
    }
    if rec.modulation == 7 || rec.modulation == 8 {
        return 13; // Beacon / APRS Bolt
    }
    if rec.modulation == 5 {
        return 12; // CW / Satellite
    }
    if (f >= 446_000_000 && f < 447_000_000) || (f >= 462_000_000 && f < 469_000_000) {
        return 6; // Handheld PMR / GMRS
    }
    8 // Simplex Wave default
}

#[inline(always)]
pub fn effective_icon(rec: &ChannelRec) -> u8 {
    let raw = rec_icon_raw(rec);
    if raw == ICON_AUTO { resolve_auto_icon(rec) } else { raw }
}

/// Compact 8x8 1-bpp MSB-first custom icon bitmaps (16 icons x 8 bytes = 128 B).
/// Shared across `page_list`, `page_edit`, `page_icons`, and `page_zones` with zero duplication.
pub const CUSTOM_ICONS: [[u8; 8]; 16] = [
    // 0: Auto / Sparkle
    [0x08, 0x08, 0x2A, 0x1C, 0x7F, 0x1C, 0x2A, 0x08],
    // 1: Repeater / Tower
    [0x18, 0x3C, 0x18, 0x24, 0x42, 0x7E, 0x24, 0x42],
    // 2: Airplane / Airband
    [0x10, 0x10, 0x38, 0x7C, 0xFE, 0x10, 0x38, 0x00],
    // 3: Anchor / Marine
    [0x18, 0x24, 0x18, 0x7E, 0x18, 0x5A, 0x3C, 0x18],
    // 4: Cross / Emergency
    [0x18, 0x18, 0x7E, 0xFF, 0xFF, 0x7E, 0x18, 0x18],
    // 5: Star / Favorite
    [0x10, 0x10, 0x38, 0xFE, 0x7C, 0x38, 0x6C, 0x44],
    // 6: Handheld Radio / PMR
    [0x04, 0x04, 0x3C, 0x24, 0x3C, 0x3C, 0x24, 0x3C],
    // 7: Cloud / Weather
    [0x00, 0x1C, 0x3E, 0x7F, 0xFF, 0x7E, 0x00, 0x2A],
    // 8: Wave / Simplex
    [0x00, 0x42, 0x99, 0x24, 0x24, 0x99, 0x42, 0x00],
    // 9: Car / Mobile
    [0x00, 0x3C, 0x42, 0xFF, 0xFF, 0x5A, 0x24, 0x00],
    // 10: Mountain / SOTA
    [0x08, 0x14, 0x22, 0x2A, 0x49, 0x55, 0x80, 0xFF],
    // 11: Home / Base
    [0x10, 0x38, 0x7C, 0xFE, 0x44, 0x54, 0x54, 0x7C],
    // 12: Satellite / ISS
    [0xC3, 0xE7, 0x3C, 0x18, 0x18, 0x3C, 0xE7, 0xC3],
    // 13: Bolt / Beacon / APRS
    [0x0C, 0x18, 0x30, 0x7E, 0x0C, 0x18, 0x30, 0x20],
    // 14: Lock / Private / TX Inhibit
    [0x3C, 0x42, 0x42, 0xFF, 0xE7, 0xE7, 0xFF, 0xFF],
    // 15: Bell / Alert / Priority
    [0x18, 0x3C, 0x3C, 0x3C, 0x7E, 0xFF, 0x00, 0x18],
];

pub const ICON_NAMES: &[u8] =
    b"Auto\0Tower\0Airband\0Marine\0Rescue\0Star\0Handy\0Weather\0Simplex\0Mobile\0Summit\0Base\0Sat\0Beacon\0Lock\0Alert\0";

#[inline(always)]
pub fn queue_blk(st: &mut ChState, blk: u8, cmd: u8, arg: u8) {
    let next = (st.q_tail + 1) & 7;
    if next != (st.q_head & 7) {
        st.q[(st.q_tail & 7) as usize] = [blk, cmd, arg];
        st.q_tail = next;
    }
}

#[inline(never)]
pub fn crc16_ccitt(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    let mut i = 0usize;
    while i < data.len() {
        crc ^= (data[i] as u16) << 8;
        let mut b = 0u8;
        while b < 8 {
            crc = if (crc & 0x8000) != 0 { (crc << 1) ^ 0x1021 } else { crc << 1 };
            b += 1;
        }
        i += 1;
    }
    crc
}

#[inline(always)]
pub fn d3(v: u16, out: &mut [u8], lead_zero: bool) {
    let (q, r) = kern_sdk::div_rem_10_u16(v);
    let (a, b) = kern_sdk::div_rem_10(q as u8);
    out[0] = if !lead_zero && a == 0 { b' ' } else { b'0' + a };
    out[1] = if !lead_zero && a == 0 && b == 0 { b' ' } else { b'0' + b };
    out[2] = b'0' + r;
}

#[inline(never)]
pub fn fmt_freq(api: &kern_sdk::KrxApiTable, hz: u32, out: &mut [u8; 7]) {
    let mut rem = 0u32;
    let m = api.udivmod_rem(hz, 1_000_000, &mut rem) as u16;
    let k = api.udivmod(rem, 1_000) as u16;
    d3(m, &mut out[0..3], false);
    out[3] = b'.';
    d3(k, &mut out[4..7], true);
}

#[inline(always)]
pub fn name_len(name: &[u8]) -> usize {
    let mut n = 0usize;
    while n < name.len() && name[n] != 0 {
        n += 1;
    }
    while n > 0 && name[n - 1] == b' ' {
        n -= 1;
    }
    n
}

#[inline(never)]
pub fn kb_raw(api: &kern_sdk::KrxApiTable, x: i16, k: &[u8], l: &[u8]) {
    kern_sdk::util::draw_key_badge(api, x, 56, k, l);
}

#[inline(always)]
pub fn kb(api: &kern_sdk::KrxApiTable, x: i16, code: u8, l: &[u8]) {
    kb_raw(api, x, kern_sdk::util::key_label(code), l);
}

#[inline(always)]
pub fn filter_label<'a>(st: &'a ChState, out: &'a mut [u8; 12]) -> &'a [u8] {
    if st.filter == FILTER_ALL {
        b"ALL"
    } else if st.filter == FILTER_FAVS {
        b"FAV"
    } else {
        let zi = (st.filter - FILTER_ZONE_BASE) as usize;
        if zi < 16 {
            let nl = name_len(&st.zone_names[zi]);
            if nl > 0 {
                return &st.zone_names[zi][..nl];
            }
        }
        let znum = st.filter - FILTER_ZONE_BASE + 1;
        out[0] = b'Z';
        let (d1, d0) = kern_sdk::div_rem_10(znum);
        if d1 > 0 {
            out[1] = b'0' + d1;
            out[2] = b'0' + d0;
            &out[..3]
        } else {
            out[1] = b'0' + d0;
            &out[..2]
        }
    }
}
