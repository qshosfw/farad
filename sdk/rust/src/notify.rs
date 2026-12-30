//! Push notifications through the optional `notifyd.dmn` service.
//!
//! ```ignore
//! let n = Notify::new(b"Timer", b"Tea is ready").icon(icon::CLOCK).chime().open(b"clock", 1);
//! notify::post(api, &n.0); // no-op (returns false) if notifyd isn't installed
//! ```

use crate::svc::Service;
use abi::{KrxApiTable, KrxNotify, NOTIFY_OP_DISMISS, NOTIFY_OP_POST, SVC_NOTIFY};

pub use abi::{
    HANDOFF_NOTIFY, NOTIFY_FLAG_ACTION, NOTIFY_FLAG_CHIME, NOTIFY_FLAG_PROGRESS,
    NOTIFY_FLAG_STICKY, NOTIFY_FLAG_WAKE,
};

/// Top-edge slide-down banner (default style `0`).
pub const NOTIFY_STYLE_BANNER: u8 = 0;
/// Animated pop-in centered modal card with 4 rounded corners (`1`).
pub const NOTIFY_STYLE_CENTER: u8 = 1;
/// Compact animated floating capsule pill with 4 rounded corners (`2`).
pub const NOTIFY_STYLE_PILL: u8 = 2;
/// High-contrast inverted center alert card with 2 px dark rounded frame (`3`).
pub const NOTIFY_STYLE_ALERT: u8 = 3;

/// The notification service handle.
pub const SERVICE: Service = Service(SVC_NOTIFY);

/// `true` when `notifyd` is installed and running.
#[inline(always)]
pub fn available(api: &KrxApiTable) -> bool {
    SERVICE.available(api)
}

/// Post (or update in place, same `tag_id`) a banner. `false` if notifyd is absent.
#[inline(always)]
pub fn post(api: &KrxApiTable, n: &KrxNotify) -> bool {
    SERVICE.call_with(api, NOTIFY_OP_POST, n) == Some(0)
}

/// `notifyd` op: set per-app Home icon badge (`param = hash16 | (badge << 16)`).
pub const NOTIFY_OP_BADGE_SET: u32 = 3;
/// `notifyd` op: query per-app Home icon badge (`param = hash16`, returns `0..=99`, `0xFE`, `0xFF`).
pub const NOTIFY_OP_BADGE_GET: u32 = 4;
/// Pulsing live activity dot on the app's Home icon.
pub const BADGE_DOT_PULSE: u8 = 0xFE;
/// Solid attention dot on the app's Home icon.
pub const BADGE_DOT: u8 = 0xFF;

/// Deterministic 16-bit FNV-1a stem hash (`b"vfo.pkg"` == `b"vfo"`).
pub const fn badge_hash(pkg_stem: &[u8]) -> u16 {
    let mut h: u16 = 0x811C;
    let mut i = 0;
    while i < pkg_stem.len() {
        let mut c = pkg_stem[i];
        if c == 0 || c == b'.' {
            break;
        }
        if c >= b'A' && c <= b'Z' {
            c += 32;
        }
        h = (h ^ (c as u16)).wrapping_mul(0x0193);
        i += 1;
    }
    if h == 0 { 1 } else { h }
}

/// Set a Home icon badge (`0` = clear, `1..=99` = counter, `BADGE_DOT` / `BADGE_DOT_PULSE`).
/// Zero-cost no-op (returns `false`) when `notifyd.dmn` is not installed.
#[inline(always)]
pub fn set_badge(api: &KrxApiTable, pkg_stem: &[u8], val: u8) -> bool {
    let p = (badge_hash(pkg_stem) as usize) | ((val as usize) << 16);
    SERVICE.call(api, NOTIFY_OP_BADGE_SET, p as *const ()) == Some(0)
}

/// Clear a Home icon badge for `pkg_stem`.
#[inline(always)]
pub fn clear_badge(api: &KrxApiTable, pkg_stem: &[u8]) -> bool {
    set_badge(api, pkg_stem, 0)
}

/// Query the current Home icon badge for `pkg_stem` (`0` if absent or `notifyd` not running).
#[inline(always)]
pub fn get_badge(api: &KrxApiTable, pkg_stem: &[u8]) -> u8 {
    SERVICE
        .call(
            api,
            NOTIFY_OP_BADGE_GET,
            badge_hash(pkg_stem) as usize as *const (),
        )
        .unwrap_or(0) as u8
}

/// Dismiss the banner with `tag_id` (`0` = whatever is showing).
#[inline(always)]
pub fn dismiss(api: &KrxApiTable, tag_id: u16) -> bool {
    SERVICE.call(api, NOTIFY_OP_DISMISS, tag_id as usize as *const ()) == Some(0)
}

fn fill(dst: &mut [u8], src: &[u8]) {
    let n = src.len().min(dst.len());
    let mut i = 0;
    while i < n {
        dst[i] = src[i];
        i += 1;
    }
}

/// Builder over the fixed 64 B [`KrxNotify`] record (stack only, no heap).
#[derive(Clone, Copy)]
pub struct Notify(pub KrxNotify);

impl Notify {
    pub fn new(title: &[u8], body: &[u8]) -> Self {
        let mut n = KrxNotify {
            tag_id: 0,
            flags: NOTIFY_FLAG_WAKE,
            icon_id: 0,
            timeout_ms: 0,
            title: [0; 12],
            body: [0; 26],
            action_pkg: [0; 12],
            action_arg: [0; 8],
        };
        fill(&mut n.title, title);
        fill(&mut n.body, body);
        Self(n)
    }
    /// Coalescing key: re-posting the same tag updates the banner in place.
    pub fn tag(mut self, tag: u16) -> Self {
        self.0.tag_id = tag;
        self
    }
    /// Built-in 8×8 `abi::icon::*` glyph.
    pub fn icon(mut self, icon_id: u8) -> Self {
        self.0.icon_id = icon_id;
        self
    }
    pub fn chime(mut self) -> Self {
        self.0.flags |= NOTIFY_FLAG_CHIME;
        self
    }
    /// Do not wake the backlight.
    pub fn quiet(mut self) -> Self {
        self.0.flags &= !NOTIFY_FLAG_WAKE;
        self
    }
    /// Stay until dismissed.
    pub fn sticky(mut self) -> Self {
        self.0.flags |= NOTIFY_FLAG_STICKY;
        self.0.timeout_ms = 0xFFFF;
        self
    }
    pub fn timeout_ms(mut self, ms: u16) -> Self {
        self.0.timeout_ms = ms;
        self
    }
    /// Select visual style (`NOTIFY_STYLE_*`, low 2 bits of `flags`).
    pub fn style(mut self, style: u8) -> Self {
        self.0.flags = (self.0.flags & !0x03) | (style & 0x03);
        self
    }
    /// Animated pop-in centered modal card with 4 rounded corners.
    pub fn center(self) -> Self {
        self.style(NOTIFY_STYLE_CENTER)
    }
    /// Compact animated floating capsule pill with 4 rounded corners.
    pub fn pill(self) -> Self {
        self.style(NOTIFY_STYLE_PILL)
    }
    /// High-contrast inverted center alert card with dark rounded frame.
    pub fn alert(self) -> Self {
        self.style(NOTIFY_STYLE_ALERT)
    }
    /// Render a minimalist progress bar (`0..=100`%) inside the `notifyd` banner.
    pub fn progress(mut self, pct: u8) -> Self {
        self.0.flags |= NOTIFY_FLAG_PROGRESS;
        self.0.action_arg[0] = pct.min(100);
        self
    }
    /// MENU opens `/apps/<pkg>.pkg`, passing `arg` via the `HANDOFF_NOTIFY` mailbox.
    pub fn open(mut self, pkg: &[u8], arg: u32) -> Self {
        self.0.flags |= NOTIFY_FLAG_ACTION;
        fill(&mut self.0.action_pkg, pkg);
        self.0.action_arg[..4].copy_from_slice(&arg.to_le_bytes());
        self
    }
    pub fn post(&self, api: &KrxApiTable) -> bool {
        post(api, &self.0)
    }
}
