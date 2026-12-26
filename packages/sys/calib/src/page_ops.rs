//! P1 v2 Block 6 (`PAGE_OPS`): Boot Loader, Unified Safety Audit/Sanitizer, MAC Commit & Backup Ops.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry};
use shared::*;

/// Single unified safety pass: audits all 5 calibration domains and optionally repairs in-place.
#[inline(never)]
fn audit_or_fix(raw: &mut [u8; 512], fix: bool) -> u8 {
    let mut mask = 0u8;
    // Bit 0/1: UHF & VHF SQL open_rssi monotonicity & corruption check
    let mut b = 0usize;
    while b < 2 {
        let base = b * 0x60;
        let mut bad = byte_at(raw, base) > 0x60;
        let mut i = 1usize;
        while i <= 9 && !bad {
            let or = byte_at(raw, base + i);
            let cr = byte_at(raw, base + 16 + i);
            if or == 0xFF || or < cr || (i > 1 && or < byte_at(raw, base + i - 1)) {
                bad = true;
            }
            i += 1;
        }
        if bad {
            mask |= 1 << b;
            if fix {
                set_byte(raw, base, if b == 0 { 0x0A } else { 0x32 });
                let mut j = 1usize;
                while j <= 9 {
                    let cr = byte_at(raw, base + 16 + j);
                    let bv = if cr < 0xF0 { cr } else { 0x50u8.saturating_add((j as u8) * 2) };
                    set_byte(raw, base + j, bv.saturating_add(3));
                    j += 1;
                }
            }
        }
        b += 1;
    }
    // Bit 2: 7-band TX PA bias safety clamp (1..=175)
    let mut band = 0usize;
    while band < 7 {
        let mut k = 0usize;
        while k < 9 {
            let off = 0x0D0 + band * 16 + k;
            let v = byte_at(raw, off);
            if v == 0 || v > SAFE_PA_MAX {
                mask |= 1 << 2;
                if fix {
                    let nv = if v == 0 || v == 0xFF {
                        if k < 3 { 50 } else if k < 6 { 100 } else { 120 }
                    } else {
                        SAFE_PA_MAX
                    };
                    set_byte(raw, off, nv);
                }
            }
            k += 1;
        }
        // Enforce physical power-tier monotonicity: LOW <= MID <= HIGH across Lo/Mid/Hi pts
        let mut pt = 0usize;
        while pt < 3 {
            let b0 = 0x0D0 + band * 16 + pt;
            let l = byte_at(raw, b0);
            let m = byte_at(raw, b0 + 3);
            let h = byte_at(raw, b0 + 6);
            if m < l || h < m {
                mask |= 1 << 2;
                if fix {
                    let nm = m.max(l);
                    set_byte(raw, b0 + 3, nm);
                    set_byte(raw, b0 + 6, h.max(nm));
                }
            }
            pt += 1;
        }
        band += 1;
    }
    // Bit 3: Battery 6-point ADC monotonicity
    let mut bat_bad = rd_u16(raw, 0x140) < 1000 || rd_u16(raw, 0x14A) > 3500;
    let mut i = 0usize;
    while i < 5 && !bat_bad {
        if rd_u16(raw, 0x140 + i * 2) >= rd_u16(raw, 0x142 + i * 2) {
            bat_bad = true;
        }
        i += 1;
    }
    if bat_bad {
        mask |= 1 << 3;
        if fix {
            const DEF_BAT: [u16; 6] = [1438, 2037, 2124, 2210, 2298, 2600];
            let mut j = 0usize;
            while j < 6 {
                wr_u16(raw, 0x140 + j * 2, unsafe { *DEF_BAT.get_unchecked(j) });
                j += 1;
            }
        }
    }
    // Bit 4: XTAL / Audio bounds
    let x = rd_u16(raw, 0x188) as i16;
    if x == -1 || x.unsigned_abs() > 200 || byte_at(raw, 0x18E) >= 64 || byte_at(raw, 0x18F) > 15 {
        mask |= 1 << 4;
        if fix {
            if x == -1 || x.unsigned_abs() > 200 { wr_u16(raw, 0x188, 0); }
            if byte_at(raw, 0x18E) >= 64 { set_byte(raw, 0x18E, 55); }
            if byte_at(raw, 0x18F) > 15 { set_byte(raw, 0x18F, 14); }
        }
    }
    mask
}

fn load_all(api: &KrxApiTable, st: &mut CalibState) {
    st.loaded = u8::from(api.read_file(b"/sys/calib.dat", &mut st.raw) == 512);
    st.audit_mask = if st.loaded != 0 { audit_or_fix(&mut st.raw, false) } else { 0x1F };
    let ext_bytes = unsafe { core::slice::from_raw_parts_mut(&mut st.ext as *mut CalibExt as *mut u8, 256) };
    let ok = api.read_file(EXT_PATH, ext_bytes) == 256
        && byte_at(ext_bytes, 0) == b'C'
        && byte_at(ext_bytes, 1) == b'E'
        && byte_at(ext_bytes, 2) == b'X'
        && byte_at(ext_bytes, 3) == b'T'
        && api.crc32(subslice(ext_bytes, 0, 252)) == st.ext.crc32;
    if !ok {
        st.ext.reset_defaults();
    }
}

fn run_action(api: &KrxApiTable, st: &mut CalibState) {
    let sel = st.sub_sel.min(4);
    if sel == 0 {
        let mut ok = true;
        if st.dirty_fac != 0 {
            ok = api.write_file(b"/sys/calib.dat", &st.raw);
            if ok {
                st.dirty_fac = 0;
                st.loaded = 1;
            }
        }
        if ok && st.dirty_ext != 0 {
            st.ext.ident = EXT_IDENT;
            st.ext.version = 1;
            let ext_bytes = unsafe { core::slice::from_raw_parts_mut(&mut st.ext as *mut CalibExt as *mut u8, 256) };
            st.ext.crc32 = api.crc32(subslice(ext_bytes, 0, 252));
            ok = api.write_file(EXT_PATH, ext_bytes);
            if ok {
                st.dirty_ext = 0;
            }
        }
        st.audit_mask = audit_or_fix(&mut st.raw, false);
        api.show_toast(if ok { b"Signed & Saved!" } else { b"Commit Failed!" }, 1100);
    } else if sel == 1 {
        let fixed = audit_or_fix(&mut st.raw, true) != 0;
        if fixed {
            st.dirty_fac = 1;
            st.audit_mask = audit_or_fix(&mut st.raw, false);
        }
        api.show_toast(if fixed { b"Repaired! Commit" } else { b"Already Clean" }, 1100);
    } else if sel == 2 {
        if api.read_file(b"/sys/calib.bak", &mut st.raw) == 512 {
            st.dirty_fac = 1;
            st.loaded = 1;
            st.audit_mask = audit_or_fix(&mut st.raw, false);
            api.show_toast(b"Loaded .bak", 1000);
        } else {
            api.show_toast(b"No .bak Found", 1000);
        }
    } else if sel == 3 {
        let ok = api.write_file(b"/user/calib_exp.dat", &st.raw);
        api.show_toast(if ok { b"Exported /user/" } else { b"Export Failed" }, 1000);
    } else {
        st.ext.reset_defaults();
        st.dirty_ext = 1;
        api.show_toast(b"Extras Reset", 1000);
    }
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut CalibState) };
    if cmd == 0 {
        load_all(api, st);
    } else if cmd == 2 {
        run_action(api, st);
    }
    0
}

krx_entry!(page_entry);
