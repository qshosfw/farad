//! Reusable rich UI components provided by the optional `modald.dmn` daemon (`0 B` firmware Flash).
//!
//! Apps can draw consistent rounded cards, sliders/gauges, animated progress capsules, pill toggle
//! switches, geometric radio rings, checkboxes with `✓`, and keycap badges via `SVC_MODAL`
//! (`hook_id(b"sys.modal.ui")`). Every helper returns `false` cleanly if `modald.dmn` is absent.

use crate::svc::Service;
use abi::{KrxApiTable, hook_id};

/// Service hook ID published by `modald.dmn`.
pub const SVC_MODAL: u16 = abi::fold_hook_16(hook_id(b"sys.modal.ui"));
/// Widget drawing operation on `SVC_MODAL`.
pub const MODAL_OP_WIDGET: u32 = 2;

pub const WIDGET_CARD: u8 = 0;
pub const WIDGET_PROGRESS: u8 = 1;
pub const WIDGET_SLIDER: u8 = 2;
pub const WIDGET_TOGGLE: u8 = 3;
pub const WIDGET_INDICATOR: u8 = 4;
pub const WIDGET_KEYCAP: u8 = 5;

/// The modal/widget service handle.
pub const SERVICE: Service = Service(SVC_MODAL);

#[repr(C)]
#[derive(Clone, Copy)]
pub struct ModalWidgetReq {
    pub x: i16,
    pub y: i16,
    pub w: u8,
    pub h: u8,
    pub val: u8,
    pub flags: u8,
    pub ptr: u32,
    pub len: u16,
    pub _pad: u16,
}

#[inline(always)]
pub fn available(api: &KrxApiTable) -> bool {
    SERVICE.available(api)
}

#[inline(always)]
fn draw(api: &KrxApiTable, kind: u8, req: &ModalWidgetReq) -> bool {
    SERVICE.call_with(api, MODAL_OP_WIDGET | ((kind as u32) << 8), req) == Some(1)
}

/// Draw a 3 px rounded card (`shadow = true` adds a 2 px drop shadow, `invert` draws light-on-dark).
pub fn card(api: &KrxApiTable, x: i16, y: i16, w: u8, h: u8, shadow: bool, invert: bool) -> bool {
    let req = ModalWidgetReq {
        x,
        y,
        w,
        h,
        val: 0,
        flags: u8::from(invert) | (u8::from(shadow) << 1),
        ptr: 0,
        len: 0,
        _pad: 0,
    };
    draw(api, WIDGET_CARD, &req)
}

/// Draw an animated rounded progress capsule (`pct = 0..=100`, `phase` animates shimmer ticks).
pub fn progress(api: &KrxApiTable, x: i16, y: i16, w: u8, pct: u8, phase: u8) -> bool {
    let req = ModalWidgetReq {
        x,
        y,
        w,
        h: 9,
        val: pct,
        flags: phase,
        ptr: 0,
        len: 0,
        _pad: 0,
    };
    draw(api, WIDGET_PROGRESS, &req)
}

/// Draw a horizontal rounded slider / gauge (`pct = 0..=100`) with circular thumb knob.
pub fn slider(api: &KrxApiTable, x: i16, y: i16, w: u8, pct: u8, invert: bool) -> bool {
    let req = ModalWidgetReq {
        x,
        y,
        w,
        h: 7,
        val: pct,
        flags: u8::from(invert),
        ptr: 0,
        len: 0,
        _pad: 0,
    };
    draw(api, WIDGET_SLIDER, &req)
}

/// Draw a 13×7 rounded pill toggle switch (`on = true` shifts thumb right).
pub fn toggle(api: &KrxApiTable, x: i16, y: i16, on: bool, invert: bool) -> bool {
    let req = ModalWidgetReq {
        x,
        y,
        w: 13,
        h: 7,
        val: u8::from(on),
        flags: u8::from(invert),
        ptr: 0,
        len: 0,
        _pad: 0,
    };
    draw(api, WIDGET_TOGGLE, &req)
}

/// Draw a 7×7 geometric radio ring (`checked` fills inner 3×3 dot).
pub fn radio(api: &KrxApiTable, x: i16, y: i16, checked: bool, invert: bool) -> bool {
    let req = ModalWidgetReq {
        x,
        y,
        w: 7,
        h: 7,
        val: u8::from(checked),
        flags: u8::from(invert),
        ptr: 0,
        len: 0,
        _pad: 0,
    };
    draw(api, WIDGET_INDICATOR, &req)
}

/// Draw a 7×7 geometric rounded checkbox (`checked` draws a crisp `✓` checkmark).
pub fn checkbox(api: &KrxApiTable, x: i16, y: i16, checked: bool, invert: bool) -> bool {
    let req = ModalWidgetReq {
        x,
        y,
        w: 7,
        h: 7,
        val: u8::from(checked),
        flags: u8::from(invert) | 2,
        ptr: 0,
        len: 0,
        _pad: 0,
    };
    draw(api, WIDGET_INDICATOR, &req)
}

/// Draw a rounded keycap badge (`[MENU]`, `[EXIT]`, `[F]`, etc.).
pub fn keycap(api: &KrxApiTable, x: i16, y: i16, w: u8, label: &[u8], invert: bool) -> bool {
    let req = ModalWidgetReq {
        x,
        y,
        w,
        h: 9,
        val: 0,
        flags: u8::from(invert),
        ptr: label.as_ptr() as u32,
        len: label.len() as u16,
        _pad: 0,
    };
    draw(api, WIDGET_KEYCAP, &req)
}
