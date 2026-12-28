//! Shared `#[repr(C, align(4))]` state & native Settings row helpers for `bluetooth.mod`.
#![allow(dead_code)]

pub use kern_sdk::util::{
    byte_at, call_paged, copy_bytes, fill_bytes, push_u16_dec, set_byte, subslice,
};
use kern_sdk::{
    COLOR_CLEAR, KRX_STATUS_CUSTOM_TITLE, KRX_STATUS_DIVIDER, KRX_STATUS_VISIBLE,
    KRX_WIDGET_MENU_ITEM, KrxApiTable, KrxStatusBar, KrxWidget, Op, nth_packed_slice,
};

pub const PAGE_UI: u8 = 0;
pub const PAGE_BLE: u8 = 1;
pub const PAGE_EDIT: u8 = 2;

pub const BLE_CMD_INIT: u8 = 0;
pub const BLE_CMD_POWER: u8 = 1;
pub const BLE_CMD_SYNC_NAME: u8 = 2;
pub const BLE_CMD_POLL: u8 = 3;
pub const BLE_CMD_SAVE_CFG: u8 = 4;

pub const EDIT_CMD_LAUNCH_NAME: u8 = 0;
pub const EDIT_CMD_TAKE_NAME: u8 = 1;

pub const VIEW_MAIN: u8 = 0;
pub const VIEW_CONN: u8 = 1;
pub const VIEW_SERVICES: u8 = 2;
pub const VIEW_INFO: u8 = 3;

pub const LINK_OFF: u8 = 0;
pub const LINK_BOOTING: u8 = 1;
pub const LINK_ADVERTISING: u8 = 2;
pub const LINK_CONNECTED: u8 = 3;

pub const CFG_DISCOVERABLE: u8 = 1 << 0;
pub const CFG_AUTO_ENABLE: u8 = 1 << 1;
pub const CFG_FLOW_CTL: u8 = 1 << 2;
pub const CFG_UPDATE_HOLD: u8 = 1 << 3;
pub const CFG_DATA_BRIDGE: u8 = 1 << 4;
pub const CFG_REMOTE_CTL: u8 = 1 << 5;
pub const CFG_TIME_SYNC: u8 = 1 << 6;
pub const CFG_DEFAULT_FLAGS: u8 = CFG_DISCOVERABLE | CFG_FLOW_CTL | CFG_REMOTE_CTL;

pub const OPT_LINK_MODE: usize = 0;
pub const OPT_TX_POWER: usize = 1;
pub const OPT_IDLE_SLEEP: usize = 2;
pub const OPT_AUDIO_MODE: usize = 3;

pub const LINK_MODE_AUTO: u8 = 0;
pub const LINK_MODE_NATIVE: u8 = 1;
pub const LINK_MODE_LEGACY: u8 = 2;

pub const AUDIO_OFF: u8 = 0;
pub const AUDIO_ADPCM: u8 = 1;
pub const AUDIO_RAW_PCM: u8 = 2;
pub const AUDIO_ULAW: u8 = 3;

pub const VISIBLE_ROWS: u8 = 4;
pub const ROW_START_Y: i16 = 10;
pub const ROW_STEP_Y: i16 = 13;

pub const FLAG_SELECTED: u8 = 1 << 0;
pub const FLAG_CHEVRON: u8 = 1 << 1;
pub const FLAG_TOGGLE: u8 = 1 << 3;
pub const FLAG_TOGGLE_ON: u8 = 1 << 4;

const VIEW_TITLES: &[u8] = b"Bluetooth\0Connection\0Services\0About\0";

#[repr(C, align(4))]
pub struct BtState {
    pub cur_y: i16,
    pub target_y: i16,
    pub anim_tick: u16,
    pub rx_frames: u16,
    pub tx_frames: u16,
    pub has_bt: u8,
    pub powered: u8,
    pub link_state: u8,
    pub view: u8,
    pub sel: u8,
    pub main_sel: u8,
    pub top_row: u8,
    pub tick_ctr: u8,
    pub rx_len: u8,
    pub rx_expect: u8,
    pub name_len: u8,
    pub ver_len: u8,
    pub cfg_flags: u8,
    pub opts: [u8; 4],
    pub rep: kern_sdk::nav::KeyRepeat,
    pub has_ble_mac: u8,
    pub cap_enhanced: u8,
    pub host_mac: [u8; 6],
    pub ble_mac: [u8; 6],
    pub name: [u8; 20],
    pub ver: [u8; 16],
    pub rx_buf: [u8; 40],
    pub fmt_buf: [u8; 24],
    pub scratch: [u8; 160],
}

#[inline(always)]
pub fn view_row_count(view: u8) -> u8 {
    match view {
        VIEW_MAIN => 7,
        VIEW_CONN => 7,
        VIEW_SERVICES => 6,
        _ => 6,
    }
}

#[inline(never)]
pub fn scroll_adjust(st: &mut BtState, sel: u8, animate: bool) {
    let rows = view_row_count(st.view);
    let mut top = st.top_row;
    if sel < top {
        top = sel;
    } else if sel >= top + VISIBLE_ROWS {
        top = sel - (VISIBLE_ROWS - 1);
    }
    let max_top = rows.saturating_sub(VISIBLE_ROWS);
    if top > max_top {
        top = max_top;
    }
    st.top_row = top;
    let y = (top as i16) * ROW_STEP_Y;
    st.target_y = y;
    if !animate {
        st.cur_y = y;
    }
}

#[inline(never)]
pub fn set_view_title(api: &KrxApiTable, view: u8) {
    let mut sb = core::mem::MaybeUninit::<KrxStatusBar>::uninit();
    let sb = unsafe {
        let p = sb.as_mut_ptr() as *mut u8;
        fill_bytes(core::slice::from_raw_parts_mut(p, core::mem::size_of::<KrxStatusBar>()), 0);
        sb.assume_init_mut()
    };
    sb.flags = KRX_STATUS_VISIBLE | KRX_STATUS_CUSTOM_TITLE | KRX_STATUS_DIVIDER;
    let _ = copy_bytes(&mut sb.title, 0, nth_packed_slice(VIEW_TITLES, view & 3));
    api.set_status_bar(sb);
}

#[inline(never)]
pub fn draw_row(
    api: &KrxApiTable,
    y: i16,
    label: &[u8],
    value: &[u8],
    flags: u8,
    anim_tick: u16,
) {
    let desc = KrxWidget {
        p0: label.as_ptr(),
        p1: value.as_ptr(),
        x: 2,
        y,
        len0: label.len() as u16,
        len1: value.len() as u16,
        extra: anim_tick,
        w: 120,
        h: 13,
        a: flags,
        b: 0,
        _pad: [0; 2],
    };
    let _ = api.call_op(
        Op::UiWidget,
        KRX_WIDGET_MENU_ITEM as usize,
        &raw const desc as usize,
        0,
    );
}

#[inline(never)]
pub fn finish_list_frame(api: &KrxApiTable, rows: u8, scroll_px: i16) {
    api.fill_rect(0, 0, 128, 9, COLOR_CLEAR);
    api.fill_rect(0, 62, 128, 2, COLOR_CLEAR);
    let pos = scroll_px.max(0) as u16;
    let tot = (rows as u16) * (ROW_STEP_Y as u16);
    let vis = (VISIBLE_ROWS as u16) * (ROW_STEP_Y as u16);
    api.draw_scrollbar(125, 10, 52, pos, tot, vis);
}
