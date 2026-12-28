//! P1 v2 Block 1 (`page_ble`): `PHY6235SC` / `Farad-BT` `USART3` Protocol & Config (`<= 2,048 B`).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_SYS_INFO_FLAG_HAS_BLUETOOTH, KrxApiTable, KrxSysInfo, Op, krx_entry, sub,
};
use shared::*;

const CFG_PATH: &[u8] = b"/pref/app/bluetooth.cfg";
const COPROC_PORT: usize = 2 << 8;
const MSG_STARTUP_IND: u16 = 0x0320; // 800: BLE -> MCU (version[16] + mac[6])
const MSG_CONN_REQ: u16 = 0x0321;    // 801: MCU -> BLE (device_name[20])
const MSG_CONN_RSP: u16 = 0x0322;    // 802: BLE -> MCU (status:u8)
const MSG_BLE_CONN_IND: u16 = 0x0323; // 803: BLE -> MCU (conn_flag:u8)

#[inline(never)]
fn crc16_x25(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    let mut i = 0usize;
    while i < data.len() {
        crc ^= byte_at(data, i) as u16;
        let mut b = 0u8;
        while b < 8 {
            crc = if (crc & 1) != 0 { (crc >> 1) ^ 0x8408 } else { crc >> 1 };
            b += 1;
        }
        i += 1;
    }
    !crc
}

#[inline(never)]
fn set_power(api: &KrxApiTable, st: &mut BtState, on: bool) {
    st.powered = u8::from(on);
    st.rx_len = 0;
    st.rx_expect = 0;
    st.link_state = if on { LINK_BOOTING } else { LINK_OFF };
    let _ = api.call_op(
        Op::IoSerial,
        (sub::io_serial::FLUSH as usize) | COPROC_PORT,
        usize::from(on),
        0,
    );
}

#[inline(never)]
fn send_conn_req(api: &KrxApiTable, st: &mut BtState) {
    if (st.cfg_flags & CFG_UPDATE_HOLD) != 0 {
        return;
    }
    fill_bytes(unsafe { core::slice::from_raw_parts_mut(st.scratch.as_mut_ptr(), 32) }, 0);
    set_byte(&mut st.scratch, 0, 0xAB);
    set_byte(&mut st.scratch, 1, 0xCD);
    set_byte(&mut st.scratch, 2, 24);
    set_byte(&mut st.scratch, 4, (MSG_CONN_REQ & 0xFF) as u8);
    set_byte(&mut st.scratch, 5, (MSG_CONN_REQ >> 8) as u8);
    set_byte(&mut st.scratch, 6, 20);
    let n = (st.name_len as usize).min(20);
    let _ = copy_bytes(&mut st.scratch, 8, subslice(&st.name, 0, n));
    let crc = crc16_x25(subslice(&st.scratch, 4, 28));
    set_byte(&mut st.scratch, 28, crc as u8);
    set_byte(&mut st.scratch, 29, (crc >> 8) as u8);
    set_byte(&mut st.scratch, 30, 0xDC);
    set_byte(&mut st.scratch, 31, 0xBA);
    let _ = api.call_op(
        Op::IoSerial,
        (sub::io_serial::WRITE as usize) | COPROC_PORT,
        st.scratch.as_ptr() as usize,
        32,
    );
    st.tx_frames = st.tx_frames.saturating_add(1);
}

#[inline(never)]
fn save_cfg(api: &KrxApiTable, st: &mut BtState) {
    fill_bytes(unsafe { core::slice::from_raw_parts_mut(st.scratch.as_mut_ptr(), 32) }, 0);
    let _ = copy_bytes(&mut st.scratch, 0, b"BT02");
    set_byte(&mut st.scratch, 4, st.cfg_flags);
    set_byte(&mut st.scratch, 5, byte_at(&st.opts, OPT_LINK_MODE));
    set_byte(
        &mut st.scratch,
        6,
        (byte_at(&st.opts, OPT_TX_POWER) & 3)
            | ((byte_at(&st.opts, OPT_IDLE_SLEEP) & 3) << 2)
            | ((byte_at(&st.opts, OPT_AUDIO_MODE) & 3) << 4),
    );
    let n = (st.name_len as usize).min(20);
    set_byte(&mut st.scratch, 7, n as u8);
    let _ = copy_bytes(&mut st.scratch, 8, subslice(&st.name, 0, n));
    let _ = api.write_file(CFG_PATH, subslice(&st.scratch, 0, 32));
}

#[inline(never)]
fn init_state(api: &KrxApiTable, st: &mut BtState) {
    let mut si = core::mem::MaybeUninit::<KrxSysInfo>::uninit();
    if api.sys_info(unsafe { si.assume_init_mut() }) {
        let info = unsafe { si.assume_init_ref() };
        st.has_bt = u8::from((info.flags & KRX_SYS_INFO_FLAG_HAS_BLUETOOTH) != 0);
        let _ = copy_bytes(&mut st.host_mac, 0, &info.mac);
    }
    st.cfg_flags = CFG_DEFAULT_FLAGS;
    set_byte(&mut st.opts, OPT_LINK_MODE, LINK_MODE_AUTO);
    set_byte(&mut st.opts, OPT_TX_POWER, 2); // High (+4 dBm default)
    set_byte(&mut st.opts, OPT_IDLE_SLEEP, 0);
    set_byte(&mut st.opts, OPT_AUDIO_MODE, AUDIO_OFF);

    let cfg = unsafe { core::slice::from_raw_parts_mut(st.scratch.as_mut_ptr(), 32) };
    let mut loaded_name = false;
    if api.read_file(CFG_PATH, cfg) == 32
        && byte_at(&st.scratch, 0) == b'B'
        && byte_at(&st.scratch, 1) == b'T'
        && byte_at(&st.scratch, 2) == b'0'
        && byte_at(&st.scratch, 3) == b'2'
    {
        st.cfg_flags = byte_at(&st.scratch, 4);
        set_byte(&mut st.opts, OPT_LINK_MODE, byte_at(&st.scratch, 5).min(LINK_MODE_LEGACY));
        let packed = byte_at(&st.scratch, 6);
        set_byte(&mut st.opts, OPT_TX_POWER, packed & 3);
        set_byte(&mut st.opts, OPT_IDLE_SLEEP, (packed >> 2) & 3);
        set_byte(&mut st.opts, OPT_AUDIO_MODE, (packed >> 4) & 3);
        let nlen = (byte_at(&st.scratch, 7) as usize).min(20);
        if nlen > 0 {
            let _ = copy_bytes(&mut st.name, 0, subslice(&st.scratch, 8, 8 + nlen));
            st.name_len = nlen as u8;
            loaded_name = true;
        }
    }

    if !loaded_name {
        let tag = unsafe { core::slice::from_raw_parts_mut(st.scratch.as_mut_ptr(), 8) };
        let mut tlen = 0usize;
        if api.read_file_at(b"/pref/system.cfg", 20, tag) == 8 {
            while tlen < 8 {
                let c = byte_at(&st.scratch, tlen);
                if c < 0x21 || c >= 0x7F {
                    break;
                }
                tlen += 1;
            }
        }
        let p = copy_bytes(&mut st.name, 0, b"Farad-");
        let p = if tlen >= 2 {
            copy_bytes(&mut st.name, p, subslice(&st.scratch, 0, tlen))
        } else {
            copy_bytes(&mut st.name, p, b"Radio")
        };
        st.name_len = p as u8;
    }

    if st.has_bt != 0 && (st.cfg_flags & CFG_AUTO_ENABLE) != 0 {
        set_power(api, st, true);
    }
}

#[inline(never)]
fn is_native_runtime(ver: &[u8; 16], len: usize) -> u8 {
    if len < 4 {
        return 0;
    }
    let b0 = byte_at(ver, 0);
    let b1 = byte_at(ver, 1);
    let b2 = byte_at(ver, 2);
    let b3 = byte_at(ver, 3);
    let is_ram = b0 == b'r' && b1 == b'a' && b2 == b'm' && b3 == b'-';
    let is_native = len >= 7
        && b0 == b'n'
        && b1 == b'a'
        && b2 == b't'
        && b3 == b'i'
        && byte_at(ver, 4) == b'v'
        && byte_at(ver, 5) == b'e'
        && byte_at(ver, 6) == b'-';
    u8::from(is_ram || is_native)
}

#[inline(never)]
fn poll_rx(api: &KrxApiTable, st: &mut BtState) -> u32 {
    let mut chunk = [0u8; 16];
    let mut changed = 0u32;
    let mut rounds = 0u8;
    while rounds < 4 {
        rounds += 1;
        let got = api.call_op(
            Op::IoSerial,
            (sub::io_serial::READ as usize) | COPROC_PORT,
            chunk.as_mut_ptr() as usize,
            chunk.len(),
        );
        if got == 0 {
            break;
        }
        let n = got.min(chunk.len());
        let mut i = 0usize;
        while i < n {
            let b = byte_at(&chunk, i);
            i += 1;
            let pos = st.rx_len as usize;
            if pos == 0 {
                if b == 0xAB {
                    set_byte(&mut st.rx_buf, 0, b);
                    st.rx_len = 1;
                }
                continue;
            }
            if pos == 1 {
                if b == 0xCD {
                    set_byte(&mut st.rx_buf, 1, b);
                    st.rx_len = 2;
                } else {
                    st.rx_len = u8::from(b == 0xAB);
                }
                continue;
            }
            if pos < st.rx_buf.len() {
                set_byte(&mut st.rx_buf, pos, b);
                st.rx_len = (pos + 1) as u8;
            } else {
                st.rx_len = 0;
                continue;
            }
            if st.rx_len == 4 {
                let blen = (byte_at(&st.rx_buf, 2) as usize) | ((byte_at(&st.rx_buf, 3) as usize) << 8);
                let total = 4 + blen + 4;
                if blen < 4 || total > st.rx_buf.len() {
                    st.rx_len = 0;
                    st.rx_expect = 0;
                } else {
                    st.rx_expect = total as u8;
                }
            } else if st.rx_expect != 0 && st.rx_len >= st.rx_expect {
                let total = st.rx_expect as usize;
                st.rx_len = 0;
                st.rx_expect = 0;
                if byte_at(&st.rx_buf, total - 2) != 0xDC || byte_at(&st.rx_buf, total - 1) != 0xBA {
                    continue;
                }
                let rx_crc = (byte_at(&st.rx_buf, total - 4) as u16)
                    | ((byte_at(&st.rx_buf, total - 3) as u16) << 8);
                if rx_crc != crc16_x25(subslice(&st.rx_buf, 4, total - 4)) {
                    continue;
                }
                st.rx_frames = st.rx_frames.saturating_add(1);
                let mtype = (byte_at(&st.rx_buf, 4) as u16) | ((byte_at(&st.rx_buf, 5) as u16) << 8);
                let mlen = (byte_at(&st.rx_buf, 6) as usize) | ((byte_at(&st.rx_buf, 7) as usize) << 8);
                match mtype {
                    MSG_STARTUP_IND if mlen >= 22 && total >= 34 => {
                        let mut vl = 0usize;
                        while vl < 16 {
                            let c = byte_at(&st.rx_buf, 8 + vl);
                            if c < 0x20 || c >= 0x7F {
                                break;
                            }
                            set_byte(&mut st.ver, vl, c);
                            vl += 1;
                        }
                        st.ver_len = vl as u8;
                        st.cap_enhanced = is_native_runtime(&st.ver, vl);
                        let _ = copy_bytes(&mut st.ble_mac, 0, subslice(&st.rx_buf, 24, 30));
                        st.has_ble_mac = 1;
                        if (st.cfg_flags & CFG_DISCOVERABLE) != 0 {
                            send_conn_req(api, st);
                        }
                        st.link_state = LINK_ADVERTISING;
                        changed = 1;
                    }
                    MSG_CONN_RSP if mlen >= 1 => {
                        if byte_at(&st.rx_buf, 8) == 0 {
                            st.link_state = LINK_ADVERTISING;
                            changed = 1;
                        }
                    }
                    MSG_BLE_CONN_IND if mlen >= 1 => {
                        st.link_state = if byte_at(&st.rx_buf, 8) != 0 {
                            LINK_CONNECTED
                        } else {
                            LINK_ADVERTISING
                        };
                        changed = 1;
                    }
                    _ => {
                        changed = 1;
                    }
                }
            }
        }
    }
    changed
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut BtState) };
    match cmd as u8 {
        BLE_CMD_INIT => {
            init_state(api, st);
            0
        }
        BLE_CMD_POWER => {
            let next = st.powered == 0;
            set_power(api, st, next);
            1
        }
        BLE_CMD_SYNC_NAME => {
            send_conn_req(api, st);
            1
        }
        BLE_CMD_POLL => poll_rx(api, st),
        BLE_CMD_SAVE_CFG => {
            save_cfg(api, st);
            1
        }
        _ => 0,
    }
}

krx_entry!(page_entry);
