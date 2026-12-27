//! Optional platform-agnostic GNSS client over the orthogonal `ServiceRegistry` (`SVC_GNSS`).
//!
//! Zero ABI syscall bloat & zero internal Flash overhead: every call routes through
//! [`crate::svc::Service`] (`Op::ProcCtl(SVC_RES)`). When no GNSS daemon (`gnss.mod`) is
//! installed or active, every helper degrades cleanly to `None` / `false`.

use crate::svc::Service;
use abi::{
    GNSS_OP_COLD_START, GNSS_OP_GET_FIX, GNSS_OP_GET_INFO, GNSS_OP_GET_LAST_LINE, GNSS_OP_GET_SATS,
    GNSS_OP_GET_SKY, GNSS_OP_SEND_RAW, GNSS_OP_SET_CONSTELLATION, GNSS_OP_SET_RATE, KrxApiTable,
    KrxGnssFix, KrxGnssSat, KrxGnssSatSummary, SVC_GNSS,
};

pub use abi::{
    GNSS_CONST_BEIDOU, GNSS_CONST_GALILEO, GNSS_CONST_GLONASS, GNSS_CONST_GPS, GNSS_CONST_QZSS,
    GNSS_CONST_SBAS,
};

pub const GNSS: Service = Service(SVC_GNSS);

/// Returns `true` when a GNSS service provider (`gnss.mod` / companion bridge) is registered.
#[inline(always)]
pub fn available(api: &KrxApiTable) -> bool {
    GNSS.available(api)
}

/// Provider interface version (`None` if no GNSS service is installed).
#[inline(always)]
pub fn version(api: &KrxApiTable) -> Option<u32> {
    GNSS.version(api)
}

/// Fetch the latest 32-byte fixed-point GNSS fix (`None` if provider absent or call fails).
#[inline(always)]
pub fn get_fix(api: &KrxApiTable) -> Option<KrxGnssFix> {
    let mut fix = KrxGnssFix::default();
    if GNSS.call(
        api,
        GNSS_OP_GET_FIX,
        &mut fix as *mut KrxGnssFix as *const (),
    ) == Some(0)
    {
        Some(fix)
    } else {
        None
    }
}

/// Fetch the latest 16-byte per-constellation reception & HDOP summary.
#[inline(always)]
pub fn get_sats(api: &KrxApiTable) -> Option<KrxGnssSatSummary> {
    let mut sats = KrxGnssSatSummary::default();
    if GNSS.call(
        api,
        GNSS_OP_GET_SATS,
        &mut sats as *mut KrxGnssSatSummary as *const (),
    ) == Some(0)
    {
        Some(sats)
    } else {
        None
    }
}

/// Request a volatile constellation bitmask (`GNSS_CONST_*`). Never burns receiver NVM.
#[inline(always)]
pub fn set_constellations(api: &KrxApiTable, mask: u8) -> bool {
    GNSS.call(api, GNSS_OP_SET_CONSTELLATION, mask as usize as *const ()) == Some(0)
}

/// Request a fix update rate in Hz (`1..=10`).
#[inline(always)]
pub fn set_rate_hz(api: &KrxApiTable, hz: u8) -> bool {
    GNSS.call(api, GNSS_OP_SET_RATE, hz as usize as *const ()) == Some(0)
}

/// Trigger a volatile cold start (clears ephemeris without touching receiver flash).
#[inline(always)]
pub fn cold_start(api: &KrxApiTable) -> bool {
    GNSS.call(api, GNSS_OP_COLD_START, core::ptr::null()) == Some(0)
}

/// Query NUL-terminated receiver identity string (`IC=/SW=/MO=`) into `out`; returns byte length.
#[inline(always)]
pub fn get_info(api: &KrxApiTable, out: &mut [u8; 64]) -> usize {
    GNSS.call(api, GNSS_OP_GET_INFO, out.as_mut_ptr() as *const ())
        .unwrap_or(0)
        .min(64) as usize
}

/// Fetch up to 12 live tracked satellites (`[KrxGnssSat; 12]`) for polar skyplots & SNR bar charts.
#[inline(always)]
pub fn get_sky(api: &KrxApiTable, out: &mut [KrxGnssSat; 12]) -> usize {
    GNSS.call(api, GNSS_OP_GET_SKY, out.as_mut_ptr() as *const ())
        .unwrap_or(0)
        .min(12) as usize
}

/// Send a raw NUL-terminated NMEA/CASIC command body (e.g. `b"PCAS06,1\0"`) via `gnss.dmn`.
#[inline(always)]
pub fn send_raw(api: &KrxApiTable, nul_terminated_body: &[u8]) -> bool {
    GNSS.call(
        api,
        GNSS_OP_SEND_RAW,
        nul_terminated_body.as_ptr() as *const (),
    ) == Some(0)
}

/// Copy the most recent raw NMEA sentence into `out` (NUL-terminated); returns rolling line seq.
#[inline(always)]
pub fn get_last_line(api: &KrxApiTable, out: &mut [u8; 64]) -> u32 {
    GNSS.call(api, GNSS_OP_GET_LAST_LINE, out.as_mut_ptr() as *const ())
        .unwrap_or(0)
}

/// Zero-float 6-character Maidenhead grid locator encoder (e.g. `b"JN58sc"`) from `deg * 1e7`.
///
/// Uses pure 32-bit arithmetic (never pulls in `__aeabi_uldivmod`). Returns `None` if
/// coordinates are out of range (`|lat| > 90°` or `|lon| > 180°`).
pub const fn maidenhead_6(lat_e7: i32, lon_e7: i32) -> Option<[u8; 6]> {
    if lat_e7 < -900_000_000
        || lat_e7 > 900_000_000
        || lon_e7 < -1_800_000_000
        || lon_e7 > 1_800_000_000
    {
        return None;
    }
    // 360 * 1e7 = 3_600_000_000 fits cleanly in u32 (u32::MAX = 4_294_967_295).
    let lon_u = if lon_e7 == 1_800_000_000 {
        3_599_999_999u32
    } else {
        (lon_e7 as i64 + 1_800_000_000) as u32
    };
    let lat_u = if lat_e7 == 900_000_000 {
        1_799_999_999u32
    } else {
        (lat_e7 + 900_000_000) as u32
    };

    let f_lon = (lon_u / 200_000_000) as u8;
    let f_lat = (lat_u / 100_000_000) as u8;
    let r_lon = lon_u - (f_lon as u32) * 200_000_000;
    let r_lat = lat_u - (f_lat as u32) * 100_000_000;

    let s_lon = (r_lon / 20_000_000) as u8;
    let s_lat = (r_lat / 10_000_000) as u8;
    let r2_lon = r_lon - (s_lon as u32) * 20_000_000;
    let r2_lat = r_lat - (s_lat as u32) * 10_000_000;

    // 20_000_000 / 24 = 833_333.33 -> (r2_lon * 24) fits in u32 (max 480_000_000)
    let sub_lon = ((r2_lon * 24) / 20_000_000) as u8;
    let sub_lat = ((r2_lat * 24) / 10_000_000) as u8;

    Some([
        b'A' + f_lon,
        b'A' + f_lat,
        b'0' + s_lon,
        b'0' + s_lat,
        b'a' + sub_lon,
        b'a' + sub_lat,
    ])
}

/// Hardware-divider (`Op::SysDiv`) 6-character Maidenhead encoder for Cortex-M0+ `.krx` pages
/// (zero software `__aeabi_uidiv` and zero unaligned struct copies).
#[inline(never)]
pub fn maidenhead_6_hw(api: &KrxApiTable, lat_e7: i32, lon_e7: i32, out: &mut [u8; 6]) -> bool {
    if lat_e7 < -900_000_000
        || lat_e7 > 900_000_000
        || lon_e7 < -1_800_000_000
        || lon_e7 > 1_800_000_000
    {
        return false;
    }
    let div = |n: u32, d: u32| api.call_op(abi::Op::SysDiv, n as usize, d as usize, 0) as u32;
    let lon_u = if lon_e7 == 1_800_000_000 {
        3_599_999_999u32
    } else {
        (lon_e7 as u32).wrapping_add(1_800_000_000)
    };
    let lat_u = if lat_e7 == 900_000_000 {
        1_799_999_999u32
    } else {
        (lat_e7 + 900_000_000) as u32
    };
    let f_lon = div(lon_u, 200_000_000);
    let f_lat = div(lat_u, 100_000_000);
    let r_lon = lon_u - f_lon * 200_000_000;
    let r_lat = lat_u - f_lat * 100_000_000;
    let s_lon = div(r_lon, 20_000_000);
    let s_lat = div(r_lat, 10_000_000);
    let r2_lon = r_lon - s_lon * 20_000_000;
    let r2_lat = r_lat - s_lat * 10_000_000;
    let sub_lon = div(r2_lon * 24, 20_000_000);
    let sub_lat = div(r2_lat * 24, 10_000_000);
    out[0] = b'A' + f_lon as u8;
    out[1] = b'A' + f_lat as u8;
    out[2] = b'0' + s_lon as u8;
    out[3] = b'0' + s_lat as u8;
    out[4] = b'a' + sub_lon as u8;
    out[5] = b'a' + sub_lat as u8;
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maidenhead_6_matches_known_reference_locations() {
        // Munich (48.1173 N, 11.5167 E) -> JN58sc
        assert_eq!(maidenhead_6(481_173_000, 115_166_666), Some(*b"JN58sc"));
        // San Francisco (37.7749 N, 122.4194 W) -> CM87ss
        assert_eq!(maidenhead_6(377_749_000, -1_224_194_000), Some(*b"CM87ss"));
        // Out of bounds rejected
        assert_eq!(maidenhead_6(900_000_001, 0), None);
        assert_eq!(maidenhead_6(0, -1_800_000_001), None);
    }
}
