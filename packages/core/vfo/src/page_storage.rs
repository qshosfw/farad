//! P1 v2 Block 5 (`PAGE_STORAGE`): Two-Tier `160 B` `.vfo` Persistence & `64 B` `VfoCfg`.
//! Uses `st.io_buf` in `.bss` so every FS syscall runs with minimal stack (< 80 B).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, krx_entry, prop, sub, util::copy_bytes};
use shared::*;

#[inline(never)]
fn cpy(dst: &mut [u8], off: usize, src: &[u8]) {
    let _ = copy_bytes(dst, off, src);
}

#[inline(never)]
fn vfo_path(slot: u8, out: &mut [u8; 15]) {
    cpy(out, 0, VFO_PATH_TPL);
    out[10] = b'a' + slot.min(2);
}

#[inline(never)]
fn vfo_crc(api: &KrxApiTable, b: &[u8]) -> u32 {
    api.crc32(&b[0..28]) ^ api.crc32(&b[32..160]).rotate_left(1)
}

#[inline(never)]
fn hdr_count(api: &KrxApiTable, path: &[u8], ident: u32) -> u16 {
    let mut hdr = [0u8; 16];
    if api.read_file_at(path, 0, &mut hdr) == 16
        && u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) == ident
    {
        let off = if hdr[4] == 1 { 10 } else { 6 };
        u16::from_le_bytes([hdr[off], hdr[off + 1]])
    } else {
        0
    }
}

#[inline(never)]
fn save_cfg(api: &KrxApiTable, st: &mut VfoState) {
    st.cfg.ident = VFOC_IDENT;
    st.cfg.version = 0x0100;
    let raw = unsafe { core::slice::from_raw_parts(&st.cfg as *const VfoCfg as *const u8, 60) };
    st.cfg.crc32 = api.crc32(raw);
    let full = unsafe { core::slice::from_raw_parts(&st.cfg as *const VfoCfg as *const u8, 64) };
    let _ = api.write_file(CFG_PATH, full);
}

#[inline(never)]
fn flush_vfo_files(api: &KrxApiTable, st: &mut VfoState) {
    let mut path = [0u8; 15];
    let mut s = 0usize;
    while s < 3 {
        let buf = &mut st.io_buf;
        let mut i = 0usize;
        while i < 32 {
            buf[i] = 0;
            i += 1;
        }
        cpy(buf, 0, b"VFO \x00\x01");
        buf[6] = s as u8;
        buf[7] = st.op_modes[s];
        let mi = st.mem_idx[s];
        buf[8] = mi as u8;
        buf[9] = (mi >> 8) as u8;
        buf[10] = unsafe { *st.active_zone.get_unchecked(s) };
        buf[11] = st.active_slot;
        let fd = st.fine_dhz[s] as u16;
        buf[12] = fd as u8;
        buf[13] = (fd >> 8) as u8;
        buf[14] = st.step_idx[s];
        let ch_b = unsafe {
            core::slice::from_raw_parts(&st.channels[s] as *const ChannelRec as *const u8, 64)
        };
        cpy(buf, 32, ch_b);
        cpy(buf, 96, &st.shadow_freqs[s].to_le_bytes());
        let crc = vfo_crc(api, buf);
        cpy(buf, 28, &crc.to_le_bytes());
        if st.last_vfo_crc[s] != crc {
            vfo_path(s as u8, &mut path);
            if api.write_file(&path, buf) {
                st.last_vfo_crc[s] = crc;
            }
        }
        s += 1;
    }
}

#[inline(never)]
fn boot_load(api: &KrxApiTable, st: &mut VfoState) {
    if st.initialized == 0 {
        st.cfg.ch_display_mode = 1; // Name-only default in Memory mode
        st.cfg.text_font_id = NAME_STYLE_BOLD; // Bold default
        st.cfg.watch_hang_100ms = 25;
        st.cfg.flags = CFG_FLAG_AFC_PIP;
        st.step_idx = [12, 12, 12];
        st.loaded_font_id = 0xFF;
        let cbuf = &mut st.io_buf[..64];
        if api.read_file(CFG_PATH, cbuf) == 64 {
            let id = u32::from_le_bytes([cbuf[0], cbuf[1], cbuf[2], cbuf[3]]);
            let crc = u32::from_le_bytes([cbuf[60], cbuf[61], cbuf[62], cbuf[63]]);
            if id == VFOC_IDENT && crc == api.crc32(&cbuf[..60]) {
                let dst = unsafe {
                    core::slice::from_raw_parts_mut(&mut st.cfg as *mut VfoCfg as *mut u8, 64)
                };
                cpy(dst, 0, cbuf);
            }
        }
        st.initialized = 1;
    }

    st.ch_total = hdr_count(api, CH_PATH, 0x4E41_4843);
    st.zone_total = hdr_count(api, ZONE_PATH, 0x454E_4F5A).min(16) as u8;
    st.ct_total = hdr_count(api, CONTACT_PATH, 0x544E_4F43);

    let mut path = [0u8; 15];
    st.active_slot = (api.prop_get32(prop::RF_WATCH_MODE) as u8).min(2);
    let mut s = 0u8;
    while s < 3 {
        let mem_raw = pull_channel_from_radio(api, st, s);
        let idx = s as usize;
        if mem_raw > 0 {
            // Respect explicit channel selection handed off from Channels app and persist it!
            st.op_modes[idx] = 1;
            st.mem_idx[idx] = (mem_raw as u16).saturating_sub(1);
            st.dirty_vfo_ticks = 48;
        } else {
            vfo_path(s, &mut path);
            let vbuf = &mut st.io_buf;
            if api.read_file(&path, vbuf) == 160
                && u32::from_le_bytes([vbuf[0], vbuf[1], vbuf[2], vbuf[3]]) == 0x204F_4656
            {
                let crc = vfo_crc(api, vbuf);
                if crc == u32::from_le_bytes([vbuf[28], vbuf[29], vbuf[30], vbuf[31]]) {
                    st.last_vfo_crc[idx] = crc;
                    st.op_modes[idx] = vbuf[7].min(2);
                    st.mem_idx[idx] = u16::from_le_bytes([vbuf[8], vbuf[9]]);
                    unsafe { *st.active_zone.get_unchecked_mut(idx) = vbuf[10].min(16); }
                    if s == 0 {
                        st.active_slot = vbuf[11].min(2);
                    }
                    st.fine_dhz[idx] = i16::from_le_bytes([vbuf[12], vbuf[13]]);
                    if vbuf[14] < 16 {
                        st.step_idx[idx] = vbuf[14];
                    }
                    st.shadow_freqs[idx] =
                        u32::from_le_bytes([vbuf[96], vbuf[97], vbuf[98], vbuf[99]]);
                    let saved_rx = u32::from_le_bytes([vbuf[32], vbuf[33], vbuf[34], vbuf[35]]);
                    if saved_rx >= MIN_FREQ_HZ {
                        let dst = unsafe {
                            core::slice::from_raw_parts_mut(
                                &mut st.channels[idx] as *mut ChannelRec as *mut u8,
                                64,
                            )
                        };
                        cpy(dst, 0, &vbuf[32..96]);
                        push_channel_to_radio(api, st, s);
                    }
                }
            }
        }
        if st.shadow_freqs[idx] < MIN_FREQ_HZ {
            st.shadow_freqs[idx] = st.channels[idx].rx_frequency_hz;
        }
        s += 1;
    }
    select_vfo_watch(api, st.active_slot, st.cfg.watch_mode);
    queue_blk(st, PAGE_FONTS, 0, 0);
}

fn call_contact(api: &KrxApiTable, st: &mut VfoState) {
    if st.ct_total == 0 {
        return;
    }
    let idx = (st.pop_val as u16).min(st.ct_total - 1);
    let raw = unsafe { core::slice::from_raw_parts_mut(st.io_buf.as_mut_ptr(), 32) };
    if api.read_file_at(CONTACT_PATH, 16u32 + ((idx as u32) << 5), raw) != 32 {
        return;
    }
    let handled = SVC_PTT.available(api)
        && SVC_PTT
            .call_with(api, 9, unsafe { &*(raw.as_ptr() as *const [u8; 32]) })
            .unwrap_or(0)
            != 0;
    if !handled && raw[14] <= 1 {
        let mut i = 0usize;
        while i < 8 && raw[i] != 0 {
            let ch = raw[i];
            let code: u8 = if ch >= b'0' && ch <= b'9' {
                ch - b'0'
            } else if ch >= b'A' && ch <= b'D' {
                ch - 55
            } else if ch == b'*' {
                14
            } else if ch == b'#' {
                15
            } else {
                0xFF
            };
            if code < 16 {
                let _ = api.call_op(Op::RfTune, sub::rf_tune::DTMF as usize, code as usize, 80);
            }
            i += 1;
        }
    }
    let mut n = 0usize;
    while n < 12 && raw[18 + n] != 0 {
        n += 1;
    }
    api.show_toast(
        if n > 0 { unsafe { core::slice::from_raw_parts(raw.as_ptr().add(18), n) } } else { b"Call" },
        950,
    );
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    match cmd as u8 {
        CMD_STO_BOOT => boot_load(api, st),
        CMD_STO_FLUSH_VFO => flush_vfo_files(api, st),
        CMD_STO_SAVE_CFG => {
            save_cfg(api, st);
            return chain_page(PAGE_SCOPE_HUD, 4, 0);
        }
        CMD_STO_CALL_CT => call_contact(api, st),
        _ => {}
    }
    1
}

krx_entry!(entry);
