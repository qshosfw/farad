//! Shared `#[repr(C, align(4))]` State & Canonical Farad `abi::tables` (`CHAN` 64 B / `ZONE` 32 B)
//! Zero-Copy Record Layouts for `/apps/channels.pkg`.
#![allow(dead_code)]

pub const CH_PATH: &[u8] = b"/user/channels.ch";
pub const CH_TMP_PATH: &[u8] = b"/user/channels.tmp";
pub const ZONE_PATH: &[u8] = b"/user/zones.zn";
pub const VFO_PKG: &[u8] = b"/apps/vfo.pkg";

pub const PAGE_IO: u8 = 0;
pub const PAGE_LIST: u8 = 1;
pub const PAGE_EDIT: u8 = 2;
pub const PAGE_ZONES: u8 = 3;

pub const VIEW_LIST: u8 = 0;
pub const VIEW_ZONES: u8 = 1;
pub const VIEW_EDIT: u8 = 2;

pub const CMD_IO_SCAN: u8 = 0;
pub const CMD_IO_TUNE: u8 = 1;
pub const CMD_IO_ADD_VFO: u8 = 2;
pub const CMD_IO_LOAD_CUR: u8 = 3;
pub const CMD_IO_SAVE_CUR: u8 = 4;
pub const CMD_IO_DELETE: u8 = 5;

pub const CMD_RENDER: u8 = 0;
pub const CMD_KEY: u8 = 1;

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

#[repr(C, align(4))]
pub struct ChState {
    pub view: u8,
    pub active_zone: u8, // 0 = All, 1..=16 = Zone mask bit (active_zone - 1)
    pub zone_count: u8,
    pub zone_sel: u8,
    pub zone_top: u8,
    pub edit_sel: u8,
    pub edit_top: u8,
    pub edit_dirty: u8,
    pub exit_swallow: u8,
    pub hold_dir: i8,
    pub hold_key: u8,
    pub op_arg: u8,
    pub ch_total: u16,
    pub sel: u16,
    pub top: u16,
    pub tick_div: u16,
    pub _pad: u16,
    pub cur: ChannelRec,
    pub zone_names: [[u8; 12]; 16],
    pub q_head: u8,
    pub q_tail: u8,
    pub q: [[u8; 3]; 8],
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
