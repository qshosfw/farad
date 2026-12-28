//! Shared `#[repr(C, align(4))]` state for P1 v2 `pttid.mod` (SelCall, PTT-ID & Roger Ringtones).
#![allow(dead_code)]

use kern_sdk::nav::KeyRepeat;

pub const CFG_PATH: &[u8] = b"/pref/app/pttid.cfg";
pub const PAGE_TONE: u8 = 0;
pub const PAGE_ROGER_FS: u8 = 1;

// 12 Iconic Roger Beep & Ringtone melodies: (freq_hz, dur_ms); dur==0 terminates each melody
const ROGER_OFF: [u8; 13] = [0, 0, 3, 6, 12, 16, 19, 26, 29, 34, 38, 42, 48];
const ROGER_SEQ: [(u16, u16); 52] = [
    (500, 60), (700, 60), (0, 0),
    (1540, 75), (1310, 75), (0, 0),
    (910, 45), (0, 25), (910, 45), (0, 25), (910, 65), (0, 0),
    (430, 60), (870, 60), (1740, 65), (0, 0),
    (1120, 120), (860, 160), (0, 0),
    (800, 55), (2200, 55), (890, 55), (1540, 55), (1300, 55), (1070, 65), (0, 0),
    (2525, 110), (2475, 140), (0, 0),
    (2000, 55), (2200, 55), (2000, 55), (2200, 55), (0, 0),
    (1190, 55), (990, 55), (510, 75), (0, 0),
    (1568, 20), (0, 10), (2093, 25), (0, 0),
    (1318, 90), (1568, 90), (0, 40), (1318, 90), (1568, 120), (0, 0),
    (880, 70), (1175, 70), (1760, 110), (0, 0),
];

#[inline(never)]
pub fn roger_note(preset: u8, step: u8) -> (u16, u16) {
    let base = ROGER_OFF[(preset.clamp(1, 12)) as usize] as usize;
    let idx = base + (step as usize);
    if idx < ROGER_SEQ.len() { ROGER_SEQ[idx] } else { (0, 0) }
}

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
