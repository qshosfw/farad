//! Monochromatic 5px, 8x8 & 16x16 icon glyph bitmaps for status bars, lists & apps.
//!
//! Drawn for the ST7565 panel whose pixels are ~1.3x taller than wide: round
//! shapes are drawn wider than tall and steep diagonals are avoided.
//!
//! Artwork lives as readable ASCII grids in the submodules and is packed at
//! compile time by [`art`]:
//! - [`status`]: the 5 px status-bar and 8x8 hold-sheet rendition of every [`Icon`].
//! - [`system`]: 8x8 list/menu/file glyphs addressed by `abi::icon` identifiers.
//! - [`app`]: 16x16 launcher artwork addressed by [`Launcher`] slot.

mod app;
mod art;
mod status;
mod system;

use crate::draw;
use crate::{Canvas, Color};
use abi::icon;

pub use app::ICONS_16;
pub use app::Launcher;
pub use kernel::ui::{Icon, StatusGlyph};
pub use system::SYSTEM_ICONS_8;

pub const ICON_WIDTH: u8 = 8;
pub const ICON_HEIGHT: u8 = 8;

pub const ICON_ANTENNA: &[u8; 8] = &status::ICONS_8[Icon::Antenna as usize];
pub const ICON_KEYPAD: &[u8; 8] = &status::ICONS_8[Icon::Keypad as usize];

/// External 8x8 icon-pack hook (`ICN1` at `/sys/icons.icn`).
/// Returns `true` when `out` has been populated with the glyph bitmap for `id`.
pub type IconHookFn = fn(id: u8, out: &mut [u8; 8]) -> bool;

static mut ICON_HOOK: Option<IconHookFn> = None;

/// Register (or clear) the external `/sys/icons.icn` streaming callback.
#[inline(always)]
pub fn set_icon_hook(hook: Option<IconHookFn>) {
    unsafe {
        ICON_HOOK = hook;
    }
}

/// Resolve an 8x8 glyph from status ROM icons (`0..22`), the external `/sys/icons.icn`
/// hook (`ICN1`, `base_id = 22` — full 106-glyph ecosystem pack on KernFS, `0 B` SRAM),
/// or the minimal 2-glyph ROM UI arrow fallback.
pub fn resolve_icon_8<'a>(id: u8, scratch: &'a mut [u8; 8]) -> Option<&'a [u8; 8]> {
    if let Some(st) = Icon::from_u8(id) {
        return Some(&status::ICONS_8[st as usize]);
    }
    #[cfg(not(target_arch = "arm"))]
    if let Some(bits) = system_icon(id) {
        return Some(bits);
    }
    if let Some(hook) = unsafe { ICON_HOOK }
        && hook(id, scratch)
    {
        return Some(scratch);
    }
    #[cfg(target_arch = "arm")]
    if let Some(bits) = system_icon(id) {
        return Some(bits);
    }
    None
}

/// Resolve an 8x8 glyph, falling back to the clean rounded [`ICON_UNKNOWN_8`] emblem
/// (never an ugly `[?]` or hollow `[ ]` box) when `/sys/icons.icn` is absent or `id` is unknown.
#[inline(always)]
pub fn resolve_icon_8_or_unknown<'a>(id: u8, scratch: &'a mut [u8; 8]) -> &'a [u8; 8] {
    resolve_icon_8(id, scratch).unwrap_or(ICON_UNKNOWN_8)
}

#[cfg(target_arch = "arm")]
static ROM_ARROWS: [[u8; 8]; 2] = [
    SYSTEM_ICONS_8[icon::ARROW_RIGHT.wrapping_sub(icon::SYSTEM_BASE) as usize],
    SYSTEM_ICONS_8[icon::ARROW_LEFT.wrapping_sub(icon::SYSTEM_BASE) as usize],
];

/// Minimal ROM fallback glyphs (`ARROW_RIGHT` / `ARROW_LEFT` = `16 B`) for list rows when
/// `/sys/icons.icn` is not yet provisioned; all 106 `abi::icon` glyphs stream from KernFS.
#[inline(always)]
pub const fn system_icon(id: u8) -> Option<&'static [u8; 8]> {
    #[cfg(not(target_arch = "arm"))]
    {
        if id == icon::GLOBE {
            return Some(ICON_GLOBE);
        }
        if id == icon::DATABASE {
            return Some(ICON_DATABASE);
        }
        let slot = id.wrapping_sub(icon::SYSTEM_BASE) as usize;
        if slot < icon::SYSTEM_COUNT {
            Some(&SYSTEM_ICONS_8[slot])
        } else {
            None
        }
    }
    #[cfg(target_arch = "arm")]
    {
        match id {
            icon::ARROW_RIGHT => Some(&ROM_ARROWS[0]),
            icon::ARROW_LEFT => Some(&ROM_ARROWS[1]),
            _ => None,
        }
    }
}

/// Compile-time lookup of a named system glyph; an out-of-range id fails the build.
const fn sys(id: u8) -> &'static [u8; 8] {
    #[cfg(target_arch = "arm")]
    {
        if id == icon::ARROW_RIGHT {
            return &ROM_ARROWS[0];
        }
        if id == icon::ARROW_LEFT {
            return &ROM_ARROWS[1];
        }
    }
    let slot = id.wrapping_sub(icon::SYSTEM_BASE) as usize;
    &SYSTEM_ICONS_8[slot]
}

/// Launcher slot that gives an `abi::icon` identifier its 16x16 artwork.
/// Identifiers without dedicated artwork use the puzzle-piece [`Launcher::Apps`].
pub const fn launcher_slot(id: u8) -> Launcher {
    match id {
        icon::APP_RADIO => Launcher::Radio,
        icon::APP_SETTINGS | icon::GEAR => Launcher::Settings,
        icon::APP_TORCH => Launcher::Flashlight,
        _ => Launcher::Apps,
    }
}

/// 16x16 launcher artwork for an `abi::icon` identifier.
#[inline(always)]
pub fn icon_16(id: u8) -> &'static [u8; 32] {
    &ICONS_16[launcher_slot(id) as usize]
}

pub fn draw_status_glyph(canvas: &mut Canvas, x: i16, y: i16, glyph: &StatusGlyph, color: Color) {
    match glyph {
        StatusGlyph::Builtin(icon) => draw_icon_5x5(canvas, x, y, *icon, color),
        StatusGlyph::Custom(bmp) => draw::draw_bitmap(canvas, x, y, 5, 5, bmp, color),
    }
}

/// Built-in 5x5 empty tofu box `□` fallback for missing external font glyphs.
pub const FALLBACK_BOX_5: [u8; 5] = [0xF8, 0x88, 0x88, 0x88, 0xF8];
/// Clean 5x5 rounded circle-dot emblem for missing/unknown status icons.
pub const FALLBACK_QMARK_5: [u8; 5] = [0x70, 0x88, 0xA8, 0x88, 0x70];
/// Clean 8x8 aspect-compensated rounded squircle-dot emblem for unknown or unprovisioned icons.
/// Designed for ST7565 1.3x tall pixels — crisp on both light and inverted-selected rows
/// without harsh rectangular `[ ]` tofu corners or cramped `[?]` glyphs.
pub const ICON_UNKNOWN_8: &[u8; 8] = &[0x3C, 0x42, 0x99, 0x99, 0x42, 0x3C, 0x00, 0x00];
/// Built-in 8x8 fallback glyph for missing external 8x8 icons.
pub const FALLBACK_BOX_8: [u8; 8] = *ICON_UNKNOWN_8;
/// Built-in 8x8 fallback glyph for unknown icons.
pub const FALLBACK_QMARK_8: &[u8; 8] = ICON_UNKNOWN_8;

/// 8x8 system glyph for an `abi::icon` identifier, falling back to [`ICON_UNKNOWN_8`] when absent.
#[inline(always)]
pub const fn system_icon_or_missing(id: u8) -> &'static [u8; 8] {
    match system_icon(id) {
        Some(bits) => bits,
        None => ICON_UNKNOWN_8,
    }
}

pub fn draw_icon(canvas: &mut Canvas, x: i16, y: i16, icon: Icon, color: Color) {
    let idx = icon as usize;
    if idx < Icon::PRIMARY_COUNT {
        draw::draw_bitmap(canvas, x, y, 8, 8, &status::ICONS_8[idx], color);
    } else {
        // Extended status icons have crisp 5px art; center inside the 8x8 cell.
        let w = icon.width();
        let dx = ((8 - w) >> 1) as i16;
        draw::draw_bitmap(canvas, x + dx, y + 1, w, 5, &status::ICONS_5[idx], color);
    }
}

pub fn draw_icon_5x5(canvas: &mut Canvas, x: i16, y: i16, icon: Icon, color: Color) {
    draw::draw_bitmap(
        canvas,
        x,
        y,
        icon.width(),
        5,
        &status::ICONS_5[icon as usize],
        color,
    );
}

pub fn draw_icon_16(canvas: &mut Canvas, x: i16, y: i16, bmp: &[u8; 32], color: Color) {
    draw::draw_bitmap(canvas, x, y, 16, 16, bmp, color);
}

/// Draw an 8x8 standard 1-bit monochrome icon bitmap.
pub fn draw_icon_8(canvas: &mut Canvas, x: i16, y: i16, bits: &[u8; 8], color: Color) {
    draw::draw_bitmap(canvas, x, y, 8, 8, bits, color);
}

// ── 16x16 launcher artwork ───────────────────────────────────────────────────
pub const ICON_16_RADIO: &[u8; 32] = &ICONS_16[Launcher::Radio as usize];
pub const ICON_16_SETTINGS: &[u8; 32] = &ICONS_16[Launcher::Settings as usize];
pub const ICON_16_FLASHLIGHT: &[u8; 32] = &ICONS_16[Launcher::Flashlight as usize];
pub const ICON_16_APPS: &[u8; 32] = &ICONS_16[Launcher::Apps as usize];

// ── Named 8x8 system glyphs (resolved by `abi::icon` identifier) ─────────────
pub const ICON_FOLDER: &[u8; 8] = sys(icon::FOLDER);
pub const ICON_CH: &[u8; 8] = sys(icon::CH);
pub const ICON_VFO: &[u8; 8] = sys(icon::VFO);

pub const ICON_APP_RADIO: &[u8; 8] = sys(icon::APP_RADIO);
pub const ICON_APP_SETTINGS: &[u8; 8] = sys(icon::APP_SETTINGS);
pub const ICON_APP_EXPLORER: &[u8; 8] = sys(icon::APP_EXPLORER);
pub const ICON_APP_TORCH: &[u8; 8] = sys(icon::APP_TORCH);
pub const ICON_APP_DIAG: &[u8; 8] = sys(icon::APP_DIAG);
pub const ICON_APP_ABOUT: &[u8; 8] = sys(icon::APP_ABOUT);

pub const CHECKBOX_OFF: &[u8; 8] = sys(icon::CHECKBOX_OFF);
pub const CHECKBOX_ON: &[u8; 8] = sys(icon::CHECKBOX_ON);
pub const RADIO_OFF: &[u8; 8] = sys(icon::RADIO_OFF);
pub const RADIO_ON: &[u8; 8] = sys(icon::RADIO_ON);
pub const ARROW_RIGHT: &[u8; 8] = sys(icon::ARROW_RIGHT);
pub const ARROW_LEFT: &[u8; 8] = sys(icon::ARROW_LEFT);
#[cfg(test)]
pub const SELECT_ARROWS: &[u8; 8] = sys(icon::SELECT_ARROWS);
pub const ICON_GEAR: &[u8; 8] = sys(icon::GEAR);
pub const FILE_DOC: &[u8; 8] = sys(icon::FILE_DOC);
pub const FILE_FOLDER: &[u8; 8] = sys(icon::FILE_FOLDER);

pub const ICON_DISPLAY: &[u8; 8] = sys(icon::DISPLAY);
pub const ICON_BUTTONS: &[u8; 8] = sys(icon::BUTTONS);
pub const ICON_AUDIO: &[u8; 8] = sys(icon::AUDIO);
pub const ICON_BATTERY: &[u8; 8] = sys(icon::BATTERY);
pub const ICON_DEVICE: &[u8; 8] = sys(icon::DEVICE);
pub const ICON_APPS: &[u8; 8] = sys(icon::APPS);
pub const ICON_SECURITY: &[u8; 8] = sys(icon::SECURITY);
pub const ICON_SYSTEM: &[u8; 8] = sys(icon::SYSTEM);
#[cfg(test)]
pub const ICON_UPLOAD: &[u8; 8] = sys(icon::UPLOAD);
pub const ICON_HOME: &[u8; 8] = sys(icon::HOME);
pub const ICON_MOON: &[u8; 8] = sys(icon::SLEEP);
/// 8x8 aspect-compensated Globe icon for Language / Region settings.
pub const ICON_GLOBE: &[u8; 8] = &[0x3C, 0x5A, 0xA5, 0xFF, 0xA5, 0x5A, 0x3C, 0x00];
/// 8x8 crisp 3D Storage Drive icon (slanted bezel + front bay + status LEDs).
pub const ICON_DATABASE: &[u8; 8] = &[0x3C, 0x42, 0x81, 0xFF, 0x85, 0x81, 0x7E, 0x00];
pub static ICON_NONE: [u8; 8] = [0u8; 8];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baked_art_matches_reference_bits() {
        assert_eq!(
            *ICON_FOLDER,
            [0x60, 0x9E, 0x81, 0xFF, 0x81, 0x81, 0x7E, 0x00]
        );
        assert_eq!(*ICON_APPS, [0x30, 0x30, 0xFC, 0x3F, 0x3F, 0xFC, 0xCC, 0x00]);
        assert_eq!(
            status::ICONS_8[Icon::Lock as usize],
            [0x38, 0x44, 0x44, 0xFE, 0xEE, 0xEE, 0xFE, 0x00]
        );
    }

    #[test]
    fn status_glyphs_stay_inside_their_width() {
        for n in 0..Icon::COUNT {
            let icon = Icon::from_index(n as u8).unwrap();
            assert_eq!(Icon::from_u8(icon.abi_id()), Some(icon));
            let mask = !(0xFFu8 >> icon.width());
            for row in status::ICONS_5[n] {
                assert_eq!(row & !mask, 0, "{icon:?} spills past its width");
            }
        }
    }

    #[test]
    fn file_type_glyphs_are_distinct() {
        let ids = [
            icon::FILE_DOC,
            icon::FILE_FOLDER,
            icon::FILE_BIN,
            icon::FILE_CONTACTS,
            icon::FILE_BANDPLAN,
            icon::FILE_FM,
            icon::FILE_IMAGE,
            icon::FILE_ZONES,
            icon::FILE_HITS,
            icon::FILE_TONES,
            icon::FILE_CALIB,
            icon::FILE_LOG,
            icon::FILE_KEY,
            icon::FILE_FONT,
            icon::FILE_SCRIPT,
            icon::FILE_UNKNOWN,
            icon::FILE_MSG,
            icon::FILE_CFG,
            icon::FILE_FW,
            icon::FILE_AUDIO,
            icon::FILE_TABLE,
            icon::FILE_CERT,
            icon::FILE_ARCHIVE,
            icon::FILE_MAP,
            icon::FILE_TEXT,
        ];
        for (i, &a) in ids.iter().enumerate() {
            for &b in &ids[i + 1..] {
                assert_ne!(system_icon(a), system_icon(b), "ids {a} and {b} share art");
            }
        }
    }

    #[test]
    fn resolve_icon_8_covers_status_rom_and_external_icn() {
        let mut scratch = [0u8; 8];
        // Status icons (0..22) must resolve directly from status ROM table.
        assert_eq!(
            resolve_icon_8(icon::ANTENNA, &mut scratch),
            Some(ICON_ANTENNA)
        );
        assert!(resolve_icon_8(icon::LOCK, &mut scratch).is_some());
        assert!(resolve_icon_8(icon::SCAN, &mut scratch).is_some());
        // Tier-0 system icon resolves directly from ROM.
        assert_eq!(
            resolve_icon_8(icon::VFO, &mut scratch),
            system_icon(icon::VFO)
        );
        // Bundled sys_icons.icn matches SYSTEM_ICONS_8 count and header invariants.
        let pack = include_bytes!("../../../../assets/media/sys_icons.icn");
        let hdr = crate::media::IconPackHeader::from_bytes(pack[..16].try_into().unwrap());
        assert!(hdr.is_valid());
        assert_eq!(hdr.base_id, icon::SYSTEM_BASE as u16);
        assert_eq!(hdr.count, icon::SYSTEM_COUNT as u16);
        assert_eq!(hdr.record_stride, 8);
    }

    #[test]
    fn system_icon_rejects_status_and_unknown_ids() {
        assert!(system_icon(icon::MOON).is_none());
        assert!(system_icon(icon::MISSING + 1).is_none());
        assert_eq!(system_icon(icon::FOLDER), Some(ICON_FOLDER));
        assert_eq!(system_icon_or_missing(0xFE), FALLBACK_QMARK_8);
    }

    #[test]
    fn launcher_slots_cover_dedicated_artwork() {
        assert_eq!(launcher_slot(icon::APP_RADIO), Launcher::Radio);
        assert_eq!(launcher_slot(icon::GEAR), Launcher::Settings);
        assert_eq!(launcher_slot(icon::APP_TORCH), Launcher::Flashlight);
        assert_eq!(launcher_slot(icon::FILE_BIN), Launcher::Apps);
        assert_eq!(icon_16(icon::APP_RADIO), ICON_16_RADIO);
    }
}
