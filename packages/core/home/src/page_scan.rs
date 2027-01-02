//! Block 0: Unbounded `/apps/` sliding-window catalog scanner & KRX asset icon hydrator.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, KrxDirEntry, icon, krx_entry};
use shared::*;

fn eq_ci(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        let mut x = unsafe { *a.as_ptr().add(i) };
        let mut y = unsafe { *b.as_ptr().add(i) };
        if x.is_ascii_uppercase() {
            x += 32;
        }
        if y.is_ascii_uppercase() {
            y += 32;
        }
        if x != y {
            return false;
        }
        i += 1;
    }
    true
}

fn is_pkg_file(name: &[u8]) -> bool {
    if name.len() <= 4 {
        return false;
    }
    let ext = subslice(name, name.len() - 4, 4);
    if !eq_ci(ext, b".pkg") && !eq_ci(ext, b".app") {
        return false;
    }
    !eq_ci(name, b"home.pkg")
}

#[inline(never)]
fn hydrate_slot(
    api: &KrxApiTable,
    ino: u16,
    dir_off: u16,
    name: &[u8],
    slot: &mut HomeItem,
) -> bool {
    unsafe {
        core::ptr::write_bytes(
            slot as *mut HomeItem as *mut u8,
            0,
            core::mem::size_of::<HomeItem>(),
        );
    }
    slot.dir_off = dir_off;
    copy_bytes(&mut slot.file, 0, name);
    let stem = subslice(name, 0, name.len().saturating_sub(4).min(11));
    copy_bytes(&mut slot.title, 0, stem);
    slot.icon_id = icon::APPS;
    if !parse_krx_meta(api, ino, Some(slot)) {
        return false;
    }
    if slot.icon_id == icon::APP_RADIO || eq_ci(name, b"vfo.pkg") {
        slot.flags |= ITEM_FLAG_RADIO;
    }
    true
}

#[inline(never)]
fn read_cached(
    api: &KrxApiTable,
    ino: u16,
    hdr: &[u8],
    n: usize,
    off: usize,
    out: &mut [u8],
) -> usize {
    let want = out.len();
    if off + want <= n {
        copy_bytes(out, 0, subslice(hdr, off, want))
    } else {
        api.read_ino_at(ino, off as u32, out)
    }
}

#[inline(never)]
fn parse_krx_meta(api: &KrxApiTable, ino: u16, mut item: Option<&mut HomeItem>) -> bool {
    let mut hdr_u = core::mem::MaybeUninit::<[u8; 32]>::uninit();
    let hdr = unsafe { &mut *hdr_u.as_mut_ptr() };
    let n = api.read_ino_at(ino, 0, hdr);
    if n < 24 {
        return false;
    }
    // Verify KRX2 format identifier: [0xC0, 0xDE, 0x01, 0xFE]
    if hdr[0] != 0xC0 || hdr[1] != 0xDE || hdr[2] != 0x01 || hdr[3] != 0xFE {
        return false;
    }
    let ver = hdr[5];
    if ver == 0 || ver > 5 {
        return false;
    }
    let sec_cnt = u16::from_le_bytes([hdr[6], hdr[7]]) as usize;
    let hdr_len = u16::from_le_bytes([hdr[8], hdr[9]]) as usize;

    let mut off = 24usize;
    let mut s = 0usize;
    let mut exec_type = 0u8;
    let mut name_off = 0usize;
    let mut assets_off = 0usize;
    let mut assets_len = 0usize;

    while s < sec_cnt && off + 4 <= hdr_len {
        let mut sh = [0u8; 4];
        if read_cached(api, ino, hdr, n, off, &mut sh) < 4 {
            break;
        }
        let sid = u16::from_le_bytes([sh[0], sh[1]]);
        let slen = u16::from_le_bytes([sh[2], sh[3]]) as usize;
        if slen < 4 || off + slen > hdr_len {
            break;
        }
        let boff = off + 4;
        let blen = slen - 4;

        if sid == 0x0001 && blen >= 25 {
            if let Some(it) = item.as_deref_mut() {
                let mut ib = [0u8; 2];
                let _ = read_cached(api, ino, hdr, n, boff, &mut ib);
                name_off = u16::from_le_bytes(ib) as usize;
                let _ = read_cached(api, ino, hdr, n, boff + 23, &mut ib);
                let ic = u16::from_le_bytes(ib);
                if ic != 0 {
                    it.icon_id = ic as u8;
                }
            }
        } else if sid == 0x0009 && blen >= 1 {
            let mut b = [0u8; 1];
            if read_cached(api, ino, hdr, n, boff, &mut b) == 1 {
                exec_type = b[0];
            }
        } else if sid == 0x0004 && blen >= 4 {
            assets_off = boff;
            assets_len = blen;
        }

        off += (slen + 3) & !3;
        s += 1;
    }

    // KrxExecType::App == 1 (2=Service, 3=Daemon, 4=Driver, 5=Module)
    if exec_type != 1 {
        return false;
    }
    let Some(item) = item else {
        return true;
    };

    // Load null-terminated title from string pool (works for any header size)
    if name_off >= 24 && name_off < hdr_len {
        let mut tbuf = [0u8; 12];
        let tn = read_cached(api, ino, hdr, n, name_off, &mut tbuf);
        let mut tlen = 0usize;
        while tlen < tn && tlen < 11 && tbuf[tlen] != 0 {
            tlen += 1;
        }
        if tlen > 0 {
            let mut k = 0;
            while k < item.title.len() {
                item.title[k] = 0;
                k += 1;
            }
            copy_bytes(&mut item.title, 0, subslice(&tbuf, 0, tlen));
        }
    }

    // Load embedded 8x8 and 16x16 icons from SEC_ASSETS (works past byte 256)
    if assets_len >= 4 {
        let mut a = assets_off;
        let aend = assets_off + assets_len;
        while a + 4 <= aend {
            let mut ah = [0u8; 4];
            if read_cached(api, ino, hdr, n, a, &mut ah) < 4 {
                break;
            }
            let kind = ah[0];
            let alen = ah[3] as usize;
            let data_off = a + 4;
            if data_off + alen > aend {
                break;
            }
            if kind == 1 && alen >= 8 {
                let _ = read_cached(api, ino, hdr, n, data_off, &mut item.icon_8);
                item.has_i8 = 1;
            } else if kind == 2 && alen >= 32 {
                let _ = read_cached(api, ino, hdr, n, data_off, &mut item.icon_16);
                item.has_i16 = 1;
            }
            a = data_off + ((alen + 3) & !3);
        }
    }

    true
}

const MAX_ORD: usize = 24;

fn fnv16_ci(name: &[u8]) -> u16 {
    let mut h = 0x811Cu16;
    let mut i = 0usize;
    while i < name.len() {
        let c = unsafe { *name.as_ptr().add(i) } | 32;
        h = (h ^ (c as u16)).wrapping_mul(0x0101);
        i += 1;
    }
    h | 1
}

fn block_entry(_cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    let st = unsafe { &mut *(param as *mut State) };
    let mut ent_u = core::mem::MaybeUninit::<[KrxDirEntry; 1]>::uninit();
    let entries = unsafe { &mut *ent_u.as_mut_ptr() };
    let mut ord_raw = [0u8; MAX_ORD * 2];
    let ord_n = (api.read_file(ORD_PATH, &mut ord_raw) >> 1).min(MAX_ORD);

    let mut rec_ino = [0u16; MAX_ORD];
    let mut rec_off = [0u16; MAX_ORD];
    let mut rec_key = [0u8; MAX_ORD];
    let mut cnt = 0usize;
    let mut dir_off = 0u16;
    loop {
        if api.list_dir_page(b"/apps", dir_off as u32, entries) == 0 {
            break;
        }
        let e = &entries[0];
        let cur_off = dir_off;
        dir_off += 1;
        let name = cstr(&e.name);
        if e.is_dir == 0 && e.size > 0 && is_pkg_file(name) && cnt < MAX_ORD {
            let h = fnv16_ci(name);
            let mut k = (cnt as u8) + 32;
            let mut oi = 0usize;
            while oi < ord_n {
                let oh = u16::from_le_bytes([
                    unsafe { *ord_raw.get_unchecked(oi << 1) },
                    unsafe { *ord_raw.get_unchecked((oi << 1) + 1) },
                ]);
                if oh == h {
                    k = oi as u8;
                    break;
                }
                oi += 1;
            }
            if ord_n == 0 {
                if eq_ci(name, b"vfo.pkg") {
                    k = 0;
                } else if eq_ci(name, b"settings.pkg") {
                    k = 1;
                }
            }
            unsafe {
                *rec_ino.get_unchecked_mut(cnt) = e.ino;
                *rec_off.get_unchecked_mut(cnt) = cur_off;
                *rec_key.get_unchecked_mut(cnt) = k;
            }
            cnt += 1;
        }
    }

    let mut i = 1usize;
    while i < cnt {
        let ino = unsafe { *rec_ino.get_unchecked(i) };
        let off = unsafe { *rec_off.get_unchecked(i) };
        let kv = unsafe { *rec_key.get_unchecked(i) };
        let mut j = i;
        while j > 0 && unsafe { *rec_key.get_unchecked(j - 1) } > kv {
            unsafe {
                *rec_ino.get_unchecked_mut(j) = *rec_ino.get_unchecked(j - 1);
                *rec_off.get_unchecked_mut(j) = *rec_off.get_unchecked(j - 1);
                *rec_key.get_unchecked_mut(j) = *rec_key.get_unchecked(j - 1);
            }
            j -= 1;
        }
        unsafe {
            *rec_ino.get_unchecked_mut(j) = ino;
            *rec_off.get_unchecked_mut(j) = off;
            *rec_key.get_unchecked_mut(j) = kv;
        }
        i += 1;
    }

    st.win_len = 0;
    let mut i = 0usize;
    while i < cnt {
        if (i as u16) >= st.win_start && (st.win_len as usize) < MAX_WIN {
            let ino = unsafe { *rec_ino.get_unchecked(i) };
            let off = unsafe { *rec_off.get_unchecked(i) };
            if api.list_dir_page(b"/apps", off as u32, entries) != 0 {
                let name = cstr(&entries[0].name);
                if hydrate_slot(
                    api,
                    ino,
                    off,
                    name,
                    unsafe { st.items.get_unchecked_mut(st.win_len as usize) },
                ) {
                    st.win_len += 1;
                }
            }
        }
        i += 1;
    }

    st.total_apps = cnt as u16;
    st.dirty_scan = 0;
    0
}

krx_entry!(block_entry);
