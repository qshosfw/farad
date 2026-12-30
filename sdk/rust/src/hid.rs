//! App-Agnostic `usb.hid.*` Zero-Wear SRAM Hook Protocol (`usb_hid.mod`).
//!
//! Allows any package, service, or scripting engine to send USB HID reports,
//! type text/keycap/QMK macro strings, or trigger saved macro slots via
//! volatile SRAM (`ipc_handoff`) with **0 SPI Flash wear** and **0 B base
//! firmware Flash overhead**.

use abi::types::KrxApiTable;

/// Default installed path of the USB HID module.
pub const MODULE_PATH: &[u8] = b"/apps/usb_hid.mod";

/// Volatile SRAM handoff slots consumed by `usb_hid.mod`.
pub const HANDOFF_CMD: u8 = 0x1A;
pub const HANDOFF_TEXT: u8 = 1;

/// Canonical hook point names declared in `packages/usb/hid/krx.toml`.
pub const HOOK_OPEN: &[u8] = b"usb.hid.open";
pub const HOOK_KBD: &[u8] = b"usb.hid.kbd";
pub const HOOK_MOUSE: &[u8] = b"usb.hid.mouse";
pub const HOOK_MEDIA: &[u8] = b"usb.hid.media";
pub const HOOK_SYS: &[u8] = b"usb.hid.sys";
pub const HOOK_PAD: &[u8] = b"usb.hid.gamepad";
pub const HOOK_REPORT: &[u8] = b"usb.hid.report";
pub const HOOK_TYPE: &[u8] = b"usb.hid.type";
pub const HOOK_MACRO: &[u8] = b"usb.hid.macro";
pub const HOOK_STOP: &[u8] = b"usb.hid.stop";

/// Stage a text / keycap / QMK macro string (`<= 31 B`) for typing on the host keyboard.
#[inline]
pub fn stage_type(api: &KrxApiTable, text: &[u8]) -> bool {
    api.ipc_handoff_put(HANDOFF_CMD, text)
}

/// Stage text in slot `1` and launch `usb_hid.mod` (compatible with scripting `handoff(1, text)`).
#[inline]
pub fn launch_type(api: &KrxApiTable, text: &[u8]) -> bool {
    api.ipc_handoff_put(HANDOFF_TEXT, text) && api.launch_pkg(MODULE_PATH)
}

/// Stage a macro slot index (`0..=7`) for `usb.hid.macro`.
#[inline]
pub fn stage_macro(api: &KrxApiTable, slot: u8) -> bool {
    api.ipc_handoff_put(HANDOFF_CMD, &[slot])
}

/// Stage a 6KRO keyboard report `[mods, k0..k5, flags]` (`flags & 1` = auto-release).
#[inline]
pub fn stage_kbd(api: &KrxApiTable, mods: u8, keys: [u8; 6], auto_release: bool) -> bool {
    let payload = [
        mods,
        keys[0],
        keys[1],
        keys[2],
        keys[3],
        keys[4],
        keys[5],
        u8::from(auto_release),
    ];
    api.ipc_handoff_put(HANDOFF_CMD, &payload)
}

/// Stage a mouse report `[btn, dx, dy, wheel, pan]`.
#[inline]
pub fn stage_mouse(api: &KrxApiTable, btn: u8, dx: i8, dy: i8, wheel: i8, pan: i8) -> bool {
    let payload = [btn, dx as u8, dy as u8, wheel as u8, pan as u8];
    api.ipc_handoff_put(HANDOFF_CMD, &payload)
}

/// Stage a Consumer Control media usage (`0x0000..=0x03FF`).
#[inline]
pub fn stage_media(api: &KrxApiTable, usage: u16, auto_release: bool) -> bool {
    let payload = [usage as u8, (usage >> 8) as u8, u8::from(auto_release)];
    api.ipc_handoff_put(HANDOFF_CMD, &payload)
}

/// Stage a System Control bitmask (`bit0=Power, bit1=Sleep, bit2=Wake`).
#[inline]
pub fn stage_sys(api: &KrxApiTable, bits: u8, auto_release: bool) -> bool {
    let payload = [bits & 0x07, u8::from(auto_release)];
    api.ipc_handoff_put(HANDOFF_CMD, &payload)
}

/// Stage a Gamepad report (`12` buttons + signed 8-bit `x`, `y` axes).
#[inline]
pub fn stage_gamepad(api: &KrxApiTable, buttons: u16, x: i8, y: i8) -> bool {
    let payload = [buttons as u8, (buttons >> 8) as u8, x as u8, y as u8];
    api.ipc_handoff_put(HANDOFF_CMD, &payload)
}

/// Stage a raw typed HID report (`[report_id, payload...]`, up to `10 B`).
#[inline]
pub fn stage_report(api: &KrxApiTable, report: &[u8]) -> bool {
    api.ipc_handoff_put(HANDOFF_CMD, report)
}
