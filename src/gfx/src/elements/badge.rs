//! Reusable Key Hint and Selection Capsule Elements.

use crate::fonts::tomthumb::FONT as TOMTHUMB;
use crate::text;
use crate::{Canvas, Color};

pub const CAPSULE_FILL: u8 = 1;
pub const CAPSULE_ROUND: u8 = 2;
pub const CAPSULE_FILL_ROUND: u8 = CAPSULE_FILL | CAPSULE_ROUND;

pub fn draw_selection_capsule(canvas: &mut Canvas, bounds: [u8; 4], flags: u8) -> Color {
    let [x, y, w, h] = bounds;
    let filled = (flags & CAPSULE_FILL) != 0;
    if filled {
        canvas.fill_rect(x, y, w, h, Color::Fill);
    } else {
        canvas.draw_rect(x, y, w, h, Color::Fill);
    }
    if (flags & CAPSULE_ROUND) != 0 && h >= 4 {
        canvas.clear_corners(x, y, w, h);
    }
    if filled { Color::Clear } else { Color::Fill }
}

pub(crate) fn key_badge_key_width(key_str: &str) -> u8 {
    text::str_width(key_str, &TOMTHUMB) as u8
}

/// Render an inverted key badge box at `(x, y)` (7px tall) and return its pixel width.
pub fn draw_key_badge_box(canvas: &mut Canvas, x: i16, y: i16, key_str: &str, on_dark: bool) -> u8 {
    let box_w = key_badge_key_width(key_str) + 4;
    let (box_col, fg_col) = if on_dark {
        (Color::Clear, Color::Fill)
    } else {
        (Color::Fill, Color::Clear)
    };
    canvas.fill_rect(x as u8, y as u8, box_w, 7, box_col);
    text::draw_str(canvas, x + 2, y + 5, key_str, &TOMTHUMB, fg_col);
    box_w
}

pub fn draw_key_badge(canvas: &mut Canvas, x: i16, y: i16, key_str: &str, label: &str) {
    let label = text::localize_scratch(label, true);
    draw_key_badge_raw(canvas, x, y, key_str, label);
}

pub(crate) fn draw_key_badge_raw(canvas: &mut Canvas, x: i16, y: i16, key_str: &str, label: &str) {
    let box_w = draw_key_badge_box(canvas, x, y, key_str, false);
    if !label.is_empty() {
        text::draw_str(
            canvas,
            x + (box_w as i16) + 2,
            y + 5,
            label,
            &TOMTHUMB,
            Color::Fill,
        );
    }
}

pub fn draw_key_badge_right(canvas: &mut Canvas, right_x: i16, y: i16, key_str: &str, label: &str) {
    let label = text::localize_scratch(label, true);
    let key_w = key_badge_key_width(key_str) as i16;
    let label_w = if label.is_empty() {
        0
    } else {
        text::str_width(label, &TOMTHUMB) + 2
    };
    draw_key_badge_raw(canvas, right_x - (key_w + 4 + label_w), y, key_str, label);
}
