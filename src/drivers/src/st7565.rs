use kern_platform_traits::display::{CommandDisplayBus, PagedFramebuffer};
use kern_platform_traits::spi::SpiSpeed;

pub const LCD_WIDTH: usize = 128;
pub const LCD_HEIGHT: usize = 64;

pub struct St7565<B> {
    bus: B,
    pub subframe: u8,
    pub motion_bypass: bool,
    pub shading_mode: u8,
    panel_synced: bool,
    last_blit_ms: u32,
    /// Per-tile folded FNV-1a hashes (`8` pages × `4` 32-pixel tiles = `64 B` SRAM).
    /// Shrinks full-canvas `dirty = 0xFF` redraws down to only the changed 32-byte tiles
    /// before touching `SPI1` `DMA1_Ch2`.
    tile_hash: [[u16; 4]; 8],
}

/// Single-loop 32-pixel tile differ returning `(x0 | (x1 << 8))` or `u16::MAX` when all four
/// tiles on the page are unchanged. Zero nested loops prevents 4x unroll bloat on Cortex-M0+.
#[inline(never)]
fn diff_page_tiles(row: &[u8; LCD_WIDTH], hashes: &mut [u16; 4], panel_synced: bool) -> u16 {
    let mut first = 4u8;
    let mut last = 0u8;
    let mut h: u32 = 1;
    let mut i = 0usize;
    while i < LCD_WIDTH {
        h = (h << 5).wrapping_add(h) ^ (unsafe { *row.get_unchecked(i) } as u32);
        i += 1;
        if (i & 31) == 0 {
            let t = (i >> 5) - 1;
            let fold = ((h >> 16) ^ h) as u16;
            let slot = unsafe { hashes.get_unchecked_mut(t) };
            if !panel_synced || *slot != fold {
                *slot = fold;
                if first == 4 {
                    first = t as u8;
                }
                last = t as u8;
            }
            h = 1;
        }
    }
    if first == 4 {
        return u16::MAX;
    }
    ((first << 5) as u16) | ((((last << 5) + 31) as u16) << 8)
}

impl<B: CommandDisplayBus> St7565<B> {
    pub const fn new(bus: B) -> Self {
        Self {
            bus,
            subframe: 0,
            motion_bypass: false,
            shading_mode: 1,
            panel_synced: false,
            last_blit_ms: 0,
            tile_hash: [[0; 4]; 8],
        }
    }

    /// Initialize in-place on already-zeroed memory (avoids stack construction + memcpy).
    pub unsafe fn init_zeroed(ptr: *mut Self, bus: B) {
        unsafe {
            core::ptr::write(core::ptr::addr_of_mut!((*ptr).bus), bus);
            (*ptr).shading_mode = 1;
        }
    }

    #[inline(always)]
    fn end_transfer(&mut self) {
        self.bus.wait_idle();
        self.bus.cs_high();
    }

    #[inline(never)]
    fn send_cmds(&mut self, cmds: &[u8]) {
        self.bus.cs_low();
        self.bus.dc_low();
        self.bus.write_bytes(cmds);
        self.end_transfer();
    }

    pub fn init(&mut self) {
        // Packed init steps: [cmd_len, cmd_bytes..., delay_ms].
        // `const` block guarantees zero stack frame/copy; `B::RESET_DELAY_MS` / `B::BOOSTER_DELAY_MS`
        // fold at compile time into a 27-byte `.rodata` table identical to a static array.
        let init_seq: &[u8; 27] = const {
            &[
                1,
                0xE2,
                B::RESET_DELAY_MS, // Software Reset
                9,
                0xA2,
                0xC0,
                0xA1,
                0xA6,
                0xA4,
                0x24,
                0x81,
                31,
                0x2B,
                1, // Bias..power step 1
                1,
                0x2E,
                1, // VB=1, VR=1, VF=0
                4,
                0x2F,
                0x2F,
                0x2F,
                0x2F,
                B::BOOSTER_DELAY_MS, // VB=1, VR=1, VF=1 x4
                2,
                0x40,
                0xAF,
                0, // Start line 0 & ON
            ]
        };
        let mut i = 0usize;
        while i < init_seq.len() {
            let n = init_seq[i] as usize;
            let start = i + 1;
            let end = start + n;
            self.send_cmds(&init_seq[start..end]);
            let ms = init_seq[end] as u32;
            if ms != 0 {
                self.bus.delay_ms(ms);
            }
            i = end + 1;
        }
        self.panel_synced = false;
    }

    /// Force a full 8-page resynchronization on the next `blit()`.
    #[inline(always)]
    pub fn invalidate_sync(&mut self) {
        self.panel_synced = false;
    }

    /// Turn on the LCD panel output (0xAF) cleanly
    pub fn turn_on(&mut self) {
        self.send_cmds(&[0x40, 0xAF]);
    }

    /// Turn off the LCD panel output (0xAE)
    pub fn turn_off(&mut self) {
        self.send_cmds(&[0xAE]);
    }

    /// Enter ST7565 sub-microamp Sleep mode (`0xAE` Display OFF + `0xA5` All Points ON).
    /// Retains display RAM and bias configuration so `exit_sleep()` avoids a 42 ms cold reset.
    pub fn enter_sleep(&mut self) {
        self.send_cmds(&[0xAE, 0xA5]);
    }

    /// Exit ST7565 Sleep mode cleanly (`0x2F` booster + `0xA4` + `0x40` + `0xAF`).
    pub fn exit_sleep(&mut self) {
        self.send_cmds(&[0x2F]); // Re-enable VB/VR/VF power circuits
        #[cfg(target_arch = "arm")]
        self.bus.delay_ms(2);
        self.send_cmds(&[0xA4, 0x40, 0xAF]);
        self.panel_synced = false;
    }

    pub fn set_contrast(&mut self, contrast_percent: u8) {
        // Map 0..=100% user setting to optimal ST7565 Electronic Volume (EV) range 21..=41.
        // EV = 31 is the factory default optimum (50% user contrast, 21 + 10 = 31 per DeltaFW).
        // Hardware EV values > 45 cause liquid crystal over-drive and pixel ghosting on ST7565.
        let pct = contrast_percent.min(100) as u16;
        let ev = 21 + utils::math::div10_u16(pct * 2).0 as u8;
        self.send_cmds(&[0x81, ev & 0x3F]);
    }

    pub fn set_inverted(&mut self, inverted: bool) {
        self.send_cmds(&[if inverted { 0xA7 } else { 0xA6 }]);
    }

    /// Dynamically enable or disable motion bypass.
    /// When true (e.g. during kinetic list scrolling or lateral transitions),
    /// the driver switches to Turbo SPI (12 MHz) and transmits crisp 1-bit high-contrast
    /// frames to prevent STN liquid crystal ghosting and smearing.
    pub fn set_motion_bypass(&mut self, bypass: bool) {
        if self.motion_bypass == bypass {
            return;
        }
        self.motion_bypass = bypass;
        self.bus.set_speed(if bypass {
            SpiSpeed::Turbo
        } else {
            SpiSpeed::Standard
        });
    }

    /// Explicitly set the SPI interface speed profile.
    pub fn set_speed(&mut self, speed: SpiSpeed) {
        self.bus.set_speed(speed);
    }

    /// Transmit canvas data to ST7565 LCD over hardware SPI.
    /// In grayscale mode with temporal FRC enabled and motion_bypass false,
    /// transmits the spatio-temporal phase slice corresponding to `self.subframe`.
    pub fn blit<F: PagedFramebuffer>(&mut self, canvas: &mut F) {
        let subframe = self.subframe;
        self.blit_subframe(canvas, subframe);
        #[cfg(feature = "grayscale")]
        if self.shading_mode == 0 && !self.motion_bypass {
            self.subframe = if self.subframe >= 2 {
                0
            } else {
                self.subframe + 1
            };
        }
    }

    /// STN-paced blit: coalesces rapid UI redraws to `min_interval_ms` (e.g. `16 ms` ≈ 60 Hz)
    /// so scrolling physics run at full speed without over-driving STN liquid crystal relaxation.
    /// Automatically bypasses pacing when `shading_mode == 0 && !motion_bypass` (intentional FRC).
    pub fn blit_paced<F: PagedFramebuffer>(
        &mut self,
        canvas: &mut F,
        now_ms: u32,
        min_interval_ms: u32,
    ) -> bool {
        let frc_active = self.shading_mode == 0 && !self.motion_bypass;
        if !frc_active
            && self.panel_synced
            && min_interval_ms != 0
            && now_ms.wrapping_sub(self.last_blit_ms) < min_interval_ms
        {
            return false;
        }
        self.last_blit_ms = now_ms;
        self.blit(canvas);
        true
    }

    fn begin_page_burst(&mut self, bus_open: &mut bool, page: u8, x0: u8) {
        self.bus.dc_low();
        if !*bus_open {
            self.bus.cs_low();
            *bus_open = true;
            if !self.panel_synced {
                self.bus.write_bytes(&[0x40]);
            }
        }
        let hw_col = 4u8 + x0;
        let cmd = [0xB0 | page, 0x10 | (hw_col >> 4), hw_col & 0x0F];
        self.bus.write_bytes(&cmd);
        self.bus.dc_high();
    }

    /// Blit an explicit subframe slice (0..3) to the ST7565 LCD using 32px tile-diff & DMA bursts.
    pub fn blit_subframe<F: PagedFramebuffer>(
        &mut self,
        canvas: &mut F,
        #[allow(unused_variables)] subframe: u8,
    ) {
        let dirty = if self.panel_synced {
            canvas.dirty_mask()
        } else {
            0xFF
        };
        if dirty == 0 {
            return;
        }

        let synced = self.panel_synced;
        let mut bus_open = false;

        for page in 0..8 {
            if (dirty & (1 << page)) == 0 {
                continue;
            }
            let hashes = unsafe { self.tile_hash.get_unchecked_mut(page) };

            #[cfg(not(feature = "grayscale"))]
            {
                let row = canvas.page_bytes(page);
                let span = diff_page_tiles(row, hashes, synced);
                if span == u16::MAX {
                    continue;
                }
                let x0 = span as u8;
                let x1 = (span >> 8) as u8;
                self.begin_page_burst(&mut bus_open, page as u8, x0);
                self.bus
                    .write_bytes(unsafe { row.get_unchecked((x0 as usize)..=(x1 as usize)) });
            }

            #[cfg(feature = "grayscale")]
            {
                let (raw_x0, raw_x1) = if synced {
                    canvas.dirty_span(page)
                } else {
                    (0, (LCD_WIDTH - 1) as u8)
                };
                if raw_x0 > raw_x1 || (raw_x1 as usize) >= LCD_WIDTH {
                    continue;
                }
                if self.motion_bypass || self.shading_mode >= 2 {
                    let row = canvas.page_bytes(page);
                    let span = diff_page_tiles(row, hashes, synced);
                    if span == u16::MAX {
                        continue;
                    }
                    let x0 = span as u8;
                    let x1 = (span >> 8) as u8;
                    self.begin_page_burst(&mut bus_open, page as u8, x0);
                    self.bus
                        .write_bytes(unsafe { row.get_unchecked((x0 as usize)..=(x1 as usize)) });
                } else {
                    let mut tmp = [0u8; LCD_WIDTH];
                    let is_frc = self.shading_mode == 0;
                    for col in (raw_x0 as usize)..=(raw_x1 as usize) {
                        tmp[col] = if is_frc {
                            canvas.subframe_byte(page, col, subframe)
                        } else {
                            canvas.dither_byte(page, col)
                        };
                    }
                    let span = if is_frc {
                        (raw_x0 as u16) | ((raw_x1 as u16) << 8)
                    } else {
                        diff_page_tiles(&tmp, hashes, synced)
                    };
                    if span == u16::MAX {
                        continue;
                    }
                    let x0 = span as u8;
                    let x1 = (span >> 8) as u8;
                    self.begin_page_burst(&mut bus_open, page as u8, x0);
                    self.bus
                        .write_bytes(unsafe { tmp.get_unchecked((x0 as usize)..=(x1 as usize)) });
                }
            }
        }

        self.panel_synced = true;
        canvas.clear_dirty();
        if bus_open {
            self.end_transfer();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockBus {
        data_bytes: usize,
        cmd_bytes: usize,
        is_data: bool,
        turbo: bool,
    }

    impl kern_platform_traits::spi::SpiDevice for MockBus {
        fn write_byte(&mut self, _byte: u8) {
            if self.is_data {
                self.data_bytes += 1;
            } else {
                self.cmd_bytes += 1;
            }
        }
        fn transfer_byte(&mut self, _byte: u8) -> u8 {
            0
        }
        fn write_bytes(&mut self, bytes: &[u8]) {
            if self.is_data {
                self.data_bytes += bytes.len();
            } else {
                self.cmd_bytes += bytes.len();
            }
        }
        fn wait_idle(&mut self) {}
        fn set_speed(&mut self, speed: SpiSpeed) {
            self.turbo = matches!(speed, SpiSpeed::Turbo);
        }
    }

    impl kern_platform_traits::time::Delay for MockBus {
        fn delay_us(&mut self, _us: u32) {}
        fn delay_ms(&mut self, _ms: u32) {}
    }

    impl CommandDisplayBus for MockBus {
        fn cs_low(&mut self) {}
        fn cs_high(&mut self) {}
        fn dc_low(&mut self) {
            self.is_data = false;
        }
        fn dc_high(&mut self) {
            self.is_data = true;
        }
    }

    struct MockCanvas {
        dirty: u8,
        pages: [[u8; LCD_WIDTH]; 8],
    }

    impl PagedFramebuffer for MockCanvas {
        fn dirty_mask(&self) -> u8 {
            self.dirty
        }
        fn dirty_span(&self, _page: usize) -> (u8, u8) {
            (0, (LCD_WIDTH - 1) as u8)
        }
        fn clear_dirty(&mut self) {
            self.dirty = 0;
        }
        fn page_bytes(&self, page: usize) -> &[u8; LCD_WIDTH] {
            &self.pages[page]
        }
        #[cfg(feature = "grayscale")]
        fn dither_byte(&self, page: usize, col: usize) -> u8 {
            self.pages[page][col]
        }
        #[cfg(feature = "grayscale")]
        fn subframe_byte(&self, page: usize, col: usize, _subframe: u8) -> u8 {
            self.pages[page][col]
        }
    }

    #[test]
    fn tile_hash_diff_shrinks_full_dirty_to_changed_32px_tiles() {
        let mut lcd = St7565::new(MockBus {
            data_bytes: 0,
            cmd_bytes: 0,
            is_data: false,
            turbo: false,
        });
        lcd.shading_mode = 2;
        let mut fb = MockCanvas {
            dirty: 0xFF,
            pages: [[0; LCD_WIDTH]; 8],
        };
        fb.pages[0][5] = 0xAA;

        // 1. Cold sync transmits all 8 pages (1024 B data + 25 B cmd incl. 0x40 start line)
        lcd.blit(&mut fb);
        assert_eq!(lcd.bus.data_bytes, 1024);
        assert_eq!(lcd.bus.cmd_bytes, 25);

        // 2. Identical full-canvas redraw (dirty = 0xFF) sends 0 data & 0 cmd bytes!
        fb.dirty = 0xFF;
        lcd.bus.data_bytes = 0;
        lcd.bus.cmd_bytes = 0;
        lcd.blit(&mut fb);
        assert_eq!(lcd.bus.data_bytes, 0);
        assert_eq!(lcd.bus.cmd_bytes, 0);

        // 3. Updating only 1 pixel in tile 3 (battery icon @ x=110) sends ONLY 32 B + 3 B cmd!
        fb.pages[0][110] = 0x55;
        fb.dirty = 0xFF;
        lcd.bus.data_bytes = 0;
        lcd.bus.cmd_bytes = 0;
        lcd.blit(&mut fb);
        assert_eq!(lcd.bus.data_bytes, 32);
        assert_eq!(lcd.bus.cmd_bytes, 3);

        // 4. invalidate_sync() forces full 1024 B resync
        lcd.invalidate_sync();
        fb.dirty = 0xFF;
        lcd.bus.data_bytes = 0;
        lcd.blit(&mut fb);
        assert_eq!(lcd.bus.data_bytes, 1024);
    }

    #[test]
    fn monkey_test_st7565_tile_diff_blit_contrast_and_sleep() {
        let mut lcd = St7565::new(MockBus {
            data_bytes: 0,
            cmd_bytes: 0,
            is_data: false,
            turbo: false,
        });
        lcd.shading_mode = 2;
        let mut fb = MockCanvas {
            dirty: 0xFF,
            pages: [[0; LCD_WIDTH]; 8],
        };
        lcd.blit(&mut fb);
        let mut rng: u32 = 0x5775_6501;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        for _ in 0..1500usize {
            let r = next_u32();
            match r % 7 {
                0..=2 => {
                    let page = ((r >> 8) & 7) as usize;
                    let col = ((r >> 12) & 127) as usize;
                    fb.pages[page][col] = (r >> 20) as u8;
                    fb.dirty |= 1u8 << page;
                    lcd.blit(&mut fb);
                    assert_eq!(fb.dirty, 0, "blit must clear dirty mask");
                }
                3 => {
                    // Identical redraw with dirty=0xFF must emit 0 SPI data bytes
                    fb.dirty = 0xFF;
                    lcd.bus.data_bytes = 0;
                    lcd.blit(&mut fb);
                    assert_eq!(
                        lcd.bus.data_bytes, 0,
                        "tile-diff sent redundant bytes on identical frame"
                    );
                }
                4 => lcd.set_contrast((r >> 8) as u8),
                5 => lcd.set_inverted((r & 0x100) != 0),
                _ => {
                    lcd.invalidate_sync();
                    fb.dirty = 0xFF;
                    lcd.bus.data_bytes = 0;
                    lcd.blit(&mut fb);
                    assert_eq!(lcd.bus.data_bytes, 1024);
                }
            }
        }
    }
}
