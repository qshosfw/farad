//! P1 v2 Block 1 (`PAGE_ROGER_FS`): Dynamic `/user/rogers/*.ton` (`KT\x01`) 12-Preset Provisioner
//! & Live `/pref/audio.cfg` Roger Beep Sync (`0 B` resident RAM).
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, nth_packed_slice, util::copy_bytes};
use shared::*;

const ROGER_FILES: &[u8] = b"\
01_classic.ton\002_mototrbo.ton\003_apx_tpt.ton\004_cobra.ton\0\
05_uv5rc.ton\006_police.ton\007_quindar.ton\008_t40.ton\0\
09_tlkr80.ton\010_tiny.ton\011_ring1.ton\012_ring2.ton\0";

#[inline(never)]
fn build_roger_path(idx0: u8, out: &mut [u8; 32]) -> usize {
    let p = copy_bytes(out, 0, b"/user/rogers/");
    copy_bytes(out, p, nth_packed_slice(ROGER_FILES, idx0.min(11)))
}

#[inline(never)]
fn seed_roger_files(api: &KrxApiTable) {
    let mut probe = [0u8; 4];
    if api.read_file_at(b"/user/rogers/01_classic.ton", 0, &mut probe) == 4 && &probe[..2] == b"KT" {
        return;
    }
    let mut path = [0u8; 32];
    let mut kt = [0u8; 36];
    let mut r = 0u8;
    while r < 12 {
        let plen = build_roger_path(r, &mut path);
        kt[0] = b'K';
        kt[1] = b'T';
        kt[2] = 1;
        let mut cnt = 0usize;
        while cnt < 8 {
            let (hz, dur) = roger_note(r + 1, cnt as u8);
            if dur == 0 { break; }
            let hb = hz.to_be_bytes();
            let db = dur.to_be_bytes();
            let o = 4 + (cnt << 2);
            kt[o] = hb[0]; kt[o + 1] = hb[1];
            kt[o + 2] = db[0]; kt[o + 3] = db[1];
            cnt += 1;
        }
        kt[3] = cnt as u8;
        let _ = api.write_file(&path[..plen], &kt[..4 + (cnt << 2)]);
        r += 1;
    }
}

#[inline(never)]
fn sync_audio_roger(api: &KrxApiTable, roger_idx: u8) {
    let mut cfg = [0u8; 84];
    if api.read_file(b"/pref/audio.cfg", &mut cfg) < 84 {
        return;
    }
    if roger_idx == 0 {
        cfg[4] = 0;
    } else {
        cfg[4] = 1;
        let mut path = [0u8; 32];
        let plen = build_roger_path(roger_idx - 1, &mut path);
        let mut i = 0usize;
        while i < 32 {
            cfg[12 + i] = if i < plen { path[i] } else { 0 };
            i += 1;
        }
    }
    let crc = api.crc32(&cfg[..80]).to_le_bytes();
    cfg[80] = crc[0]; cfg[81] = crc[1]; cfg[82] = crc[2]; cfg[83] = crc[3];
    if api.write_file(b"/pref/audio.cfg", &cfg) {
        let _ = api.reload_config();
    }
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let s = unsafe { &*(arg as *const PttState) };
    if cmd == 0 {
        seed_roger_files(api);
    } else {
        sync_audio_roger(api, s.cfg[2]);
    }
    1
}

krx_entry!(entry);
