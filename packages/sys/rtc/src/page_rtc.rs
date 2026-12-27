//! P1 v2 Block 2 (`page_rtc`): Gregorian civil RTC read/write helper (`<= 2,048 B`).
#![no_std]
#![no_main]

use kern_sdk::{KrxApiTable, krx_entry};

fn entry(op: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 1;
    }
    if op == 0 {
        let out = unsafe { &mut *(param as *mut [u8; 7]) };
        *out = kern_sdk::rtc::read_local_civil(api);
        0
    } else {
        let inp = unsafe { &*(param as *const [u8; 7]) };
        let yr = (inp[0] as u16) | ((inp[1] as u16) << 8);
        u32::from(!kern_sdk::rtc::write_local_civil(
            api, yr, inp[2], inp[3], inp[4], inp[5], inp[6],
        ))
    }
}

krx_entry!(entry);
