//! Optional platform-agnostic GNSS client over the orthogonal `ServiceRegistry` (`SVC_GNSS`).
//!
//! Zero ABI syscall bloat & zero internal Flash overhead: every call routes through
//! [`crate::svc::Service`] (`Op::ProcCtl(SVC_RES)`). When no GNSS daemon (`gnss.mod`) is
//! installed or active, every helper degrades cleanly to `None` / `false`.

use crate::svc::Service;
use abi::{
    GNSS_OP_COLD_START, GNSS_OP_GET_FIX, GNSS_OP_GET_INFO, GNSS_OP_GET_SATS,
    GNSS_OP_SET_CONSTELLATION, GNSS_OP_SET_RATE, KrxApiTable, KrxGnssFix, KrxGnssSatSummary,
    SVC_GNSS,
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

/// Zero-float 6-character Maidenhead grid locator encoder (e.g. `b"JN58td"`) from `deg * 1e7`.
///
/// Returns `None` if coordinates are out of range (`|lat| > 90°` or `|lon| > 180°`).
/// Shared across APRS, VFO overlay, and QSO logger apps with 0 B kernel Flash overhead.
pub const fn maidenhead_6(lat_e7: i32, lon_e7: i32) -> Option<[u8; 6]> {
    if lat_e7 < -900_000_000
        || lat_e7 > 900_000_000
        || lon_e7 < -1_800_000_000
        || lon_e7 > 1_800_000_000
    {
        return None;
    }
    // Shift to [0, 360*1e7) and [0, 180*1e7); clamp exact upper boundary to last subsquare.
    let lon_u = if lon_e7 == 1_800_000_000 {
        3_599_999_999u64
    } else {
        (lon_e7 as i64 + 1_800_000_000) as u64
    };
    let lat_u = if lat_e7 == 900_000_000 {
        1_799_999_999u64
    } else {
        (lat_e7 as i64 + 900_000_000) as u64
    };

    // Field: 20° lon (200_000_000), 10° lat (100_000_000)
    let f_lon = (lon_u / 200_000_000) as u8;
    let f_lat = (lat_u / 100_000_000) as u8;
    let r_lon = lon_u % 200_000_000;
    let r_lat = lat_u % 100_000_000;

    // Square: 2° lon (20_000_000), 1° lat (10_000_000)
    let s_lon = (r_lon / 20_000_000) as u8;
    let s_lat = (r_lat / 10_000_000) as u8;
    let r2_lon = r_lon % 20_000_000;
    let r2_lat = r_lat % 10_000_000;

    // Subsquare: 5' lon (20_000_000 / 24), 2.5' lat (10_000_000 / 24)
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
