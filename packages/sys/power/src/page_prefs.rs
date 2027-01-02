//! P1 v2 Block 5 (`PAGE_PREFS`): Battery Settings OptionSheets & `/pref/battery.cfg` Persistence.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_SYS_INFO_FLAG_HAS_SIDE3, KrxApiTable, KrxSysInfo, Op, krx_entry, nth_packed_slice, prop,
    sub,
};
use shared::*;

const OPT_SRCS: [&[u8]; 6] = [
    prop::options::BATTERY_K1.as_bytes(),
    prop::options::BATTERY_K5.as_bytes(),
    prop::options::BATTERY_K10.as_bytes(),
    prop::options::BATTERY_FORMAT.as_bytes(),
    prop::options::AUTO_POWER_OFF.as_bytes(),
    prop::options::POWER_PROFILE.as_bytes(),
];

const OPT_BLOB_LEN: usize = {
    let mut n = 0usize;
    let mut i = 0usize;
    while i < OPT_SRCS.len() {
        n += OPT_SRCS[i].len();
        i += 1;
    }
    n
};

const OPT_PACK: ([u8; OPT_BLOB_LEN], [u16; 7]) = {
    let mut blob = [0u8; OPT_BLOB_LEN];
    let mut offs = [0u16; 7];
    let mut pos = 0usize;
    let mut i = 0usize;
    while i < OPT_SRCS.len() {
        offs[i] = pos as u16;
        let s = OPT_SRCS[i];
        let mut j = 0usize;
        while j < s.len() {
            blob[pos] = s[j];
            pos += 1;
            j += 1;
        }
        i += 1;
    }
    offs[6] = pos as u16;
    (blob, offs)
};

#[inline(never)]
fn opt_table(id: u8) -> &'static [u8] {
    let idx = (id as usize).min(5);
    let a = unsafe { *OPT_PACK.1.get_unchecked(idx) } as usize;
    let b = unsafe { *OPT_PACK.1.get_unchecked(idx + 1) } as usize;
    unsafe { core::slice::from_raw_parts(OPT_PACK.0.as_ptr().add(a), b - a) }
}

#[inline(never)]
fn batt_ord(is_k1: u8, raw: u8) -> (u8, u8) {
    if is_k1 == 2 {
        (
            2,
            match raw {
                1 => 0,
                6 => 1,
                2 => 2,
                5 => 3,
                _ => 1,
            },
        )
    } else if is_k1 != 0 {
        (0, if raw >= 3 { (raw - 3).min(2) } else { raw.min(2) })
    } else {
        (1, if raw <= 2 { raw } else if raw == 5 { 3 } else { 0 })
    }
}

#[inline(never)]
fn push_opt(dst: &mut [u8; 48], mut p: usize, tid: u8, ord: u8) -> usize {
    p = copy_bytes(dst, p, nth_packed_slice(opt_table(tid), ord));
    set_byte(dst, p, 0);
    (p + 1).min(47)
}

fn lookup_bat1(api: &KrxApiTable, pack_id: u8, out_model: &mut [u8; 12]) -> Option<u16> {
    let mut rec = [0u8; 32];
    if api.read_file_at(b"/sys/batteries.bat", 16 + ((pack_id as u32) << 5), &mut rec) < 32
        || rec[0] != pack_id
    {
        return None;
    }
    let _ = copy_bytes(out_model, 0, subslice(&rec, 12, 24));
    Some(u16::from_le_bytes([rec[4], rec[5]]))
}

fn hydrate_choices(api: &KrxApiTable, st: &mut PowerState) {
    let raw = api.prop_get(prop::BATTERY_TYPE);
    let mut m_buf = [0u8; 12];
    let mut p = if let Some(cap) = lookup_bat1(api, raw, &mut m_buf) {
        st.cap_mah = cap;
        let mut ml = 0usize;
        while ml < 12 && m_buf[ml] != 0 {
            ml += 1;
        }
        let end = copy_bytes(&mut st.choice_vals, 0, subslice(&m_buf, 0, ml));
        set_byte(&mut st.choice_vals, end, 0);
        (end + 1).min(47)
    } else {
        st.cap_mah = pack_capacity_mah(raw);
        let (bt, bo) = batt_ord(st.is_k1, raw);
        push_opt(&mut st.choice_vals, 0, bt, bo)
    };
    p = push_opt(&mut st.choice_vals, p, 3, api.prop_get(prop::BATTERY_FORMAT));
    p = push_opt(&mut st.choice_vals, p, 4, api.prop_get(prop::AUTO_POWER_OFF));
    let _ = push_opt(&mut st.choice_vals, p, 5, api.prop_get(prop::POWER_PROFILE));
}

#[inline(always)]
fn load_prefs(api: &KrxApiTable, st: &mut PowerState) {
    let mut si = core::mem::MaybeUninit::<KrxSysInfo>::uninit();
    if api.sys_info(unsafe { si.assume_init_mut() })
        && (unsafe { si.assume_init_ref() }.flags & KRX_SYS_INFO_FLAG_HAS_SIDE3) != 0
    {
        st.is_k1 = 2;
    } else {
        let mut scfg = [0u8; 40];
        if api.read_file(b"/pref/system.cfg", &mut scfg) >= 2 {
            let m = byte_at(&scfg, 1);
            st.is_k1 = u8::from(m == 0 || m == 3);
        }
    }
    let mut bcfg = [0u8; 20];
    if api.read_file(b"/pref/battery.cfg", &mut bcfg) >= 20 {
        st.cal_tweak_mv =
            clamp_i16(i16::from_le_bytes([byte_at(&bcfg, 6), byte_at(&bcfg, 7)]), -500, 500);
        let warn = u16::from_le_bytes([byte_at(&bcfg, 8), byte_at(&bcfg, 9)]);
        let shut = u16::from_le_bytes([byte_at(&bcfg, 10), byte_at(&bcfg, 11)]);
        st.warn_mv = if (6000..=7600).contains(&warn) { warn } else { 6800 };
        st.shut_mv = if (5800..=7000).contains(&shut) { shut } else { 6300 };
    }
    hydrate_choices(api, st);
}

#[inline(always)]
fn save_batt_cfg(api: &KrxApiTable, st: &mut PowerState) {
    let mut bcfg = [0u8; 20];
    if api.read_file(b"/pref/battery.cfg", &mut bcfg) >= 20 {
        let _ = copy_bytes(&mut bcfg, 6, &clamp_i16(st.cal_tweak_mv, -500, 500).to_le_bytes());
        let _ = copy_bytes(&mut bcfg, 8, &st.warn_mv.to_le_bytes());
        let _ = copy_bytes(&mut bcfg, 10, &st.shut_mv.to_le_bytes());
        let crc = api.crc32(subslice(&bcfg, 0, 16)).to_le_bytes();
        let _ = copy_bytes(&mut bcfg, 16, &crc);
        if api.write_file(b"/pref/battery.cfg", &bcfg) {
            let _ = api.call_op(Op::SysQuery, sub::sys_query::RELOAD as usize, 0, 0);
        }
    }
}

#[inline(always)]
fn open_sheet(api: &KrxApiTable, st: &mut PowerState) {
    let sel = st.home_sel.min(3);
    let tlen = copy_bytes(
        &mut st.sheet_title,
        0,
        nth_packed_slice(b"Capacity\0Status Bar\0Deep Sleep\0Power Profile\0", sel),
    );
    const PIDS: [u8; 4] = [
        prop::BATTERY_TYPE,
        prop::BATTERY_FORMAT,
        prop::AUTO_POWER_OFF,
        prop::POWER_PROFILE,
    ];
    let raw = api.prop_get(unsafe { *PIDS.get_unchecked(sel as usize) });
    let (tid, cur) = if sel == 0 {
        batt_ord(st.is_k1, raw)
    } else {
        (sel + 2, raw)
    };
    let olen = copy_bytes(&mut st.sheet_buf, 0, opt_table(tid));
    api.show_sheet(
        MODAL_CAPACITY + sel,
        subslice(&st.sheet_title, 0, tlen),
        subslice(&st.sheet_buf, 0, olen),
        cur,
        true,
    );
}

#[inline(always)]
fn apply_sheet(api: &KrxApiTable, st: &mut PowerState) {
    let pick = st.modal_pick;
    let idx = st.modal_tag.wrapping_sub(MODAL_CAPACITY);
    if idx >= 4 {
        return;
    }
    const PIDS: [u8; 4] = [
        prop::BATTERY_TYPE,
        prop::BATTERY_FORMAT,
        prop::AUTO_POWER_OFF,
        prop::POWER_PROFILE,
    ];
    let val = if idx == 0 {
        if st.is_k1 == 2 {
            match pick {
                0 => 1,
                1 => 6,
                2 => 2,
                _ => 5,
            }
        } else if st.is_k1 != 0 {
            if pick < 2 { pick + 3 } else { 5 }
        } else if pick <= 2 {
            pick
        } else {
            5
        }
    } else {
        pick
    };
    if api.pref_set(unsafe { *PIDS.get_unchecked(idx as usize) }, val) {
        st.dirty = 1;
    }
    hydrate_choices(api, st);
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut PowerState) };
    if cmd == 0 {
        load_prefs(api, st);
    } else if cmd == 1 {
        open_sheet(api, st);
    } else if cmd == 2 {
        apply_sheet(api, st);
    } else if cmd == 3 {
        save_batt_cfg(api, st);
    }
    0
}

krx_entry!(page_entry);
