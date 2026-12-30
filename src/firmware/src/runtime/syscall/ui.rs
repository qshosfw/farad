//! UI & OS Compositor System Call Handlers (`Op::UiModal`, `Op::UiWidget`, domain `0x7`).

use super::{ptr_ref, str_or_default};
use kernel::proc::abi::*;

#[inline(always)]
fn modal_mut() -> &'static mut crate::orchestrator::compositor::ModalCompositor {
    crate::orchestrator::compositor::active_modal_mut()
}

pub fn set_tray_icon(icon_id: u8) -> u8 {
    let slot = crate::runtime::native_runner::slot_ref();
    let pid = slot.pid;
    if icon_id == KRX_ICON_NONE {
        crate::orchestrator::status_tray_mut().clear_icon(pid);
        1
    } else if let Some(g) =
        crate::runtime::native_runner::decode_status_glyph(&slot.status_bar, icon_id)
    {
        crate::orchestrator::status_tray_mut().set_glyph(pid, g) as u8
    } else {
        0
    }
}

unsafe fn show_modal_req(req: *const KrxModalReq) {
    let Some(r) = (unsafe { ptr_ref(req) }) else {
        return;
    };
    if r.kind == 2 {
        // Text input is provided by `os.textinput` (`textinput.mod`) via SRAM handoff;
        // never fall through to a Confirm dialog.
        modal_mut().show_toast("Need textinput.mod", 900);
        return;
    }
    if r.kind == 3 {
        let opts_len = (r.m_len as usize) | ((r.o_len as usize) << 8);
        let t_str = unsafe { str_or_default(r.title, r.t_len as usize, "Select") };
        if let Some(raw) = unsafe { super::ptr_slice(r.msg, opts_len) }
            && raw
                .iter()
                .all(|&b| b == 0 || b.wrapping_sub(0x20) <= (0x7E - 0x20))
        {
            let opts = unsafe { core::str::from_utf8_unchecked(raw) };
            modal_mut().show_sheet(r.tag, t_str, opts, r.max_len as usize, r.c_len != 0);
        }
        return;
    }
    utils::static_bytes!(
        static DEFS = b"Notice\0\0\0\0Confirm\0\0OK\0CANCEL\0";
    );
    unsafe fn pick_str<'a>(p: *const u8, len: u8, idx: u8) -> &'a str {
        unsafe { str_or_default(p, len as usize, utils::format::nth_cstr(&DEFS, idx)) }
    }
    let base = u8::from(r.kind != 0) * 4;
    let title = unsafe { pick_str(r.title, r.t_len, base) };
    let msg = unsafe { pick_str(r.msg, r.m_len, base + 1) };
    let ok = unsafe { pick_str(r.ok, r.o_len, base + 2) };
    let cancel = unsafe { pick_str(r.cancel, r.c_len, base + 3) };
    modal_mut().show_confirm_copied(r.tag, title, msg, ok, cancel);
}

/// High-level widgets live in the caller-side SDK (`KrxApiTable::draw_menu_item_widget`)
/// built directly on orthogonal `Op::GfxDraw` / `Op::GfxText` primitives (`0 B` kernel ROM).
pub unsafe fn op_ui_widget(_a0: usize, _a1: usize, _a2: usize) -> usize {
    ::abi::Status::Unsupported.to_raw()
}

pub unsafe fn op_ui_modal(a0: usize, a1: usize, a2: usize) -> usize {
    use ::abi::sub::ui_modal;
    match a0 as u8 {
        ui_modal::SHOW => {
            unsafe { show_modal_req(a1 as *const KrxModalReq) };
            0
        }
        ui_modal::TOAST => {
            let msg_str = unsafe { str_or_default(a1 as *const u8, (a2 as u8) as usize, "") };
            if !msg_str.is_empty() {
                modal_mut().show_toast(msg_str, (a2 >> 16) as u16);
            }
            0
        }
        ui_modal::SET_BAR => {
            if a1 == 0 || super::guest_range_valid(a1, 64, false) {
                crate::runtime::native_runner::set_slot_status_bar(a1 as *const KrxStatusBar);
                1
            } else {
                0
            }
        }
        _ => ::abi::Status::Unsupported.to_raw(),
    }
}
