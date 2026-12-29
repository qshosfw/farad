#![no_std]

pub mod assets;
pub mod canvas;
pub mod draw;
pub mod elements;
pub mod layout;
pub mod text;
pub mod views;

pub use assets::{fonts, icons, media};
pub use canvas::{Canvas, Color, LCD_HEIGHT, LCD_WIDTH};
pub use kern_platform_traits::display::{DisplayCaps, PixelFormat, RenderSurface, SemanticColor};
pub use kernel::ui::{Icon, StatusGlyph};
pub use layout::{Rect, UiMetrics};

/// Lossless 24-bit (`3 B`) packed glyph descriptor:
/// - `off_lo`: `bitmap_offset[7:0]`
/// - `off_hi_dim`: `bitmap_offset[8]` | `(width[2:0] << 1)` | `(height[3:0] << 4)`
/// - `metrics`: `((x_advance - 1) & 7)` | `(((x_offset + 1) & 3) << 3)` | `((-y_offset & 7) << 5)`
#[derive(Debug, Clone, Copy)]
#[repr(C)]
pub struct GfxGlyph {
    pub off_lo: u8,
    pub off_hi_dim: u8,
    pub metrics: u8,
}

const _: () = assert!(core::mem::size_of::<GfxGlyph>() == 3);

impl GfxGlyph {
    pub const fn new(
        bitmap_offset: u16,
        width: u8,
        height: u8,
        x_advance: u8,
        x_offset: i8,
        y_offset: i8,
    ) -> Self {
        assert!(bitmap_offset < 512 && width < 8 && height < 16);
        let off_hi_dim = (((bitmap_offset >> 8) as u8) & 1) | ((width & 0x07) << 1) | (height << 4);
        let xa_bits = x_advance.saturating_sub(1) & 0x07;
        let xo_bits = (((x_offset + 1) as u8) & 0x03) << 3;
        let yo_bits = (((-y_offset) as u8) & 0x07) << 5;
        Self {
            off_lo: bitmap_offset as u8,
            off_hi_dim,
            metrics: xa_bits | xo_bits | yo_bits,
        }
    }

    #[inline(always)]
    pub const fn bitmap_offset(&self) -> usize {
        (self.off_lo as usize) | (((self.off_hi_dim & 1) as usize) << 8)
    }

    #[inline(always)]
    pub const fn width(&self) -> u8 {
        (self.off_hi_dim >> 1) & 0x07
    }

    #[inline(always)]
    pub const fn height(&self) -> u8 {
        self.off_hi_dim >> 4
    }

    #[inline(always)]
    pub const fn x_advance(&self) -> u8 {
        (self.metrics & 0x07) + 1
    }

    #[inline(always)]
    pub const fn x_offset(&self) -> i8 {
        (((self.metrics >> 3) & 0x03) as i8) - 1
    }

    #[inline(always)]
    pub const fn y_offset(&self) -> i8 {
        -(((self.metrics >> 5) as u8) as i8)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct GfxFont {
    pub bitmap: &'static [u8],
    pub glyphs: &'static [GfxGlyph],
    pub first: u8,
    pub last: u8,
    pub y_advance: u8,
}
