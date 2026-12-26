//! P1 v2 Block 15 (`PAGE_OLAFI_FONTS`): Extended `13x16` Digit Font Bank
//! (`Slashed`, `Heavy`, `Terminus`, `Rounded`, `7-Seg`) — 0 B resident RAM, paged on switch.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, util::copy_bytes};
use shared::*;

const SLASHED_12X14: &[u8; 240] = include_bytes!("../assets/slashed_13x16.bin");
const HEAVY_12X14: &[u8; 240] = include_bytes!("../assets/heavy_13x16.bin");
const TERM_A: &[u8; 120] = include_bytes!("../assets/olafi_term_13x16_a.bin");
const TERM_B: &[u8; 120] = include_bytes!("../assets/olafi_term_13x16_b.bin");
const ROUND_A: &[u8; 120] = include_bytes!("../assets/olafi_alt_13x16_a.bin");
const ROUND_B: &[u8; 120] = include_bytes!("../assets/olafi_alt_13x16_b.bin");
const SEG7_A: &[u8; 120] = include_bytes!("../assets/olafi_7seg_13x16_a.bin");
const SEG7_B: &[u8; 120] = include_bytes!("../assets/olafi_7seg_13x16_b.bin");

#[inline(never)]
fn load_pair(dst: &mut [u8; 286], a: &[u8], b: &[u8]) {
    let _ = copy_bytes(dst, 0, a);
    let _ = copy_bytes(dst, 120, b);
}

fn entry(cmd: u32, _api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    let fid = cmd as u8;
    match fid {
        FONT_SLASHED => { let _ = copy_bytes(&mut st.hero_digits, 0, SLASHED_12X14); }
        FONT_HEAVY => { let _ = copy_bytes(&mut st.hero_digits, 0, HEAVY_12X14); }
        FONT_TERMINUS => load_pair(&mut st.hero_digits, TERM_A, TERM_B),
        FONT_ROUNDED => load_pair(&mut st.hero_digits, ROUND_A, ROUND_B),
        _ => load_pair(&mut st.hero_digits, SEG7_A, SEG7_B),
    }
    st.hero_w = 12;
    st.hero_h = if fid == FONT_7SEG { 15 } else { 14 };
    st.hero_stride = 24;
    st.hero_fmt = 0;
    st.loaded_font_id = fid;
    1
}

krx_entry!(entry);
