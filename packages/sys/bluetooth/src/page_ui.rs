//! P1 v2 Block 0 (`page_ui`): Multi-Submenu Native Settings Renderer (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    ALIGN_CENTER, COLOR_FILL, FONT_TOMTHUMB, KrxApiTable, icon, krx_entry, nth_packed_slice,
    util::draw_key_badge_right,
};
use shared::*;

const MAIN_LABELS: &[u8] =
    b"Bluetooth\0Status\0Device Name\0Discoverable\0Pairing\0Features\0About\0";
const PAIR_LABELS: &[u8] =
    b"Status\0Advertise\0Auto-Enable\0Compatibility\0Safe Pacing\0";
const SVC_LABELS: &[u8] =
    b"Mode\0Profile\0Firmware Update\0Audio Stream\0APRS Bridge\0";
const INFO_LABELS: &[u8] =
    b"Hardware\0Firmware\0BT Address\0Radio ID\0Traffic\0Reset Counters\0";

const LINK_STATES: &[u8] = b"Off\0Starting\0Discoverable\0Connected\0Hidden\0Update Mode\0";
const PROTO_NAMES: &[u8] = b"Auto\0Native\0Legacy\0";
const MODE_NAMES: &[u8] = b"Standard\0Enhanced\0";
const PROFILE_NAMES: &[u8] = b"Serial\0Full Radio\0";
const HW_NAMES: &[u8] = b"Bluetooth 5.4\0Enhanced BT\0";
const MISC: &[u8] = b"Now\0Not Ready\0Reset\0Unavailable\0";

#[inline(never)]
fn link_status_idx(st: &BtState) -> u8 {
    if (st.cfg_flags & CFG_OTA_HOLD) != 0 && st.powered != 0 {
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
        api.draw_text(64, 33, b"Bluetooth Unavailable", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        api.draw_text(64, 43, b"Not fitted on radio", FONT_TOMTHUMB, COLOR_FILL, ALIGN_CENTER);
        draw_key_badge_right(api, 126, 55, b"EXIT", b"Back");
        return 0;
    }

    let rows = view_row_count(st.view);
    let labels = match st.view {
        VIEW_MAIN => MAIN_LABELS,
        VIEW_PAIR => PAIR_LABELS,
        VIEW_SERVICES => SVC_LABELS,
        _ => INFO_LABELS,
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
                    1 => nth_packed_slice(LINK_STATES, link_status_idx(st)),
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
                        nth_packed_slice(MODE_NAMES, st.cap_farad_bt & 1)
                    }
                },
                VIEW_PAIR => match row {
                    0 => nth_packed_slice(LINK_STATES, link_status_idx(st)),
                    1 => {
                        flags |= FLAG_CHEVRON;
                        nth_packed_slice(MISC, 0)
                    }
                    2 => {
                        flags |= toggle_flags((st.cfg_flags & CFG_AUTO_ENABLE) != 0);
                        b""
                    }
                    3 => nth_packed_slice(PROTO_NAMES, st.proto.min(2)),
                    _ => {
                        flags |= toggle_flags((st.cfg_flags & CFG_SAFE_PACING) != 0);
                        b""
                    }
                },
                VIEW_SERVICES => match row {
                    0 => nth_packed_slice(MODE_NAMES, st.cap_farad_bt & 1),
                    1 => nth_packed_slice(PROFILE_NAMES, st.cap_farad_bt & 1),
                    2 => {
                        flags |= toggle_flags((st.cfg_flags & CFG_OTA_HOLD) != 0);
                        b""
                    }
                    3 => {
                        if st.cap_farad_bt != 0 {
                            flags |= toggle_flags((st.cfg_flags & CFG_AUDIO_ULAW) != 0);
                            b""
                        } else {
                            nth_packed_slice(MISC, 3)
                        }
                    }
                    _ => {
                        flags |= toggle_flags((st.cfg_flags & CFG_APRS_BRIDGE) != 0);
                        b""
                    }
                },
                _ => match row {
                    0 => nth_packed_slice(HW_NAMES, st.cap_farad_bt & 1),
                    1 => {
                        if st.ver_len > 0 {
                            subslice(&st.ver, 0, (st.ver_len as usize).min(16))
                        } else {
                            nth_packed_slice(MODE_NAMES, 0)
                        }
                    }
                    2 => {
                        if st.has_ble_mac != 0 {
                            fmt_mac(&st.ble_mac, &mut st.fmt_buf)
                        } else {
                            nth_packed_slice(MISC, 1)
                        }
                    }
                    3 => fmt_mac(&st.host_mac, &mut st.fmt_buf),
                    4 => fmt_traffic(st.rx_frames, st.tx_frames, &mut st.fmt_buf),
                    _ => {
                        flags |= FLAG_CHEVRON;
                        nth_packed_slice(MISC, 2)
                    }
                },
            };
            draw_row(api, y, nth_packed_slice(labels, row), val, flags, anim);
        }
        row += 1;
    }
    finish_list_frame(api, rows, sy);
    0
}

krx_entry!(page_entry);
