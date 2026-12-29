//! Stateless Box, Header, Sheet, and Modal Frame Elements.

use super::badge::{draw_key_badge, draw_key_badge_right};
use crate::text;
use crate::{Canvas, Color};

/// Draw a cleared, 1px bordered box with 1px rounded outer corners.
pub fn draw_rounded_box(canvas: &mut Canvas, x: u8, y: u8, w: u8, h: u8) {
    canvas.fill_rect(x, y, w, h, Color::Clear);
    canvas.draw_rect(x, y, w, h, Color::Fill);
    if w > 4 && h > 4 {
        canvas.clear_corners(x, y, w, h);
    }
}

/// Center-screen modal outer box with 1px clear halo, clear interior, and rounded border.
pub fn draw_modal_box(canvas: &mut Canvas, w: u8, h: u8) -> (u8, u8) {
    let x = canvas.width().saturating_sub(w) >> 1;
    let y = canvas.height().saturating_sub(h) >> 1;
    let hx = x.saturating_sub(1);
    let hy = y.saturating_sub(1);
    let hw = (x.saturating_add(w).saturating_add(1)).min(canvas.width()) - hx;
    let hh = (y.saturating_add(h).saturating_add(1)).min(canvas.height()) - hy;
    canvas.fill_rect(hx, hy, hw, hh, Color::Clear);
    draw_rounded_box(canvas, x, y, w, h);
    (x, y)
}

/// Draw standard inverted (negated) header bar across the screen width.
pub fn draw_negated_header(canvas: &mut Canvas, y: i16, title: &str) {
    let yu = y as u8;
    let title = text::localize_scratch(title, true);
    canvas.fill_rect(0, yu, 128, 9, Color::Fill);
    canvas.draw_pixel(0, yu, Color::Clear);
    canvas.draw_pixel(127, yu, Color::Clear);
    text::draw_str_max_x(
        canvas,
        3,
        y + 6,
        title,
        &crate::fonts::tomthumb::FONT,
        Color::Clear,
        80,
    );
}

/// Shared bottom-sheet modal frame (inverted header, outer border, clear background).
#[inline(always)]
pub fn draw_sheet_frame(canvas: &mut Canvas, title: &str, sheet_y: i16, sheet_h: u8) -> i16 {
    let base_y = 64i16.saturating_sub(sheet_h as i16);
    let y_offset = (sheet_y - base_y).max(0) as i8;
    draw_sheet_slide_up(canvas, title, sheet_h, y_offset)
}

/// Shared bottom-sheet modal frame rendered with a vertical slide-up offset.
pub fn draw_sheet_slide_up(canvas: &mut Canvas, title: &str, sheet_h: u8, y_offset: i8) -> i16 {
    let base_y = 64i16.saturating_sub(sheet_h as i16);
    let sheet_y = (base_y + y_offset.max(0) as i16).min(64);
    if sheet_y >= 64 {
        return 64;
    }
    let visible_h = (64 - sheet_y).min(sheet_h as i16) as u8;
    let sy = sheet_y as u8;
    if sy > 0 {
        canvas.draw_horizontal_line(0, sy - 1, 128, Color::Clear);
    }
    draw_rounded_box(canvas, 0, sy, 128, visible_h);
    draw_negated_header(canvas, sheet_y, title);
    sheet_y
}

/// Render optional bottom-left `[M]` confirm and bottom-right `[EXIT]` cancel badges on a sheet.
pub fn draw_sheet_badges(
    canvas: &mut Canvas,
    sheet_y: i16,
    sheet_h: u8,
    confirm: &str,
    cancel: &str,
) {
    let by = (sheet_y + sheet_h as i16).saturating_sub(10);
    if by < 64 {
        if !confirm.is_empty() {
            draw_key_badge(canvas, 3, by, "M", confirm);
        }
        if !cancel.is_empty() {
            draw_key_badge_right(canvas, 125, by, "EXIT", cancel);
        }
    }
}
