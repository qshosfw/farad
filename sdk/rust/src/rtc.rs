//! Gregorian civil calendar helpers over the kernel's monotonic UTC Unix clock
//! (`Op::SysQuery(RTC_GET)` / `Op::SysQuery(RTC_SET)` + `prop::TZ_QUARTER`).

use crate::{KrxApiTable, Op, prop, sub};

#[inline(always)]
fn udiv32(api: &KrxApiTable, num: u32, den: u32) -> u32 {
    api.call_op(Op::SysDiv, num as usize, den as usize, 0) as u32
}

#[inline(always)]
const fn is_unix_leap(year: u16) -> bool {
    (year & 3) == 0 && year != 2100
}

#[inline(always)]
const fn unix_dim(year: u16, month: u8) -> u8 {
    if month == 2 {
        28 + is_unix_leap(year) as u8
    } else {
        30 + (((0x15AAu16 >> month) & 1) as u8)
    }
}

/// Local timezone offset in seconds from `prop::TZ_QUARTER` (`0..=104`, `48 = UTC+00:00`).
#[inline(always)]
pub fn tz_offset_secs(api: &KrxApiTable) -> i32 {
    ((api.prop_get(prop::TZ_QUARTER).min(104) as i32) - 48) * 900
}

/// Current UTC Unix timestamp in seconds from the kernel clock.
#[inline(always)]
pub fn now_unix_utc(api: &KrxApiTable) -> u32 {
    api.call_op(Op::SysQuery, sub::sys_query::RTC_GET as usize, 0, 0) as u32
}

/// Current local Unix timestamp in seconds (UTC + configured timezone offset).
#[inline(never)]
pub fn now_unix_local(api: &KrxApiTable) -> u32 {
    let utc = now_unix_utc(api);
    let tz = tz_offset_secs(api);
    utc.wrapping_add(tz as u32)
}

/// Current local `(hour, min, sec)` without full calendar decomposition.
#[inline(never)]
pub fn read_local_hms(api: &KrxApiTable) -> (u8, u8, u8) {
    let local = now_unix_local(api);
    let days = udiv32(api, local, 86_400);
    let rem = local - days * 86_400;
    let hr = udiv32(api, rem, 3600);
    let rem_m = rem - hr * 3600;
    let mn = udiv32(api, rem_m, 60);
    (hr as u8, mn as u8, (rem_m - mn * 60) as u8)
}

/// Current local Gregorian civil date/time packed as
/// `[year_lo, year_hi, month, day, hour, min, sec]`.
#[inline(never)]
pub fn read_local_civil(api: &KrxApiTable) -> [u8; 7] {
    let local = now_unix_local(api);
    let mut d = udiv32(api, local, 86_400);
    let rem = local - d * 86_400;
    let hr = udiv32(api, rem, 3600);
    let rem_m = rem - hr * 3600;
    let mn = udiv32(api, rem_m, 60);
    let sc = rem_m - mn * 60;

    let mut year = 1970u16;
    loop {
        let diy = 365 + is_unix_leap(year) as u32;
        if d < diy {
            break;
        }
        d -= diy;
        year += 1;
    }
    let mut month = 1u8;
    while month < 12 {
        let dim = unix_dim(year, month) as u32;
        if d < dim {
            break;
        }
        d -= dim;
        month += 1;
    }
    [
        (year & 0xFF) as u8,
        (year >> 8) as u8,
        month,
        (d + 1) as u8,
        hr as u8,
        mn as u8,
        sc as u8,
    ]
}

/// Sets the kernel UTC Unix clock from a local Gregorian civil date/time.
#[inline(never)]
pub fn write_local_civil(
    api: &KrxApiTable,
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    min: u8,
    sec: u8,
) -> bool {
    if year < 1970 || !(1..=12).contains(&month) || day == 0 || day > unix_dim(year, month) {
        return false;
    }
    let mut days = 0u32;
    let mut y = 1970u16;
    while y < year {
        days += 365 + is_unix_leap(y) as u32;
        y += 1;
    }
    let mut m = 1u8;
    while m < month {
        days += unix_dim(year, m) as u32;
        m += 1;
    }
    days += (day - 1) as u32;
    let local_secs = days
        .wrapping_mul(86_400)
        .wrapping_add((hour as u32) * 3600 + (min as u32) * 60 + (sec as u32));
    let utc = local_secs.wrapping_sub(tz_offset_secs(api) as u32);
    api.call_op(
        Op::SysQuery,
        sub::sys_query::RTC_SET as usize,
        utc as usize,
        1,
    ) == 0
}
