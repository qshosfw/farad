//! Shared State for `textinput.mod` (Full-Featured Multiline, Selection, Dialog, Tiny Font & Presets).
#![allow(dead_code, unused_imports)]

pub use kern_sdk::textinput::{
    FLAG_DIALOG, FLAG_DIGITS_ONLY, FLAG_SINGLE_LINE, FLAG_TINY_TEXT, FLAG_UPPER, HANDOFF_REQ,
    HANDOFF_RES,
};
pub use kern_sdk::util::{
    byte_at, call_paged, copy_bytes, draw_key_badge, draw_key_badge_box, draw_key_badge_right,
    fill_bytes, set_byte, set_status_title as set_title, subslice,
};

pub const PAGE_RENDER: u8 = 0;
pub const PAGE_DICT: u8 = 1;
pub const PAGE_GUIDE: u8 = 2;
pub const PAGE_CHROME: u8 = 3;
pub const PAGE_IPC: u8 = 4;

pub const MODAL_TOOLS: u8 = 1;
pub const MODAL_PRESETS: u8 = 2;

pub const MODE_ABC_TITLE: u8 = 0; // Abc
pub const MODE_UPPER: u8 = 1; // ABC
pub const MODE_LOWER: u8 = 2; // abc
pub const MODE_DIGITS: u8 = 3; // 123
pub const MODE_SYM: u8 = 4; // Sym

pub const DIALOG_ANIM_MAX: i16 = 32;
pub const MAX_TEXT: usize = 128;

#[repr(C, align(4))]
pub struct TextState {
    pub buf: [u8; MAX_TEXT],
    pub tap_ms: u16,
    pub exit_hold_ms: u16,
    pub cur_rep_ms: u16,
    pub dialog_open: i16,
    pub cur_dir: i8,
    pub len: u8,
    pub max_len: u8,
    pub cursor: u8,
    pub sel_anchor: u8, // 0xFF = no active selection
    pub mode: u8,
    pub multiline: u8,
    pub show_grid: u8,
    pub exit_pressed: u8,
    pub req_tag: u8,
    pub req_flags: u8,
    pub ret_len: u8,
    pub pick_idx: u8,
    pub tap_key: u8, // 0 = idle, 1..=10 = digit key 0..9 + 1
    pub tap_idx: u8,
    pub blink_ticks: u8,
    pub sug_word_start: u8,
    pub sug_len: u8,
    pub scroll_row: u8,
    pub title_len: u8,
    pub sug_buf: [u8; 16],
    pub title: [u8; 16],
    pub ret_path: [u8; 32],
    pub io_scratch: [u8; 192],
}

impl TextState {
    pub const fn new() -> Self {
        Self {
            buf: [0; MAX_TEXT],
            tap_ms: 0,
            exit_hold_ms: 0,
            cur_rep_ms: 0,
            dialog_open: DIALOG_ANIM_MAX,
            cur_dir: 0,
            len: 0,
            max_len: 120,
            cursor: 0,
            sel_anchor: 0xFF,
            mode: MODE_ABC_TITLE,
            multiline: 1,
            show_grid: 0,
            exit_pressed: 0,
            req_tag: 0,
            req_flags: 0,
            ret_len: 0,
            pick_idx: 0,
            tap_key: 0,
            tap_idx: 0,
            blink_ticks: 0,
            sug_word_start: 0,
            sug_len: 0,
            scroll_row: 0,
            title_len: 0,
            sug_buf: [0; 16],
            title: [0; 16],
            ret_path: [0; 32],
            io_scratch: [0; 192],
        }
    }

    #[inline(always)]
    pub fn is_dialog(&self) -> bool {
        (self.req_flags & FLAG_DIALOG) != 0
    }

    #[inline(always)]
    pub fn is_tiny(&self) -> bool {
        (self.req_flags & FLAG_TINY_TEXT) != 0
    }

    #[inline(always)]
    pub fn dialog_sheet_h(&self) -> u8 {
        if self.multiline != 0 { 52 } else { 46 }
    }

    #[inline(always)]
    pub fn dialog_sheet_y(&self) -> i16 {
        let h = self.dialog_sheet_h() as i16;
        (64 - h + ((h * (DIALOG_ANIM_MAX - self.dialog_open)) >> 5)).min(64)
    }
}

/// Format an unsigned byte in decimal into `buf[pos..]`, returning the new offset.
#[inline]
pub fn push_u8_dec(buf: &mut [u8], mut pos: usize, mut v: u8) -> usize {
    if v >= 100 {
        let mut d = b'0';
        while v >= 100 {
            v -= 100;
            d += 1;
        }
        set_byte(buf, pos, d);
        pos += 1;
        let mut t = b'0';
        while v >= 10 {
            v -= 10;
            t += 1;
        }
        set_byte(buf, pos, t);
        pos += 1;
    } else if v >= 10 {
        let mut t = b'0';
        while v >= 10 {
            v -= 10;
            t += 1;
        }
        set_byte(buf, pos, t);
        pos += 1;
    }
    set_byte(buf, pos, b'0' + v);
    pos + 1
}

/// Canonical T9 multi-tap keymaps (`0..=9`), zero-reloc packed tables.
#[inline(always)]
pub fn key_chars(digit: u8, mode: u8) -> &'static [u8] {
    let d = digit.min(9);
    if mode == MODE_DIGITS {
        kern_sdk::nth_packed_slice(b"0\01\02\03\04\05\06\07\08\09\0", d)
    } else if mode == MODE_SYM {
        kern_sdk::nth_packed_slice(
            b" \n\0.,?!-/\0@#:;_\0+=()[]\0$%&*^\0<>~|\\\0'\"`\00123\04567\089\0",
            d,
        )
    } else {
        kern_sdk::nth_packed_slice(
            b" 0\n\0.,-_/1?!@\0abc2\0def3\0ghi4\0jkl5\0mno6\0pqrs7\0tuv8\0wxyz9\0",
            d,
        )
    }
}
