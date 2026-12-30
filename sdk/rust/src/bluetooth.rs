//! Zero-Cost Platform-Agnostic Bluetooth Service Client (`SVC_BLUETOOTH`, `0x4254`).
//!
//! Enables any Farad userland app or daemon (APRS/KISS TNC, audio streaming, HID PTT/keypad,
//! phone companion, telemetry beacons, wireless firmware updates) to interact with Bluetooth
//! cleanly over `ServiceRegistry` with **0 B** internal MCU Flash overhead.

use crate::svc::Service;
use abi::types::{KrxApiTable, SVC_OP_PROBE};

/// Orthogonal `ServiceRegistry` interface ID for Bluetooth (`"BT"`).
pub const SVC_BLUETOOTH: u16 = 0x4254;
/// Service client handle bound to `SVC_BLUETOOTH`.
pub const BLUETOOTH: Service = Service(SVC_BLUETOOTH);

// ── Link States (`BtStatus.link_state`) ──────────────────────────────────────
pub const LINK_OFF: u8 = 0;
pub const LINK_STARTING: u8 = 1;
pub const LINK_DISCOVERABLE: u8 = 2;
pub const LINK_CONNECTED: u8 = 3;
pub const LINK_UPDATE_HOLD: u8 = 4;

// ── Capability Flags (`BtStatus.caps`) ───────────────────────────────────────
pub const CAP_RIGWIRE: u8 = 1 << 0; // Transparent RigWire v2 over BLE GATT
pub const CAP_ENHANCED: u8 = 1 << 1; // Low-latency high-baud enhanced firmware
pub const CAP_AUDIO_ULAW: u8 = 1 << 2; // Bi-directional BLE audio streaming
pub const CAP_HID_GADGET: u8 = 1 << 3; // BLE HID PTT / keypad / media controls
pub const CAP_PERIPH_HUB: u8 = 1 << 4; // Central-mode peripheral hub (GPS/sensors)
pub const CAP_DFU_OTA: u8 = 1 << 5; // Wireless Bluetooth module firmware update

// ── `SVC_BLUETOOTH` Operations ───────────────────────────────────────────────
pub const BT_OP_GET_STATUS: u32 = 1; // param: *mut BtStatus -> 0 on OK
pub const BT_OP_SET_POWER: u32 = 2; // param: 0 = off, 1 = on -> 0 on OK
pub const BT_OP_SET_NAME: u32 = 3; // param: *const BtSlice (<= 20 B) -> 0 on OK
pub const BT_OP_ADVERTISE: u32 = 4; // param: 0 -> re-broadcast advertising name
pub const BT_OP_SET_BAUD: u32 = 5; // param: baud rate (115200..921600)
pub const BT_OP_SET_UPDATE: u32 = 6; // param: 0 = normal, 1 = wireless update hold
pub const BT_OP_SEND_RAW: u32 = 7; // param: *const BtSlice -> bytes written
pub const BT_OP_RECV_RAW: u32 = 8; // param: *mut BtSlice -> bytes read

/// `32 B` ($2^5$) orthogonal Bluetooth telemetry & capability snapshot.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct BtStatus {
    pub link_state: u8,
    pub caps: u8,
    pub baud_khz: u16, // e.g. 115 (115.2k), 921 (921.6k)
    pub rx_frames: u16,
    pub tx_frames: u16,
    pub ble_mac: [u8; 6],
    pub host_mac: [u8; 6],
    pub name_len: u8,
    pub flags: u8,
    pub name: [u8; 10],
}

/// Compact byte-slice descriptor for `BT_OP_SET_NAME`, `BT_OP_SEND_RAW`, `BT_OP_RECV_RAW`.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BtSlice {
    pub ptr: *mut u8,
    pub len: u16,
    pub _pad: u16,
}

#[inline(always)]
pub fn available(api: &KrxApiTable) -> bool {
    BLUETOOTH
        .call(api, SVC_OP_PROBE, core::ptr::null())
        .is_some()
}

#[inline(always)]
pub fn get_status(api: &KrxApiTable, out: &mut BtStatus) -> bool {
    BLUETOOTH.call(api, BT_OP_GET_STATUS, out as *mut BtStatus as *const ()) == Some(0)
}

#[inline(always)]
pub fn set_power(api: &KrxApiTable, on: bool) -> bool {
    BLUETOOTH.call(api, BT_OP_SET_POWER, usize::from(on) as *const ()) == Some(0)
}

#[inline(always)]
pub fn set_name(api: &KrxApiTable, name: &[u8]) -> bool {
    let s = BtSlice {
        ptr: name.as_ptr() as *mut u8,
        len: name.len().min(20) as u16,
        _pad: 0,
    };
    BLUETOOTH.call(api, BT_OP_SET_NAME, &s as *const BtSlice as *const ()) == Some(0)
}

#[inline(always)]
pub fn advertise(api: &KrxApiTable) -> bool {
    BLUETOOTH.call(api, BT_OP_ADVERTISE, core::ptr::null()) == Some(0)
}

#[inline(always)]
pub fn set_baud(api: &KrxApiTable, baud: u32) -> bool {
    BLUETOOTH.call(api, BT_OP_SET_BAUD, baud as usize as *const ()) == Some(0)
}

#[inline(always)]
pub fn set_update_mode(api: &KrxApiTable, hold: bool) -> bool {
    BLUETOOTH.call(api, BT_OP_SET_UPDATE, usize::from(hold) as *const ()) == Some(0)
}

#[inline(always)]
pub fn send_raw(api: &KrxApiTable, data: &[u8]) -> usize {
    let s = BtSlice {
        ptr: data.as_ptr() as *mut u8,
        len: data.len() as u16,
        _pad: 0,
    };
    BLUETOOTH
        .call(api, BT_OP_SEND_RAW, &s as *const BtSlice as *const ())
        .unwrap_or(0) as usize
}

#[inline(always)]
pub fn recv_raw(api: &KrxApiTable, dst: &mut [u8]) -> usize {
    let mut s = BtSlice {
        ptr: dst.as_mut_ptr(),
        len: dst.len() as u16,
        _pad: 0,
    };
    BLUETOOTH
        .call(api, BT_OP_RECV_RAW, &mut s as *mut BtSlice as *const ())
        .unwrap_or(0) as usize
}
