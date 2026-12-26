//! P1 v2 Block 11 (`PAGE_FONTS`): Verified Big-Digit Font Pre-Warmer
//! (`Modern 13x14` default, `Bold 12x14`, `Narrow 11x16`, `Compact 10x11`)
//! + External `/user/fonts/*.dgt` (`DGT1`) Plugin Font Loader.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, util::copy_bytes};
use shared::*;

static MODERN_13X14: &[u8; 260] = include_bytes!("../assets/modern_13x16.bin");
static BOLD_12X14: &[u8; 240] = include_bytes!("../assets/modern_11x14.bin");
static NARROW_12X14: &[u8; 240] = include_bytes!("../assets/narrow_11x16.bin");
static COMPACT_11X11: &[u8; 220] = include_bytes!("../assets/compact_10x11.bin");
static SMALL_7X8: &[u8; 77] = include_bytes!("../assets/delta_7x8.bin");

#[inline(never)]
fn set_font(st: &mut VfoState, data: &[u8], w: u8, h: u8, fid: u8) {
    let _ = copy_bytes(&mut st.hero_digits, 0, data);
    st.hero_w = w;
    st.hero_h = h;
    st.hero_stride = w << 1;
    st.hero_fmt = 0;
    st.loaded_font_id = fid;
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    if cmd == 1 {
        st.cfg.flags ^= CFG_FLAG_HALO;
        queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
        return 1;
    }
    if cmd == 2 {
        st.cfg.digit_font_id = st.op_arg;
        queue_blk(st, PAGE_STORAGE, CMD_STO_SAVE_CFG, 0);
    }
    let fid = st.cfg.digit_font_id;
    if st.loaded_font_id == fid && st.hero_w > 0 {
        return 1;
    }
    if st.has_small_digits == 0 {
        let _ = copy_bytes(&mut st.small_digits, 0, SMALL_7X8);
        st.has_small_digits = 1;
    }
    if fid == 0x80 && st.cfg.digit_font_file[0] != 0 {
        let mut path = [0u8; 32];
        let mut p = copy_bytes(&mut path, 0, b"/user/fonts/");
        let mut i = 0usize;
        while i < 16 && st.cfg.digit_font_file[i] != 0 && p < 28 {
            path[p] = st.cfg.digit_font_file[i];
            p += 1;
            i += 1;
        }
        p = copy_bytes(&mut path, p, b".dgt");
        let mut dh = [0u8; 16];
        if api.read_file_at(&path[..p], 0, &mut dh) == 16
            && dh[0] == b'D'
            && dh[1] == b'G'
            && dh[2] == b'T'
            && dh[3] == b'1'
        {
            let stride = dh[8].min(26);
            let bytes = (stride as usize) * (dh[10].min(11) as usize);
            if bytes > 0
                && bytes <= 286
                && api.read_file_at(&path[..p], 16, &mut st.hero_digits[..bytes]) == bytes
            {
                st.hero_w = dh[6];
                st.hero_h = dh[7];
                st.hero_stride = stride;
                st.hero_fmt = dh[9];
                st.loaded_font_id = fid;
                return 1;
            }
        }
    }
    match fid {
        FONT_CLASSIC => set_font(st, BOLD_12X14, 12, 14, fid),
        FONT_NARROW => set_font(st, NARROW_12X14, 12, 14, fid),
        FONT_COMPACT => set_font(st, COMPACT_11X11, 11, 11, fid),
        FONT_SLASHED | FONT_HEAVY | FONT_TERMINUS | FONT_ROUNDED | FONT_7SEG => {
            queue_blk(st, PAGE_OLAFI_FONTS, fid, 0);
        }
        _ => set_font(st, MODERN_13X14, 13, 12, FONT_MODERN),
    }
    1
}

krx_entry!(entry);
