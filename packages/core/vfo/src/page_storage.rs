//! P1 v2 Block 5 (`PAGE_STORAGE`): Two-Tier `160 B` `.vfo` Persistence & `64 B` `VfoCfg`.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, key, krx_entry, prop, util::copy_bytes};
use shared::*;

#[inline(never)]
fn vfo_path(slot: u8, out: &mut [u8; 15]) {
    let _ = copy_bytes(out, 0, VFO_PATH_TPL);
    out[10] = b'a' + slot.min(2);
}

#[inline(never)]
fn vfo_crc(api: &KrxApiTable, b: &[u8]) -> u32 {
    api.crc32(&b[0..28]) ^ api.crc32(&b[32..160]).rotate_left(1)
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
fn flush_vfo_files(api: &KrxApiTable, st: &VfoState) {
    let mut buf = [0u8; 160];
    let mut path = [0u8; 15];
    let mut s = 0usize;
    while s < 3 {
        let _ = copy_bytes(&mut buf, 0, b"VFO \x00\x01");
        buf[6] = s as u8;
        buf[7] = st.op_modes[s];
        let mi = st.mem_idx[s];
        buf[8] = mi as u8;
        buf[9] = (mi >> 8) as u8;
        buf[10] = st.active_zone;
        let fd = st.fine_dhz[s] as u16;
        buf[12] = fd as u8;
        buf[13] = (fd >> 8) as u8;
        let ch_b = unsafe { core::slice::from_raw_parts(&st.channels[s] as *const ChannelRec as *const u8, 64) };
        let _ = copy_bytes(&mut buf, 32, ch_b);
        let _ = copy_bytes(&mut buf, 96, ch_b);
        let _ = copy_bytes(&mut buf, 96, &st.shadow_freqs[s].to_le_bytes());
        let crc = vfo_crc(api, &buf);
        let _ = copy_bytes(&mut buf, 28, &crc.to_le_bytes());
        vfo_path(s as u8, &mut path);
        let _ = api.write_file(&path, &buf);
        s += 1;
    }
}

#[inline(never)]
fn boot_load(api: &KrxApiTable, st: &mut VfoState) {
    if st.initialized == 0 {
        st.cfg.ident = VFOC_IDENT;
        st.cfg.version = 0x0100;
        st.cfg.meter_style = METER_SEGMENTS;
        st.cfg.watch_hang_100ms = 25;
        st.cfg.flags = CFG_FLAG_AFC_PIP;
        st.step_idx = [12, 12, 12];
        st.loaded_font_id = 0xFF;
        let cbuf = &mut st.hero_digits[..64];
        if api.read_file(CFG_PATH, cbuf) == 64 {
            let id = u32::from_le_bytes([cbuf[0], cbuf[1], cbuf[2], cbuf[3]]);
            let crc = u32::from_le_bytes([cbuf[60], cbuf[61], cbuf[62], cbuf[63]]);
            if id == VFOC_IDENT && crc == api.crc32(&cbuf[..60]) {
                let dst = unsafe { core::slice::from_raw_parts_mut(&mut st.cfg as *mut VfoCfg as *mut u8, 64) };
                let _ = copy_bytes(dst, 0, cbuf);
            }
        }
        st.initialized = 1;
    }

    let mut hdr = [0u8; 16];
    if api.read_file_at(CH_PATH, 0, &mut hdr) == 16
        && u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) == 0x4E41_4843
    {
        st.ch_total = u16::from_le_bytes([hdr[6], hdr[7]]);
    }

    let mut path = [0u8; 15];
    let mut s = 0u8;
    while s < 3 {
        let _ = pull_channel_from_radio(api, st, s);
        let idx = s as usize;
        vfo_path(s, &mut path);
        let vbuf = &mut st.hero_digits[..160];
        if api.read_file(&path, vbuf) == 160
            && u32::from_le_bytes([vbuf[0], vbuf[1], vbuf[2], vbuf[3]]) == 0x204F_4656
        {
            let crc = vfo_crc(api, vbuf);
            if crc == u32::from_le_bytes([vbuf[28], vbuf[29], vbuf[30], vbuf[31]]) {
                st.op_modes[idx] = vbuf[7].min(2);
                st.mem_idx[idx] = u16::from_le_bytes([vbuf[8], vbuf[9]]);
                st.fine_dhz[idx] = i16::from_le_bytes([vbuf[12], vbuf[13]]);
                st.shadow_freqs[idx] = u32::from_le_bytes([vbuf[96], vbuf[97], vbuf[98], vbuf[99]]);
            }
        }
        if st.shadow_freqs[idx] < MIN_FREQ_HZ {
            st.shadow_freqs[idx] = st.channels[idx].rx_frequency_hz;
        }
        let sx10 = st.channels[idx].step_hz_x10;
        let mut si = 0usize;
        while si < 16 {
            if STEPS_10HZ[si] == sx10 { st.step_idx[idx] = si as u8; break; }
            si += 1;
        }
        s += 1;
    }
    st.active_slot = (api.prop_get32(prop::RF_WATCH_MODE) as u8).min(2);
    queue_blk(st, PAGE_FONTS, 0, 0);
}

#[inline(never)]
fn slider_meta(pk: u8) -> (u8, i32) {
    match pk {
        POP_SLIDER => (prop::RF_SQUELCH, 9),
        POP_MIC_GAIN => (prop::MIC_GAIN, 31),
        POP_RF_AFC => (prop::RF_AFC, 8),
        _ => (0, 0),
    }
}

#[inline(never)]
fn on_popover_key(api: &KrxApiTable, st: &mut VfoState, packed: u8) -> u32 {
    let k = packed & 0x3F;
    let state = (packed >> 6) as u32;
    let d: i32 = match k {
        key::UP | key::KEY6 => 1,
        key::DOWN | key::KEY4 => -1,
        _ => 0,
    };
    if state == key::STATE_HELD && d != 0 {
        st.hold_dir = d as i8;
        st.hold_key = k;
        return 1;
    }
    if state != key::STATE_PRESSED { return 1; }
    let s = (st.active_slot & 3).min(2) as usize;
    let (pid, mx) = slider_meta(st.pop_kind);
    if d != 0 {
        st.pop_val += d;
        if mx > 0 {
            st.pop_val = st.pop_val.clamp(0, mx);
            if st.pop_kind == POP_SLIDER { st.channels[s].squelch_level = st.pop_val as u8; }
            let _ = api.prop_set(pid, st.pop_val as u8);
        } else if st.pop_kind == POP_SAVE_CH {
            st.save_slot = (st.save_slot as i32 + d).clamp(0, 254) as u16;
        } else {
            let lim = if st.pop_kind == POP_FONT { FONT_COUNT as i32 - 1 } else { 8 };
            if st.pop_val < 0 { st.pop_val = lim; } else if st.pop_val > lim { st.pop_val = 0; }
            if st.pop_kind == POP_FONT {
                st.cfg.digit_font_id = st.pop_val as u8;
                queue_blk(st, PAGE_FONTS, 0, 0);
                save_cfg(api, st);
            } else {
                queue_blk(st, PAGE_MENU_OPS, CMD_MENU_APPLY_SHIFT, 0);
            }
        }
    } else if k == key::STAR {
        if st.pop_kind == POP_FONT {
            st.cfg.flags ^= CFG_FLAG_HALO;
            save_cfg(api, st);
        } else if mx > 0 {
            let nk = match st.pop_kind {
                POP_SLIDER => POP_MIC_GAIN,
                POP_MIC_GAIN => POP_RF_AFC,
                _ => POP_SLIDER,
            };
            st.pop_kind = nk;
            let (np, nm) = slider_meta(nk);
            st.pop_val = if nk == POP_SLIDER {
                st.channels[s].squelch_level as i32
            } else {
                (api.prop_get32(np) as i32).clamp(0, nm)
            };
        }
    } else if k == key::MENU || k == key::EXIT {
        if k == key::MENU {
            if st.pop_kind == POP_SAVE_CH { queue_blk(st, PAGE_MEMORY, CMD_STO_SAVE_CH, 0); }
            st.dirty_vfo_ticks = 60;
        } else {
            st.exit_swallow = 1;
        }
        st.ui_mode = st.nav_prev;
    }
    1
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    match cmd as u8 {
        CMD_STO_BOOT => boot_load(api, st),
        CMD_STO_FLUSH_VFO => flush_vfo_files(api, st),
        CMD_STO_SAVE_CFG => save_cfg(api, st),
        10 => return on_popover_key(api, st, st.op_arg),
        _ => {}
    }
    1
}

krx_entry!(entry);
