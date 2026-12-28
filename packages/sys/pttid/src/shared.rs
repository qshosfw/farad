//! Shared `#[repr(C, align(4))]` state for P1 v2 `pttid.mod` (SelCall, PTT-ID & Roger Ringtones).
#![allow(dead_code)]

use kern_sdk::nav::KeyRepeat;

pub const CFG_PATH: &[u8] = b"/pref/app/pttid.cfg";
pub const PAGE_TONE: u8 = 0;

#[repr(C, align(4))]
pub struct PttState {
    // cfg: [0]=ptt_mode(0..3), [1]=selcall_std(0..6), [2]=roger_idx(0..8),
    //      [3]=side_beep(0..1), [4]=dur_idx(0..3), [5]=id_idx(0..4)
    pub cfg: [u8; 6],
    pub sel: u8,
    pub top: u8,
    pub editing: u8,
    pub rep: KeyRepeat,

    // Non-blocking tone sequencer (0 = idle, 1 = SelCall, 2 = Roger/Ringtone)
    pub seq_kind: u8,
    pub seq_step: u8,
    pub seq_rem_ms: u16,
    pub seq_dt: u16,
}
