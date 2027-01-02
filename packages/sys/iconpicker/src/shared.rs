//! Shared state for `iconpicker.mod` (`os.iconpicker`).
#![allow(dead_code)]

pub const COLS: u8 = 5;
pub const ROWS: u8 = 3;
pub const PER_PAGE: u8 = COLS * ROWS; // 15 glyphs per page

#[repr(C, align(4))]
pub struct PickerState {
    pub tag: u8,
    pub base_id: u8,
    pub count: u8,
    pub sel: u8,
    pub pack_len: u8,
    pub ret_len: u8,
    pub exit_armed: u8,
    pub _pad: u8,
    pub rep: kern_sdk::nav::KeyRepeat,
    pub pack_path: [u8; 40],
    pub ret_path: [u8; 32],
}
