//! P1 v2 Block 0 (`PAGE_MACRO`): 5-in-1 Composite USB Descriptors (CDC + HID IN/OUT),
//! Macro Loader (`/user/hid_macros.txt`), Cold Mode Builders (`MED`, `NUM`, `KEY`, `PAD`),
//! Callable `usb.hid.*` IPC Hook Decoder, and Full Printable ASCII-to-HID Encoder.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, krx_entry, textinput, types::KrxUsbExt};
use shared::*;

/// Composite USB Config (107 B): CDC (IF 0+1) + Multi-Report HID (IF 2, EP4 IN 0x84 @ 4ms, EP5 OUT 0x05 @ 8ms).
const COMP_HID_CFG: [u8; CFG_DESC_LEN] = [
    9, 2, 107, 0, 3, 1, 0, 0x80, 100,
    8, 11, 0, 2, 0x02, 0x02, 0x01, 0,
    9, 4, 0, 0, 1, 0x02, 0x02, 0x01, 0,
    5, 0x24, 0x00, 0x10, 0x01,
    5, 0x24, 0x01, 0x00, 0x01,
    4, 0x24, 0x02, 0x02,
    5, 0x24, 0x06, 0x00, 0x01,
    7, 5, 0x83, 0x03, 8, 0, 16,
    9, 4, 1, 0, 2, 0x0A, 0x00, 0x00, 0,
    7, 5, 0x02, 0x02, 64, 0, 0,
    7, 5, 0x81, 0x02, 64, 0, 0,
    9, 4, 2, 0, 2, 0x03, 0x00, 0x00, 0,
    9, 0x21, 0x11, 0x01, 0x00, 1, 0x22, 229, 0,
    7, 5, 0x84, 0x03, 16, 0, 4,
    7, 5, 0x05, 0x03, 16, 0, 8,
];

/// 5-in-1 HID Report Descriptor (229 B):
/// ID 1: 6KRO Keyboard + Host LED Output, ID 2: Consumer Control,
/// ID 3: Mouse + Wheel + AC Pan, ID 4: System Control, ID 5: Gamepad (12 btn + X/Y).
const HID_REP_DESC: [u8; REP_DESC_LEN] = [
    0x05, 0x01, 0x09, 0x06, 0xA1, 0x01, 0x85, 0x01,
    0x05, 0x07, 0x19, 0xE0, 0x29, 0xE7, 0x15, 0x00, 0x25, 0x01,
    0x75, 0x01, 0x95, 0x08, 0x81, 0x02,
    0x95, 0x01, 0x75, 0x08, 0x81, 0x01,
    0x95, 0x05, 0x75, 0x01, 0x05, 0x08, 0x19, 0x01, 0x29, 0x05, 0x91, 0x02,
    0x95, 0x01, 0x75, 0x03, 0x91, 0x01,
    0x95, 0x06, 0x75, 0x08, 0x15, 0x00, 0x25, 0x65,
    0x05, 0x07, 0x19, 0x00, 0x29, 0x65, 0x81, 0x00,
    0xC0,
    0x05, 0x0C, 0x09, 0x01, 0xA1, 0x01, 0x85, 0x02,
    0x15, 0x00, 0x26, 0xFF, 0x03, 0x19, 0x00, 0x2A, 0xFF, 0x03,
    0x75, 0x10, 0x95, 0x01, 0x81, 0x00,
    0xC0,
    0x05, 0x01, 0x09, 0x02, 0xA1, 0x01, 0x85, 0x03,
    0x09, 0x01, 0xA1, 0x00,
    0x05, 0x09, 0x19, 0x01, 0x29, 0x03, 0x15, 0x00, 0x25, 0x01,
    0x95, 0x03, 0x75, 0x01, 0x81, 0x02,
    0x95, 0x01, 0x75, 0x05, 0x81, 0x01,
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31, 0x09, 0x38,
    0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x03, 0x81, 0x06,
    0x05, 0x0C, 0x0A, 0x38, 0x02, 0x95, 0x01, 0x81, 0x06,
    0xC0, 0xC0,
    0x05, 0x01, 0x09, 0x80, 0xA1, 0x01, 0x85, 0x04,
    0x19, 0x81, 0x29, 0x83, 0x15, 0x00, 0x25, 0x01,
    0x75, 0x01, 0x95, 0x03, 0x81, 0x02,
    0x95, 0x01, 0x75, 0x05, 0x81, 0x01,
    0xC0,
    0x05, 0x01, 0x09, 0x05, 0xA1, 0x01, 0x85, 0x05,
    0x05, 0x09, 0x19, 0x01, 0x29, 0x0C, 0x15, 0x00, 0x25, 0x01,
    0x75, 0x01, 0x95, 0x0C, 0x81, 0x02,
    0x75, 0x04, 0x95, 0x01, 0x81, 0x01,
    0x05, 0x01, 0x09, 0x30, 0x09, 0x31,
    0x15, 0x81, 0x25, 0x7F, 0x75, 0x08, 0x95, 0x02, 0x81, 0x02,
    0xC0,
];

const BUILTIN_LABELS: &[u8] =
    b"Copy\0Paste\0Undo\0Redo\0Switch\0Lock\0Mute\0Shot\0";

const BUILTIN_COMBOS: [(u8, u8); 8] = [
    (0x01, 0x06), // Ctrl+C
    (0x01, 0x19), // Ctrl+V
    (0x01, 0x1D), // Ctrl+Z
    (0x03, 0x1D), // Ctrl+Shift+Z
    (0x04, 0x2B), // Alt+Tab
    (0x08, 0x0F), // GUI+L
    (0x03, 0x10), // Ctrl+Shift+M
    (0x0A, 0x16), // GUI+Shift+S
];

#[inline(never)]
fn take_t9_or_handoff(api: &KrxApiTable, st: &mut HidState) {
    let mut scr = [0u8; 40];
    fill_bytes(&mut st.type_buf, 0);
    if let Some((tag, confirmed, n)) =
        textinput::take_result_with_scratch(api, &mut scr, &mut st.type_buf)
        && confirmed
        && n > 0
    {
        if n < MACRO_LEN {
            set_byte(&mut st.type_buf, n, 0);
        }
        st.mode = MODE_MACRO;
        if tag == TAG_T9_TYPE {
            st.typing = 1;
        } else if tag == TAG_T9_EDIT && st.macro_count > 0 {
            let mut sb = [0u8; 1];
            let slot = if api.ipc_handoff_take(HANDOFF_EDIT_SLOT, &mut sb) > 0 {
                (byte_at(&sb, 0) as usize).min((st.macro_count - 1) as usize)
            } else {
                0
            };
            let dst = unsafe { st.macros.get_unchecked_mut(slot) };
            let _ = copy_bytes(dst, 0, &st.type_buf);
            st.macro_sel = slot as u8;
            st.custom_macros = 1;
        }
    } else if api.ipc_handoff_take(1, &mut st.type_buf) > 0 {
        st.mode = MODE_MACRO;
        st.typing = 1;
    }
}

#[inline(never)]
fn load_macros(api: &KrxApiTable, st: &mut HidState) {
    let mut raw = [0u8; 160];
    let n = api.read_file(b"/user/hid_macros.txt", &mut raw);
    st.macro_count = 0;
    st.custom_macros = 0;
    if n > 0 {
        let mut p = 0usize;
        while p < n && (st.macro_count as usize) < MAX_MACROS {
            let s = p;
            while p < n && byte_at(&raw, p) != b'\n' && byte_at(&raw, p) != b'\r' {
                p += 1;
            }
            if p > s {
                let idx = st.macro_count as usize;
                let dst = unsafe { st.macros.get_unchecked_mut(idx) };
                fill_bytes(dst, 0);
                let l = (p - s).min(MACRO_LEN - 1);
                let _ = copy_bytes(dst, 0, subslice(&raw, s, s + l));
                st.macro_count += 1;
            }
            while p < n && (byte_at(&raw, p) == b'\n' || byte_at(&raw, p) == b'\r') {
                p += 1;
            }
        }
        if st.macro_count > 0 {
            st.custom_macros = 1;
            return;
        }
    }
    let mut p = 0usize;
    while p < BUILTIN_LABELS.len() && (st.macro_count as usize) < MAX_MACROS {
        let mut q = p;
        while q < BUILTIN_LABELS.len() && byte_at(BUILTIN_LABELS, q) != 0 {
            q += 1;
        }
        if q > p {
            let idx = st.macro_count as usize;
            let dst = unsafe { st.macros.get_unchecked_mut(idx) };
            fill_bytes(dst, 0);
            let _ = copy_bytes(dst, 0, subslice(BUILTIN_LABELS, p, q.min(p + MACRO_LEN - 1)));
            st.macro_count += 1;
        }
        p = q + 1;
    }
}

#[inline(never)]
fn init_usb_and_macros(api: &KrxApiTable, st: &mut HidState) {
    let _ = copy_bytes(&mut st.cfg, 0, &COMP_HID_CFG);
    let _ = copy_bytes(&mut st.rep, 0, &HID_REP_DESC);
    st.ext = KrxUsbExt {
        cfg_ptr: st.cfg.as_ptr(),
        rep_ptr: st.rep.as_ptr(),
        cfg_len: CFG_DESC_LEN as u16,
        rep_len: REP_DESC_LEN as u16,
        in_ep_mask: 1 << 4,
        out_ep_mask: 1 << 5,
        _pad: [0; 2],
    };
    st.speed_gear = GEAR_NORM;
    load_macros(api, st);
    take_t9_or_handoff(api, st);
    let _ = api.usb_attach(&st.ext);
    set_status_title(api, b"USB HID");
}

#[inline(never)]
fn trigger_macro(st: &mut HidState) {
    if st.macro_count == 0 {
        return;
    }
    let i = (st.type_pos as usize).min((st.macro_count - 1) as usize);
    if st.custom_macros == 0 && i < BUILTIN_COMBOS.len() {
        let (mods, kc) = unsafe { *BUILTIN_COMBOS.get_unchecked(i) };
        let _ = ring_push(st, &[1, mods, 0, kc, 0, 0, 0, 0, 0]);
        let _ = ring_push(st, &[1, 0, 0, 0, 0, 0, 0, 0, 0]);
        return;
    }
    // Support optional `Label:Body` syntax in `/user/hid_macros.txt`!
    let src = unsafe { st.macros.get_unchecked(i) };
    let mut start = 0usize;
    let mut k = 0usize;
    while k < MACRO_LEN && byte_at(src, k) != 0 {
        if byte_at(src, k) == b':' {
            start = k + 1;
            break;
        }
        if byte_at(src, k) == b'{' {
            break;
        }
        k += 1;
    }
    fill_bytes(&mut st.type_buf, 0);
    let _ = copy_bytes(&mut st.type_buf, 0, subslice(src, start, MACRO_LEN));
    st.type_pos = 0;
    st.type_release = 0;
    st.type_wait_ms = 0;
    st.typing = 1;
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut HidState) };
    let c = (cmd & 0xFF) as u8;
    if c == PCMD_INIT {
        init_usb_and_macros(api, st);
        1
    } else if c == PCMD_MACRO {
        trigger_macro(st);
        1
    } else {
        0
    }
}

krx_entry!(page_entry);
