//! Offset-free algebraic UI layout primitives (`Rect`, `UiMetrics`).
//!
//! All methods are `const fn` / `#[inline(always)]` so monochrome `128×64` targets
//! constant-fold layout expressions down to immediate coordinates with **0 B Flash bloat**,
//! while larger or color displays (`160×128`, `240×320`, `320×240`) adapt automatically
//! from [`DisplayCaps`] without hardcoded pixel offsets.

use kern_platform_traits::display::DisplayCaps;

/// Axis-aligned layout rectangle (`8 B` exact $2^3$).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct Rect {
    pub x: i16,
    pub y: i16,
    pub w: u16,
    pub h: u16,
}

const _: () = assert!(core::mem::size_of::<Rect>() == 8);

impl Rect {
    #[inline(always)]
    pub const fn new(x: i16, y: i16, w: u16, h: u16) -> Self {
        Self { x, y, w, h }
    }

    #[inline(always)]
    pub const fn right(&self) -> i16 {
        self.x.saturating_add(self.w as i16)
    }

    #[inline(always)]
    pub const fn bottom(&self) -> i16 {
        self.y.saturating_add(self.h as i16)
    }

    /// Shrink uniformly on horizontal (`dx`) and vertical (`dy`) edges.
    #[inline(always)]
    pub const fn inset(&self, dx: u16, dy: u16) -> Self {
        let w = self.w.saturating_sub(dx.saturating_mul(2));
        let h = self.h.saturating_sub(dy.saturating_mul(2));
        Self {
            x: self.x.saturating_add(dx as i16),
            y: self.y.saturating_add(dy as i16),
            w,
            h,
        }
    }

    /// Split off a strip of height `top_h` from the top, returning `(top, remainder)`.
    #[inline(always)]
    pub const fn split_top(&self, top_h: u16) -> (Self, Self) {
        let clamped = if top_h > self.h { self.h } else { top_h };
        let top = Self::new(self.x, self.y, self.w, clamped);
        let rest = Self::new(
            self.x,
            self.y.saturating_add(clamped as i16),
            self.w,
            self.h - clamped,
        );
        (top, rest)
    }

    /// Split off a strip of height `bottom_h` from the bottom, returning `(remainder, bottom)`.
    #[inline(always)]
    pub const fn split_bottom(&self, bottom_h: u16) -> (Self, Self) {
        let clamped = if bottom_h > self.h { self.h } else { bottom_h };
        let rem_h = self.h - clamped;
        let top = Self::new(self.x, self.y, self.w, rem_h);
        let bot = Self::new(self.x, self.y.saturating_add(rem_h as i16), self.w, clamped);
        (top, bot)
    }

    /// Split off a column of width `left_w` from the left, returning `(left, remainder)`.
    #[inline(always)]
    pub const fn split_left(&self, left_w: u16) -> (Self, Self) {
        let clamped = if left_w > self.w { self.w } else { left_w };
        let left = Self::new(self.x, self.y, clamped, self.h);
        let rest = Self::new(
            self.x.saturating_add(clamped as i16),
            self.y,
            self.w - clamped,
            self.h,
        );
        (left, rest)
    }

    /// Split off a column of width `right_w` from the right, returning `(remainder, right)`.
    #[inline(always)]
    pub const fn split_right(&self, right_w: u16) -> (Self, Self) {
        let clamped = if right_w > self.w { self.w } else { right_w };
        let rem_w = self.w - clamped;
        let left = Self::new(self.x, self.y, rem_w, self.h);
        let right = Self::new(self.x.saturating_add(rem_w as i16), self.y, clamped, self.h);
        (left, right)
    }

    /// Horizontal origin for centering an item of width `item_w` inside this rect.
    #[inline(always)]
    pub const fn center_x(&self, item_w: u16) -> i16 {
        self.x
            .saturating_add((self.w.saturating_sub(item_w) >> 1) as i16)
    }

    /// Vertical origin for centering an item of height `item_h` inside this rect.
    #[inline(always)]
    pub const fn center_y(&self, item_h: u16) -> i16 {
        self.y
            .saturating_add((self.h.saturating_sub(item_h) >> 1) as i16)
    }

    /// Horizontal origin for right-aligning an item of width `item_w` with `pad` pixels margin.
    #[inline(always)]
    pub const fn right_x(&self, item_w: u16, pad: u16) -> i16 {
        self.right()
            .saturating_sub(item_w.saturating_add(pad) as i16)
    }

    /// Compute cell `(col, row)` inside a `cols × rows` grid with `(gap_x, gap_y)` gutters.
    #[inline(always)]
    pub const fn grid_cell(
        &self,
        cols: u16,
        rows: u16,
        col: u16,
        row: u16,
        gap_x: u16,
        gap_y: u16,
    ) -> Self {
        if cols == 0 || rows == 0 {
            return Self::new(self.x, self.y, 0, 0);
        }
        let total_gx = gap_x.saturating_mul(cols.saturating_sub(1));
        let total_gy = gap_y.saturating_mul(rows.saturating_sub(1));
        let cell_w = self.w.saturating_sub(total_gx) / cols;
        let cell_h = self.h.saturating_sub(total_gy) / rows;
        let cx = self
            .x
            .saturating_add(col.saturating_mul(cell_w.saturating_add(gap_x)) as i16);
        let cy = self
            .y
            .saturating_add(row.saturating_mul(cell_h.saturating_add(gap_y)) as i16);
        Self::new(cx, cy, cell_w, cell_h)
    }
}

/// Display-derived UI layout metrics computed from [`DisplayCaps`] (`32 B` exact $2^5$).
///
/// Replaces scattered `128`, `64`, `8`, `56` pixel literals with geometry-derived regions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct UiMetrics {
    pub viewport: Rect,
    pub status_bar: Rect,
    pub content: Rect,
    pub row_height: u8,
    pub margin_x: u8,
    pub margin_y: u8,
    pub visible_rows: u8,
    pub _pad: [u8; 4],
}

const _: () = assert!(core::mem::size_of::<UiMetrics>() == 32);

impl UiMetrics {
    /// Derive layout regions and density metrics from a display's [`DisplayCaps`].
    #[inline(always)]
    pub const fn from_caps(caps: DisplayCaps) -> Self {
        let viewport = Rect::new(0, 0, caps.width, caps.height);
        let (_, after_left) = viewport.split_left(caps.safe_left as u16);
        let (safe_h, _) = after_left.split_right(caps.safe_right as u16);
        let (status_bar, after_top) = safe_h.split_top(caps.safe_top as u16);
        let (content, _) = after_top.split_bottom(caps.safe_bottom as u16);

        let is_large = caps.height >= 160;
        let row_height: u8 = if is_large { 20 } else { 11 };
        let margin_x: u8 = if caps.width >= 240 { 6 } else { 2 };
        let margin_y: u8 = if is_large { 4 } else { 1 };
        let visible_rows = if row_height > 0 {
            let r = content.h / (row_height as u16);
            if r > 255 { 255 } else { r as u8 }
        } else {
            0
        };

        Self {
            viewport,
            status_bar,
            content,
            row_height,
            margin_x,
            margin_y,
            visible_rows,
            _pad: [0; 4],
        }
    }

    /// Precomputed metrics for `128×64` monochrome ST7565 panels (`const`-folded to immediates).
    pub const MONO_128X64: Self = Self::from_caps(DisplayCaps::MONO_128X64);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_128x64_metrics_match_canonical_regions() {
        let m = UiMetrics::MONO_128X64;
        assert_eq!(m.viewport, Rect::new(0, 0, 128, 64));
        assert_eq!(m.status_bar, Rect::new(0, 0, 128, 8));
        assert_eq!(m.content, Rect::new(0, 8, 128, 56));
        assert_eq!(m.visible_rows, 5);
    }

    #[test]
    fn rgb565_320x240_metrics_adapt_without_fixed_offsets() {
        let m = UiMetrics::from_caps(DisplayCaps::RGB565_320X240);
        assert_eq!(m.viewport, Rect::new(0, 0, 320, 240));
        assert_eq!(m.status_bar, Rect::new(0, 0, 320, 20));
        assert_eq!(m.content, Rect::new(0, 20, 320, 220));
        assert_eq!(m.row_height, 20);
        assert_eq!(m.visible_rows, 11);
    }

    #[test]
    fn rect_splits_and_grid_cells_are_exact() {
        let body = UiMetrics::MONO_128X64.content;
        let (hdr, rest) = body.split_top(12);
        assert_eq!(hdr, Rect::new(0, 8, 128, 12));
        assert_eq!(rest, Rect::new(0, 20, 128, 44));

        let cell = body.grid_cell(3, 2, 1, 1, 2, 2);
        assert_eq!(cell.w, 41);
        assert_eq!(cell.h, 27);
        assert_eq!(cell.x, 43);
        assert_eq!(cell.y, 8 + 29);
        assert_eq!(hdr.center_x(28), 50);
        assert_eq!(hdr.right_x(16, 4), 108);
    }
}
