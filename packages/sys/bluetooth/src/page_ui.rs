//! P1 v2 Block 0 (`page_ui`): Platform- & Protocol-Agnostic Settings Renderer (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, icon, krx_entry, nth_packed_slice,
    util::draw_key_badge_right,
};
use shared::*;

// 0..7: Main, 7..14: Connection, 14..20: Services, 20..26: About
const ALL_LABELS: &[u8] = b"\
Bluetooth\0Status\0Device Name\0Discoverable\0Connection\0Services\0About\0\
Status\0Advertise\0Auto-Enable\0Link Mode\0TX Power\0Auto-Sleep\0Flow Control\0\
Capability\0Audio Link\0Data Bridge\0Remote Control\0Time & Pos\0Update Mode\0\
Hardware\0Firmware\0BT Address\0Radio ID\0Traffic\0Clear Stats\0";

// 0..6: Link States, 6..9: Mode, 9..13: Power, 13..17: Sleep, 17..21: Audio, 21..23: Cap, 23..25: Hw, 25..28: Misc
const VALS: &[u8] = b"\
Off\0Starting\0Discoverable\0Connected\0Hidden\0Update Mode\0\
Auto\0Native\0Legacy\0\
Low\0Medium\0High\0Max\0\
Off\05m\015m\030m\0\
Off\0ADPCM\0Raw PCM\0u-Law\0\
Standard\0Enhanced\0\
Bluetooth 5.4\0Enhanced BT\0\
Now\0Pending\0Clear\0";

#[inline(never)]
fn val_str(idx: u8) -> &'static [u8] {
    nth_packed_slice(VALS, idx)
}

#[inline(never)]
fn link_status_idx(st: &BtState) -> u8 {
    if (st.cfg_flags & CFG_UPDATE_HOLD) != 0 && st.powered != 0 {
        5
    } else if st.link_state == LINK_ADVERTISING && (st.cfg_flags & CFG_DISCOVERABLE) == 0 {
        4
    } else {
        st.link_state & 3
    }
}

#[inline(never)]
fn fmt_mac<'a>(mac: &[u8; 6], out: &'a mut [u8; 24]) -> &'a [u8] {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut i = 0usize;
    let mut p = 0usize;
    while i < 6 {
        if i > 0 {
            set_byte(out, p, b':');
            p += 1;
        }
        let b = byte_at(mac, i);
        set_byte(out, p, byte_at(HEX, (b >> 4) as usize));
        set_byte(out, p + 1, byte_at(HEX, (b & 0x0F) as usize));
        p += 2;
        i += 1;
    }
    subslice(out, 0, p)
}

#[inline(never)]
fn fmt_traffic<'a>(rx: u16, tx: u16, out: &'a mut [u8; 24]) -> &'a [u8] {
    let p = copy_bytes(out, 0, b"R");
    let p = push_u16_dec(out, p, rx, 0);
    let p = copy_bytes(out, p, b" T");
    let p = push_u16_dec(out, p, tx, 0);
    subslice(out, 0, p)
}

#[inline(always)]
fn toggle_flags(on: bool) -> u8 {
    FLAG_TOGGLE | if on { FLAG_TOGGLE_ON } else { 0 }
}

fn page_entry(_cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut BtState) };
    if st.has_bt == 0 {
        api.draw_icon(60, 16, icon::BLUETOOTH, COLOR_FILL);
        api.draw_text(64, 33, b"No Bluetooth", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        api.draw_text(64, 43, b"Not fitted", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        draw_key_badge_right(api, 126, 55, b"EXIT", b"Back");
        return 0;
    }

    let rows = view_row_count(st.view);
    let lbl_base: u8 = if st.view == VIEW_MAIN {
        0
    } else if st.view == VIEW_CONN {
        7
    } else if st.view == VIEW_SERVICES {
        14
    } else {
        20
    };
    let sy = st.cur_y;
    let sel = st.sel;
    let anim = st.anim_tick;
    let mut row = 0u8;
    while row < rows {
        let y = ROW_START_Y + (row as i16) * ROW_STEP_Y - sy;
        if y > -ROW_STEP_Y && y < 64 {
            let mut flags = u8::from(row == sel);
            let val: &[u8] = match st.view {
                VIEW_MAIN => match row {
                    0 => {
                        flags |= toggle_flags(st.powered != 0);
                        b""
                    }
                    1 => val_str(link_status_idx(st)),
                    2 => {
                        flags |= FLAG_CHEVRON;
                        subslice(&st.name, 0, (st.name_len as usize).min(20))
                    }
                    3 => {
                        flags |= toggle_flags((st.cfg_flags & CFG_DISCOVERABLE) != 0);
                        b""
                    }
                    4 | 6 => {
                        flags |= FLAG_CHEVRON;
                        b""
                    }
                    _ => {
                        flags |= FLAG_CHEVRON;
                        val_str(21 + (st.cap_enhanced & 1))
                    }
                },
                VIEW_CONN => {
                    if row == 0 {
                        val_str(link_status_idx(st))
                    } else if row == 1 {
                        flags |= FLAG_CHEVRON;
                        val_str(25)
                    } else if row == 2 || row == 6 {
                        let m = if row == 2 { CFG_AUTO_ENABLE } else { CFG_FLOW_CTL };
                        flags |= toggle_flags((st.cfg_flags & m) != 0);
                        b""
                    } else {
                        let base = if row == 3 { 6 } else if row == 4 { 9 } else { 13 };
                        let v = byte_at(&st.opts, (row - 3) as usize);
                        val_str(base + if row == 3 { v.min(2) } else { v & 3 })
                    }
                }
                VIEW_SERVICES => {
                    if row == 0 {
                        val_str(21 + (st.cap_enhanced & 1))
                    } else if row == 1 {
                        val_str(17 + (byte_at(&st.opts, OPT_AUDIO_MODE) & 3))
                    } else {
                        let m = if row == 5 { CFG_UPDATE_HOLD } else { 1u8 << (row + 2) };
                        flags |= toggle_flags((st.cfg_flags & m) != 0);
                        b""
                    }
                }
                _ => match row {
                    0 => val_str(23 + (st.cap_enhanced & 1)),
                    1 => {
                        if st.ver_len > 0 {
                            subslice(&st.ver, 0, (st.ver_len as usize).min(16))
                        } else {
                            val_str(21)
                        }
                    }
                    2 => {
                        if st.has_ble_mac != 0 {
                            fmt_mac(&st.ble_mac, &mut st.fmt_buf)
                        } else {
                            val_str(26)
                        }
                    }
                    3 => fmt_mac(&st.host_mac, &mut st.fmt_buf),
                    4 => fmt_traffic(st.rx_frames, st.tx_frames, &mut st.fmt_buf),
                    _ => {
                        flags |= FLAG_CHEVRON;
                        val_str(27)
                    }
                },
            };
            draw_row(api, y, nth_packed_slice(ALL_LABELS, lbl_base + row), val, flags, anim);
        }
        row += 1;
    }
    finish_list_frame(api, rows, sy);
    0
}

krx_entry!(page_entry);
