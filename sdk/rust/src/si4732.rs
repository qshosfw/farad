//! Zero-Cost Si4732-A10 All-Band RF Receiver Client (`SVC_RF_TUNER` v2).
//!
//! Works transparently alongside standard `TUNER_OP_*` calls (so generic apps like
//! `fmradio.pkg` use `si4732.drv` identically to `bk1080.drv`), while exposing the full
//! Si4732-A10 HF/AM/FM/LW/MW/SW/SSB/CW/RDS/Patch/Raw-I2C control surface with **0 B**
//! internal MCU Flash overhead.

use crate::svc::Service;
use abi::types::{KrxApiTable, SVC_OP_PROBE, SVC_RF_TUNER};

/// Service client handle bound to `SVC_RF_TUNER` (`0x5246`).
pub const TUNER: Service = Service(SVC_RF_TUNER);

// ── Demodulation Modes (`SI_OP_SET_MODE`) ────────────────────────────────────
pub const MODE_FM: u8 = 0; // 64.0..108.0 MHz (10 kHz units in TUNER_OP_TUNE)
pub const MODE_AM: u8 = 1; // 150..30000 kHz LW/MW/SW (1 kHz units)
pub const MODE_LSB: u8 = 2; // Lower Sideband (AN332 SSB patch)
pub const MODE_USB: u8 = 3; // Upper Sideband (AN332 SSB patch)
pub const MODE_CW: u8 = 4; // CW (USB + narrow SSB filter + BFO)

// ── Extended `SVC_RF_TUNER` v2 Operations (`0x10..=0x1B`) ────────────────────
pub const SI_OP_SET_MODE: u32 = 0x10; // param: MODE_* (0..=4)
pub const SI_OP_SET_BFO: u32 = 0x11; // param: i16 Hz (-16000..=+16000)
pub const SI_OP_SET_BW: u32 = 0x12; // param: AM 0..=6 (+bit8 AMPLFLT); SSB 0..=5 (+bit4 SBCUTFLT, +bit8 AFC_DIS)
pub const SI_OP_SET_AGC: u32 = 0x13; // param: bit 8 = disable AGC, bits 0..5 = manual atten dB
pub const SI_OP_SET_PROP: u32 = 0x14; // param: (prop_id << 16) | value
pub const SI_OP_GET_PROP: u32 = 0x15; // param: prop_id -> returns u16 value or u32::MAX
pub const SI_OP_SET_AVC: u32 = 0x16; // param: bits 0..7 = AVC max gain dB (12..=127), bits 8..15 = soft-mute max atten dB (0..=32)
pub const SI_OP_SET_ANT_CAP: u32 = 0x17; // param: 0 = auto, 1..=191 (FM) or 1..=6143 (AM/SW)
pub const SI_OP_RDS_POLL: u32 = 0x18; // param: *mut SiRdsGroup -> returns 1 if group read, 0 if FIFO empty
pub const SI_OP_GET_RSQ: u32 = 0x19; // param: *mut SiRsqStatus -> returns 0 on OK
pub const SI_OP_LOAD_PATCH: u32 = 0x1A; // param: 0 = `/sys/si4732_ssb.pat`, else *const SiPatchPath
pub const SI_OP_RAW_IO: u32 = 0x1B; // param: *mut SiRawIo (CTS-gated raw I2C command/response)

/// Bandwidth bitflags for `SI_OP_SET_BW`.
pub const BW_FLAG_SBCUTFLT: u32 = 1 << 4; // SSB: enable sideband cutoff filter
pub const BW_FLAG_AMPLFLT: u32 = 1 << 8; // AM: enable 50/60 Hz power-line noise rejection
pub const BW_FLAG_AFC_DIS: u32 = 1 << 8; // SSB: disable DSP AFC (default on)

/// `16 B` ($2^4$) hardware FM RDS/RBDS group returned by `SI_OP_RDS_POLL`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SiRdsGroup {
    pub block_a: u16,
    pub block_b: u16,
    pub block_c: u16,
    pub block_d: u16,
    pub sync_flags: u8, // byte 2 of FM_RDS_STATUS (bit 0 = RDSSYNC)
    pub fifo_used: u8,  // byte 3 of FM_RDS_STATUS
    pub ble_errors: u8, // byte 12 of FM_RDS_STATUS (2 bits/block: A[7:6] B[5:4] C[3:2] D[1:0])
    pub status: u8,     // byte 0 of FM_RDS_STATUS
    pub _pad: [u8; 4],
}

/// `16 B` ($2^4$) full Si4732 RSQ & receiver telemetry returned by `SI_OP_GET_RSQ`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct SiRsqStatus {
    pub bfo_hz: i16,
    pub ant_cap: u16,
    pub rssi: u8,       // dBuV (0..=127)
    pub snr: u8,        // dB (0..=127)
    pub multipath: u8,  // FM multipath (0..=100), 0 in AM/SSB
    pub blend: u8,      // FM stereo blend % (bit 7 = pilot, bits 0..6 = blend)
    pub freq_off: i8,   // Signed frequency offset (kHz)
    pub rsq_flags: u8,  // bit 0=VALID, bit 1=AFCRL, bit 3=SMUTE, bit 5=SSB_LOADED
    pub mode: u8,       // MODE_*
    pub bw_idx: u8,     // active bandwidth index
    pub agc_atten: u8,  // bits 0..5=atten dB, bit 7=AGC disabled
    pub avc_max_db: u8, // AM/SSB AVC max gain dB
    pub _pad: [u8; 2],
}

/// KernFS patch path descriptor for `SI_OP_LOAD_PATCH`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SiPatchPath {
    pub ptr: *const u8,
    pub len: u16,
    pub _pad: u16,
}

/// CTS-gated raw I2C command/response descriptor for `SI_OP_RAW_IO`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SiRawIo {
    pub cmd: *const u8,
    pub resp: *mut u8,
    pub cmd_len: u8,
    pub resp_len: u8,
    pub cts_ms: u16,
}

/// Returns `true` if the active `SVC_RF_TUNER` driver supports Si4732 v2 extended controls.
#[inline(always)]
pub fn is_si4732(api: &KrxApiTable) -> bool {
    matches!(TUNER.call(api, SVC_OP_PROBE, core::ptr::null()), Some(v) if v >= 2)
}

#[inline(always)]
pub fn set_mode(api: &KrxApiTable, mode: u8) -> bool {
    TUNER.call(api, SI_OP_SET_MODE, mode as usize as *const ()) == Some(0)
}

#[inline(always)]
pub fn set_bfo(api: &KrxApiTable, bfo_hz: i16) -> bool {
    TUNER.call(api, SI_OP_SET_BFO, (bfo_hz as u16) as usize as *const ()) == Some(0)
}

#[inline(always)]
pub fn set_bw(api: &KrxApiTable, bw_and_flags: u32) -> bool {
    TUNER.call(api, SI_OP_SET_BW, bw_and_flags as usize as *const ()) == Some(0)
}

#[inline(always)]
pub fn set_agc(api: &KrxApiTable, disable_agc: bool, atten_db: u8) -> bool {
    let p = (usize::from(disable_agc) << 8) | ((atten_db & 0x3F) as usize);
    TUNER.call(api, SI_OP_SET_AGC, p as *const ()) == Some(0)
}

#[inline(always)]
pub fn set_avc(api: &KrxApiTable, avc_max_db: u8, soft_mute_max_db: u8) -> bool {
    let p = ((soft_mute_max_db as usize) << 8) | (avc_max_db as usize);
    TUNER.call(api, SI_OP_SET_AVC, p as *const ()) == Some(0)
}

#[inline(always)]
pub fn set_ant_cap(api: &KrxApiTable, cap: u16) -> bool {
    TUNER.call(api, SI_OP_SET_ANT_CAP, cap as usize as *const ()) == Some(0)
}

#[inline(always)]
pub fn set_prop(api: &KrxApiTable, prop_id: u16, val: u16) -> bool {
    let p = ((prop_id as usize) << 16) | (val as usize);
    TUNER.call(api, SI_OP_SET_PROP, p as *const ()) == Some(0)
}

#[inline(always)]
pub fn get_prop(api: &KrxApiTable, prop_id: u16) -> Option<u16> {
    match TUNER.call(api, SI_OP_GET_PROP, prop_id as usize as *const ()) {
        Some(v) if v != u32::MAX => Some(v as u16),
        _ => None,
    }
}

#[inline(always)]
pub fn rds_poll(api: &KrxApiTable, out: &mut SiRdsGroup) -> bool {
    TUNER.call(api, SI_OP_RDS_POLL, out as *mut SiRdsGroup as *const ()) == Some(1)
}

#[inline(always)]
pub fn get_rsq(api: &KrxApiTable, out: &mut SiRsqStatus) -> bool {
    TUNER.call(api, SI_OP_GET_RSQ, out as *mut SiRsqStatus as *const ()) == Some(0)
}

#[inline(always)]
pub fn load_patch(api: &KrxApiTable, path: Option<&[u8]>) -> bool {
    match path {
        None => TUNER.call(api, SI_OP_LOAD_PATCH, core::ptr::null()) == Some(0),
        Some(p) => {
            let req = SiPatchPath {
                ptr: p.as_ptr(),
                len: p.len() as u16,
                _pad: 0,
            };
            TUNER.call(
                api,
                SI_OP_LOAD_PATCH,
                &req as *const SiPatchPath as *const (),
            ) == Some(0)
        }
    }
}

#[inline(always)]
pub fn raw_io(api: &KrxApiTable, io: &mut SiRawIo) -> bool {
    TUNER.call(api, SI_OP_RAW_IO, io as *mut SiRawIo as *const ()) == Some(0)
}
