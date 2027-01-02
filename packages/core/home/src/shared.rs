//! Shared state, Q4 animation physics & config for `/apps/home.pkg` (P1 Paged Home Shell).

use kern_sdk::KrxHookEntry;

pub const MAX_WIN: usize = 8;
pub const MAX_QUICK_HOOKS: usize = 2;

pub const BLK_SCAN: usize = 0;
pub const BLK_GRID: usize = 1;
pub const BLK_LIST: usize = 2;
pub const BLK_SPOTLIGHT: usize = 3;
pub const BLK_DRAWER: usize = 4;
pub const BLK_SETTINGS: usize = 5;
pub const BLK_OPS: usize = 6;
pub const BLK_HOOKS: usize = 7;
pub const BLK_APP_ACT: usize = 8;

pub const CMD_SCAN_WIN: u32 = 1;
pub const CMD_RENDER: u32 = 2;
pub const CMD_DRAWER_RENDER: u32 = 3;
pub const CMD_DRAWER_ACT: u32 = 4;
pub const CMD_SET_LOAD: u32 = 5;
pub const CMD_SET_SAVE: u32 = 12;
pub const CMD_SET_RESET: u32 = 13;
pub const CMD_SET_RENDER: u32 = 6;
pub const CMD_SET_ACT: u32 = 7;
pub const CMD_SET_SHEET: u32 = 8;
pub const CMD_OPS_KEY: u32 = 9;
pub const CMD_OPS_ENC: u32 = 10;
pub const CMD_OPS_STATUS: u32 = 11;
pub const CMD_SCAN_HOOKS: u32 = 14;
pub const CMD_REFRESH_BADGES: u32 = 15;
pub const CMD_APP_ACT: u32 = 16;

pub const VIEW_GRID: u8 = 0;
pub const VIEW_LIST: u8 = 1;
pub const VIEW_CARDS: u8 = 2;
pub const VIEW_SETTINGS: u8 = 3;

pub const GRID_3X2: u8 = 0;
pub const GRID_4X2: u8 = 1;
pub const GRID_2X2: u8 = 2;

pub const BASE_DRAWER_ITEMS: u8 = 7;
pub const SETTINGS_ITEMS: u8 = 9;
pub const DRAWER_HIDDEN_Y: i16 = 128 << 4;
pub const DRAWER_OPEN_Y: i16 = 46 << 4;

pub const MODAL_VIEW: u8 = 1;
pub const MODAL_DENSITY: u8 = 2;
pub const MODAL_ANIM: u8 = 3;
pub const MODAL_TRANS: u8 = 4;
pub const MODAL_APP_ACTION: u8 = 5;

pub const ORD_PATH: &[u8] = b"/pref/app/home.ord";

pub const FLAG_SELECTED: u8 = 1 << 0;
pub const FLAG_CHEVRON: u8 = 1 << 1;
pub const FLAG_TOGGLE: u8 = 1 << 3;
pub const FLAG_TOGGLE_ON: u8 = 1 << 4;

pub const CFG_PATH: &[u8] = b"/pref/app/home.cfg";
pub const CFG_FOURCC: [u8; 4] = *b"HOME";

pub const VIEW_NAMES: &[u8] = b"Icon Grid\0Kinetic List\0Focus\0";
pub const DENSITY_NAMES: &[u8] = b"3x2 Standard\04x2 Compact\02x2 Large\0";
pub const ANIM_NAMES: &[u8] = b"Spring Glide\0Fast Snap\0Subtle Bounce\0Off\0";
pub const TRANS_NAMES: &[u8] = b"Slide\0Bayer Dissolve\0Instant\0";

pub const ITEM_FLAG_RADIO: u8 = 1 << 0;
pub const BADGE_DOT_PULSE: u8 = 0xFE;
pub const BADGE_DOT: u8 = 0xFF;

pub const ICON_8_TORCH: [u8; 8] = [
    0x7E, 0xFF, 0x7E, 0x3C, 0x18, 0x18, 0x18, 0x00,
];
pub const ICON_16_TORCH: [u8; 32] = [
    0x00, 0x00, 0x31, 0x8C, 0x11, 0x88, 0x00, 0x00, 0x7F, 0xFE, 0xC0, 0x03, 0xFF, 0xFF, 0x7F, 0xFE,
    0x1F, 0xF8, 0x07, 0xE0, 0x06, 0x60, 0x07, 0xE0, 0x07, 0xE0, 0x07, 0xE0, 0x03, 0xC0, 0x00, 0x00,
];
pub const ICON_8_APPS: [u8; 8] = [
    0x30, 0x30, 0xFC, 0x3F, 0x3F, 0xFC, 0xCC, 0x00,
];
pub const ICON_16_APPS: [u8; 32] = [
    0x00, 0x00, 0x07, 0x80, 0x0F, 0xC0, 0x7F, 0xFC, 0x7F, 0xFC, 0x7F, 0xFF, 0x7F, 0xFF, 0x7F, 0xFF,
    0x7F, 0xFF, 0x7F, 0xFC, 0x78, 0x7C, 0x70, 0x3C, 0x78, 0x7C, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HomeConfig {
    pub fourcc: [u8; 4],
    pub version: u8,
    pub view_mode: u8,
    pub grid_density: u8, // 0=3x2, 1=4x2, 2=2x2
    pub anim_style: u8,   // 0=Spring, 1=Fast, 2=Bounce, 3=Off
    pub page_trans: u8,   // 0=Slide, 1=Bayer, 2=Instant
    pub live_badges: u8,
    pub icon_bob: u8,
    pub _pad: u8,
    pub crc32: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct HomeItem {
    pub title: [u8; 12],
    pub file: [u8; 24],
    pub dir_off: u16,
    pub icon_id: u8,
    pub has_i8: u8,
    pub has_i16: u8,
    pub flags: u8,
    pub badge: u8,
    pub _pad: u8,
    pub icon_8: [u8; 8],
    pub icon_16: [u8; 32],
}

#[repr(C)]
pub struct State {
    pub cfg: HomeConfig,
    pub sel: u16,
    pub top: u16,
    pub win_start: u16,
    pub total_apps: u16,
    pub last_page: u16,
    pub win_len: u8,
    pub active_view: u8,
    pub prev_view: u8,
    pub launched_from_hook: u8,
    pub show_nums: u8,
    pub show_labels: u8,
    pub nav_layout: u8,
    pub ui_anim: u8,
    pub pressed: u8,
    pub tick: u8,
    pub dirty_scan: u8,
    pub intro_prog: u8,
    pub drawer_open: u8,
    pub drawer_sel: u8,
    pub drawer_top: u8,
    pub set_sel: u8,
    pub set_scroll_y: i16,
    pub set_target_y: i16,
    pub list_scroll_y: i16,
    pub list_target_y: i16,
    pub held_key: u8,
    pub has_torch: u8,
    pub repeat_ms: u16,
    pub rf_active: u8,
    pub enc_streak: u8,
    pub enc_last_tick: u8,
    pub quick_hook_cnt: u8,
    pub hooks_loaded: u8,
    // Q4 fixed-point animation coordinates (16 sub-pixels per pixel)
    pub sel_x_q4: i16,
    pub sel_y_q4: i16,
    pub sel_w_q4: i16,
    pub page_slide_q4: i16,
    pub drawer_y_q4: i16,
    pub drawer_pill_q4: i16,
    pub quick_hooks: [KrxHookEntry; MAX_QUICK_HOOKS],
    pub items: [HomeItem; MAX_WIN],
}

#[inline(always)]
pub fn total_len(st: &State) -> u16 {
    st.total_apps + (st.has_torch as u16)
}

#[inline(always)]
pub fn item_at<'a>(st: &'a State, idx: u16) -> Option<&'a HomeItem> {
    if idx < st.total_apps
        && idx >= st.win_start
        && ((idx - st.win_start) as usize) < (st.win_len as usize)
    {
        Some(&st.items[(idx - st.win_start) as usize])
    } else {
        None
    }
}

#[inline(always)]
pub fn is_radio_item(st: &State, idx: u16) -> bool {
    item_at(st, idx).is_some_and(|it| (it.flags & ITEM_FLAG_RADIO) != 0)
}

#[inline(always)]
pub fn item_badge(st: &State, idx: u16, torch_on: bool) -> u8 {
    if st.cfg.live_badges == 0 {
        return 0;
    }
    if idx == st.total_apps {
        return if torch_on { BADGE_DOT_PULSE } else { 0 };
    }
    if let Some(it) = item_at(st, idx) {
        if it.badge != 0 {
            return it.badge;
        }
        if (it.flags & ITEM_FLAG_RADIO) != 0 && st.rf_active != 0 {
            return BADGE_DOT_PULSE;
        }
    }
    0
}

/// Format a numeric badge (`1..=99`) into `buf`, returning byte length (`1` or `2`).
/// When `compact` is true, values `> 9` render as `"9+"`.
#[inline(always)]
pub fn fmt_badge_num(val: u8, compact: bool, buf: &mut [u8; 2]) -> usize {
    if val <= 9 {
        buf[0] = b'0' + val;
        1
    } else if compact {
        buf[0] = b'9';
        buf[1] = b'+';
        2
    } else {
        let (t, o) = kern_sdk::div_rem_10_u16(val.min(99) as u16);
        buf[0] = b'0' + (t as u8);
        buf[1] = b'0' + o;
        2
    }
}

/// Draw a high-contrast monochrome notification pill or status dot perched at `(rx, ty)`
/// (top-right anchor) with a 1 px knockout halo so it pops cleanly on both light and
/// inverted-selected tiles.
#[inline(never)]
pub fn draw_corner_badge(
    api: &kern_sdk::KrxApiTable,
    rx: i16,
    ty: i16,
    badge: u8,
    inverted_bg: bool,
    tick: u8,
    compact: bool,
) {
    use kern_sdk::{ALIGN_CENTER, COLOR_CLEAR, COLOR_FILL, FONT_TOMTHUMB};
    if badge == 0 {
        return;
    }
    let pill = if inverted_bg { COLOR_CLEAR } else { COLOR_FILL };
    let halo = if inverted_bg { COLOR_FILL } else { COLOR_CLEAR };
    if badge >= BADGE_DOT_PULSE {
        // 5x5 knockout halo + 3x3 rounded dot (pulses gently for BADGE_DOT_PULSE)
        let x0 = rx - 4;
        api.fill_rect(x0, ty, 5, 5, halo);
        let pulse = badge == BADGE_DOT_PULSE && ((tick >> 3) & 1) != 0;
        if pulse {
            api.fill_rect(x0 + 1, ty + 2, 3, 1, pill);
            api.fill_rect(x0 + 2, ty + 1, 1, 3, pill);
        } else {
            api.fill_rect(x0 + 1, ty + 1, 3, 3, pill);
        }
        return;
    }
    let mut nbuf = [0u8; 2];
    let nlen = fmt_badge_num(badge, compact, &mut nbuf);
    let pw: i16 = if nlen == 1 { 7 } else { 11 };
    let px = rx - pw;
    // 1 px knockout halo around rounded 7px-tall pill
    api.fill_rect(px - 1, ty - 1, (pw + 2) as u8, 9, halo);
    api.fill_rect(px, ty, pw as u8, 7, pill);
    api.clear_corners(px, ty, pw as u8, 7);
    api.draw_text(
        px + (pw >> 1) + 1,
        ty + 6,
        subslice(&nbuf, 0, nlen),
        FONT_TOMTHUMB,
        halo,
        ALIGN_CENTER,
    );
}

#[inline(always)]
pub fn grid_cols(density: u8) -> u16 {
    match density {
        GRID_4X2 => 4,
        GRID_2X2 => 2,
        _ => 3,
    }
}

#[inline(always)]
pub fn grid_per_page(density: u8) -> u16 {
    grid_cols(density) << 1
}

#[inline(never)]
pub fn grid_page_of(idx: u16, density: u8) -> u16 {
    match density {
        GRID_4X2 => idx >> 3,
        GRID_2X2 => idx >> 2,
        _ => (((idx as u32) * 10_923) >> 16) as u16,
    }
}

#[inline(never)]
pub fn grid_tile_rect(st: &State, idx: u16) -> (i16, i16, i16) {
    let d = st.cfg.grid_density;
    let cols = grid_cols(d);
    let per_page = cols << 1;
    let total = total_len(st);
    let total_pages = grid_page_of(total + per_page - 1, d).max(1);
    let single = i16::from(total_pages == 1);
    let tile_h = 25 + single;
    let page = grid_page_of(idx, d);
    let rel = idx - page * per_page;
    let (col, row) = if rel >= cols {
        (rel - cols, 1i16)
    } else {
        (rel, 0i16)
    };
    let (x0, stride, w) = match d {
        GRID_4X2 => (2i16, 31i16, 30i16),
        GRID_2X2 => (3i16, 62i16, 60i16),
        _ => (2i16, 42i16, 40i16),
    };
    (
        x0 + (col as i16) * stride,
        8 + single + row * (tile_h + 1),
        w,
    )
}

#[inline(always)]
pub fn effective_anim(st: &State) -> u8 {
    if st.ui_anim == 0 || st.cfg.anim_style == 3 {
        0
    } else if st.cfg.anim_style == 1 || st.ui_anim == 1 {
        1
    } else {
        2
    }
}

#[inline(never)]
pub fn ease_q4(cur: i16, tgt: i16, anim: u8) -> i16 {
    if anim == 0 || cur == tgt {
        return tgt;
    }
    let diff = tgt - cur;
    let (shift, min_step) = if anim == 1 { (1, 14) } else { (1, 10) };
    let mut step = diff >> shift;
    if step.abs() < min_step {
        step = if diff > 0 { min_step } else { -min_step };
    }
    if diff.abs() <= step.abs() {
        tgt
    } else {
        cur + step
    }
}

#[inline(always)]
pub fn item_title<'a>(st: &'a State, idx: u16) -> &'a [u8] {
    if idx == st.total_apps {
        b"Torch"
    } else if let Some(it) = item_at(st, idx) {
        cstr(&it.title)
    } else {
        b"App"
    }
}

#[inline(always)]
pub fn item_icon_16<'a>(st: &'a State, idx: u16) -> &'a [u8; 32] {
    if idx == st.total_apps {
        &ICON_16_TORCH
    } else if let Some(it) = item_at(st, idx) {
        if it.has_i16 != 0 {
            return &it.icon_16;
        }
        &ICON_16_APPS
    } else {
        &ICON_16_APPS
    }
}

#[inline(always)]
pub fn copy_bytes(dst: &mut [u8], off: usize, src: &[u8]) -> usize {
    let cap = dst.len().saturating_sub(off);
    let n = src.len().min(cap);
    let mut i = 0;
    while i < n {
        unsafe { *dst.as_mut_ptr().add(off + i) = *src.as_ptr().add(i) };
        i += 1;
    }
    off + n
}

#[inline(always)]
pub fn cstr(buf: &[u8]) -> &[u8] {
    let mut n = 0;
    while n < buf.len() && unsafe { *buf.as_ptr().add(n) } != 0 {
        n += 1;
    }
    unsafe { core::slice::from_raw_parts(buf.as_ptr(), n) }
}

#[inline(always)]
pub fn subslice(buf: &[u8], off: usize, len: usize) -> &[u8] {
    let start = off.min(buf.len());
    let n = len.min(buf.len() - start);
    unsafe { core::slice::from_raw_parts(buf.as_ptr().add(start), n) }
}
