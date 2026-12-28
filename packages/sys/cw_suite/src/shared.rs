//! Shared `#[repr(C, align(4))]` state for P1 v2 `cw_suite.mod`.
#![allow(dead_code)]

use kern_sdk::nav::KeyRepeat;

pub const CFG_PATH: &[u8] = b"/pref/app/cw.cfg";

pub const PAGE_HUD: u8 = 0;
pub const PAGE_CFG: u8 = 1;
pub const PAGE_KEYER: u8 = 2;

pub const VIEW_HUD: u8 = 0;
pub const VIEW_CFG: u8 = 1;

pub const KEYER_STRAIGHT: u8 = 0;
pub const KEYER_IAMBIC_A: u8 = 1;
pub const KEYER_IAMBIC_B: u8 = 2;
pub const KEYER_ULTIMATIC: u8 = 3;
pub const KEYER_BUG: u8 = 4;

pub const TX_CARRIER: u8 = 0;
pub const TX_TONE_FM: u8 = 1;
pub const TX_FSK: u8 = 2;
pub const TX_PRACTICE: u8 = 3;

pub const CFG_COUNT: u8 = 8;

/// Standard binary-tree Morse lookup (index 1 = root, left = dit `i*2`, right = dah `i*2+1`).
pub const MORSE_TREE: [u8; 64] = *b"\
  ETIANMSURWDKGOHV\
F?L?PJBXCYZQ??54\
?3???2??+????16=\
/?????7???8?90??";

pub const MACROS: &[u8] = b"CQ CQ DE FARAD K\0DE FARAD\0UR 5NN 5NN K\073 TU SK\0QRZ?\0CQ FARAD BCN\0";

#[repr(C, align(4))]
pub struct CwState {
    // Persistent config (8 bytes):
    // [0]=keyer(0..4), [1]=wpm(5..45), [2]=pitch_idx(0..10 => 400+i*50Hz),
    // [3]=tx_mode(0..3), [4]=usb_pad(0=Auto,1=Rev,2=Off), [5]=qsk_idx(0..3),
    // [6]=rx_dec(0=Off,1=On), [7]=beacon_idx(0=Off,1=5s,2=15s,3=30s)
    pub cfg: [u8; 8],
    pub view: u8,
    pub sel: u8,
    pub top: u8,
    pub editing: u8,
    pub rep: KeyRepeat,

    // Live TX keyer & macro state
    pub key_down: u8,
    pub rf_tx_on: u8,
    pub pad_dit: u8,
    pub pad_dah: u8,
    pub last_elem: u8,   // 0=none, 1=dit, 2=dah
    pub mem_elem: u8,    // Iambic memory
    pub elem_ms: u16,
    pub qsk_ms: u16,
    pub beacon_ms: u16,
    pub macro_idx: u8,   // 0xFF = idle
    pub macro_pos: u8,
    pub macro_bits: u8,  // shift register for current char (MSB-first, sentinel 1)
    pub usb_busy: u8,    // 1 = USB CDC/RigWire owns PA11/PA12, 0 = safe for paddle

    // Adaptive CW RX decoder state (f4hwn RSSI EMA + hysteresis + adaptive dot)
    pub rx_noise_q8: i32,
    pub rx_dot_ms: u16,
    pub rx_state_ms: u16,
    pub rx_mark: u8,
    pub rx_tree: u8,
    pub rx_rssi: i8,
    pub rx_sig_bar: u8,

    // Scrolling TX & RX display lines (20 chars each)
    pub tx_line: [u8; 20],
    pub rx_line: [u8; 20],
    pub base_freq_hz: u32,
    pub op_arg: u16,
}

impl CwState {
    #[inline(always)]
    pub fn unit_ms(&self) -> u16 {
        let w = self.cfg[1].clamp(5, 45) as u16;
        // 1200 / wpm (integer, no division needed via compact table or udivmod)
        match w {
            5..=7 => 200,
            8..=10 => 130,
            11..=13 => 100,
            14..=16 => 80,
            17..=19 => 67,
            20..=23 => 55,
            24..=27 => 46,
            28..=32 => 40,
            33..=38 => 33,
            _ => 28,
        }
    }

    #[inline(always)]
    pub fn pitch_hz(&self) -> u16 {
        400 + (self.cfg[2].min(10) as u16) * 50
    }
}

#[inline(always)]
pub fn push_line(line: &mut [u8; 20], ch: u8) {
    let mut i = 0usize;
    while i < 19 {
        line[i] = line[i + 1];
        i += 1;
    }
    line[19] = ch;
}
