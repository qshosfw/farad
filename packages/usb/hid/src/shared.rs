//! Shared State for `usb_hid.mod` — Full 5-in-1 Composite USB 2.0 HID Engine
//! (6KRO Keyboard + Host LEDs, Consumer Media, Smooth Mouse + Wheel/AC Pan,
//!  System Control, Gamepad, Callable `HOOK` IPC Surface, TX Ring, Simultaneous CDC).
#![allow(dead_code, unused_imports)]

pub use kern_sdk::util::{
    byte_at, call_paged, copy_bytes, draw_key_badge, draw_key_badge_right, fill_bytes, push_u16_dec,
    set_byte, set_status_title, subslice,
};
use kern_sdk::types::KrxUsbExt;

pub const MODE_MOUSE: u8 = 0;
pub const MODE_MEDIA: u8 = 1;
pub const MODE_MACRO: u8 = 2;
pub const MODE_BRIDGE: u8 = 3;
pub const MODE_PAD: u8 = 4;
pub const MODE_COUNT: u8 = 5;

pub const GEAR_SLOW: u8 = 0;
pub const GEAR_NORM: u8 = 1;
pub const GEAR_FAST: u8 = 2;

pub const TAP_GRACE_MS: u16 = 75;
pub const SCROLL_REPEAT_MS: u16 = 80;

pub const MAX_MACROS: usize = 8;
pub const MACRO_LEN: usize = 32;

/// Power-of-two TX ring for zero-drop ordered HID reports across EP4 IN (`0x84`).
pub const TX_RING_CAP: usize = 8;
pub const TX_RING_MASK: usize = TX_RING_CAP - 1;
pub const TX_SLOT_LEN: usize = 10;

/// Composite descriptor lengths (CDC IF 0+1 + HID IF 2 w/ EP4 IN + EP5 OUT).
pub const CFG_DESC_LEN: usize = 107;
pub const REP_DESC_LEN: usize = 229;

/// Callable `HOOK` IDs (`fnv1a_32`).
pub const HOOK_OPEN: u32 = 0x7D06_9AA4;
pub const HOOK_KBD: u32 = 0x4607_C32B;
pub const HOOK_MOUSE: u32 = 0x7C39_E247;
pub const HOOK_MEDIA: u32 = 0x769B_B488;
pub const HOOK_SYS: u32 = 0xB184_6E75;
pub const HOOK_PAD: u32 = 0xD151_153F;
pub const HOOK_REPORT: u32 = 0x4673_AD26;
pub const HOOK_TYPE: u32 = 0x24CD_876C;
pub const HOOK_MACRO: u32 = 0x132D_2960;
pub const HOOK_STOP: u32 = 0xC7D8_1B4C;

/// Dedicated `ipc_handoff` slots for callable `usb.hid.*` hook payloads and T9 macro editing.
pub const HANDOFF_HID_CMD: u8 = 0x1A;
pub const HANDOFF_EDIT_SLOT: u8 = 0x1B;

/// `os.textinput` T9 session tags.
pub const TAG_T9_TYPE: u8 = 0x51;
pub const TAG_T9_EDIT: u8 = 0x52;

/// `page_macro.rs` / `page_modes.rs` / `page_keys.rs` command codes.
pub const PCMD_INIT: u8 = 0;
pub const PCMD_MEDIA: u8 = 1;
pub const PCMD_BRIDGE: u8 = 2;
pub const PCMD_MACRO: u8 = 3;
pub const PCMD_PAD: u8 = 4;
pub const PCMD_IPC: u8 = 5;
pub const PCMD_NEXT_STEP: u8 = 6;
pub const PCMD_T9_TYPE: u8 = 7;
pub const PCMD_T9_EDIT: u8 = 8;

/// Returned in bit 31 by `page_keys.rs` when the next macro token is a non-blocking delay (ms).
pub const STEP_DELAY_FLAG: u32 = 1 << 31;

#[inline(never)]
pub fn ring_push(st: &mut HidState, data: &[u8]) -> bool {
    let head = st.tx_head;
    let next = head.wrapping_add(1) & (TX_RING_MASK as u8);
    if next == st.tx_tail || data.is_empty() || data.len() > TX_SLOT_LEN {
        return false;
    }
    let slot = unsafe { st.tx_ring.get_unchecked_mut(head as usize) };
    let _ = copy_bytes(slot, 0, data);
    unsafe { *st.tx_len.get_unchecked_mut(head as usize) = data.len() as u8 };
    st.tx_head = next;
    true
}

#[repr(C, align(4))]
pub struct HidState {
    pub ext: KrxUsbExt,
    pub cfg: [u8; CFG_DESC_LEN],
    pub rep: [u8; REP_DESC_LEN],
    pub held_mask: u32,
    pub move_ms: u16,
    pub scroll_ms: u16,
    pub sub_x: i16,
    pub sub_y: i16,
    pub pend_dx: i16,
    pub pend_dy: i16,
    pub pend_wh: i8,
    pub pend_pan: i8,
    pub mouse_btn: u8,
    pub btn_sent: u8,
    pub speed_gear: u8,
    pub mode: u8,
    pub macro_sel: u8,
    pub macro_count: u8,
    pub custom_macros: u8,
    pub typing: u8,
    pub type_pos: u8,
    pub type_release: u8,
    pub type_wait_ms: u16,
    pub anim_phase: u8,
    pub dir_flash: u8,
    pub last_dir: u8, // bit0=L, bit1=R, bit2=U, bit3=D, bit4=SCR
    pub host_leds: u8, // bit0=Num, bit1=Caps, bit2=Scroll, bit3=Compose, bit4=Kana
    pub last_media: u16,
    pub last_sys: u8,
    pub last_kbd0: u8,
    pub ipc_hook: u32,
    pub tx_head: u8,
    pub tx_tail: u8,
    pub tx_len: [u8; TX_RING_CAP],
    pub tx_ring: [[u8; TX_SLOT_LEN]; TX_RING_CAP],
    pub tx_count: u16,
    pub macros: [[u8; MACRO_LEN]; MAX_MACROS],
    pub type_buf: [u8; MACRO_LEN],
    pub fmt: [u8; 20],
}
