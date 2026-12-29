//! P1 v2 Block 6 (`PAGE_LIST`): Native Farad Settings-Grade 4-Row Kinetic Memories List.
//!
//! Uses official `api.draw_menu_item` (13 px pitch, 4 rows, rounded selection capsule,
//! `FONT_MUMATRIX` titles, right-aligned non-redundant freq/metadata, official `sys_icons.icn`
//! icons + live `.icn` kit overlay when customized, and `api.draw_scrollbar`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    COLOR_CLEAR, COLOR_FILL, COLOR_INVERT, KrxApiTable, krx_entry, nth_packed_slice,
};
use shared::*;

#[inline(never)]
fn push_b(dst: *mut u8, p: &mut usize, cap: usize, src: &[u8]) {
    let mut i = 0usize;
    while i < src.len() && *p < cap {
        unsafe { *dst.add(*p) = src[i]; }
        *p += 1;
        i += 1;
    }
}

#[inline(never)]
fn fmt_right_meta(api: &KrxApiTable, rec: &ChannelRec, has_name: bool, out: *mut u8) -> usize {
    let mut p = 0usize;
    let is_split = rec.tx_frequency_hz != 0 && rec.tx_frequency_hz != rec.rx_frequency_hz;
    if has_name {
        let mut fb_u = core::mem::MaybeUninit::<[u8; 7]>::uninit();
        let fb = unsafe { &mut *fb_u.as_mut_ptr() };
        fmt_freq(api, rec.rx_frequency_hz, fb);
        let mut s = 0usize;
        while s < 3 && fb[s] == b' ' { s += 1; }
        push_b(out, &mut p, 12, &fb[s..7]);
    } else {
        push_b(out, &mut p, 12, nth_packed_slice(MOD_NAMES, rec.modulation));
    }
    if is_split {
        push_b(out, &mut p, 12, if rec.tx_frequency_hz > rec.rx_frequency_hz { b"+" } else { b"-" });
    }
    if !has_name {
        let pwr: &[u8] = if rec.power_mw >= 4000 { b" 5W" } else if rec.power_mw >= 1500 { b" 2W" } else { b" .5W" };
        push_b(out, &mut p, 12, pwr);
    }
    p
}

fn entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };

    if st.view_total == 0 {
        queue_blk(st, PAGE_LIST_HUD, CMD_RENDER, 0);
        return 1;
    }

    let first_row = api.udivmod(st.cur_y.max(0) as u32, 13) as u16;
    let direct = st.filter == FILTER_ALL && st.search_len == 0;
    let mut rec_u: core::mem::MaybeUninit<ChannelRec> = core::mem::MaybeUninit::uninit();
    let mut matched = if direct { first_row } else { 0u16 };
    let mut phys = if direct { first_row } else { 0u16 };
    let mut drawn = 0u16;
    st.modal_len = 0;

    while phys < st.ch_total && drawn < 5 {
        let raw = unsafe { core::slice::from_raw_parts_mut(rec_u.as_mut_ptr() as *mut u8, 64) };
        if api.read_file_at(CH_PATH, 16u32 + ((phys as u32) << 6), raw) == 64 {
            let rec = unsafe { &*rec_u.as_ptr() };
            if direct || rec_matches(api, rec, st) {
                if matched >= first_row {
                    let y = 10 + (matched as i16) * 13 - st.cur_y;
                    let is_sel = matched == st.sel;
                    if is_sel {
                        let dst = &mut st.cur as *mut ChannelRec as *mut u32;
                        let src = rec_u.as_ptr() as *const u32;
                        let mut w = 0usize;
                        while w < 16 { unsafe { *dst.add(w) = *src.add(w); } w += 1; }
                        st.cur_phys = phys;
                    }
                    if y >= -2 && y < 64 {
                        let nl = name_len(&rec.name);
                        let mut fb_u = core::mem::MaybeUninit::<[u8; 7]>::uninit();
                        let title: &[u8] = if nl > 0 {
                            &rec.name[..nl.min(12)]
                        } else {
                            let fb = unsafe { &mut *fb_u.as_mut_ptr() };
                            fmt_freq(api, rec.rx_frequency_hz, fb);
                            let mut s = 0usize;
                            while s < 3 && fb[s] == b' ' { s += 1; }
                            &fb[s..7]
                        };

                        let mut vbuf_u = core::mem::MaybeUninit::<[u8; 12]>::uninit();
                        let vp = vbuf_u.as_mut_ptr() as *mut u8;
                        let vlen = fmt_right_meta(api, rec, nl > 0, vp);
                        let code: u8 = if y >= 7 && y + 10 <= 64 {
                            if has_kit_tag(rec) {
                                0x80 | (rec.user_tag[4] & 0x7F)
                            } else if has_user_tag(rec) && rec_icon_raw(rec) != 0 {
                                rec_icon_raw(rec) & 15
                            } else if rec_is_fav(rec) {
                                5
                            } else if rec.tx_frequency_hz != 0 && rec.tx_frequency_hz != rec.rx_frequency_hz {
                                1
                            } else {
                                0
                            }
                        } else {
                            0
                        };
                        api.draw_menu_item(
                            y,
                            title,
                            unsafe { core::slice::from_raw_parts(vp, vlen) },
                            if code != 0 { 0xFE } else { kern_sdk::icon::CH },
                            u8::from(is_sel),
                        );

                        if code != 0 && st.modal_len < 5 {
                            let base = (st.modal_len as usize) * 3;
                            st.modal_buf[base] = y as u8;
                            st.modal_buf[base + 1] = u8::from(is_sel);
                            st.modal_buf[base + 2] = code;
                            st.modal_len += 1;
                        }
                    }
                    drawn += 1;
                }
                matched += 1;
            }
        }
        phys += 1;
    }

    queue_blk(st, PAGE_LIST_HUD, CMD_RENDER, 1);
    1
}

krx_entry!(entry);
