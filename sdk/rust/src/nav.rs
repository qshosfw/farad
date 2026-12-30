//! Standardized Farad Menu Navigation, Outline Edit Mode Flags & Fast Key-Hold Repeat.
//!
//! Ensures uniform ergonomics across all `.pkg` apps and `.mod` settings modules:
//! - Respects `prop::NAV_LAYOUT` (UV-K1 Left/Right vs UV-K5 Up/Down).
//! - Respects `prop::HOLD_DELAY`, `prop::REPEAT_RATE`, and 2x `prop::FAST_SCROLL` acceleration.
//! - Provides canonical `KRX_WIDGET_MENU_ITEM` flags including Settings-style outline edit mode
//!   (`ROW_OUTLINE | ROW_ARROW_LEFT | ROW_ARROW_RIGHT`).

use crate::{KrxApiTable, key, prop};

pub const ROW_SELECTED: u8 = 1 << 0;
pub const ROW_CHEVRON: u8 = 1 << 1;
pub const ROW_OUTLINE: u8 = 1 << 2;
pub const ROW_TOGGLE: u8 = 1 << 3;
pub const ROW_TOGGLE_ON: u8 = 1 << 4;
pub const ROW_ARROW_LEFT: u8 = 1 << 5;
pub const ROW_ARROW_RIGHT: u8 = 1 << 6;

/// Standardized `(-1 / 0 / +1)` navigation direction for lists and inline value editing.
///
/// - UV-K1 (`nav_layout == 0`): `UP` = -1 (prev / dec), `DOWN` = +1 (next / inc).
/// - UV-K5 (`nav_layout != 0`): `UP` = -1 in list / +1 when editing, `DOWN` = +1 in list / -1 when editing.
/// - `KEY4` = -1, `KEY6` = +1, `KEY2` = -1 (list) / +1 (edit), `KEY8` = +1 (list) / -1 (edit).
#[inline]
pub fn nav_dir(k: u8, nav_layout: u8, editing: bool) -> i8 {
    let mut d: i8 = match k {
        key::UP | key::KEY2 | key::KEY4 => -1,
        key::DOWN | key::KEY8 | key::KEY6 => 1,
        _ => 0,
    };
    if editing
        && ((nav_layout != 0 && (k == key::UP || k == key::DOWN))
            || k == key::KEY2
            || k == key::KEY8)
    {
        d = -d;
    }
    d
}

/// Compact 4-byte standardized key-hold repeater (`HOLD_DELAY` -> `REPEAT_RATE` -> 2x `FAST_SCROLL`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KeyRepeat {
    pub held_key: u8, // 0 = idle, else key + 1
    pub steps: u8,
    pub rem_ms: u16,
}

impl KeyRepeat {
    pub const fn new() -> Self {
        Self {
            held_key: 0,
            steps: 0,
            rem_ms: 0,
        }
    }

    #[inline(always)]
    pub fn clear(&mut self) {
        self.held_key = 0;
        self.steps = 0;
        self.rem_ms = 0;
    }

    #[inline(always)]
    pub fn is_active(&self) -> bool {
        self.held_key != 0
    }

    /// Arm repeat on `STATE_PRESSED` using the user's configured `HOLD_DELAY`.
    #[inline]
    pub fn arm(&mut self, api: &KrxApiTable, k: u8) {
        self.held_key = k.wrapping_add(1);
        self.steps = 0;
        self.rem_ms = 200 + (api.prop_get(prop::HOLD_DELAY).min(3) as u16) * 110;
    }

    /// Advance repeater on `KRX_EV_TICK`; returns `Some(key_code)` whenever a repeat step fires.
    #[inline]
    pub fn tick(&mut self, api: &KrxApiTable, dt_ms: u16) -> Option<u8> {
        if self.held_key == 0 {
            return None;
        }
        let dt = dt_ms.max(16);
        if self.rem_ms > dt {
            self.rem_ms -= dt;
            return None;
        }
        let mut ms = 40u16 + (api.prop_get(prop::REPEAT_RATE).min(3) as u16) * 28;
        if self.steps >= 4 && api.prop_get(prop::FAST_SCROLL) != 0 {
            ms = (ms >> 1).max(20);
        }
        self.steps = self.steps.saturating_add(1);
        self.rem_ms = ms;
        Some(self.held_key - 1)
    }
}
