//! 5x4 keypad matrix and dedicated PTT input model.

/// Maps friendly key names to the 19-bit `ALL_KEYS` bit index (`0..=18`).
pub fn key_name_to_bit(name: &str) -> Option<u8> {
    match name.trim().to_ascii_lowercase().as_str() {
        "side1" => Some(0),
        "side2" => Some(1),
        "menu" | "m" | "enter" => Some(2),
        "1" => Some(3),
        "4" => Some(4),
        "7" => Some(5),
        "up" => Some(6),
        "2" => Some(7),
        "5" => Some(8),
        "8" => Some(9),
        "down" => Some(10),
        "3" => Some(11),
        "6" => Some(12),
        "9" => Some(13),
        "exit" | "esc" | "back" => Some(14),
        "star" | "*" => Some(15),
        "0" => Some(16),
        "f" | "fn" | "hash" | "#" => Some(17),
        "ptt" => Some(18),
        "side3" | "sk3" => Some(19),
        "ab" | "a/b" => Some(20),
        "vm" | "v/m" => Some(21),
        "band" => Some(22),
        _ => None,
    }
}

pub struct KeypadMatrix {
    /// Sustainably held key bitmask (cleared by `release_all` or timed release).
    pub held_mask: u32,
    /// Optional scheduled auto-release `(bit_mask, release_at_virtual_ms)`.
    timed_releases: Vec<(u32, u64)>,
}

impl KeypadMatrix {
    pub fn new() -> Self {
        Self {
            held_mask: 0,
            timed_releases: Vec::new(),
        }
    }

    pub fn press_for_ms(&mut self, bit: u8, hold_ms: u64, now_ms: u64) {
        let m = 1u32 << bit;
        self.held_mask |= m;
        self.timed_releases.retain(|(bm, _)| *bm != m);
        self.timed_releases.push((m, now_ms.saturating_add(hold_ms.max(45))));
    }

    pub fn set_held(&mut self, bit: u8, down: bool) {
        let m = 1u32 << bit;
        self.timed_releases.retain(|(bm, _)| *bm != m);
        if down {
            self.held_mask |= m;
        } else {
            self.held_mask &= !m;
        }
    }

    pub fn release_all(&mut self) {
        self.held_mask = 0;
        self.timed_releases.clear();
    }

    pub fn tick_ms(&mut self, now_ms: u64) {
        let mut expired = 0u32;
        self.timed_releases.retain(|&(m, until)| {
            if now_ms >= until {
                expired |= m;
                false
            } else {
                true
            }
        });
        self.held_mask &= !expired;
    }

    /// Synthesize `GPIOB` input levels for rows `PB15..PB12` and `PTT` (`PB10`)
    /// given `GPIOB` `MODER` and `ODR` (columns `PB6..PB3`).
    pub fn overlay_gpiob_idr(&self, base_idr: u32, moder: u32, odr: u32) -> u32 {
        let mut idr = base_idr | (1 << 10) | (0x0F << 12);
        let mask = self.held_mask;
        if mask == 0 {
            return idr;
        }

        // PTT (bit 18) pulls PB10 directly to GND
        if (mask & (1 << 18)) != 0 {
            idr &= !(1 << 10);
        }
        // Side1 (bit 0) -> PB15 to GND; Side2 (bit 1) -> PB14 to GND
        if (mask & (1 << 0)) != 0 {
            idr &= !(1 << 15);
        }
        if (mask & (1 << 1)) != 0 {
            idr &= !(1 << 14);
        }

        // Matrix columns: col 0 = PB6, col 1 = PB5, col 2 = PB4, col 3 = PB3
        for col in 0..4usize {
            let col_pin = 6 - col;
            let col_mode = (moder >> (col_pin * 2)) & 0b11;
            let col_driven_low = col_mode == 0b01 && ((odr >> col_pin) & 1) == 0;
            if !col_driven_low {
                continue;
            }
            let base_bit = 2 + col * 4;
            // row 0 -> PB15, row 1 -> PB14, row 2 -> PB13, row 3 -> PB12
            for row in 0..4usize {
                if (mask & (1 << (base_bit + row))) != 0 {
                    let row_pin = 15 - row;
                    idr &= !(1 << row_pin);
                }
            }
        }
        idr
    }

    /// Overlay UV-K10 Pro keypad rows (`PB15..PB12`) driven by `KB_COLS = [PF8, PB4, PB3, PA14]`.
    /// `col_low_mask` bit `c` is 1 when column `c` is configured as output and driven LOW.
    pub fn overlay_k10pro_gpiob_idr(&self, base_idr: u32, col_low_mask: u8) -> u32 {
        let mut idr = base_idr | (0x0F << 12);
        let mask = self.held_mask;
        if mask == 0 {
            return idr;
        }
        // Direct side keys (Side1 -> PB15, Side2 -> PB14, Side3 -> PB13)
        if (mask & (1 << 0)) != 0 {
            idr &= !(1 << 15);
        }
        if (mask & (1 << 1)) != 0 {
            idr &= !(1 << 14);
        }
        if (mask & (1 << 19)) != 0 {
            idr &= !(1 << 13);
        }
        for col in 0..4usize {
            if (col_low_mask & (1 << col)) == 0 {
                continue;
            }
            let base_bit = 2 + col * 4;
            for row in 0..4usize {
                if (mask & (1 << (base_bit + row))) != 0 {
                    let row_pin = 15 - row;
                    idr &= !(1 << row_pin);
                }
            }
        }
        idr
    }

    /// Overlay UV-K10 Pro extra keypad row 5 (`PA8`) driven by `KB_COLS = [PF8, PB4, PB3, PA14]`.
    /// - Col 0 (`PF8`)  -> A/B  (bit 20)
    /// - Col 1 (`PB4`)  -> V/M  (bit 21)
    /// - Col 3 (`PA14`) -> Band (bit 22)
    pub fn overlay_k10pro_gpioa_idr(&self, base_idr: u32, col_low_mask: u8) -> u32 {
        let mut idr = base_idr | (1 << 8);
        let mask = self.held_mask;
        if ((col_low_mask & (1 << 0)) != 0 && (mask & (1 << 20)) != 0)
            || ((col_low_mask & (1 << 1)) != 0 && (mask & (1 << 21)) != 0)
            || ((col_low_mask & (1 << 3)) != 0 && (mask & (1 << 22)) != 0)
        {
            idr &= !(1 << 8);
        }
        idr
    }
}

