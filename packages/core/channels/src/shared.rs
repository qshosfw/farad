//! Shared `#[repr(C, align(4))]` State & Canonical Farad `abi::tables` (`CHAN` 64 B, `ZONE` 32 B,
//! `RFSC` 32 B, `HITS` 32 B, `BNDP` 32 B) Zero-Copy Layouts for `/apps/channels.pkg`.
#![allow(dead_code)]

pub const PKG_PATH: &[u8] = b"/apps/channels.pkg";
pub const CH_PATH: &[u8] = b"/user/channels.ch";
pub const CH_TMP_PATH: &[u8] = b"/user/channels.tmp";
pub const ZONE_PATH: &[u8] = b"/user/zones.zn";
pub const ZONE_TMP_PATH: &[u8] = b"/user/zones.tmp";
pub const RNG_PATH: &[u8] = b"/user/ranges.rng";
pub const RNG_TMP_PATH: &[u8] = b"/user/ranges.tmp";
pub const HIT_PATH: &[u8] = b"/user/scanner.hit";
pub const HIT_TMP_PATH: &[u8] = b"/user/scanner.tmp";
pub const BAND_PATH: &[u8] = b"/user/bandplans.bnd";
pub const VFO_PKG: &[u8] = b"/apps/vfo.pkg";

pub const PAGE_IO: u8 = 0;
pub const PAGE_OPS: u8 = 1;
pub const PAGE_STORE: u8 = 2;
pub const PAGE_ICONS: u8 = 3;
pub const PAGE_ICON_IPC: u8 = 4;
pub const PAGE_ROOT: u8 = 5;
pub const PAGE_LIST: u8 = 6;
pub const PAGE_LIST_HUD: u8 = 7;
pub const PAGE_LIST_CTRL: u8 = 8;
pub const PAGE_WIZARD: u8 = 9;
pub const PAGE_WIZARD_CTRL: u8 = 10;
pub const PAGE_EDIT: u8 = 11;
pub const PAGE_EDIT_CTRL: u8 = 12;
pub const PAGE_ZONES: u8 = 13;
pub const PAGE_BANDS: u8 = 14;
pub const PAGE_HITS: u8 = 15;
pub const PAGE_ACTIONS: u8 = 16;
pub const PAGE_TEXT_IPC: u8 = 17;
pub const PAGE_PICKER: u8 = 18;
pub const PAGE_FREQ: u8 = 19;
pub const PAGE_FREQ_CTRL: u8 = 20;
pub const PAGE_TONE: u8 = 21;
pub const PAGE_EDIT_EXT: u8 = 22;

pub const VIEW_HUB: u8 = 0;
pub const VIEW_LIST: u8 = 1;
pub const VIEW_ZONES: u8 = 2;
pub const VIEW_BANDS: u8 = 3;
pub const VIEW_HITS: u8 = 4;
pub const VIEW_EDIT: u8 = 5;
pub const VIEW_ICONS: u8 = 6;
pub const VIEW_WIZARD: u8 = 7;
pub const VIEW_FREQ: u8 = 8;
pub const VIEW_TONE: u8 = 9;

/// Channel browsing layout modes (`st.layout`):
pub const LAYOUT_LIST: u8 = 0;
pub const LAYOUT_CARDS: u8 = 1;
pub const LAYOUT_GRID: u8 = 2;

pub const CMD_IO_SCAN: u8 = 0;
pub const CMD_IO_TUNE: u8 = 1;
pub const CMD_IO_LOAD_CUR: u8 = 2;
pub const CMD_IO_JUMP: u8 = 3;
pub const CMD_IO_PREP_WIZARD: u8 = 4;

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
pub const CMD_STO_COMMIT_WIZ: u8 = 6;

pub const CMD_RENDER: u8 = 0;
pub const CMD_KEY: u8 = 1;
pub const CMD_SUB_ACTION: u8 = 2;

pub const FILTER_ALL: u8 = 0;
pub const FILTER_FAVS: u8 = 1;
pub const FILTER_SPLIT: u8 = 2;
pub const FILTER_SIMPLEX: u8 = 3;
pub const FILTER_ACTIVE: u8 = 4;
pub const FILTER_VHF: u8 = 5;
pub const FILTER_UHF: u8 = 6;
pub const FILTER_AIR: u8 = 7;
pub const FILTER_ZONE_BASE: u8 = 8;

pub const USER_TAG_IDENT: [u8; 4] = [b'I', b'C', b'O', 1];
pub const USER_TAG_KIT: [u8; 4] = [b'K', b'I', b'T', 1];
pub const KIT_PACK_PATH: &[u8] = b"/sys/icons/symbols.icn";
pub const FAV_FLAG_STAR: u8 = 1 << 0;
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
pub const MODAL_SEARCH: u8 = 10;
pub const MODAL_FILTER: u8 = 11;
pub const MODAL_PICK_OFFSET: u8 = 12;
pub const MODAL_PICK_MODE: u8 = 13;
pub const MODAL_PICK_POWER: u8 = 14;
pub const MODAL_PICK_BW: u8 = 15;
pub const MODAL_PICK_ZONE: u8 = 16;
pub const MODAL_PICK_STEP: u8 = 17;
pub const MODAL_PICK_COMP: u8 = 18;
pub const MODAL_PICK_ROGER: u8 = 19;
pub const MODAL_PICK_STE: u8 = 20;
pub const MODAL_MANAGE: u8 = 21;

pub const STEP_VALS_X10: [u16; 8] = [250, 500, 625, 833, 1000, 1250, 2500, 5000];
pub const STEP_NAMES: &[u8] = b"2.5k\05.0k\06.25k\08.33k\010k\012.5k\025k\050k\0";
pub const ROGER_NAMES: &[u8] = b"Off\0Classic\0Tiny\0MDC\0";
pub const STE_NAMES: &[u8] = b"Off\055Hz\0120d\0180d\0240d\0";

#[inline(always)]
pub fn ch_step_idx(step_x10: u16) -> u8 {
    let mut i = 0usize;
    while i < 8 {
        if STEP_VALS_X10[i] == step_x10 {
            return i as u8;
        }
        i += 1;
    }
    5 // default 12.5 kHz
}

#[inline(always)]
pub fn hdr_count(hdr: &[u8; 16]) -> u16 {
    if hdr[4] == 1 {
        u16::from_le_bytes([hdr[10], hdr[11]])
    } else {
        u16::from_le_bytes([hdr[6], hdr[7]])
    }
}

pub const BW_COUNT: u8 = 15;
pub const BW_50HZ: [u16; 15] = [90, 110, 125, 140, 167, 180, 200, 250, 280, 340, 400, 460, 500, 520, 800];

#[inline(always)]
pub fn ch_bw_idx(ch: &ChannelRec) -> u8 {
    let bw = ch.bandwidth_50hz;
    if bw == 0 {
        return if (ch.flags & CH_FLAG_WIDE) != 0 { 12 } else { 7 };
    }
    let mut best = 0u8;
    let mut best_d = u16::MAX;
    let mut i = 0usize;
    while i < BW_50HZ.len() {
        let d = BW_50HZ[i].abs_diff(bw);
        if d < best_d {
            best_d = d;
            best = i as u8;
        }
        i += 1;
    }
    best
}

#[inline(always)]
pub fn set_ch_bw(ch: &mut ChannelRec, idx: u8) {
    let i = (idx as usize).min(BW_50HZ.len() - 1);
    let bw = BW_50HZ[i];
    ch.bandwidth_50hz = bw;
    if bw >= 280 {
        ch.flags |= CH_FLAG_WIDE;
    } else {
        ch.flags &= !CH_FLAG_WIDE;
    }
}

#[inline(always)]
pub fn ch_zone_idx(ch: &ChannelRec) -> u8 {
    if ch.zone_mask == 0 {
        0
    } else {
        (ch.zone_mask.trailing_zeros() as u8).min(15)
    }
}

pub const HANDOFF_DRAFT: u8 = 0x4E; // Dedicated 16 B kernel NavFrame slot (isolated from HANDOFF_REQ/RES!)

pub const CH_FLAG_BCLO: u16 = 1 << 0;
pub const CH_FLAG_SKIP: u16 = 1 << 1;
pub const CH_FLAG_REVERSE: u16 = 1 << 2;
pub const CH_FLAG_TX_INHIBIT: u16 = 1 << 5;
pub const CH_FLAG_FAVORITE: u16 = 1 << 10;
pub const CH_FLAG_WIDE: u16 = 1 << 13;

pub const MOD_NAMES: &[u8] = b"FM\0AM\0AMB\0USB\0DSB\0CW\0WFM\0PKT\0DIG\0RAW\0BYP\0";
pub const BW_NAMES: &[u8] =
    b"4.5k\05.5k\06.25\07.0k\08.33\09.0k\010k\012.5\014k\017k\020k\023k\025k\026k\0OPEN\0";
pub const PWR_NAMES: &[u8] = b"LOW\0MID\0HIGH\0";
pub const COMP_NAMES: &[u8] = b"Off\0TX\0RX\0RX+TX\0";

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
    pub label: [u8; 8],
    pub record_crc: u16,
}

const _: () = assert!(core::mem::size_of::<HitRec>() == 32);

pub const HIT_FLAG_LOCKED_OUT: u16 = 1 << 1;
pub const HIT_FLAG_SAVED_TO_CH: u16 = 1 << 5;

#[repr(C, align(4))]
pub struct ChState {
    pub view: u8,
    pub layout: u8,        // 0 = Focus-Expand List, 1 = Hero Cards, 2 = 3x2 Grid
    pub hub_sel: u8,
    pub hub_top: u8,
    pub filter: u8,        // 0 = All, 1 = Favs, 2..6 = Smart Bands/Modes, 8..=23 = Zone 1..=16
    pub menu_latch: u8,    // 1 while MENU pressed (cleared on Hold so Hold-M never tunes VFO!)
    pub wiz_step: u8,      // 0..=4 (5-step guided creation wizard)
    pub wiz_sub: u8,       // sub-field focus inside wizard step 3/4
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
    pub slide_q4: i16,     // smooth horizontal view transition (Q4 fixed-point)
    pub cur_y: i16,        // smooth kinetic vertical scroll offset (px)
    pub target_y: i16,     // target vertical scroll offset (px)
    pub ch_total: u16,
    pub view_total: u16,
    pub fav_count: u16,
    pub sel: u16,
    pub top: u16,
    pub cur_phys: u16,
    pub tick_div: u16,
    pub zone_counts: [u16; 16],
    pub cur: ChannelRec,
    pub zone_names: [[u8; 12]; 16],
    pub search_buf: [u8; 12],
    pub search_len: u8,
    pub modal_len: u8,
    pub _pad1: [u8; 2],
    pub modal_buf: [u8; 24],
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
pub fn has_kit_tag(rec: &ChannelRec) -> bool {
    rec.user_tag[0] == USER_TAG_KIT[0]
        && rec.user_tag[1] == USER_TAG_KIT[1]
        && rec.user_tag[2] == USER_TAG_KIT[2]
        && rec.user_tag[3] == USER_TAG_KIT[3]
}

#[inline(always)]
pub fn ensure_user_tag(rec: &mut ChannelRec) {
    if !has_user_tag(rec) && !has_kit_tag(rec) {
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

#[inline(never)]
pub fn rec_is_fav(rec: &ChannelRec) -> bool {
    (rec.flags & CH_FLAG_FAVORITE) != 0
        || (rec.user_tag[3] == 1
            && (rec.user_tag[0] == b'I' || rec.user_tag[0] == b'K')
            && (rec.user_tag[5] & FAV_FLAG_STAR) != 0)
}

#[inline(always)]
pub fn rec_set_icon(rec: &mut ChannelRec, icon_id: u8) {
    let fav = if rec_is_fav(rec) { FAV_FLAG_STAR } else { 0 };
    let mut i = 0usize;
    while i < 4 { rec.user_tag[i] = USER_TAG_IDENT[i]; i += 1; }
    rec.user_tag[4] = icon_id & 0x0F;
    rec.user_tag[5] = fav;
    rec.user_tag[6] = 0;
    rec.user_tag[7] = 0;
}

#[inline(always)]
pub fn rec_set_kit_icon(rec: &mut ChannelRec, kit_id: u8) {
    let fav = if rec_is_fav(rec) { FAV_FLAG_STAR } else { 0 };
    let mut i = 0usize;
    while i < 4 { rec.user_tag[i] = USER_TAG_KIT[i]; i += 1; }
    rec.user_tag[4] = kit_id;
    rec.user_tag[5] = fav;
    rec.user_tag[6] = 0;
    rec.user_tag[7] = 0;
}

/// Compact variant without `resolve_auto_icon` for tight editor/wizard blocks.
#[inline(never)]
pub fn draw_ch_icon_raw(api: &kern_sdk::KrxApiTable, x: i16, y: i16, rec: &ChannelRec, fg: u8) {
    if has_kit_tag(rec) {
        let mut bits = [0u8; 8];
        if api.read_file_at(KIT_PACK_PATH, 16u32 + ((rec.user_tag[4] as u32) << 3), &mut bits) == 8 {
            api.draw_bitmap_color(x, y, 8, 8, &bits, fg);
            return;
        }
    }
    api.draw_bitmap_color(x, y, 8, 8, &CUSTOM_ICONS[rec_icon_raw(rec) as usize & 15], fg);
}

/// Draw a channel's 8x8 icon: streams from `/sys/icons/symbols.icn` when `KIT\x01` is set,
/// otherwise uses the built-in 16-icon dynamic bitmap table.
#[inline(never)]
pub fn draw_ch_icon(api: &kern_sdk::KrxApiTable, x: i16, y: i16, rec: &ChannelRec, fg: u8) {
    if has_kit_tag(rec) {
        let mut bits = [0u8; 8];
        if api.read_file_at(KIT_PACK_PATH, 16u32 + ((rec.user_tag[4] as u32) << 3), &mut bits) == 8 {
            api.draw_bitmap_color(x, y, 8, 8, &bits, fg);
            return;
        }
    }
    let ico = effective_icon(rec) as usize & 15;
    api.draw_bitmap_color(x, y, 8, 8, &CUSTOM_ICONS[ico], fg);
}

#[inline(never)]
pub fn rec_toggle_fav(rec: &mut ChannelRec) {
    let next = !rec_is_fav(rec);
    ensure_user_tag(rec);
    rec.flags = (rec.flags & !CH_FLAG_FAVORITE) | if next { CH_FLAG_FAVORITE } else { 0 };
    rec.user_tag[5] = (rec.user_tag[5] & !FAV_FLAG_STAR) | u8::from(next);
}

#[inline(always)]
pub fn to_upper(b: u8) -> u8 {
    if b >= b'a' && b <= b'z' { b - 32 } else { b }
}

#[inline(always)]
fn t9_matches(ch: u8, q: u8) -> bool {
    let uc = to_upper(ch);
    let uq = to_upper(q);
    if uc == uq {
        return true;
    }
    if uq >= b'2' && uq <= b'9' && uc >= b'A' && uc <= b'Z' {
        const T9: [u8; 26] = *b"22233344455566677778889999";
        return T9[(uc - b'A') as usize] == uq;
    }
    false
}

/// Case-insensitive + T9 keypad substring match against channel name OR MHz.kHz digits (`145`, `767`->`PMR`, `RPT`).
/// Uses `api.udivmod_rem` (hardware DIV) so `__aeabi_uidivmod` is never linked.
#[inline(never)]
pub fn rec_matches_search(api: &kern_sdk::KrxApiTable, rec: &ChannelRec, q: &[u8]) -> bool {
    if q.is_empty() { return true; }
    let ql = q.len();
    let nl = name_len(&rec.name);
    if nl >= ql {
        let mut i = 0usize;
        while i + ql <= nl {
            let mut ok = true;
            let mut j = 0usize;
            while j < ql {
                if !t9_matches(rec.name[i + j], q[j]) { ok = false; break; }
                j += 1;
            }
            if ok { return true; }
            i += 1;
        }
    }
    let mut fstr = [b' '; 7];
    fmt_freq(api, rec.rx_frequency_hz, &mut fstr);
    let mut i = 0usize;
    while i + ql <= 7 {
        let mut ok = true;
        let mut j = 0usize;
        while j < ql {
            if fstr[i + j] != q[j] { ok = false; break; }
            j += 1;
        }
        if ok { return true; }
        i += 1;
    }
    false
}

#[inline(always)]
pub fn rec_sys_icon(rec: &ChannelRec) -> u8 {
    use kern_sdk::icon;
    if rec_is_fav(rec) {
        icon::STAR
    } else if (rec.flags & (CH_FLAG_TX_INHIBIT | CH_FLAG_SKIP)) != 0 {
        icon::LOCK
    } else if rec.tx_frequency_hz != 0 && rec.tx_frequency_hz != rec.rx_frequency_hz {
        icon::SIGNAL
    } else if rec.modulation == 1 || rec.modulation == 2 {
        icon::SPECTRUM
    } else {
        icon::VFO
    }
}

#[inline(never)]
pub fn rec_matches_filter(rec: &ChannelRec, filter: u8) -> bool {
    let f = rec.rx_frequency_hz;
    let is_split = rec.tx_frequency_hz != 0 && rec.tx_frequency_hz != f;
    match filter {
        FILTER_ALL => true,
        FILTER_FAVS => rec_is_fav(rec),
        FILTER_SPLIT => is_split,
        FILTER_SIMPLEX => !is_split,
        FILTER_ACTIVE => (rec.flags & CH_FLAG_SKIP) == 0,
        FILTER_VHF => f >= 136_000_000 && f < 174_000_000,
        FILTER_UHF => f >= 400_000_000 && f < 480_000_000,
        FILTER_AIR => rec.modulation == 1 || (f >= 108_000_000 && f < 137_000_000),
        _ if filter >= FILTER_ZONE_BASE => {
            let zbit = 1u16 << ((filter - FILTER_ZONE_BASE) & 15);
            (rec.zone_mask & zbit) != 0
        }
        _ => true,
    }
}

#[inline(never)]
pub fn rec_matches(api: &kern_sdk::KrxApiTable, rec: &ChannelRec, st: &ChState) -> bool {
    if !rec_matches_filter(rec, st.filter) { return false; }
    if st.search_len == 0 { return true; }
    rec_matches_search(api, rec, &st.search_buf[..st.search_len as usize])
}

#[inline(always)]
pub fn resolve_auto_icon(rec: &ChannelRec) -> u8 {
    let f = rec.rx_frequency_hz;
    if (rec.flags & CH_FLAG_TX_INHIBIT) != 0 { return 14; }
    if rec.tx_frequency_hz != 0 && rec.tx_frequency_hz != f { return 1; }
    if (rec.modulation == 1 || rec.modulation == 2) && f >= 108_000_000 && f < 138_000_000 { return 2; }
    if f >= 162_400_000 && f <= 162_550_000 { return 7; }
    if f >= 156_000_000 && f < 163_000_000 { return 3; }
    if rec.modulation == 7 || rec.modulation == 8 { return 13; }
    if rec.modulation == 5 { return 12; }
    if (f >= 446_000_000 && f < 447_000_000) || (f >= 462_000_000 && f < 469_000_000) { return 6; }
    8
}

#[inline(never)]
pub fn effective_icon(rec: &ChannelRec) -> u8 {
    let raw = rec_icon_raw(rec);
    if raw == ICON_AUTO { resolve_auto_icon(rec) } else { raw }
}

/// 16 crisp 8x8 1-bpp monochrome icons (128 B).
pub const CUSTOM_ICONS: [[u8; 8]; 16] = [
    [0x08, 0x08, 0x2A, 0x1C, 0x7F, 0x1C, 0x2A, 0x08], // 0: Auto
    [0x18, 0x3C, 0x18, 0x24, 0x42, 0x7E, 0x24, 0x42], // 1: Tower
    [0x10, 0x10, 0x38, 0x7C, 0xFE, 0x10, 0x38, 0x00], // 2: Airband
    [0x18, 0x24, 0x18, 0x7E, 0x18, 0x5A, 0x3C, 0x18], // 3: Marine
    [0x18, 0x18, 0x7E, 0xFF, 0xFF, 0x7E, 0x18, 0x18], // 4: Rescue
    [0x10, 0x10, 0x38, 0xFE, 0x7C, 0x38, 0x6C, 0x44], // 5: Star
    [0x04, 0x04, 0x3C, 0x24, 0x3C, 0x3C, 0x24, 0x3C], // 6: Handy
    [0x00, 0x1C, 0x3E, 0x7F, 0xFF, 0x7E, 0x00, 0x2A], // 7: Weather
    [0x00, 0x42, 0x99, 0x24, 0x24, 0x99, 0x42, 0x00], // 8: Simplex
    [0x00, 0x3C, 0x42, 0xFF, 0xFF, 0x5A, 0x24, 0x00], // 9: Mobile
    [0x08, 0x14, 0x22, 0x2A, 0x49, 0x55, 0x80, 0xFF], // 10: Summit
    [0x10, 0x38, 0x7C, 0xFE, 0x44, 0x54, 0x54, 0x7C], // 11: Base
    [0xC3, 0xE7, 0x3C, 0x18, 0x18, 0x3C, 0xE7, 0xC3], // 12: Sat
    [0x0C, 0x18, 0x30, 0x7E, 0x0C, 0x18, 0x30, 0x20], // 13: Beacon
    [0x3C, 0x42, 0x42, 0xFF, 0xE7, 0xE7, 0xFF, 0xFF], // 14: Lock
    [0x18, 0x3C, 0x3C, 0x3C, 0x7E, 0xFF, 0x00, 0x18], // 15: Alert
];

pub const ICON_NAMES: &[u8] =
    b"Auto\0Tower\0Airband\0Marine\0Rescue\0Star\0Handy\0Weather\0Simplex\0Mobile\0Summit\0Base\0Sat\0Beacon\0Lock\0Alert\0";

/// Draw the unified 4-tab pill header (`CH` · `ZONE` · `BAND` · `HITS`) at `y = 9..17`.
#[inline(never)]
pub fn draw_tab_bar(api: &kern_sdk::KrxApiTable, active: u8) {
    const TABS: &[u8] = b"CH\0ZONE\0BAND\0HITS\0";
    let mut i = 0u8;
    while i < 4 {
        let x = 2 + (i as i16) * 31;
        let lbl = kern_sdk::nth_packed_slice(TABS, i);
        let fg = if i == active {
            api.fill_rect(x, 9, 29, 8, kern_sdk::COLOR_FILL);
            api.clear_corners(x, 9, 29, 8);
            kern_sdk::COLOR_CLEAR
        } else {
            kern_sdk::COLOR_FILL
        };
        api.draw_text(x + 14, 15, lbl, kern_sdk::FONT_TOMTHUMB, fg, kern_sdk::ALIGN_CENTER);
        i += 1;
    }
    api.draw_line(0, 17, 127, 17, kern_sdk::COLOR_FILL);
}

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
pub fn nav_step(api: &kern_sdk::KrxApiTable, k: u8) -> i8 {
    let flip = api.prop_get(kern_sdk::prop::NAV_LAYOUT) != 0;
    if k == kern_sdk::key::UP {
        if flip { 1 } else { -1 }
    } else if k == kern_sdk::key::DOWN {
        if flip { -1 } else { 1 }
    } else {
        0
    }
}

#[inline(always)]
pub fn name_len(name: &[u8]) -> usize {
    let mut n = 0usize;
    while n < name.len() && name[n] != 0 { n += 1; }
    while n > 0 && name[n - 1] == b' ' { n -= 1; }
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
    if st.search_len > 0 {
        return &st.search_buf[..st.search_len as usize];
    }
    if st.filter == FILTER_ALL {
        b"ALL"
    } else if st.filter == FILTER_FAVS {
        b"FAV"
    } else {
        let zi = (st.filter - FILTER_ZONE_BASE) as usize;
        if zi < 16 {
            let nl = name_len(&st.zone_names[zi]);
            if nl > 0 { return &st.zone_names[zi][..nl]; }
        }
        let znum = st.filter - FILTER_ZONE_BASE + 1;
        out[0] = b'Z';
        let (d1, d0) = kern_sdk::div_rem_10(znum);
        if d1 > 0 {
            out[1] = b'0' + d1; out[2] = b'0' + d0; &out[..3]
        } else {
            out[1] = b'0' + d0; &out[..2]
        }
    }
}
