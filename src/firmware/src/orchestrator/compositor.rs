//! OS UI Compositor
//! Automatically composites application graphics workspace, status bar overlays, and system modal dialogs.

use gfx::Canvas;
#[cfg(any(test, not(feature = "krx_native")))]
use gfx::views::{
    DialogState, DialogView, KeyRepeater, OptionSheet, SheetResult, SheetView, ToastBanner,
    ToastState, TransitionProgress, View,
};
use kernel::app::ModalResult;
use kernel::event::{Event, KeyCode, KeyState};

use super::keypad_lock::KeypadLockManager;

/// Kernel hook ID for the optional rich animated modal/sheet daemon (`modald.dmn`, same pattern
/// as `SVC_NOTIFY` in `notifyd.dmn`). When absent or unbound, `ModalCompositor` falls back
/// seamlessly to its lean built-in kernel UI with zero state loss.
pub const SVC_MODAL: u16 = {
    let h = ::abi::hook_id(b"sys.modal.ui");
    let f = (h ^ (h >> 16)) as u16;
    if f == 0 { 1 } else { f }
};
/// Render active modal/sheet via `modald.dmn`:
/// `op = 1 | (kind << 8) | (seq << 16) | (anim_en << 24)`, `param = &LeanDialog | &LeanSheet`.
/// Returns `0` (fallback), `1` (settled), `2` (animating).
pub const MODAL_HOOK_OP_RENDER: u32 = 1;

/// Shared zero-copy descriptor passed to `SVC_MODAL` `kind == 4` (Lock / Sleep / Force-Quit /
/// Headless Exit Confirm overlays).
#[cfg(all(feature = "krx_native", not(test)))]
#[repr(C)]
pub(crate) struct KrxLockView {
    pub y_offset: i8,
    pub icon_id: u8,
    pub pct: u8,
    pub flags: u8,
    pub title_ptr: u32,
    pub title_len: u16,
    pub msg_len: u16,
    pub msg_ptr: u32,
}

#[cfg(all(feature = "krx_native", not(test)))]
#[inline(never)]
pub(crate) fn try_render_modal_hook_raw(kind: u8, arg0: u8, arg1: u8, ptr: *const ()) -> u32 {
    let op =
        MODAL_HOOK_OP_RENDER | ((kind as u32) << 8) | ((arg0 as u32) << 16) | ((arg1 as u32) << 24);
    crate::runtime::syscall::service::dispatch_kernel_hook(SVC_MODAL, op, ptr).unwrap_or(0)
}

#[cfg(all(feature = "krx_native", not(test)))]
#[inline(always)]
fn try_render_modal_hook(kind: u8, seq: u8, ptr: *const ()) -> u32 {
    let anim = u8::from(crate::master_config_ref().display.animations_enabled());
    try_render_modal_hook_raw(kind, seq, anim, ptr)
}

#[cfg(any(test, feature = "krx_native"))]
#[inline(never)]
pub(crate) fn draw_modal_frame(canvas: &mut Canvas, y: u8, h: u8, title: &str, sub: &str) {
    use gfx::Color;
    let font = &gfx::fonts::tomthumb::FONT;
    // 1px outer halo separates the card cleanly from dimmed or busy backdrops.
    canvas.fill_rect(
        5,
        y.saturating_sub(1),
        118,
        h.saturating_add(2),
        Color::Clear,
    );
    canvas.draw_rect(6, y, 116, h, Color::Fill);
    canvas.clear_corners(6, y, 116, h);
    // Inverted 9px header bar with ellipsis-safe padded title.
    canvas.fill_rect(7, y + 1, 114, 9, Color::Fill);
    gfx::text::draw_str_ellipsis(canvas, 10, (y + 8) as i16, title, font, Color::Clear, 118);
    if !sub.is_empty() {
        let mut line_y = (y + 18) as i16;
        for line in gfx::text::lines(sub).take(2) {
            gfx::text::draw_str_ellipsis(canvas, 10, line_y, line, font, Color::Fill, 118);
            line_y += 8;
        }
    }
}

/// Lean, zero-alloc built-in option-sheet fallback (`168 B`) used on `krx_native` hardware
/// when no rich `modal.dmn` daemon is installed. Drops `SheetView`/`OptionSheet`/`KeyRepeater`
/// from resident ROM while remaining 100% reliable for all `.pkg` apps calling `api.show_sheet`.
#[cfg(any(test, feature = "krx_native"))]
#[repr(C)]
pub struct LeanSheet {
    title_len: u8,
    opts_len: u8,
    count: u8,
    selected: u8,
    scroll: u8,
    radio: bool,
    checked: u8,
    buf: [u8; 161],
}

#[cfg(any(test, feature = "krx_native"))]
impl LeanSheet {
    pub fn init(&mut self, title: &str, opts: &str, selected: usize, radio: bool) {
        let tb = title.as_bytes();
        let tlen = tb.len().min(24);
        let ob = opts.as_bytes();
        let olen = ob.len().min(self.buf.len() - tlen);
        unsafe {
            let p = self.buf.as_mut_ptr();
            core::ptr::copy_nonoverlapping(tb.as_ptr(), p, tlen);
            core::ptr::copy_nonoverlapping(ob.as_ptr(), p.add(tlen), olen);
        }
        self.title_len = tlen as u8;
        self.opts_len = olen as u8;
        let mut count = 0u8;
        let mut prev = 0u8;
        for &b in &ob[..olen] {
            if b != 0 && prev == 0 {
                count = count.saturating_add(1);
            }
            prev = b;
        }
        self.count = count;
        self.selected = if count == 0 {
            0
        } else {
            (selected.min(count as usize - 1)) as u8
        };
        self.checked = self.selected;
        self.scroll = self.selected.saturating_sub(2);
        self.radio = radio;
    }

    #[inline(always)]
    fn title_str(&self) -> &str {
        let n = self.title_len as usize;
        unsafe { core::str::from_utf8_unchecked(&self.buf[..n]) }
    }

    #[inline(never)]
    fn opt_at(&self, idx: u8) -> &str {
        let slice = unsafe {
            core::slice::from_raw_parts(
                self.buf.as_ptr().add(self.title_len as usize),
                self.opts_len as usize,
            )
        };
        utils::format::nth_cstr(slice, idx)
    }

    pub fn step(&mut self, delta: i32) {
        let total = self.count;
        if total <= 1 {
            return;
        }
        let fwd = delta >= 0;
        let mut next = self.selected;
        loop {
            next = if fwd {
                if next + 1 >= total { 0 } else { next + 1 }
            } else if next == 0 {
                total - 1
            } else {
                next - 1
            };
            if next == self.selected || self.opt_at(next).as_bytes().first() != Some(&b'-') {
                break;
            }
        }
        self.selected = next;
        if next < self.scroll {
            self.scroll = next;
        } else if next >= self.scroll + 3 {
            self.scroll = next - 2;
        }
    }

    pub fn handle_event(&mut self, tag: u8, event: &Event) -> Option<ModalResult<'static>> {
        match *event {
            Event::Encoder(d) if d != 0 => {
                self.step(d as i32);
                None
            }
            Event::Key {
                code,
                state: KeyState::Pressed,
            } => match code {
                KeyCode::Up | KeyCode::Key2 => {
                    self.step(-1);
                    None
                }
                KeyCode::Down | KeyCode::Key8 => {
                    self.step(1);
                    None
                }
                KeyCode::Menu | KeyCode::Key5 => Some(ModalResult::SheetSelected {
                    tag,
                    index: self.selected as usize,
                }),
                KeyCode::Exit => Some(ModalResult::Canceled(tag)),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn render(&self, canvas: &mut Canvas) {
        use gfx::Color;
        let font = &gfx::fonts::tomthumb::FONT;
        draw_modal_frame(canvas, 14, 46, self.title_str(), "");
        let vis = (self.count.saturating_sub(self.scroll)).min(3);
        for row in 0..vis {
            let idx = self.scroll + row;
            let y = 26 + (row as i16) * 10;
            let fg = if idx == self.selected {
                canvas.fill_rect(9, y as u8, 110, 9, Color::Fill);
                Color::Clear
            } else {
                Color::Fill
            };
            gfx::text::draw_str_ellipsis(canvas, 12, y + 7, self.opt_at(idx), font, fg, 117);
        }
    }
}

/// Lean, zero-alloc built-in dialog fallback (`116 B`) used on `krx_native` hardware
/// when no rich `modal.dmn` daemon is installed. Supports popups, confirms, and hold-to-confirm
/// while dropping `DialogView` + `TransitionProgress` + `HoldProgress` from resident ROM.
#[cfg(any(test, feature = "krx_native"))]
#[repr(C)]
pub struct LeanDialog {
    pub hold_ms: u16,
    pub held_ms: u16,
    pub holding: bool,
    pub title: utils::format::InlineStr<20>,
    pub msg: utils::format::InlineStr<64>,
    pub ok: utils::format::InlineStr<10>,
    pub cancel: utils::format::InlineStr<10>,
}

#[cfg(any(test, feature = "krx_native"))]
impl LeanDialog {
    pub fn init(&mut self, title: &str, msg: &str, ok: &str, cancel: &str) {
        self.hold_ms = 0;
        self.held_ms = 0;
        self.holding = false;
        self.title.set(title);
        self.msg.set(msg);
        self.ok.set(ok);
        self.cancel.set(cancel);
    }

    pub fn handle_event(
        &mut self,
        tag: u8,
        last_hold_ms: &mut u32,
        event: &Event,
    ) -> Option<ModalResult<'static>> {
        match *event {
            Event::Tick if self.holding && self.hold_ms > 0 => {
                let dt = super::tick_dt_ms(last_hold_ms, 250);
                self.held_ms = self.held_ms.saturating_add(dt);
                if self.held_ms >= self.hold_ms {
                    self.holding = false;
                    return Some(ModalResult::Confirmed(tag));
                }
                None
            }
            Event::Key {
                code: KeyCode::Menu | KeyCode::Key5,
                state: state @ (KeyState::Pressed | KeyState::Released),
            } => {
                if self.hold_ms > 0 {
                    self.holding = state == KeyState::Pressed;
                    self.held_ms = 0;
                    *last_hold_ms = 0;
                    None
                } else if state == KeyState::Pressed {
                    Some(ModalResult::Confirmed(tag))
                } else {
                    None
                }
            }
            Event::Key {
                code: KeyCode::Exit,
                state: KeyState::Pressed,
            } => Some(ModalResult::Dismissed(tag)),
            _ => None,
        }
    }

    pub fn render(&self, canvas: &mut Canvas) {
        use gfx::Color;
        let font = &gfx::fonts::tomthumb::FONT;
        draw_modal_frame(canvas, 8, 50, self.title.as_str(), self.msg.as_str());
        canvas.draw_horizontal_line(9, 44, 110, Color::Fill);
        let cancel = self.cancel.as_str();
        if !cancel.is_empty() {
            gfx::text::draw_str_ellipsis(canvas, 10, 53, cancel, font, Color::Fill, 64);
        }
        let ok = self.ok.as_str();
        if !ok.is_empty() {
            gfx::text::draw_str_ellipsis(canvas, 68, 53, ok, font, Color::Fill, 118);
        }
    }
}

#[repr(u8)]
pub enum ActiveModal {
    None = 0,
    #[cfg(any(test, not(feature = "krx_native")))]
    Dialog(DialogState, [u8; 20]) = 1,
    #[cfg(all(feature = "krx_native", not(test)))]
    Dialog(LeanDialog) = 1,
    #[cfg(any(test, not(feature = "krx_native")))]
    Sheet(TransitionProgress, KeyRepeater, OptionSheet, [u8; 168]) = 3,
    #[cfg(all(feature = "krx_native", not(test)))]
    Sheet(LeanSheet) = 3,
}

#[repr(C)]
pub struct ModalCompositor {
    pub tag: u8,
    hook_seq: u8,
    hook_animating: core::cell::Cell<bool>,
    pub(crate) lock_overlay_active: bool,
    pub last_hold_ms: u32,
    pub modal: ActiveModal,
    #[cfg(any(test, not(feature = "krx_native")))]
    pub toast: ToastState,
}

impl ModalCompositor {
    pub const fn new() -> Self {
        Self {
            tag: 0,
            hook_seq: 0,
            hook_animating: core::cell::Cell::new(false),
            lock_overlay_active: false,
            last_hold_ms: 0,
            modal: ActiveModal::None,
            #[cfg(any(test, not(feature = "krx_native")))]
            toast: ToastState::new(),
        }
    }

    #[inline(always)]
    pub fn is_active(&self) -> bool {
        #[cfg(any(test, not(feature = "krx_native")))]
        {
            !matches!(self.modal, ActiveModal::None) || self.toast.is_active
        }
        #[cfg(all(feature = "krx_native", not(test)))]
        {
            !matches!(self.modal, ActiveModal::None)
        }
    }

    pub fn is_animating(&self) -> bool {
        #[cfg(all(feature = "krx_native", not(test)))]
        {
            !matches!(self.modal, ActiveModal::None)
                && (self.hook_animating.get()
                    || matches!(&self.modal, ActiveModal::Dialog(dlg) if dlg.holding))
        }
        #[cfg(any(test, not(feature = "krx_native")))]
        match &self.modal {
            ActiveModal::Sheet(anim, _, _, _) => !anim.is_complete(),
            ActiveModal::Dialog(model, _) => !model.anim.is_complete() || model.is_hold_animating(),
            _ => false,
        }
    }

    pub fn show_toast(&mut self, msg: &str, duration_ms: u16) {
        #[cfg(all(feature = "krx_native", not(test)))]
        {
            crate::system::post_fw_toast(msg, duration_ms);
        }
        #[cfg(any(test, not(feature = "krx_native")))]
        {
            self.toast.show(msg, duration_ms);
        }
    }

    /// Advance non-blocking toast expiry timer; returns `true` when an active toast expires.
    #[cfg(any(test, not(feature = "krx_native")))]
    pub fn tick(&mut self, dt_ms: u16) -> bool {
        let was_active = self.toast.is_active;
        self.toast.tick(dt_ms);
        was_active && !self.toast.is_active
    }

    #[inline(always)]
    pub fn close(&mut self) {
        self.modal = ActiveModal::None;
    }

    unsafe fn reset_slot(&mut self, tag: u8, disc: u8) -> *mut u8 {
        crate::orchestrator::sink_enter_keys();
        self.tag = tag;
        self.hook_seq = self.hook_seq.wrapping_add(1).max(1);
        self.hook_animating.set(false);
        self.last_hold_ms = 0;
        let ptr = (&mut self.modal as *mut ActiveModal).cast::<u8>();
        unsafe {
            core::ptr::write_bytes(ptr, 0, core::mem::size_of::<ActiveModal>());
            *ptr = disc;
        }
        ptr
    }

    #[cfg(any(test, not(feature = "krx_native")))]
    #[inline(never)]
    fn intern_in(
        pool: &mut [u8],
        cur: &mut usize,
        s: &str,
        max_len: usize,
    ) -> Option<&'static str> {
        let start = *cur;
        let n = s.len().min(max_len).min(pool.len().saturating_sub(start));
        if n == 0 {
            return None;
        }
        unsafe {
            let p = pool.as_mut_ptr().add(start);
            core::ptr::copy_nonoverlapping(s.as_ptr(), p, n);
            *cur = start + n;
            Some(core::str::from_utf8_unchecked(core::slice::from_raw_parts(
                p, n,
            )))
        }
    }

    #[inline(always)]
    pub fn show_confirm(
        &mut self,
        tag: u8,
        title: &str,
        message: &str,
        confirm: &'static str,
        cancel: &'static str,
    ) {
        self.show_confirm_copied(tag, title, message, confirm, cancel);
    }

    #[inline(never)]
    pub fn show_confirm_copied(
        &mut self,
        tag: u8,
        title: &str,
        message: &str,
        confirm: &str,
        cancel: &str,
    ) {
        #[cfg(all(feature = "krx_native", not(test)))]
        {
            unsafe { self.reset_slot(tag, 1) };
            if let ActiveModal::Dialog(dlg) = &mut self.modal {
                dlg.init(title, message, confirm, cancel);
            }
        }
        #[cfg(any(test, not(feature = "krx_native")))]
        {
            unsafe { self.reset_slot(tag, 1) };
            if let ActiveModal::Dialog(model, btn_pool) = &mut self.modal {
                model.anim = TransitionProgress::new(4);
                let mut cur = 0usize;
                model.confirm_label = Self::intern_in(btn_pool, &mut cur, confirm, 10);
                model.cancel_label = Self::intern_in(btn_pool, &mut cur, cancel, 10);
                model.custom_title.set(title);
                #[cfg(test)]
                wrap_alert_inline(message, &mut model.custom_msg);
                #[cfg(not(test))]
                model.custom_msg.set(message);
            }
        }
    }

    pub fn set_hold_ms(&mut self, hold_ms: u16) {
        crate::orchestrator::clear_sunk_keys();
        #[cfg(any(test, not(feature = "krx_native")))]
        if let ActiveModal::Dialog(model, _) = &mut self.modal {
            model.hold.required_ms = hold_ms;
        }
        #[cfg(all(feature = "krx_native", not(test)))]
        if let ActiveModal::Dialog(dlg) = &mut self.modal {
            dlg.hold_ms = hold_ms;
        }
    }

    pub fn show_hold_confirm(
        &mut self,
        tag: u8,
        title: &str,
        message: &str,
        confirm: &'static str,
        cancel: &'static str,
        hold_ms: u16,
    ) {
        self.show_confirm(tag, title, message, confirm, cancel);
        self.set_hold_ms(hold_ms);
    }

    #[inline(always)]
    pub fn show_popup(&mut self, tag: u8, title: &str, message: &str) {
        self.show_confirm(tag, title, message, "", "");
    }

    #[inline(never)]
    pub fn show_sheet(&mut self, tag: u8, title: &str, opts: &str, selected: usize, radio: bool) {
        #[cfg(all(feature = "krx_native", not(test)))]
        {
            unsafe { self.reset_slot(tag, 3) };
            if let ActiveModal::Sheet(sheet) = &mut self.modal {
                sheet.init(title, opts, selected, radio);
            }
        }
        #[cfg(any(test, not(feature = "krx_native")))]
        {
            unsafe { self.reset_slot(tag, 3) };
            if let ActiveModal::Sheet(anim, rep, slot_sheet, pool) = &mut self.modal {
                let cfg = crate::master_config_ref();
                *anim = if cfg.display.animations_enabled() {
                    TransitionProgress::new(4)
                } else {
                    TransitionProgress::completed(4)
                };
                *rep = KeyRepeater::new(8, 2);
                rep.configure(
                    cfg.keys.hold_delay_ms(),
                    cfg.keys.repeat_rate_ms(),
                    cfg.keys.fast_scroll != 0,
                );
                let mut cur = 0usize;
                let t_str = Self::intern_in(pool, &mut cur, title, 24).unwrap_or("");
                let o_str = Self::intern_in(pool, &mut cur, opts, 168).unwrap_or("");
                *slot_sheet =
                    OptionSheet::new(t_str, gfx::views::SheetOptions::Packed(o_str), selected)
                        .with_radio(radio);
            }
        }
    }

    pub fn handle_event(&mut self, event: &Event) -> Option<ModalResult<'_>> {
        let tag = self.tag;
        match &mut self.modal {
            ActiveModal::None => None,
            #[cfg(any(test, not(feature = "krx_native")))]
            ActiveModal::Dialog(model, _) => {
                if DialogView.on_event(model, event) {
                    if matches!(event, Event::Tick) && model.is_hold_animating() {
                        let dt = super::tick_dt_ms(&mut self.last_hold_ms, 250);
                        if model.advance_hold(dt) {
                            return Some(ModalResult::Confirmed(tag));
                        }
                    } else if !model.is_hold_animating() {
                        self.last_hold_ms = 0;
                    }
                    return None;
                }
                if let Event::Key {
                    code,
                    state: KeyState::Pressed,
                } = event
                {
                    match code {
                        KeyCode::Menu | KeyCode::Key5 => Some(ModalResult::Confirmed(tag)),
                        KeyCode::Exit => Some(ModalResult::Dismissed(tag)),
                        _ => None,
                    }
                } else {
                    None
                }
            }
            #[cfg(all(feature = "krx_native", not(test)))]
            ActiveModal::Dialog(dlg) => dlg.handle_event(tag, &mut self.last_hold_ms, event),
            #[cfg(any(test, not(feature = "krx_native")))]
            ActiveModal::Sheet(anim, repeater, sheet, _) => {
                if let Event::Tick = event {
                    anim.tick();
                }
                match SheetView::handle_event(repeater, sheet, event) {
                    SheetResult::Confirmed(idx) => {
                        Some(ModalResult::SheetSelected { tag, index: idx })
                    }
                    SheetResult::Canceled => Some(ModalResult::Canceled(tag)),
                    _ => None,
                }
            }
            #[cfg(all(feature = "krx_native", not(test)))]
            ActiveModal::Sheet(sheet) => sheet.handle_event(tag, event),
        }
    }

    #[inline(always)]
    pub fn is_blocking_active(&self) -> bool {
        !matches!(self.modal, ActiveModal::None)
    }

    #[inline(always)]
    pub fn dismiss(&mut self) {
        self.modal = ActiveModal::None;
        #[cfg(feature = "krx_native")]
        crate::runtime::background::BgManager::release_borrowed_p1();
    }

    #[inline(never)]
    pub fn render_overlay(&self, canvas: &mut Canvas) {
        #[cfg(all(feature = "krx_native", not(test)))]
        {
            let (kind, ptr) = match &self.modal {
                ActiveModal::None => return,
                ActiveModal::Dialog(dlg) => (1u8, dlg as *const LeanDialog as *const ()),
                ActiveModal::Sheet(sheet) => (3u8, sheet as *const LeanSheet as *const ()),
            };
            let rc = try_render_modal_hook(kind, self.hook_seq, ptr);
            self.hook_animating.set(rc == 2);
            if rc == 0 {
                match &self.modal {
                    ActiveModal::Dialog(dlg) => dlg.render(canvas),
                    ActiveModal::Sheet(sheet) => sheet.render(canvas),
                    ActiveModal::None => {}
                }
            }
        }
        #[cfg(any(test, not(feature = "krx_native")))]
        {
            match &self.modal {
                ActiveModal::None => {}
                ActiveModal::Dialog(model, _) => {
                    DialogView.render(canvas, model);
                }
                ActiveModal::Sheet(anim, _, sheet, _) => {
                    SheetView::render_slide_up(canvas, sheet, anim.slide_offset(48));
                }
            }
            if self.toast.is_active {
                ToastBanner.render(canvas, &self.toast);
            }
        }
    }
}

pub static mut ACTIVE_MODAL: ModalCompositor = ModalCompositor::new();

#[inline(never)]
pub fn active_modal_mut() -> &'static mut ModalCompositor {
    unsafe { &mut *core::ptr::addr_of_mut!(ACTIVE_MODAL) }
}

pub const TAG_LOW_BATTERY_POPUP: u8 = 0xFE;
pub const TAG_SYSTEM_ALERT: u8 = 0xFD;

#[cfg(test)]
const MAX_ALERT_LINE_PX: i16 = 112;

pub use kernel::shell::{AlertQueue, SystemAlert};

static mut SYSTEM_ALERTS: AlertQueue = AlertQueue::new();

#[cfg(test)]
fn wrap_alert_bytes(raw: &str, dst: &mut [u8]) -> usize {
    const MAX_COLS: usize = (MAX_ALERT_LINE_PX as usize) / 4; // TomThumb glyphs <= 4 px
    let b = raw.as_bytes();
    let (mut i, mut pos, mut col) = (0usize, 0usize, 0usize);
    while i < b.len() && pos < dst.len() {
        let ch = b[i];
        if ch == b'\n' || ch == b' ' {
            if ch == b'\n' {
                dst[pos] = b'\n';
                pos += 1;
                col = 0;
            }
            i += 1;
            continue;
        }
        let s = i;
        while i < b.len() && b[i] != b' ' && b[i] != b'\n' {
            i += 1;
        }
        let wlen = i - s;
        if col > 0 {
            let wrap = col + 1 + wlen > MAX_COLS;
            dst[pos] = if wrap { b'\n' } else { b' ' };
            pos += 1;
            col = if wrap { 0 } else { col + 1 };
        }
        if pos + wlen > dst.len() {
            break;
        }
        let mut k = 0usize;
        while k < wlen {
            dst[pos + k] = b[s + k];
            k += 1;
        }
        pos += wlen;
        col += wlen;
    }
    pos
}

/// Non-generic word-wrapper directly into `InlineStr<88>`.
#[cfg(test)]
fn wrap_alert_inline(raw: &str, out: &mut utils::format::InlineStr<88>) {
    out.len = wrap_alert_bytes(raw, &mut out.buf) as u8;
}

/// Word-wraps `raw` for TomThumb rendering inside the modal/sheet viewport.
#[cfg(test)]
pub fn wrap_alert_text<const N: usize>(raw: &str, out: &mut heapless::String<N>) {
    let vec = unsafe { out.as_mut_vec() };
    vec.clear();
    let _ = vec.resize_default(N);
    let len = wrap_alert_bytes(raw, vec.as_mut_slice());
    vec.truncate(len);
}

/// Queues a persistent notification for presentation once the Launcher is active.
pub fn queue_system_alert(title: &str, message: &str) {
    unsafe {
        (*core::ptr::addr_of_mut!(SYSTEM_ALERTS)).push_raw(title, message, true);
    }
}

/// Queues a low-priority onboarding/welcome notice only when no alert is already pending.
pub fn queue_system_alert_if_empty(title: &str, message: &str) {
    unsafe {
        (*core::ptr::addr_of_mut!(SYSTEM_ALERTS)).push_raw(title, message, false);
    }
}

#[cfg(test)]
pub fn pop_system_alert() -> Option<SystemAlert> {
    unsafe { (*core::ptr::addr_of_mut!(SYSTEM_ALERTS)).pop() }
}

#[cfg(test)]
pub fn clear_system_alerts() {
    unsafe {
        (*core::ptr::addr_of_mut!(SYSTEM_ALERTS)).clear();
    }
}

/// Presents the next queued system notification as a modal dialog.
pub fn present_next_system_alert() -> bool {
    let modal = active_modal_mut();
    if modal.is_active() {
        return false;
    }
    let q = unsafe { &mut *core::ptr::addr_of_mut!(SYSTEM_ALERTS) };
    let Some(alert) = q.peek() else {
        return false;
    };
    crate::services::play_dialog_sound(crate::services::melody::DialogSoundType::Prompt);
    crate::orchestrator::sink_exit_key();
    modal.show_confirm(
        TAG_SYSTEM_ALERT,
        alert.title.as_str(),
        alert.message.as_str(),
        "OK",
        "",
    );
    q.discard_head();
    true
}

/// Displays an immediate non-blocking Low Battery alert modal on top of active screen.
pub fn show_low_battery_popup() {
    active_modal_mut().show_confirm(
        TAG_LOW_BATTERY_POPUP,
        "Low Battery",
        "Charge radio soon.",
        "OK",
        "",
    );
}

pub struct OsCompositor;

impl OsCompositor {
    #[inline(never)]
    fn render_status_bar(
        active_app_id: usize,
        canvas: &mut Canvas,
        sb_cfg: &mut kernel::app::StatusBarConfig<'_>,
    ) {
        let mut native_center_uninit =
            core::mem::MaybeUninit::<[kernel::ui::StatusGlyph; 2]>::uninit();
        let mut merged_uninit = core::mem::MaybeUninit::<[kernel::ui::StatusGlyph; 4]>::uninit();
        let native_center_icons = unsafe { native_center_uninit.assume_init_mut() };
        let merged = unsafe { merged_uninit.assume_init_mut() };
        #[cfg(any(test, not(feature = "krx_native")))]
        let mut n = {
            let len = sb_cfg.left_icons.len().min(merged.len());
            if len > 0 {
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        sb_cfg.left_icons.as_ptr(),
                        merged.as_mut_ptr(),
                        len,
                    );
                }
            }
            len
        };
        #[cfg(all(feature = "krx_native", not(test)))]
        let mut n = 0usize;
        #[cfg(feature = "krx_native")]
        if active_app_id >= crate::apps::AppRegistry::count() {
            let (ln, cn, has_custom) =
                crate::runtime::native_runner::apply_slot_status_icons(merged, native_center_icons);
            if has_custom {
                sb_cfg.center_icons =
                    unsafe { core::slice::from_raw_parts(native_center_icons.as_ptr(), cn) };
                if ln > 0 {
                    n = ln;
                }
            }
        }
        if !sb_cfg.partial {
            if sb_cfg.context != ::abi::StatusBarContext::TitledApp {
                sb_cfg.title = None;
            } else if sb_cfg.title.is_none()
                && let Some(meta) = crate::AppRegistry::descriptor(active_app_id)
            {
                sb_cfg.title = Some(meta.name);
            }
        }
        let mut push_icon = |ic: kernel::ui::Icon| {
            if n < merged.len() {
                merged[n] = kernel::ui::StatusGlyph::Builtin(ic);
                n += 1;
            }
        };
        if sb_cfg.context != ::abi::StatusBarContext::BareFullscreen {
            #[cfg(feature = "radio")]
            let (tx, rx, tx_lock, rssi_dbm) = {
                let rv = crate::services::radio::radio_view();
                let rf = rv.flags;
                (
                    (rf & kernel::service::radio::RADIO_FLAG_TX) != 0,
                    (rf & kernel::service::radio::RADIO_FLAG_RX_OPEN) != 0,
                    crate::master_config_ref().system.tx_lock != 0
                        && crate::orchestrator::tx_lock_icon_active(),
                    rv.rssi_dbm,
                )
            };
            #[cfg(feature = "radio")]
            if tx {
                push_icon(kernel::ui::Icon::Tx);
                if rx {
                    push_icon(kernel::ui::Icon::Rx);
                }
            } else if !matches!(
                sb_cfg.context,
                ::abi::StatusBarContext::IconicRadio | ::abi::StatusBarContext::MinimalOverlay
            ) {
                if rx {
                    if sb_cfg.signal_level.is_none() {
                        sb_cfg.signal_level = Some(
                            kernel::shell::status_bar::RssiBarFilter::dbm_to_bars(rssi_dbm, true)
                                .clamp(1, 4),
                        );
                    }
                    push_icon(kernel::ui::Icon::Rx);
                }
            }
            if crate::hardware::is_torch_on() {
                push_icon(kernel::ui::Icon::Flashlight);
            }
            #[cfg(feature = "radio")]
            if tx_lock {
                push_icon(kernel::ui::Icon::Shield);
            }
        }
        sb_cfg.left_icons = unsafe { core::slice::from_raw_parts(merged.as_ptr(), n) };
        let right_limit =
            crate::services::draw_status_bar_right_mode(canvas, false, sb_cfg.partial);
        if !sb_cfg.partial {
            gfx::views::chrome::draw_status_bar_layout(canvas, sb_cfg, right_limit);
        }
    }

    pub fn render(active_app_id: usize, canvas: &mut Canvas, lock_mgr: &KeypadLockManager) {
        let modal_ref = active_modal_mut();
        let lock_active = lock_mgr.is_overlay_active();
        modal_ref.lock_overlay_active = lock_active;
        let has_modal = modal_ref.is_active();
        let has_blocking_modal = modal_ref.is_blocking_active() || lock_active;

        #[cfg(feature = "krx_native")]
        let reuse_dimmed_bg = if has_blocking_modal {
            crate::runtime::background::BgManager::has_borrowed_p1()
        } else {
            if crate::runtime::background::BgManager::has_borrowed_p1() {
                crate::runtime::background::BgManager::release_borrowed_p1();
            }
            false
        };
        #[cfg(not(feature = "krx_native"))]
        let reuse_dimmed_bg = false;

        #[cfg(feature = "krx_native")]
        let preserve_bg = active_app_id != crate::apps::APP_ID_LAUNCHER
            && crate::runtime::native_runner::slot_preserves_bg();
        #[cfg(not(feature = "krx_native"))]
        let preserve_bg = false;

        if !reuse_dimmed_bg {
            if preserve_bg {
                #[cfg(feature = "krx_native")]
                if crate::runtime::native_runner::take_bg_dim_needed() {
                    canvas.dim_backdrop(9);
                }
            } else {
                canvas.clear();
            }

            let mut sb_cfg = kernel::app::StatusBarConfig::default();
            crate::AppRegistry::render(active_app_id, canvas, &mut sb_cfg);
            let sb_visible = sb_cfg.visible;

            if sb_visible {
                Self::render_status_bar(active_app_id, canvas, &mut sb_cfg);
            }

            if has_modal && has_blocking_modal {
                canvas.dim_backdrop(if sb_visible || preserve_bg { 9 } else { 0 });
            }
        }

        // Render OS modal overlay on top of screen if active
        if has_modal {
            modal_ref.render_overlay(canvas);
        } else if lock_mgr.should_show_f_drawer() {
            let cfg = crate::services::config();
            if cfg.keys.f_drawer != 0 {
                let y_offset = if cfg.display.animations_enabled() {
                    lock_mgr.f_drawer_y_offset(40)
                } else {
                    0
                };
                render_f_shortcut_drawer(
                    canvas,
                    &cfg.keys,
                    active_app_id,
                    y_offset,
                    lock_mgr.f_key_remaining_ms,
                );
            }
        }

        // Render active Zone A service overlays (notifications, HUDs, etc.) above foreground UI
        #[cfg(feature = "krx_native")]
        let _ = crate::runtime::background::BgManager::overlay_dispatch(
            kernel::proc::abi::KRX_OP_RENDER,
            0,
            0,
        );

        // Render Keypad Lock Toast Modal overlay only when active
        if lock_mgr.is_overlay_active() {
            lock_mgr.render_overlay(canvas);
        }

        // Render timed physical headless-exit confirmation overlay above everything else
        crate::system::render_exit_confirm_overlay(canvas);
    }
}

/// Slide-up `[F]` key shortcut drawer (passes `&KeyConfig` zero-copy to `SVC_MODAL` `kind == 5`).
#[inline(never)]
fn render_f_shortcut_drawer(
    canvas: &mut Canvas,
    keys: &crate::config::keys::KeyConfig,
    active_app_id: usize,
    y_offset: i8,
    f_rem_ms: u16,
) {
    #[cfg(all(feature = "krx_native", not(test)))]
    {
        let cur_ctx = crate::apps::shortcut::active_context(active_app_id) & 0x0F;
        let rem_nib = ((f_rem_ms >> 8) as u8).min(15);
        if try_render_modal_hook_raw(
            5,
            y_offset as u8,
            cur_ctx | (rem_nib << 4),
            keys as *const crate::config::keys::KeyConfig as *const (),
        ) != 0
        {
            return;
        }
    }
    let _ = (keys, active_app_id, f_rem_ms);
    let top = 51i16 + y_offset as i16;
    if top < 64 {
        draw_modal_frame(canvas, top as u8, (64 - top) as u8, "F-Key", "");
    }
}

#[cfg(test)]
pub(crate) mod test_guard {
    use core::sync::atomic::{AtomicBool, Ordering};

    static UI_TEST_LOCK: AtomicBool = AtomicBool::new(false);

    pub(crate) struct UiTestGuard;

    impl UiTestGuard {
        pub(crate) fn lock() -> Self {
            while UI_TEST_LOCK
                .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
                .is_err()
            {
                core::hint::spin_loop();
            }
            Self
        }
    }

    impl Drop for UiTestGuard {
        fn drop(&mut self) {
            UI_TEST_LOCK.store(false, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_alert_text_fits_within_bottom_sheet_width() {
        let mut out = heapless::String::<120>::new();
        wrap_alert_text(
            "A device passcode protects 3 encrypted files, and Passcode unlock is disabled in this firmware.",
            &mut out,
        );
        assert!(gfx::text::count_lines(out.as_str()) >= 2);
        for line in gfx::text::lines(out.as_str()) {
            let px = gfx::text::str_width(line, &gfx::fonts::tomthumb::FONT);
            assert!(
                px <= MAX_ALERT_LINE_PX,
                "line overflowed ({px} px): {line:?}"
            );
        }
    }

    #[test]
    fn system_alert_queue_dedups_and_preserves_order() {
        clear_system_alerts();
        queue_system_alert("Storage Protected", "First copy");
        queue_system_alert("Storage Protected", "Updated first copy");

        let a1 = pop_system_alert().unwrap();
        assert_eq!(a1.title.as_str(), "Storage Protected");
        assert_eq!(a1.message.as_str(), "Updated first copy");
        assert!(pop_system_alert().is_none());

        // Pushing beyond capacity evicts oldest slot cleanly
        queue_system_alert("First", "1");
        queue_system_alert("Second", "2");
        assert_eq!(pop_system_alert().unwrap().title.as_str(), "Second");
        assert!(pop_system_alert().is_none());

        // Low-priority welcome notice never overwrites a pending storage/calib warning
        queue_system_alert("Default Calib", "Factory calib missing.");
        queue_system_alert_if_empty("Welcome to Farad", "Sync apps in Farad Dock.");
        assert_eq!(pop_system_alert().unwrap().title.as_str(), "Default Calib");
    }

    #[test]
    fn show_confirm_auto_wraps_long_lines_and_accepts_key5() {
        let mut compositor = ModalCompositor::new();
        compositor.show_confirm(
            7,
            "Settings App",
            "Package checksum mismatch detected during launch verification.",
            "OK",
            "",
        );
        if let ActiveModal::Dialog(model, _) = &compositor.modal {
            assert!(gfx::text::count_lines(model.custom_msg.as_str()) >= 2);
            for line in gfx::text::lines(model.custom_msg.as_str()) {
                assert!(
                    gfx::text::str_width(line, &gfx::fonts::tomthumb::FONT) <= MAX_ALERT_LINE_PX
                );
            }
        } else {
            panic!("expected popup modal");
        }
        assert!(matches!(
            compositor.handle_event(&Event::Key {
                code: KeyCode::Key5,
                state: KeyState::Pressed,
            }),
            Some(ModalResult::Confirmed(7))
        ));
    }

    #[test]
    fn modal_single_badge_mode_allows_ok_only() {
        let mut compositor = ModalCompositor::new();
        compositor.show_confirm(
            TAG_SYSTEM_ALERT,
            "Storage Protected",
            "Message body",
            "OK",
            "",
        );
        match &compositor.modal {
            ActiveModal::Dialog(model, _) => {
                assert_eq!(model.confirm_label, Some("OK"));
                assert_eq!(model.cancel_label, None);
            }
            _ => panic!("expected popup modal"),
        }
    }

    #[test]
    fn hold_confirm_requires_sustained_hold_and_resets_on_release() {
        let mut compositor = ModalCompositor::new();
        compositor.show_hold_confirm(
            42,
            "Format Storage?",
            "Erase all files?",
            "Hold",
            "Cancel",
            1000,
        );
        assert!(
            compositor
                .handle_event(&Event::Key {
                    code: KeyCode::Menu,
                    state: KeyState::Pressed,
                })
                .is_none()
        );
        for _ in 0..5 {
            assert!(compositor.handle_event(&Event::Tick).is_none());
        }
        assert!(
            compositor
                .handle_event(&Event::Key {
                    code: KeyCode::Menu,
                    state: KeyState::Released,
                })
                .is_none()
        );
        // Smooth 3x decay rewinds progress back to 0 across subsequent ticks
        for _ in 0..3 {
            assert!(compositor.handle_event(&Event::Tick).is_none());
        }
        assert!(
            compositor
                .handle_event(&Event::Key {
                    code: KeyCode::Menu,
                    state: KeyState::Held,
                })
                .is_none()
        );
        let mut confirmed = false;
        for _ in 0..20 {
            if matches!(
                compositor.handle_event(&Event::Tick),
                Some(ModalResult::Confirmed(42))
            ) {
                confirmed = true;
                break;
            }
        }
        assert!(confirmed, "sustained Menu hold must confirm hold modal");
    }

    #[test]
    fn monkey_test_compositor_modals_and_alert_queue() {
        let _guard = test_guard::UiTestGuard::lock();
        const KEYS: [KeyCode; 12] = [
            KeyCode::Menu,
            KeyCode::Exit,
            KeyCode::Key5,
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::Key0,
            KeyCode::Key1,
            KeyCode::Key2,
            KeyCode::Star,
            KeyCode::Hash,
            KeyCode::Side1,
            KeyCode::Ptt,
        ];
        let mut comp = ModalCompositor::new();
        let mut canvas = Canvas::new();
        let mut rng: u32 = 0xA1E2_7001;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        clear_system_alerts();

        for step in 0..2500usize {
            let r = next_u32();
            match r % 16 {
                0..=4 => {
                    let _ = comp.tick(50);
                    let _ = comp.handle_event(&Event::Tick);
                }
                5..=9 => {
                    let code = KEYS[((r >> 8) as usize) % KEYS.len()];
                    let state = match (r >> 16) % 3 {
                        0 => KeyState::Pressed,
                        1 => KeyState::Held,
                        _ => KeyState::Released,
                    };
                    if comp.handle_event(&Event::Key { code, state }).is_some() {
                        comp.dismiss();
                    }
                }
                10 => {
                    let delta = if (r & 0x100) == 0 { 1 } else { -1 };
                    let _ = comp.handle_event(&Event::Encoder(delta));
                }
                11 => match (r >> 8) % 4 {
                    0 => comp.show_toast("Toast", 400),
                    1 => comp.show_popup(1, "Notice", "Short body text"),
                    2 => comp.show_confirm(2, "Confirm", "Apply change?", "OK", "Cancel"),
                    _ => comp.show_hold_confirm(3, "Danger", "Hold to apply", "Hold", "Back", 600),
                },
                12 => {
                    comp.show_sheet(
                        5,
                        "Actions",
                        "One\0Two\0Three\0",
                        ((r >> 8) % 3) as usize,
                        (r & 0x100) != 0,
                    );
                }
                13 => {
                    comp.dismiss();
                    comp.toast.dismiss();
                    assert!(!comp.is_active());
                }
                14 => {
                    let title = if (r & 0x100) == 0 {
                        "Alert A"
                    } else {
                        "Alert B"
                    };
                    queue_system_alert(
                        title,
                        "Long alert message that wraps across multiple lines safely.",
                    );
                }
                _ => {
                    let _ = pop_system_alert();
                }
            }

            if (step & 15) == 0 {
                canvas.clear();
                comp.render_overlay(&mut canvas);
            }
        }

        comp.dismiss();
        comp.toast.dismiss();
        clear_system_alerts();
        assert!(!comp.is_active());
        assert!(pop_system_alert().is_none());
    }

    #[test]
    fn lean_sheet_navigation_scroll_select_and_cancel() {
        let mut sheet = LeanSheet {
            title_len: 0,
            opts_len: 0,
            count: 0,
            selected: 0,
            scroll: 0,
            radio: false,
            checked: 0,
            buf: [0; 161],
        };
        sheet.init("Mode", "One\0Two\0Three\0Four\0Five\0Six\0", 4, true);
        assert_eq!(sheet.count, 6);
        assert_eq!(sheet.selected, 4);
        assert_eq!(sheet.scroll, 2);
        assert_eq!(sheet.opt_at(4), "Five");

        // Wrap down from 5 -> 0
        assert!(
            sheet
                .handle_event(
                    7,
                    &Event::Key {
                        code: KeyCode::Down,
                        state: KeyState::Pressed
                    }
                )
                .is_none()
        );
        assert_eq!(sheet.selected, 5);
        assert!(
            sheet
                .handle_event(
                    7,
                    &Event::Key {
                        code: KeyCode::Down,
                        state: KeyState::Pressed
                    }
                )
                .is_none()
        );
        assert_eq!(sheet.selected, 0);
        assert_eq!(sheet.scroll, 0);

        // Separator "--" rows are skipped automatically in both directions
        sheet.init("Actions", "Tune\0--\0Delete\0", 0, false);
        assert!(
            sheet
                .handle_event(
                    7,
                    &Event::Key {
                        code: KeyCode::Down,
                        state: KeyState::Pressed
                    }
                )
                .is_none()
        );
        assert_eq!(sheet.selected, 2);
        assert!(
            sheet
                .handle_event(
                    7,
                    &Event::Key {
                        code: KeyCode::Up,
                        state: KeyState::Pressed
                    }
                )
                .is_none()
        );
        assert_eq!(sheet.selected, 0);

        // Confirm returns SheetSelected with current index
        assert_eq!(
            sheet.handle_event(
                7,
                &Event::Key {
                    code: KeyCode::Menu,
                    state: KeyState::Pressed
                }
            ),
            Some(ModalResult::SheetSelected { tag: 7, index: 0 })
        );
        // Exit returns Canceled
        assert_eq!(
            sheet.handle_event(
                7,
                &Event::Key {
                    code: KeyCode::Exit,
                    state: KeyState::Pressed
                }
            ),
            Some(ModalResult::Canceled(7))
        );

        let mut canvas = Canvas::new();
        sheet.render(&mut canvas);
    }

    #[test]
    fn lean_dialog_confirm_hold_and_dismiss() {
        let mut dlg = LeanDialog {
            hold_ms: 0,
            held_ms: 0,
            holding: false,
            title: utils::format::InlineStr::new(),
            msg: utils::format::InlineStr::new(),
            ok: utils::format::InlineStr::new(),
            cancel: utils::format::InlineStr::new(),
        };
        let mut last_ms = 0u32;
        dlg.init("Confirm", "Erase flash?\nLine 2", "OK", "Cancel");
        assert_eq!(
            dlg.handle_event(
                3,
                &mut last_ms,
                &Event::Key {
                    code: KeyCode::Menu,
                    state: KeyState::Pressed
                }
            ),
            Some(ModalResult::Confirmed(3))
        );
        assert_eq!(
            dlg.handle_event(
                3,
                &mut last_ms,
                &Event::Key {
                    code: KeyCode::Exit,
                    state: KeyState::Pressed
                }
            ),
            Some(ModalResult::Dismissed(3))
        );

        // Hold-to-confirm requires holding until hold_ms elapses; early release cancels hold
        dlg.hold_ms = 200;
        assert!(
            dlg.handle_event(
                4,
                &mut last_ms,
                &Event::Key {
                    code: KeyCode::Menu,
                    state: KeyState::Pressed
                }
            )
            .is_none()
        );
        assert!(dlg.holding);
        assert!(
            dlg.handle_event(
                4,
                &mut last_ms,
                &Event::Key {
                    code: KeyCode::Menu,
                    state: KeyState::Released
                }
            )
            .is_none()
        );
        assert!(!dlg.holding);

        let mut canvas = Canvas::new();
        dlg.render(&mut canvas);
    }

    #[test]
    fn lean_modal_repr_c_layout_matches_modald() {
        assert_eq!(core::mem::offset_of!(LeanDialog, hold_ms), 0);
        assert_eq!(core::mem::offset_of!(LeanDialog, held_ms), 2);
        assert_eq!(core::mem::offset_of!(LeanDialog, holding), 4);
        assert_eq!(core::mem::offset_of!(LeanDialog, title), 5);
        assert_eq!(core::mem::offset_of!(LeanDialog, msg), 26);
        assert_eq!(core::mem::offset_of!(LeanDialog, ok), 91);
        assert_eq!(core::mem::offset_of!(LeanDialog, cancel), 102);

        assert_eq!(core::mem::offset_of!(LeanSheet, title_len), 0);
        assert_eq!(core::mem::offset_of!(LeanSheet, opts_len), 1);
        assert_eq!(core::mem::offset_of!(LeanSheet, count), 2);
        assert_eq!(core::mem::offset_of!(LeanSheet, selected), 3);
        assert_eq!(core::mem::offset_of!(LeanSheet, scroll), 4);
        assert_eq!(core::mem::offset_of!(LeanSheet, radio), 5);
        assert_eq!(core::mem::offset_of!(LeanSheet, checked), 6);
        assert_eq!(core::mem::offset_of!(LeanSheet, buf), 7);

        assert_eq!(core::mem::size_of::<crate::config::keys::KeyConfig>(), 64);
        assert_eq!(
            core::mem::offset_of!(crate::config::keys::KeyConfig, actions),
            10
        );
        assert_eq!(
            core::mem::offset_of!(crate::config::keys::KeyConfig, ctx_rules),
            48
        );
    }

    #[cfg(feature = "krx_native")]
    #[test]
    fn preserve_bg_dims_once_and_resets_on_slot_init() {
        use crate::runtime::native_runner::{
            init_native_slot, set_slot_status_bar, slot_mut, slot_preserves_bg, take_bg_dim_needed,
        };
        init_native_slot();
        assert!(!slot_preserves_bg());

        slot_mut().is_loaded = true;
        let mut sb = kernel::proc::abi::KrxStatusBar::EMPTY;
        sb.flags = kernel::proc::abi::KRX_STATUS_PRESERVE_BG;
        set_slot_status_bar(&sb);

        assert!(slot_preserves_bg());
        assert!(
            take_bg_dim_needed(),
            "first render must dim preserved backdrop"
        );
        assert!(
            !take_bg_dim_needed(),
            "subsequent renders must not re-dim dialog"
        );

        init_native_slot();
        assert!(!slot_preserves_bg());
    }
}
