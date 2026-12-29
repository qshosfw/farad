//! ST7565 128x64 monochrome/dithered SPI LCD controller model.

#[derive(Clone)]
pub struct St7565Panel {
    pub gram: [u8; 1024],
    pub display_on: bool,
    pub inverted: bool,
    pub all_points_on: bool,
    pub contrast: u8,
    pub start_line: u8,
    page: u8,
    col: u8,
    awaiting_ev: bool,
    pub frame_seq: u64,
}

impl St7565Panel {
    pub fn new() -> Self {
        Self {
            gram: [0u8; 1024],
            display_on: false,
            inverted: false,
            all_points_on: false,
            contrast: 31,
            start_line: 0,
            page: 0,
            col: 0,
            awaiting_ev: false,
            frame_seq: 0,
        }
    }

    pub fn reset(&mut self) {
        self.display_on = false;
        self.inverted = false;
        self.all_points_on = false;
        self.contrast = 31;
        self.start_line = 0;
        self.page = 0;
        self.col = 0;
        self.awaiting_ev = false;
    }

    pub fn spi_byte(&mut self, dc_high: bool, byte: u8) {
        if !dc_high {
            if self.awaiting_ev {
                self.contrast = byte & 0x3F;
                self.awaiting_ev = false;
                return;
            }
            match byte {
                0x81 => self.awaiting_ev = true,
                0xAE => self.display_on = false,
                0xAF => self.display_on = true,
                0xA4 => self.all_points_on = false,
                0xA5 => self.all_points_on = true,
                0xA6 => self.inverted = false,
                0xA7 => self.inverted = true,
                0xE2 => self.reset(),
                0x40..=0x7F => self.start_line = byte & 0x3F,
                0xB0..=0xB7 => self.page = byte & 0x07,
                0x00..=0x0F => self.col = (self.col & 0xF0) | (byte & 0x0F),
                0x10..=0x1F => self.col = (self.col & 0x0F) | ((byte & 0x0F) << 4),
                _ => {}
            }
        } else {
            self.awaiting_ev = false;
            // UV-K1 / UV-K5v3 ST7565 panel shifts columns by COL_OFFSET = 4
            let panel_col = self.col.wrapping_sub(4);
            if (panel_col as usize) < 128 && (self.page as usize) < 8 {
                let idx = (self.page as usize) * 128 + (panel_col as usize);
                if self.gram[idx] != byte {
                    self.gram[idx] = byte;
                    self.frame_seq = self.frame_seq.wrapping_add(1);
                }
            }
            self.col = self.col.wrapping_add(1);
        }
    }

    pub fn visible_framebuffer(&self) -> [u8; 1024] {
        if !self.display_on {
            return [0u8; 1024];
        }
        if self.all_points_on {
            return [0xFFu8; 1024];
        }
        self.gram
    }
}
