//! PY32F071xB System-on-Chip memory map & peripheral bus.

use std::collections::VecDeque;
use std::path::Path;

use crate::board::{
    Bk1080Chip, Bk4829Chip, FlashInitMode, KeypadMatrix, Py25q16Flash, St7565Panel,
};
use crate::chips::{Atgm336hGnss, Phy6235Ble, Si4732Chip};
use crate::models::{BoardModel, ModelId};

pub const FLASH_BASE: u32 = 0x0800_0000;
pub const FLASH_LEN: usize = 128 * 1024;
pub const APP_FLASH_OFFSET: usize = 0x2800; // 0x0800_2800 (UV-K1 / UV-K5v3)
pub const K10PRO_APP_FLASH_OFFSET: usize = 0x2000; // 0x0800_2000 (UV-K10 Pro)
pub const SRAM_BASE: u32 = 0x2000_0000;
pub const SRAM_LEN: usize = 16 * 1024;


mod boot;
mod gpio;
#[cfg(test)]
mod tests;

pub use boot::BootloaderProfile;
use boot::{
    crc32_mpeg2_word, is_valid_armv6m_vectors, load_firmware_into_flash,
    populate_bootloader_stub, qs_bl_crc16_xmodem, qs_bl_obfuscate,
};
pub use gpio::GpioPort;

#[derive(Clone, Copy, Default)]
pub struct DmaChRegs {
    pub ccr: u32,
    pub cndtr: u32,
    pub cpar: u32,
    pub cmar: u32,
    pub init_ndtr: u32,
    pub init_mar: u32,
}

pub struct Py32Soc {
    pub flash: Vec<u8>,
    pub sram: [u8; SRAM_LEN],
    pub uid_rom: [u8; 0x400],

    // Cortex-M0+ System Control Space
    pub syst_csr: u32,
    pub syst_rvr: u32,
    pub syst_cvr: u32,
    pub nvic_iser: u32,
    pub nvic_ispr: u32,
    pub nvic_ipr: [u8; 32],
    pub scb_vtor: u32,
    pub scb_scr: u32,
    pub scb_shpr2: u32,
    pub scb_shpr3: u32,
    pub pendsv_pending: bool,
    pub systick_pending: bool,
    pub warm_reset_requested: bool,

    // Clocks & timing
    pub virtual_cycles: u64,
    pub virtual_us_rem_cycles: u32,
    pub virtual_us: u64,
    pub sysclk_hz: u32,
    pub rcc_cr: u32,
    pub rcc_icscr: u32,
    pub rcc_cfgr: u32,
    pub rcc_pllcfgr: u32,
    pub rcc_iopenr: u32,
    pub rcc_ahbenr: u32,
    pub rcc_apb1enr: u32,
    pub rcc_apb2enr: u32,
    pub rcc_ccipr: u32,
    pub rcc_bdcr: u32,
    pub rcc_csr: u32,
    pub flash_acr: u32,
    pub flash_cr: u32,
    pub flash_sr: u32,
    pub flash_key_step: u8,
    pub has_external_bootloader: bool,
    pub bl_profile: BootloaderProfile,
    pub stock_dfu_active: bool,
    pub stub_bl_entered: bool,
    pub stock_dfu_packed_xor: bool,
    pub stock_dfu_last_beacon_us: u64,
    pub stock_dfu_pages_written: u32,
    pub stock_dfu_last_write_us: u64,
    pub stock_dfu_rx: Vec<u8>,
    pub usb_vbus: bool,
    pub charging: bool,
    pub powered: bool,
    pub volume_pct: u8,
    pub battery_mv: u16,
    pub mcu_temp_deci_c: i16,
    pub rssi_dbm: i16,
    pub carrier: bool,

    // TIM2 / TIM3 / TIM14 (PWM backlight & timing) & IWDG watchdog
    pub tim1_arr: u32,
    pub tim1_ccr3: u32,
    pub tim2_cr1: u32,
    pub tim2_psc: u32,
    pub tim2_arr: u32,
    pub tim2_ccr1: u32,
    pub tim2_cnt_base_us: u64,
    pub tim2_cnt_offset: u32,
    pub tim3_arr: u32,
    pub tim3_ccr: [u32; 4],
    pub tim14_arr: u32,
    pub tim14_ccr1: u32,
    pub tim16_cr1: u32,
    pub tim16_arr: u32,
    pub tim16_ccr1: u32,
    // Basic / audio TRGO timers (TIM6 @ 0x4000_1000, TIM7 @ 0x4000_1400, TIM15 @ 0x4001_4000)
    pub tim6_cr1: u32,
    pub tim6_cr2: u32,
    pub tim6_psc: u32,
    pub tim6_arr: u32,
    pub tim6_sr: u32,
    pub tim7_cr1: u32,
    pub tim7_cr2: u32,
    pub tim7_psc: u32,
    pub tim7_arr: u32,
    pub tim15_cr1: u32,
    pub tim15_psc: u32,
    pub tim15_arr: u32,
    // DAC1 (PA4 VOICE_DAC / BEEP @ 0x4000_7400)
    pub dac_cr: u32,
    pub dac_dhr12r1: u32,
    pub dac_dor1: u32,
    pub iwdg_enabled: bool,
    pub iwdg_feeds: u64,

    // CRC32 (MPEG-2 0x04C11DB7) & Hardware 32-bit Divider (`DIV` @ 0x4002_3800)
    pub crc_dr: u32,
    pub crc_idr: u8,
    pub div_dend: u32,
    pub div_sor: u32,
    pub div_quot: u32,
    pub div_rema: u32,
    pub div_sign: u32,
    pub div_stat: u32,

    // DMA1 (7 channels @ 0x4002_0000)
    pub dma_isr: u32,
    pub dma: [DmaChRegs; 7],

    // ADC1 & Battery simulation
    pub adc_sr: u32,
    pub adc_cr1: u32,
    pub adc_cr2: u32,
    pub adc_sqr3: u32,
    pub adc_jsqr: u32,
    pub adc_jdr: [u32; 4],
    pub adc_dr: u32,
    pub adc_ltr: u32,
    pub adc_htr: u32,
    pub battery_adc_raw: u16, // ~2227 => 7.60V (~82%)
    pub temp_adc_raw: u16,    // 895 => 25.0C @ 3.30V VDDA
    /// Live buffered discriminator / APRS_AF sample (`PB1` / `ADC1_IN9`, 0..4095).
    pub af_adc_raw: u16,

    // GPIO ports A(0), B(1), C(2), D(3), F(5)
    pub gpio: [GpioPort; 6],
    pub exti_imr: u32,
    pub exti_rtsr: u32,
    pub exti_ftsr: u32,
    pub exti_pr: u32,
    pub syscfg_regs: [u32; 16],

    // SPI1 / SPI2
    pub spi1_cr1: u32,
    pub spi1_cr2: u32,
    pub spi1_rx: u8,
    pub spi1_rxne: bool,
    pub spi2_cr1: u32,
    pub spi2_cr2: u32,
    pub spi2_rx: u8,
    pub spi2_rxne: bool,

    // USART1 (RigWire + boot serial log)
    pub usart1_cr1: u32,
    pub usart1_cr3: u32,
    pub usart1_brr: u32,
    pub usart1_rx_dr: Option<u8>,
    pub uart_rx_fifo: VecDeque<u8>,
    pub uart_tx_fifo: VecDeque<u8>,
    pub serial_line_buf: String,
    pub serial_lines: VecDeque<String>,

    // Backup / RTC / PWR / LPTIM / USBD scratch
    pub rtc_bkp: [u32; 32],
    pub pwr_cr1: u32,
    pub pwr_csr: u32,
    pub lptim_isr: u32,
    pub lptim_ier: u32,
    pub lptim_cr: u32,
    pub lptim_arr: u32,
    pub usbd_regs: [u8; 0x800],

    // CTC (Clock Trimming Controller @ 0x4000_6C00), COMP1..3 (@ 0x4001_0200), OPA1..3 (@ 0x4001_0300)
    pub ctc_cr: u32,
    pub ctc_ctl: u32,
    pub comp_csr: [u32; 3],
    pub opa_cr: [u32; 3],
    // USART3 (`PHY6235SC` BLE 5.4 coprocessor on UV-K10 Pro)
    pub usart3_cr1: u32,
    pub usart3_brr: u32,
    pub usart3_cr3: u32,

    // Board peripherals
    pub lcd: St7565Panel,
    pub spiflash: Py25q16Flash,
    pub bk4829: Bk4829Chip,
    pub bk1080: Bk1080Chip,
    pub si4732: Si4732Chip,
    pub ble: Phy6235Ble,
    pub gnss: Atgm336hGnss,
    pub keypad: KeypadMatrix,
    pub model: ModelId,
    pub boot_vector_base: u32,
    /// True when emulating Quansheng UV-K10 Pro (`0x0800_2000`, `LCD_A0=PF2`, `BK4829=PF5/PF6/PF9`, `PB7` power sense).
    pub is_k10pro: bool,
    /// Hardware SRAM data watchpoints: `(addr, len, mode)` where bit0=read, bit1=write.
    pub watchpoints: Vec<(u32, u32, u8)>,
    /// Latched watchpoint trigger `(addr, value, is_write)`.
    pub watchpoint_hit: Option<(u32, u32, bool)>,
    /// Execution profiling counters for live CPU load %.
    pub active_cycles: u64,
    pub sleep_cycles: u64,
}

impl Py32Soc {
    #[cfg(test)]
    pub fn new(
        firmware_image: &[u8],
        flash_path: Option<&Path>,
        ephemeral_flash: bool,
        flash_mode: FlashInitMode,
    ) -> std::io::Result<Self> {
        Self::new_with_bootloader(
            firmware_image,
            None,
            flash_path,
            ephemeral_flash,
            flash_mode,
        )
    }

    pub fn new_with_bootloader(
        firmware_image: &[u8],
        bootloader_image: Option<&[u8]>,
        flash_path: Option<&Path>,
        ephemeral_flash: bool,
        flash_mode: FlashInitMode,
    ) -> std::io::Result<Self> {
        let mut flash = vec![0xFFu8; FLASH_LEN];
        let mut boot_vector_base = load_firmware_into_flash(&mut flash, firmware_image)?;
        let is_k10pro = boot_vector_base == FLASH_BASE + K10PRO_APP_FLASH_OFFSET as u32;
        let (has_external_bootloader, bl_profile) = if let Some(bl) = bootloader_image {
            let max_bl = if is_k10pro {
                K10PRO_APP_FLASH_OFFSET
            } else {
                APP_FLASH_OFFSET
            };
            let n = bl.len().min(max_bl);
            flash[..n].copy_from_slice(&bl[..n]);
            boot_vector_base = FLASH_BASE;
            (true, BootloaderProfile::ExternalRom)
        } else {
            let prof = if is_k10pro {
                BootloaderProfile::UvK10ProStock802
            } else {
                BootloaderProfile::UvK1Stock702
            };
            populate_bootloader_stub(&mut flash, prof);
            (false, prof)
        };

        let mut uid_rom = [0xFFu8; 0x400];
        // Deterministic 96-bit device UID ("KERN-EMU-001") at 0x1FFF_3000
        uid_rom[0..12].copy_from_slice(b"KERNEMU00001");
        // FLASH_SIZE_REG at 0x1FFF_31FC = 128 KB
        uid_rom[0x1FC..0x1FE].copy_from_slice(&128u16.to_le_bytes());
        // HSI calibration trims at 0x1FFF_3210 (16 MHz) & 0x1FFF_3220 (24 MHz)
        uid_rom[0x210..0x214].copy_from_slice(&0x0000_1000u32.to_le_bytes());
        uid_rom[0x220..0x224].copy_from_slice(&0x0000_1000u32.to_le_bytes());
        // Temperature sensor calibration @ 25.0C (0x1FFF_3228) & 85.0C (0x1FFF_3230) @ 3.30V
        // (PY32F071 verified silicon points, matching `py32_hal::adc::calc_temp_deci_c`).
        uid_rom[0x228..0x22A].copy_from_slice(&895u16.to_le_bytes());
        uid_rom[0x230..0x232].copy_from_slice(&1135u16.to_le_bytes());
        // Factory HSI48 / USB clock trim at 0x1FFF_3340 (read by stock K1 PY32F071 bootloader)
        uid_rom[0x340..0x344].copy_from_slice(&0x0000_0080u32.to_le_bytes());

        let spiflash = Py25q16Flash::new(flash_path, ephemeral_flash, flash_mode)?;

        let mut soc = Self {
            flash,
            sram: [0u8; SRAM_LEN],
            uid_rom,
            syst_csr: 0,
            syst_rvr: 47_999,
            syst_cvr: 47_999,
            nvic_iser: 0,
            nvic_ispr: 0,
            nvic_ipr: [0; 32],
            scb_vtor: boot_vector_base,
            scb_scr: 0,
            scb_shpr2: 0,
            scb_shpr3: 0,
            pendsv_pending: false,
            systick_pending: false,
            warm_reset_requested: false,
            virtual_cycles: 0,
            virtual_us_rem_cycles: 0,
            virtual_us: 0,
            sysclk_hz: 48_000_000,
            rcc_cr: (1 << 8) | (1 << 10) | (1 << 24) | (1 << 25),
            rcc_icscr: 2 << 13, // 16 MHz HSI base -> PLL x3 = 48 MHz
            rcc_cfgr: 0x0000_0012,
            rcc_pllcfgr: 0x0000_0006,
            rcc_iopenr: 0,
            rcc_ahbenr: 1 << 8,
            rcc_apb1enr: 0,
            rcc_apb2enr: 0,
            rcc_ccipr: 0,
            rcc_bdcr: 0,
            rcc_csr: 1 << 27, // PWRRSTF on cold boot
            flash_acr: 1,
            flash_cr: 1 << 31, // LOCK set on reset
            flash_sr: 0,
            flash_key_step: 0,
            has_external_bootloader,
            bl_profile,
            stock_dfu_active: false,
            stub_bl_entered: false,
            stock_dfu_packed_xor: false,
            stock_dfu_last_beacon_us: 0,
            stock_dfu_pages_written: 0,
            stock_dfu_last_write_us: 0,
            stock_dfu_rx: Vec::new(),
            usb_vbus: false,
            charging: false,
            powered: true,
            volume_pct: 35,
            battery_mv: 7600,
            mcu_temp_deci_c: 250,
            rssi_dbm: -120,
            carrier: false,
            tim1_arr: 2020,
            tim1_ccr3: 0,
            tim2_cr1: 0,
            tim2_psc: 47,
            tim2_arr: 0xFFFF_FFFF,
            tim2_ccr1: 0,
            tim2_cnt_base_us: 0,
            tim2_cnt_offset: 0,
            tim3_arr: 2020,
            tim3_ccr: [0; 4],
            tim14_arr: 1000,
            tim14_ccr1: 0,
            tim16_cr1: 0,
            tim16_arr: 127,
            tim16_ccr1: 0,
            tim6_cr1: 0,
            tim6_cr2: 0,
            tim6_psc: 0,
            tim6_arr: 1999,
            tim6_sr: 0,
            tim7_cr1: 0,
            tim7_cr2: 0,
            tim7_psc: 0,
            tim7_arr: 1999,
            tim15_cr1: 0,
            tim15_psc: 0,
            tim15_arr: 1999,
            dac_cr: 0,
            dac_dhr12r1: 2048,
            dac_dor1: 2048,
            iwdg_enabled: false,
            iwdg_feeds: 0,
            crc_dr: 0xFFFF_FFFF,
            crc_idr: 0,
            div_dend: 0,
            div_sor: 1,
            div_quot: 0,
            div_rema: 0,
            div_sign: 0,
            div_stat: 1,
            dma_isr: 0,
            dma: [DmaChRegs::default(); 7],
            adc_sr: 0,
            adc_cr1: 0,
            adc_cr2: 0,
            adc_sqr3: 8,
            adc_jsqr: 0,
            adc_jdr: [0; 4],
            adc_dr: 2227,
            adc_ltr: 0,
            adc_htr: 0x0FFF,
            battery_adc_raw: 2227,
            temp_adc_raw: 895,
            af_adc_raw: 2048,
            gpio: [GpioPort::default(); 6],
            exti_imr: 0,
            exti_rtsr: 0,
            exti_ftsr: 0,
            exti_pr: 0,
            syscfg_regs: [0; 16],
            spi1_cr1: 0,
            spi1_cr2: 0,
            spi1_rx: 0,
            spi1_rxne: false,
            spi2_cr1: 0,
            spi2_cr2: 0,
            spi2_rx: 0,
            spi2_rxne: false,
            usart1_cr1: 0,
            usart1_cr3: 0,
            usart1_brr: 417,
            usart1_rx_dr: None,
            uart_rx_fifo: VecDeque::with_capacity(4096),
            uart_tx_fifo: VecDeque::with_capacity(4096),
            serial_line_buf: String::new(),
            serial_lines: VecDeque::with_capacity(64),
            rtc_bkp: [0; 32],
            pwr_cr1: 0,
            pwr_csr: 0,
            lptim_isr: 0,
            lptim_ier: 0,
            lptim_cr: 0,
            lptim_arr: 0,
            usbd_regs: [0; 0x800],
            ctc_cr: 0,
            ctc_ctl: 0,
            comp_csr: [0; 3],
            opa_cr: [0; 3],
            usart3_cr1: 0,
            usart3_brr: 417,
            usart3_cr3: 0,
            lcd: St7565Panel::new(),
            spiflash,
            bk4829: Bk4829Chip::new(),
            bk1080: Bk1080Chip::new(),
            si4732: Si4732Chip::new(),
            ble: Phy6235Ble::new(),
            gnss: Atgm336hGnss::new(),
            keypad: KeypadMatrix::new(),
            model: if is_k10pro {
                ModelId::UvK10Pro
            } else {
                ModelId::UvK1
            },
            boot_vector_base,
            is_k10pro,
            watchpoints: Vec::new(),
            watchpoint_hit: None,
            active_cycles: 0,
            sleep_cycles: 0,
        };
        soc.rtc_bkp[1] = 1 << 5; // RTC CRL_RTOFF ready
        Ok(soc)
    }

    /// Warm reset (`SYSRESETREQ`): preserves `SRAM` (for `.uninit` crash BootRecord) and `rtc_bkp`!
    pub fn warm_reset_peripherals(&mut self) {
        self.syst_csr = 0;
        self.syst_rvr = 47_999;
        self.syst_cvr = 47_999;
        self.nvic_iser = 0;
        self.nvic_ispr = 0;
        self.pendsv_pending = false;
        self.systick_pending = false;
        self.warm_reset_requested = false;
        self.stub_bl_entered = false;
        for g in &mut self.gpio {
            g.lckr = 0;
            g.lck_step = 0;
        }
        self.scb_vtor = self.boot_vector_base;
        self.rcc_csr = 1 << 28; // SFTRSTF
        self.usart1_rx_dr = None;
        self.flash_cr = 1 << 31;
        self.flash_sr = 0;
        self.flash_key_step = 0;
        self.stub_bl_entered = false;
        for g in &mut self.gpio {
            g.lckr = 0;
            g.lck_step = 0;
        }
        self.evaluate_boot_mode();
    }

    /// Emulate RVCT `__main` startup when `dfu.mod` hands off into the stub bootloader ROM:
    /// zeroes bootloader `.bss` (`0x2000_0020..0x2000_0028`), sets standby `state = 1`, and
    /// for UV-K10 Pro draws the authentic 8.02.05 startup progress box (which `dfu_hook.bin`
    /// then scrubs and replaces via `k10_restore_screen`).
    pub fn on_stub_bl_entry(&mut self) {
        if self.stub_bl_entered {
            return;
        }
        self.stub_bl_entered = true;
        self.sram[0x20..0x28].fill(0);
        self.sram[0x20] = 1;
        if self.bl_profile == BootloaderProfile::UvK10ProStock802 {
            self.lcd.gram[2 * 128 + 3] = 0x80;
            self.lcd.gram[3 * 128 + 3] = 0xFF;
            self.lcd.gram[4 * 128 + 3] = 0x01;
            self.lcd.gram[2 * 128 + 124] = 0x80;
            self.lcd.gram[3 * 128 + 124] = 0xFF;
            self.lcd.gram[4 * 128 + 124] = 0x01;
            for x in 4..124 {
                self.lcd.gram[2 * 128 + x] = 0x80;
                self.lcd.gram[4 * 128 + x] = 0x01;
            }
            self.lcd.frame_seq = self.lcd.frame_seq.wrapping_add(1);
        }
    }

    /// Evaluate hardware boot chords & `RTC_ALR` reboot tag after cold/warm reset.
    ///
    /// Exact Quansheng hardware rule:
    /// - `PTT` ONLY (`Side1` & `Side2` released) -> Stock Hardware Bootloader DFU Mode
    /// - `PTT + Side2` -> Farad Hooked DFU (`dfu.mod`)
    /// - `PTT + Side1` -> Stage-2 `kboot` / Multiboot
    pub fn evaluate_boot_mode(&mut self) {
        if self.has_external_bootloader {
            self.stock_dfu_active = false;
            return;
        }
        let mask = self.keypad.held_mask;
        let ptt_only = (mask & (1 << 18)) != 0 && (mask & 0b11) == 0;
        // RebootMode::Bootloader = 1 stored in RTC backup register low nibble
        let rtc_bl =
            (self.rtc_bkp[10] & 0xFFFF_0000) == 0x4B52_0000 && (self.rtc_bkp[10] & 0xFF) == 1;
        if ptt_only || rtc_bl {
            // Consume one-shot RTC bootloader tag so subsequent resets do not stay trapped in DFU!
            if rtc_bl {
                self.rtc_bkp[10] = 0;
            }
            self.enter_stock_dfu();
        } else {
            self.stock_dfu_active = false;
        }
    }

    /// Initialize behavioral stock bootloader DFU mode for the active `bl_profile`
    /// (SRAM state struct at `0x2000_0020`, `PC13` flashlight on UV-K1, or stock LCD box on K10 Pro).
    fn enter_stock_dfu(&mut self) {
        self.stock_dfu_active = true;
        self.stock_dfu_packed_xor = false;
        self.stock_dfu_last_beacon_us = 0;
        self.stock_dfu_pages_written = 0;
        self.stock_dfu_last_write_us = 0;
        self.stock_dfu_rx.clear();
        self.uart_tx_fifo.clear();
        // Mirror stock bootloader SRAM state at 0x2000_0020 (state=1 standby, hs=0, cur=0, tot=0)
        self.sram[0x20..0x28].fill(0);
        self.sram[0x20] = 1;
        match self.bl_profile {
            BootloaderProfile::UvK10ProStock802 => {
                // Draw authentic K10 Pro 8.02.05 startup empty progress-bar box onto ST7565 (0x080011EE..0x0800121E)
                self.lcd.reset();
                self.lcd.display_on = true;
                self.gpio[1].odr |= (1 << 2) | (1 << 5); // PB2 CS=HIGH, PB5 Blue BL ON
                self.lcd.gram[2 * 128 + 3] = 0x80;
                self.lcd.gram[3 * 128 + 3] = 0xFF;
                self.lcd.gram[4 * 128 + 3] = 0x01;
                self.lcd.gram[2 * 128 + 124] = 0x80;
                self.lcd.gram[3 * 128 + 124] = 0xFF;
                self.lcd.gram[4 * 128 + 124] = 0x01;
                for x in 4..124 {
                    self.lcd.gram[2 * 128 + x] = 0x80;
                    self.lcd.gram[4 * 128 + x] = 0x01;
                }
                self.lcd.frame_seq = self.lcd.frame_seq.wrapping_add(1);
                self.serial_lines
                    .push_back("[BL] Quansheng UV-K10 Pro Bootloader 8.02.05 DFU Mode".to_string());
            }
            BootloaderProfile::MotoUf2 => {
                self.lcd.reset();
                self.serial_lines
                    .push_back("[BL] Moto UF2 MSC Bootloader DFU Mode".to_string());
            }
            _ => {
                // Turn on flashlight LED (PC13) just like stock UV-K1 bootloader
                self.gpio[2].odr |= 1 << 13;
                self.lcd.reset();
                self.serial_lines
                    .push_back("[BL] Quansheng Stock Bootloader 7.02.02 DFU Mode".to_string());
            }
        }
    }

    /// Switch simulated bootloader architecture/profile and rewrite the bootloader ROM stub.
    pub fn set_bl_profile(&mut self, profile: BootloaderProfile) {
        self.bl_profile = profile;
        self.has_external_bootloader = profile == BootloaderProfile::ExternalRom;
        if profile != BootloaderProfile::ExternalRom {
            self.is_k10pro = profile == BootloaderProfile::UvK10ProStock802;
            populate_bootloader_stub(&mut self.flash, profile);
        }
    }

    /// Structured DFU + KBHP v1.0 telemetry snapshot for emulator studio / scripts.
    pub fn dfu_telemetry_json(&self) -> String {
        let bl_state = self.sram[0x20];
        let (hs, cur, tot, k10_bar) = if self.bl_profile == BootloaderProfile::UvK10ProStock802 {
            (
                self.sram[0x22],
                u16::from_le_bytes([self.sram[0x24], self.sram[0x25]]),
                u16::from_le_bytes([self.sram[0x26], self.sram[0x27]]),
                self.sram[0x21],
            )
        } else {
            (
                self.sram[0x21],
                u16::from_le_bytes([self.sram[0x22], self.sram[0x23]]),
                u16::from_le_bytes([self.sram[0x24], self.sram[0x25]]),
                0,
            )
        };
        let kbhp_ident = u32::from_le_bytes(self.sram[0x35C0..0x35C4].try_into().unwrap());
        let kbhp_valid = kbhp_ident == 0x5048_424B;
        let kbhp_status = if kbhp_valid { self.sram[0x35F0] } else { 0 };
        let kbhp_pages = if kbhp_valid {
            u16::from_le_bytes([self.sram[0x35F4], self.sram[0x35F5]])
        } else {
            0
        };
        let kbhp_total = if kbhp_valid {
            u16::from_le_bytes([self.sram[0x35F6], self.sram[0x35F7]])
        } else {
            0
        };
        let hook_active = self.scb_vtor == 0x2000_3400 && (self.syst_csr & 1) != 0;
        format!(
            "{{\"bl_profile\":\"{}\",\"stock_dfu\":{},\"hook_active\":{},\"bl_state\":{},\"handshake\":{},\"cur_page\":{},\"tot_pages\":{},\"k10_bar_col\":{},\"kbhp_valid\":{},\"kbhp_status\":{},\"kbhp_pages\":{},\"kbhp_total\":{}}}",
            self.bl_profile.as_str(),
            self.stock_dfu_active,
            hook_active,
            bl_state,
            hs,
            cur,
            tot,
            k10_bar,
            kbhp_valid,
            kbhp_status,
            kbhp_pages,
            kbhp_total,
        )
    }

    /// Deterministically switch emulator boot mode (`"firmware"`, `"bootloader"`, or `"recovery"`).
    /// Always clears stale UART/SRAM/RTC state so mode transitions are instantaneous and reliable.
    pub fn force_boot_mode(&mut self, mode: &str) {
        self.keypad.release_all();
        self.sram.fill(0);
        self.rtc_bkp = [0; 32];
        self.rtc_bkp[1] = 1 << 5;
        self.rcc_csr = 1 << 27;
        self.uart_tx_fifo.clear();
        self.uart_rx_fifo.clear();
        self.stock_dfu_rx.clear();
        self.stock_dfu_pages_written = 0;
        self.stock_dfu_last_write_us = 0;
        self.stock_dfu_packed_xor = false;
        self.lcd.reset();
        self.usart1_rx_dr = None;
        self.nvic_iser = 0;
        self.nvic_ispr = 0;
        self.pendsv_pending = false;
        self.systick_pending = false;
        self.warm_reset_requested = false;
        self.stub_bl_entered = false;
        for g in &mut self.gpio {
            g.lckr = 0;
            g.lck_step = 0;
        }
        match mode {
            "bootloader" | "bl" | "dfu" => {
                self.has_external_bootloader = false;
                self.enter_stock_dfu();
            }
            "recovery" | "safe" | "dfu_mod" => {
                self.stock_dfu_active = false;
                self.gpio[2].odr &= !(1 << 13);
                // Arm RTC backup domain tag (`IDENT_BYTE=0xA5`, `FLAG_BOOTLOADER_HOLD=0x08`)
                // so firmware `boot::recovery::run()` boots directly into `/apps/dfu.mod`
                // on both UV-K1 and UV-K10 Pro with zero held physical keys.
                self.rtc_bkp[8] = 0xA500;
                self.rtc_bkp[9] = 0x0800;
                self.scb_vtor = self.boot_vector_base;
                self.serial_lines
                    .push_back("[EMU] Cold boot into Farad DFU (/apps/dfu.mod)".to_string());
            }
            _ => {
                self.stock_dfu_active = false;
                self.gpio[2].odr &= !(1 << 13);
                self.scb_vtor = self.boot_vector_base;
                self.serial_lines
                    .push_back("[EMU] Cold boot into Application Firmware".to_string());
            }
        }
    }

    /// Hot-load a firmware image (ELF, raw `.bin`, or `pack.py` XOR-packed `.bin`) into flash
    /// and reset cleanly into application firmware.
    pub fn load_firmware_bytes(&mut self, img: &[u8]) -> std::io::Result<u32> {
        let mut unpacked: Vec<u8>;
        let src: &[u8] =
            if img.len() >= 8 && &img[0..4] != b"\x7FELF" && !is_valid_armv6m_vectors(img) {
                let mut probe = [0u8; 16];
                let n = img.len().min(16);
                probe[..n].copy_from_slice(&img[..n]);
                qs_bl_obfuscate(&mut probe[..n]);
                if is_valid_armv6m_vectors(&probe[..n]) {
                    unpacked = img.to_vec();
                    qs_bl_obfuscate(&mut unpacked);
                    &unpacked
                } else {
                    img
                }
            } else {
                img
            };

        self.flash[0x2000..FLASH_LEN].fill(0xFF);
        let vtor = load_firmware_into_flash(&mut self.flash, src)?;
        self.boot_vector_base = vtor;
        self.is_k10pro = vtor == FLASH_BASE + K10PRO_APP_FLASH_OFFSET as u32;
        self.has_external_bootloader = false;
        self.bl_profile = if self.is_k10pro {
            BootloaderProfile::UvK10ProStock802
        } else {
            BootloaderProfile::UvK1Stock702
        };
        populate_bootloader_stub(&mut self.flash, self.bl_profile);
        self.force_boot_mode("firmware");
        Ok(vtor)
    }

    /// Safe developer SRAM poke (`0x2000_0000..0x2000_4000`).
    pub fn poke_sram_u8(&mut self, addr: u32, val: u8) -> bool {
        if addr >= SRAM_BASE && ((addr - SRAM_BASE) as usize) < SRAM_LEN {
            self.sram[(addr - SRAM_BASE) as usize] = val;
            true
        } else {
            false
        }
    }

    pub fn boot_mode_str(&self) -> &'static str {
        if self.stock_dfu_active || (!self.has_external_bootloader && self.scb_vtor == 0x2000_3400)
        {
            "bootloader_dfu"
        } else if self.has_external_bootloader {
            "external_bootloader"
        } else {
            "firmware"
        }
    }

    /// Simulate a VDD brownout below ~2.8 V (`PVDO` bit 2 + `EXTI16` + `NVIC IRQ 1` PVD),
    /// enabling deterministic testing of Farad's instant TX PA quench handler.
    pub fn inject_vdd_brownout(&mut self, below_2v8: bool) {
        if below_2v8 {
            self.pwr_csr |= 1 << 2;
            self.exti_pr |= 1 << 16;
            self.nvic_ispr |= 1 << 1; // IRQ 1 = PVD
        } else {
            self.pwr_csr &= !(1 << 2);
        }
    }

    pub fn set_usb_state(&mut self, connected: bool, charging: bool) {
        self.usb_vbus = connected;
        self.charging = charging;
        // Reflect USB SOF / connection state in USBD peripheral registers & battery ADC
        if connected {
            self.usbd_regs[0x00] |= 1; // FADDR / active marker
            if charging && self.battery_mv < 8200 {
                self.set_battery_mv(self.battery_mv.saturating_add(150).min(8350));
            }
        }
    }

    /// Behavioral Quansheng Stock Bootloader supporting both:
    /// - **UV-K1 / UV-K5v3 (`7.02.02`)**: `0x0518` beacon, `0x0530`/`0x0514` -> `0x0515`,
    ///   `0x0519` -> `0x051A` (app base `0x0800_2800`), `0x05DD` reboot, `PC13` activity blink,
    ///   and live SRAM mirroring at `0x2000_0020..0x2000_0026`.
    /// - **UV-K10 Pro (`8.02.05`)**: `0x02C0` beacon, `0x02D8` handshake, `0x02C1` -> `0x02C2`
    ///   (app base `0x0800_2000`), authentic ST7565 Page-3 progress stripe (`x = 4..123`),
    ///   and live SRAM mirroring at `0x2000_0020..0x2000_0028`.
    ///
    /// Returns `true` when the bootloader requests a CPU reboot into newly flashed firmware.
    pub fn step_stock_bootloader(&mut self, step_us: u64) -> bool {
        self.virtual_us = self.virtual_us.wrapping_add(step_us);
        let is_k10 = self.bl_profile == BootloaderProfile::UvK10ProStock802;
        let app_off = self.bl_profile.app_flash_offset();

        // Emit periodic ready beacon every 200 ms virtual time
        if self.stock_dfu_last_beacon_us == 0
            || self
                .virtual_us
                .saturating_sub(self.stock_dfu_last_beacon_us)
                >= 200_000
        {
            self.stock_dfu_last_beacon_us = self.virtual_us.max(1);
            if is_k10 {
                // Authentic K10 Pro 0x02C0 ready beacon: 4B header + 16B UID + 16B version = 36B body
                let mut body = [0u8; 36];
                body[0] = 0xC0;
                body[1] = 0x02;
                body[2] = 0x20;
                body[3] = 0x00;
                body[4..20].copy_from_slice(b"KERNK10PRO000001");
                body[20..27].copy_from_slice(b"8.02.05");
                self.emit_qs_bl_frame(&body);
            } else {
                // Authentic UV-K1 0x0518 MSG_NOTIFY_DEV_INFO: 4B header + 16B UID + 16B version = 36B body
                let mut body = [0u8; 36];
                body[0] = 0x18;
                body[1] = 0x05;
                body[2] = 0x20;
                body[3] = 0x00;
                body[4..20].copy_from_slice(b"KERNEMU000000001");
                body[20..27].copy_from_slice(b"7.02.02");
                self.emit_qs_bl_frame(&body);
            }
        }

        // Drain incoming UART bytes into stock_dfu_rx and parse AB CD ... DC BA frames
        while let Some(b) = self.uart_rx_fifo.pop_front() {
            self.stock_dfu_rx.push(b);
            if self.stock_dfu_rx.len() > 1024 {
                self.stock_dfu_rx.clear();
            }
        }

        // Parse framed packets: AB CD <len_lo> <len_hi> <body[len]> <crc_lo> <crc_hi> DC BA
        while let Some(start) = self.stock_dfu_rx.windows(2).position(|w| w == [0xAB, 0xCD]) {
            if start > 0 {
                self.stock_dfu_rx.drain(..start);
            }
            if self.stock_dfu_rx.len() < 8 {
                break;
            }
            let plen = u16::from_le_bytes([self.stock_dfu_rx[2], self.stock_dfu_rx[3]]) as usize;
            let total = 4 + plen + 4;
            if plen > 520 {
                self.stock_dfu_rx.drain(..2);
                continue;
            }
            if self.stock_dfu_rx.len() < total {
                break;
            }
            let pkt: Vec<u8> = self.stock_dfu_rx.drain(..total).collect();
            if pkt[total - 2] != 0xDC || pkt[total - 1] != 0xBA || plen < 4 {
                continue;
            }

            // Support both authentic XOR-obfuscated Quansheng frames and raw unobfuscated test frames
            let mut body = pkt[4..4 + plen].to_vec();
            let raw_cmd = u16::from_le_bytes([body[0], body[1]]);
            let is_known_raw =
                matches!(raw_cmd, 0x0514 | 0x0519 | 0x0530 | 0x05DD | 0x02D8 | 0x02C1);
            if !is_known_raw {
                qs_bl_obfuscate(&mut body);
            }
            let cmd = u16::from_le_bytes([body[0], body[1]]);
            match cmd {
                0x0514 | 0x0530 => {
                    // UV-K1 Handshake / BL version confirmation -> set hs=1 at 0x2000_0021, reply 0x0515
                    self.sram[0x21] = 1;
                    let mut rep = [0u8; 20];
                    rep[0] = 0x15;
                    rep[1] = 0x05;
                    rep[2] = 0x10;
                    rep[3] = 0x00;
                    rep[4..11].copy_from_slice(b"7.02.02");
                    self.emit_qs_bl_frame(&rep);
                }
                0x02D8 => {
                    // UV-K10 Pro 8.0x handshake: matches 4-char prefix ("8.02") or wildcard '*'
                    if body.len() >= 8 && (body[4] == b'*' || &body[4..8] == b"8.02") {
                        self.sram[0x22] = 1; // 0x2000_0022 handshake_ok
                    }
                }
                0x0519 | 0x02C1 if plen >= 16 => {
                    // Program 256-byte page into app flash (0x0800_2800 K1 or 0x0800_2000 K10Pro)
                    let page_idx = u16::from_le_bytes([body[8], body[9]]) as usize;
                    let total_pages = u16::from_le_bytes([body[10], body[11]]);
                    let mut page_buf = body[16..plen].to_vec();
                    if page_idx == 0 {
                        // Erase app flash region before programming page 0 so trailing stale bytes never survive
                        self.flash[app_off..FLASH_LEN].fill(0xFF);
                        self.boot_vector_base = FLASH_BASE + app_off as u32;
                        self.has_external_bootloader = false;
                        // Auto-detect `pack.py` XOR-obfuscated firmware (`firmware_packed.bin`) vs raw binary
                        self.stock_dfu_packed_xor = false;
                        if page_buf.len() >= 8 && !is_valid_armv6m_vectors(&page_buf) {
                            let mut probe = [0u8; 16];
                            let n = page_buf.len().min(16);
                            probe[..n].copy_from_slice(&page_buf[..n]);
                            qs_bl_obfuscate(&mut probe[..n]);
                            if is_valid_armv6m_vectors(&probe[..n]) {
                                self.stock_dfu_packed_xor = true;
                            }
                        }
                    }
                    if self.stock_dfu_packed_xor {
                        qs_bl_obfuscate(&mut page_buf);
                    }
                    let dst = app_off + page_idx * 256;
                    if dst + page_buf.len() <= FLASH_LEN {
                        self.flash[dst..dst + page_buf.len()].copy_from_slice(&page_buf);
                    }
                    self.stock_dfu_pages_written = self.stock_dfu_pages_written.wrapping_add(1);
                    self.stock_dfu_last_write_us = self.virtual_us.max(1);

                    // Update authentic bootloader SRAM state struct at 0x2000_0020
                    let done = total_pages > 0 && (page_idx as u16 + 1) >= total_pages;
                    self.sram[0x20] = if done { 3 } else { 2 };
                    if is_k10 || cmd == 0x02C1 {
                        self.sram[0x24..0x26].copy_from_slice(&(page_idx as u16).to_le_bytes());
                        self.sram[0x26..0x28].copy_from_slice(&total_pages.to_le_bytes());
                        // Authentic K10 Pro stock BL Page-3 progress stripe (0x0800044A..0x0800046A)
                        if total_pages > 0 {
                            let col = ((((page_idx as u32 + 1) * 119) / total_pages as u32) + 4)
                                .min(123) as u8;
                            if col != self.sram[0x21] {
                                self.lcd.gram[3 * 128 + col as usize] = 0xFF;
                                self.lcd.frame_seq = self.lcd.frame_seq.wrapping_add(1);
                                self.sram[0x21] = col;
                            }
                        }
                        // Authentic K10 Pro 0x02C2 ACK (<IHB = timestamp, page_idx, err=0)
                        let rep = [
                            0xC2, 0x02, 0x07, 0x00, body[4], body[5], body[6], body[7], body[8],
                            body[9], 0x00,
                        ];
                        self.emit_qs_bl_frame(&rep);
                    } else {
                        self.sram[0x22..0x24].copy_from_slice(&(page_idx as u16).to_le_bytes());
                        self.sram[0x24..0x26].copy_from_slice(&total_pages.to_le_bytes());
                        // Physical UV-K1 bootloader blinks PC13 flashlight during active page writes
                        if (self.stock_dfu_pages_written & 3) == 0 {
                            self.gpio[2].odr ^= 1 << 13;
                        }
                        // Authentic 0x051A MSG_PROG_FW_RESP
                        let rep = [
                            0x1A, 0x05, 0x08, 0x00, body[4], body[5], body[6], body[7], body[8],
                            body[9], 0x00, 0x00,
                        ];
                        self.emit_qs_bl_frame(&rep);
                    }
                }
                0x05DD => {
                    // Clean reboot out of stock DFU into newly flashed application firmware
                    self.force_boot_mode("firmware");
                    self.serial_lines
                        .push_back("[BL] Rebooting into application firmware".to_string());
                    return true;
                }
                _ => {}
            }
        }

        // Restore PC13 solid ON once flash write burst finishes (>300 ms idle) on UV-K1
        if !is_k10
            && self.stock_dfu_last_write_us != 0
            && self.virtual_us.saturating_sub(self.stock_dfu_last_write_us) >= 300_000
        {
            self.gpio[2].odr |= 1 << 13;
            self.stock_dfu_last_write_us = 0;
        }
        false
    }

    fn emit_qs_bl_frame(&mut self, body: &[u8]) {
        self.uart_tx_fifo.push_back(0xAB);
        self.uart_tx_fifo.push_back(0xCD);
        let len = (body.len() as u16).to_le_bytes();
        self.uart_tx_fifo.push_back(len[0]);
        self.uart_tx_fifo.push_back(len[1]);
        let crc = qs_bl_crc16_xmodem(body).to_le_bytes();
        let mut enc = Vec::with_capacity(body.len() + 2);
        enc.extend_from_slice(body);
        enc.extend_from_slice(&crc);
        qs_bl_obfuscate(&mut enc);
        for b in enc {
            self.uart_tx_fifo.push_back(b);
        }
        self.uart_tx_fifo.push_back(0xDC);
        self.uart_tx_fifo.push_back(0xBA);
    }

    pub fn set_battery_mv(&mut self, mv: u16) {
        let clamped = mv.clamp(5800, 8500);
        self.battery_mv = clamped;
        // Linear map around authentic 7600 mV = 2227 ADC counts (~0.293 counts/mV)
        self.battery_adc_raw = (((clamped as u32) * 2227) / 7600).min(4095) as u16;
    }

    /// Inject MCU die temperature in deci-Celsius (e.g. `250` = 25.0 °C, `850` = 85.0 °C).
    /// Maps linearly onto the PY32F071 `TS_CAL1` (895 @ 25.0 °C) / `TS_CAL2` (1135 @ 85.0 °C) curve.
    pub fn set_temp_deci_c(&mut self, deci_c: i16) {
        let clamped = deci_c.clamp(-400, 1300);
        self.mcu_temp_deci_c = clamped;
        let raw = 895i32 + ((clamped as i32 - 250) * 240) / 600;
        self.temp_adc_raw = raw.clamp(100, 4095) as u16;
    }

    /// Directly drive the physical PC13 flashlight pin (works in both Stock Bootloader DFU and firmware).
    pub fn set_flashlight_pin(&mut self, on: bool) {
        if on {
            self.gpio[2].odr |= 1 << 13;
        } else {
            self.gpio[2].odr &= !(1 << 13);
        }
    }

    /// Physical top rotary power-switch + analog volume potentiometer model.
    /// Returns `true` when transitioning `OFF -> ON` so the caller executes a real cold boot
    /// (honoring any currently held physical keys such as `PTT` for Stock Bootloader DFU).
    pub fn set_power_knob(&mut self, powered: bool, volume_pct: u8) -> bool {
        let was_powered = self.powered;
        self.powered = powered;
        if !powered {
            self.volume_pct = 0;
            self.stock_dfu_active = false;
            self.stock_dfu_pages_written = 0;
            self.stock_dfu_last_write_us = 0;
            self.lcd.reset();
            self.gpio[0].odr = 0;
            self.gpio[2].odr = 0;
            self.gpio[5].odr = 0;
            self.uart_tx_fifo.clear();
            self.uart_rx_fifo.clear();
            false
        } else {
            self.volume_pct = volume_pct.min(100);
            !was_powered
        }
    }

    #[inline]
    fn lcd_dc_high(&self) -> bool {
        let p = self.model_spec().lcd_a0;
        self.gpio[p.port].pin_out_high(p.pin)
    }

    pub fn rgb_backlight(&self) -> (bool, bool, bool) {
        if self.is_k10pro {
            let af_pb6 = ((self.gpio[1].moder >> 12) & 3) == 2;
            let af_pa15 = ((self.gpio[0].moder >> 30) & 3) == 2;
            let af_pb5 = ((self.gpio[1].moder >> 10) & 3) == 2;
            let r = if af_pb6 {
                self.tim1_ccr3 > 0
            } else {
                (self.gpio[1].odr & (1 << 6)) != 0
            };
            let g = if af_pa15 {
                self.tim2_ccr1 > 0
            } else {
                (self.gpio[0].odr & (1 << 15)) != 0
            };
            let b = if af_pb5 {
                self.tim3_ccr[1] > 0
            } else {
                (self.gpio[1].odr & (1 << 5)) != 0
            };
            (r, g, b)
        } else {
            let on = self.backlight_on();
            (on, on, on)
        }
    }

    pub fn backlight_on(&self) -> bool {
        let spec = self.model_spec();
        if spec.has_rgb_backlight {
            let (r, g, b) = self.rgb_backlight();
            r || g || b
        } else if let Some(p) = spec.mono_backlight {
            self.gpio[p.port].pin_out_high(p.pin)
                || ((self.tim16_cr1 & 1) != 0 && self.tim16_ccr1 > 0)
        } else {
            false
        }
    }

    pub fn flashlight_on(&self) -> bool {
        if let Some(p) = self.model_spec().flashlight {
            self.gpio[p.port].pin_out_high(p.pin)
        } else {
            false
        }
    }

    pub fn audio_pa_on(&self) -> bool {
        let p = self.model_spec().audio_pa;
        self.gpio[p.port].pin_out_high(p.pin)
    }

    #[inline]
    pub fn step_cycles(&mut self, cycles: u32) {
        self.virtual_cycles = self.virtual_cycles.wrapping_add(cycles as u64);

        // Advance microsecond clock from sysclk
        let c_per_us = (self.sysclk_hz / 1_000_000).max(1);
        self.virtual_us_rem_cycles += cycles;
        if self.virtual_us_rem_cycles >= c_per_us {
            let add_us = self.virtual_us_rem_cycles / c_per_us;
            self.virtual_us_rem_cycles %= c_per_us;
            self.virtual_us = self.virtual_us.wrapping_add(add_us as u64);
            if self.bk4829.qsb_fading {
                self.bk4829.tick_fading(self.virtual_us / 1000);
            }
        }

        // Advance SysTick when enabled (bit 0)
        if (self.syst_csr & 1) != 0 {
            let rvr = (self.syst_rvr & 0x00FF_FFFF).max(1);
            if self.syst_cvr > cycles {
                self.syst_cvr -= cycles;
            } else {
                let rem = cycles - self.syst_cvr;
                self.syst_cvr = rvr - (rem % (rvr + 1));
                self.syst_csr |= 1 << 16; // COUNTFLAG
                if (self.syst_csr & 2) != 0 {
                    self.systick_pending = true;
                }
            }
        }

        // Pump incoming RigWire UART bytes either into circular `DMA1_Ch6` (`CR3_DMAR`) or `USART1_DR`
        if (self.usart1_cr1 & (1 << 2)) != 0 {
            if (self.usart1_cr3 & (1 << 6)) != 0
                && (self.dma[5].ccr & 1) != 0
                && self.dma[5].init_ndtr > 0
            {
                while let Some(b) = self.uart_rx_fifo.pop_front() {
                    let dst = self.dma[5].cmar;
                    if (SRAM_BASE..SRAM_BASE + SRAM_LEN as u32).contains(&dst) {
                        self.sram[(dst - SRAM_BASE) as usize] = b;
                    }
                    if (self.dma[5].ccr & (1 << 7)) != 0 {
                        self.dma[5].cmar = self.dma[5].cmar.wrapping_add(1);
                    }
                    self.dma[5].cndtr = self.dma[5].cndtr.saturating_sub(1);
                    if self.dma[5].cndtr == 0 {
                        self.dma_isr |= 0x7 << 20;
                        if (self.dma[5].ccr & (1 << 5)) != 0 {
                            self.dma[5].cmar = self.dma[5].init_mar;
                            self.dma[5].cndtr = self.dma[5].init_ndtr;
                        } else {
                            self.dma[5].ccr &= !1;
                            break;
                        }
                    }
                }
            } else if self.usart1_rx_dr.is_none()
                && let Some(b) = self.uart_rx_fifo.pop_front()
            {
                self.usart1_rx_dr = Some(b);
                if (self.usart1_cr1 & (1 << 5)) != 0 {
                    // RXNEIE -> IRQ 27 (USART1)
                    self.nvic_ispr |= 1 << 27;
                }
            }
        }
        // Pump outgoing RigWire UART bytes from `DMA1_Ch5` (`CR3_DMAT`, req = 0x08)
        if (self.usart1_cr3 & (1 << 7)) != 0 && (self.dma[4].ccr & 1) != 0 && self.dma[4].cndtr > 0
        {
            while self.dma[4].cndtr > 0 {
                let src = self.dma[4].cmar;
                let b = self.read_u8(src);
                if self.gnss.powered {
                    self.gnss.on_tx_byte(b);
                } else {
                    self.uart_tx_fifo.push_back(b);
                }
                if (self.dma[4].ccr & (1 << 7)) != 0 {
                    self.dma[4].cmar = self.dma[4].cmar.wrapping_add(1);
                }
                self.dma[4].cndtr -= 1;
            }
            self.dma_isr |= 0x3 << 16; // GIF5 | TCIF5
            self.dma[4].ccr &= !1;
        }
    }

    /// Fast-forward idle `WFI` up to the next SysTick boundary (instant sleep wakeup / zero busy-spin).
    pub fn fast_forward_wfi(&mut self) {
        if !self.uart_rx_fifo.is_empty() || self.usart1_rx_dr.is_some() {
            self.step_cycles(8);
            return;
        }
        // If deep sleep armed EXTI15 (PB15 Exit key) and Exit or Side1 is pressed, fire EXTI4_15 (IRQ 7)!
        if (self.exti_imr & (1 << 15)) != 0 && (self.keypad.held_mask & ((1 << 14) | (1 << 0))) != 0
        {
            self.exti_pr |= 1 << 15;
            self.nvic_ispr |= 1 << 7;
            return;
        }
        if (self.syst_csr & 1) != 0 && self.syst_cvr > 0 {
            let jump = self.syst_cvr;
            self.step_cycles(jump);
        } else if (self.lptim_cr & 1) != 0 {
            // LPTIM1 wakeup in deep sleep STOP mode
            self.virtual_us = self.virtual_us.wrapping_add(50_000);
            self.lptim_isr |= 1 << 1; // ARRM
            self.exti_pr |= 1 << 29;
            self.nvic_ispr |= 1 << 17; // TIM6_LPTIM1_DAC
        } else {
            self.step_cycles(64);
        }
    }

    fn resync_sysclk(&mut self) {
        const HSI_KHZ: [u32; 5] = [4_000, 8_000, 16_000, 22_120, 24_000];
        let hsifs = ((self.rcc_icscr >> 13) & 0x07) as usize;
        let hsi = HSI_KHZ.get(hsifs).copied().unwrap_or(16_000) * 1_000;
        let sws = self.rcc_cfgr & 0x38;
        let base = match sws {
            0x10 => {
                let mul = if ((self.rcc_pllcfgr >> 2) & 0x03) == 1 {
                    3
                } else {
                    2
                };
                mul * if hsi >= 16_000_000 { hsi } else { 24_000_000 }
            }
            0x08 => 24_000_000,
            _ => {
                let div = (self.rcc_cr >> 11) & 0x07;
                hsi >> div
            }
        };
        let hpre = (self.rcc_cfgr >> 4) & 0x0F;
        let shift = if hpre >= 8 { (hpre - 7).min(9) } else { 0 };
        self.sysclk_hz = (base >> shift).max(1_000_000);
    }

    pub fn set_model(&mut self, model: ModelId) {
        self.model = model;
        self.is_k10pro = model == ModelId::UvK10Pro;
        let prof = if self.is_k10pro {
            BootloaderProfile::UvK10ProStock802
        } else {
            BootloaderProfile::UvK1Stock702
        };
        if self.bl_profile != BootloaderProfile::ExternalRom {
            self.bl_profile = prof;
            populate_bootloader_stub(&mut self.flash, prof);
        }
    }

    pub fn model_spec(&self) -> &'static BoardModel {
        self.model.spec()
    }

    /// Feed live baseband 12-bit unsigned ADC samples (`PB1` `APRS_AF` / `ADC1_IN9`).
    /// In `Silicon` mode, when `DMA1_Ch1` is enabled for `ADC1` (`SYSCFG_CFGR3[5:0] == 0x00`),
    /// streams samples directly into the guest circular ping-pong SRAM buffer and raises `HTIF1`/`TCIF1`.
    pub fn feed_audio_dma(&mut self, samples_u12: &[u16]) {
        if let Some(&last) = samples_u12.last() {
            self.af_adc_raw = last & 0x0FFF;
            if (self.adc_cr1 & (1 << 23)) != 0
                && (self.af_adc_raw as u32 > self.adc_htr
                    || (self.af_adc_raw as u32) < self.adc_ltr)
            {
                self.adc_sr |= 1 << 0; // AWD flag
            }
        }
        let dma_ch1 = &mut self.dma[0];
        let req0 = self.syscfg_regs[2] & 0x3F; // SYSCFG_CFGR3 bits [5:0] = Ch1 req (0x00 = ADC1)
        let adc_dma_en = (self.adc_cr2 & (1 << 8)) != 0;
        if (dma_ch1.ccr & 1) == 0 || !adc_dma_en || req0 != 0x00 || dma_ch1.init_ndtr == 0 {
            return;
        }
        for &s in samples_u12 {
            let dst = dma_ch1.cmar;
            if (SRAM_BASE..SRAM_BASE + SRAM_LEN as u32).contains(&dst) {
                let off = (dst - SRAM_BASE) as usize;
                if off + 1 < SRAM_LEN {
                    let b = (s & 0x0FFF).to_le_bytes();
                    self.sram[off] = b[0];
                    self.sram[off + 1] = b[1];
                }
            }
            if (dma_ch1.ccr & (1 << 7)) != 0 {
                dma_ch1.cmar = dma_ch1.cmar.wrapping_add(2);
            }
            dma_ch1.cndtr = dma_ch1.cndtr.saturating_sub(1);
            let half = dma_ch1.init_ndtr / 2;
            if dma_ch1.cndtr == half {
                self.dma_isr |= (1 << 0) | (1 << 2); // GIF1 | HTIF1
                if (dma_ch1.ccr & (1 << 2)) != 0 {
                    self.nvic_ispr |= 1 << 9; // DMA1_Channel1_IRQn
                }
            }
            if dma_ch1.cndtr == 0 {
                self.dma_isr |= (1 << 0) | (1 << 1); // GIF1 | TCIF1
                if (dma_ch1.ccr & (1 << 1)) != 0 {
                    self.nvic_ispr |= 1 << 9;
                }
                if (dma_ch1.ccr & (1 << 5)) != 0 {
                    dma_ch1.cmar = dma_ch1.init_mar;
                    dma_ch1.cndtr = dma_ch1.init_ndtr;
                } else {
                    dma_ch1.ccr &= !1;
                    break;
                }
            }
        }
    }

    pub fn dac_enabled(&self) -> bool {
        (self.dac_cr & 1) != 0
    }

    fn sync_gpio_side_effects(&mut self) {
        let spec = self.model_spec();
        // External SPI Flash CS
        let flash_cs_low = !self.gpio[spec.flash_cs.port].pin_out_high(spec.flash_cs.pin);
        self.spiflash.set_cs(flash_cs_low);

        // BK4829 3-wire SPI routed declaratively per model
        let csn = self.gpio[spec.bk_csn.port].pin_out_high(spec.bk_csn.pin);
        let scl = self.gpio[spec.bk_scl.port].pin_out_high(spec.bk_scl.pin);
        let sda = self.gpio[spec.bk_sda.port].pin_out_high(spec.bk_sda.pin);
        self.bk4829.on_pins(csn, scl, sda);

        if spec.has_ble_coproc {
            // BK4829 REG_33 bit 1 (0x0002 = GPIO5) gates PHY6235SC BLE 3V rail (Q800)
            let bt_en = (self.bk4829.regs[0x33] & (1 << 1)) != 0;
            self.ble.set_powered(bt_en);
        }
        if spec.has_gnss_mux {
            // BK4829 REG_33 bit 0 (0x0001 = GPIO6) gates ATGM336H GNSS LDO + BL1551B USART1 mux
            // Hardware-confirmed via uvk10-gps-fix (GNSSTest-0.5: REG_33 & 0x0001).
            let gps_en = (self.bk4829.regs[0x33] & (1 << 0)) != 0;
            self.gnss.set_powered(gps_en);
        }

        // FM / HF I2C bus routed declaratively per model
        let fm_scl = self.gpio[spec.fm_scl.port].pin_out_high(spec.fm_scl.pin);
        let fm_sda = self.gpio[spec.fm_sda.port].pin_out_high(spec.fm_sda.pin);
        self.bk1080.on_pins(fm_scl, fm_sda);
        if spec.has_si4732_hf {
            self.si4732.on_pins(fm_scl, fm_sda);
        }
    }

    fn peek_mem_byte(&self, addr: u32) -> u8 {
        match addr {
            0x0000_0000..=0x0001_FFFF => self.flash[addr as usize],
            0x0800_0000..=0x0801_FFFF => self.flash[(addr - FLASH_BASE) as usize],
            0x2000_0000..=0x2000_3FFF => self.sram[(addr - SRAM_BASE) as usize],
            _ => 0xFF,
        }
    }

    /// Realistic 50-ohm RF PA battery voltage sag in mV while transmitting.
    pub fn tx_sag_mv(&self) -> u16 {
        if !self.bk4829.is_tx_active() {
            return 0;
        }
        let bias = self.bk4829.pa_bias() as u32;
        (60 + (bias * 260) / 255) as u16
    }

    /// Live battery voltage seen by ADC1 (nominal voltage minus active PA TX load sag).
    pub fn effective_battery_mv(&self) -> u16 {
        self.battery_mv.saturating_sub(self.tx_sag_mv()).max(5400)
    }

    /// Hardware PWM backlight duty cycle (`0..=100%`) derived from `TIM1/2/3/16/14` or GPIO fallback.
    pub fn backlight_pwm_pct(&self) -> u8 {
        if self.is_k10pro {
            let pct = |ccr: u32, arr: u32| -> u8 {
                if arr > 0 && ccr > 0 {
                    ((ccr.min(arr) * 100) / arr) as u8
                } else {
                    0
                }
            };
            let m = pct(self.tim1_ccr3, self.tim1_arr)
                .max(pct(self.tim2_ccr1, self.tim2_arr))
                .max(pct(self.tim3_ccr[1], self.tim3_arr));
            if m > 0 {
                return m;
            }
        } else if (self.tim16_cr1 & 1) != 0 && self.tim16_arr > 0 && self.tim16_ccr1 > 0 {
            return ((self.tim16_ccr1.min(self.tim16_arr) * 100) / self.tim16_arr) as u8;
        }
        if let Some(pct) = self
            .tim3_ccr
            .iter()
            .copied()
            .max()
            .filter(|&c| c > 0)
            .and_then(|max_ccr| (max_ccr.min(self.tim3_arr) * 100).checked_div(self.tim3_arr))
        {
            return pct as u8;
        }
        if self.tim14_arr > 0 && self.tim14_ccr1 > 0 {
            return ((self.tim14_ccr1.min(self.tim14_arr) * 100) / self.tim14_arr) as u8;
        }
        if self.backlight_on() { 100 } else { 0 }
    }

    fn adc_sample_channel(&self, ch: u32) -> u32 {
        match ch {
            8 => {
                let eff_mv = self.effective_battery_mv() as u32;
                ((eff_mv * 2227) / 7600).min(4095)
            }
            9 => self.af_adc_raw as u32, // PB1 APRS_AF buffered discriminator tap
            16 => self.temp_adc_raw as u32,
            17 => 1489, // 1.20V @ 3.30V VDDA
            _ => 2048,
        }
    }

    fn push_usart1_tx_byte(&mut self, b: u8) {
        if self.gnss.powered {
            // BL1551B analog switch routes USART1 TX to ATGM336H GNSS instead of K-plug
            self.gnss.on_tx_byte(b);
            return;
        }
        self.uart_tx_fifo.push_back(b);
        if b == b'\n' {
            let line = self.serial_line_buf.trim_end_matches('\r').to_string();
            if !line.is_empty() {
                if self.serial_lines.len() >= 64 {
                    self.serial_lines.pop_front();
                }
                self.serial_lines.push_back(line);
            }
            self.serial_line_buf.clear();
        } else if (b.is_ascii_graphic() || b == b' ' || b == b'\r')
            && self.serial_line_buf.len() < 160
        {
            self.serial_line_buf.push(b as char);
        } else if b == 0 {
            self.serial_line_buf.clear();
        }
    }

    fn run_dma_bursts(&mut self) {
        // Channel 2: SPI1_TX -> ST7565 LCD
        if (self.spi1_cr2 & 2) != 0 && (self.dma[1].ccr & 1) != 0 && self.dma[1].cndtr > 0 {
            let count = self.dma[1].cndtr;
            let minc = (self.dma[1].ccr & (1 << 7)) != 0;
            let cs_active = !self.gpio[1].pin_out_high(2);
            let dc_high = self.lcd_dc_high();
            for i in 0..count {
                let src = if minc {
                    self.dma[1].cmar.wrapping_add(i)
                } else {
                    self.dma[1].cmar
                };
                let b = self.peek_mem_byte(src);
                if cs_active {
                    self.lcd.spi_byte(dc_high, b);
                }
            }
            self.spi1_rx = 0xFF;
            self.spi1_rxne = true;
            self.dma[1].cndtr = 0;
            self.dma_isr |= 0x7 << 4;
        }

        // Channel 3 (SPI2_RX) & Channel 4 (SPI2_TX) -> PY25Q16 NOR Flash
        if (self.spi2_cr2 & 2) != 0 && (self.dma[3].ccr & 1) != 0 && self.dma[3].cndtr > 0 {
            let count = self.dma[3].cndtr;
            let tx_minc = (self.dma[3].ccr & (1 << 7)) != 0;
            let rx_en =
                (self.spi2_cr2 & 1) != 0 && (self.dma[2].ccr & 1) != 0 && self.dma[2].cndtr > 0;
            let rx_minc = (self.dma[2].ccr & (1 << 7)) != 0;
            for i in 0..count {
                let tx_addr = if tx_minc {
                    self.dma[3].cmar.wrapping_add(i)
                } else {
                    self.dma[3].cmar
                };
                let tx_b = self.peek_mem_byte(tx_addr);
                let rx_b = self.spiflash.transfer(tx_b);
                self.spi2_rx = rx_b;
                self.spi2_rxne = true;
                if rx_en && i < self.dma[2].cndtr {
                    let rx_addr = if rx_minc {
                        self.dma[2].cmar.wrapping_add(i)
                    } else {
                        self.dma[2].cmar
                    };
                    if (SRAM_BASE..SRAM_BASE + SRAM_LEN as u32).contains(&rx_addr) {
                        self.sram[(rx_addr - SRAM_BASE) as usize] = rx_b;
                    }
                }
            }
            self.dma[3].cndtr = 0;
            self.dma_isr |= 0x7 << 12;
            if rx_en {
                self.dma[2].cndtr = 0;
                self.dma_isr |= 0x7 << 8;
            }
        }

        // Channel 5: USART1_TX (`CR3_DMAT`, bit 7)
        if (self.usart1_cr3 & (1 << 7)) != 0 && (self.dma[4].ccr & 1) != 0 && self.dma[4].cndtr > 0
        {
            let count = self.dma[4].cndtr;
            let minc = (self.dma[4].ccr & (1 << 7)) != 0;
            for i in 0..count {
                let src = if minc {
                    self.dma[4].cmar.wrapping_add(i)
                } else {
                    self.dma[4].cmar
                };
                let b = self.peek_mem_byte(src);
                self.push_usart1_tx_byte(b);
            }
            self.dma[4].cndtr = 0;
            self.dma_isr |= 0x7 << 16;
        }
    }

    fn read_tim2_cnt(&self) -> u32 {
        if (self.tim2_cr1 & 1) == 0 {
            return self.tim2_cnt_offset;
        }
        let elapsed = self.virtual_us.saturating_sub(self.tim2_cnt_base_us) as u32;
        self.tim2_cnt_offset.wrapping_add(elapsed)
    }

    #[inline]
    fn check_watchpoint(&mut self, addr: u32, size: u32, val: u32, is_write: bool) {
        if self.watchpoints.is_empty() || self.watchpoint_hit.is_some() {
            return;
        }
        let bit = if is_write { 2 } else { 1 };
        let end = addr.saturating_add(size);
        for &(wa, wlen, mode) in &self.watchpoints {
            if (mode & bit) != 0 && addr < wa.saturating_add(wlen) && end > wa {
                self.watchpoint_hit = Some((addr, val, is_write));
                break;
            }
        }
    }

    #[inline]
    pub fn read_u8(&mut self, addr: u32) -> u8 {
        match addr {
            0x0000_0000..=0x0001_FFFF => self.flash[addr as usize],
            0x0800_0000..=0x0801_FFFF => self.flash[(addr - FLASH_BASE) as usize],
            0x2000_0000..=0x2000_3FFF => {
                let v = self.sram[(addr - SRAM_BASE) as usize];
                self.check_watchpoint(addr, 1, v as u32, false);
                v
            }
            0x1FFF_0F04..=0x1FFF_0F05 => {
                let v = 1489u16.to_le_bytes();
                v[(addr & 1) as usize]
            }
            0x1FFF_3000..=0x1FFF_33FF => self.uid_rom[(addr - 0x1FFF_3000) as usize],
            0x4001_300C => {
                self.spi1_rxne = false;
                self.spi1_rx
            }
            0x4000_380C => {
                self.spi2_rxne = false;
                self.spi2_rx
            }
            0x4002_3004 => self.crc_idr,
            0x4000_5C00..=0x4000_63FF => self.usbd_regs[(addr - 0x4000_5C00) as usize],
            0xE000_E400..=0xE000_E41F => self.nvic_ipr[(addr - 0xE000_E400) as usize],
            _ => {
                let w = self.read_u32(addr & !3);
                ((w >> ((addr & 3) * 8)) & 0xFF) as u8
            }
        }
    }

    #[inline]
    pub fn read_u16(&mut self, addr: u32) -> u16 {
        match addr {
            0x0000_0000..=0x0001_FFFE => {
                let i = addr as usize;
                u16::from_le_bytes([self.flash[i], self.flash[i + 1]])
            }
            0x0800_0000..=0x0801_FFFE => {
                let i = (addr - FLASH_BASE) as usize;
                u16::from_le_bytes([self.flash[i], self.flash[i + 1]])
            }
            0x2000_0000..=0x2000_3FFE => {
                let i = (addr - SRAM_BASE) as usize;
                let v = u16::from_le_bytes([self.sram[i], self.sram[i + 1]]);
                self.check_watchpoint(addr, 2, v as u32, false);
                v
            }
            _ => {
                let b0 = self.read_u8(addr);
                let b1 = self.read_u8(addr.wrapping_add(1));
                u16::from_le_bytes([b0, b1])
            }
        }
    }

    pub fn read_u32(&mut self, addr: u32) -> u32 {
        match addr {
            0x0000_0000..=0x0001_FFFC => {
                let i = addr as usize;
                u32::from_le_bytes(self.flash[i..i + 4].try_into().unwrap())
            }
            0x0800_0000..=0x0801_FFFC => {
                let i = (addr - FLASH_BASE) as usize;
                u32::from_le_bytes(self.flash[i..i + 4].try_into().unwrap())
            }
            0x2000_0000..=0x2000_3FFC => {
                let i = (addr - SRAM_BASE) as usize;
                let v = u32::from_le_bytes(self.sram[i..i + 4].try_into().unwrap());
                self.check_watchpoint(addr, 4, v, false);
                v
            }
            0x1FFF_3000..=0x1FFF_33FC => {
                let i = (addr - 0x1FFF_3000) as usize;
                u32::from_le_bytes(self.uid_rom[i..i + 4].try_into().unwrap())
            }
            // TIM2
            0x4000_0000 => self.tim2_cr1,
            0x4000_0024 => self.read_tim2_cnt(),
            0x4000_0028 => self.tim2_psc,
            0x4000_002C => self.tim2_arr,
            0x4000_0034 => self.tim2_ccr1,
            // TIM3 (PWM backlight / RGB @ 0x4000_0400)
            0x4000_042C => self.tim3_arr,
            0x4000_0434 => self.tim3_ccr[0],
            0x4000_0438 => self.tim3_ccr[1],
            0x4000_043C => self.tim3_ccr[2],
            0x4000_0440 => self.tim3_ccr[3],
            // TIM1 (RGB Red @ 0x4001_2C00)
            0x4001_2C2C => self.tim1_arr,
            0x4001_2C3C => self.tim1_ccr3,
            // TIM16 (K1 PF8 PWM @ 0x4001_4400)
            0x4001_4400 => self.tim16_cr1,
            0x4001_442C => self.tim16_arr,
            0x4001_4434 => self.tim16_ccr1,
            // TIM14 (PWM @ 0x4000_2000)
            0x4000_202C => self.tim14_arr,
            0x4000_2034 => self.tim14_ccr1,
            // RTC / Backup domain (0x4000_2800..0x4000_287C)
            0x4000_2800..=0x4000_287C => {
                let idx = ((addr - 0x4000_2800) >> 2) as usize;
                self.rtc_bkp.get(idx).copied().unwrap_or(0)
            }
            // IWDG (SR always 0 = not busy updating)
            0x4000_3000..=0x4000_3010 => 0,
            // SPI2
            0x4000_3800 => self.spi2_cr1,
            0x4000_3804 => self.spi2_cr2,
            0x4000_3808 => (1 << 1) | u32::from(self.spi2_rxne), // SR_TXE | SR_RXNE
            0x4000_380C => {
                self.spi2_rxne = false;
                self.spi2_rx as u32
            }
            // PWR
            0x4000_7000 => self.pwr_cr1,
            0x4000_7004 => self.pwr_csr, // PVDO bit 2 = 0 (VDD healthy > 2.8V)
            // LPTIM1
            0x4000_7C00 => self.lptim_isr | (1 << 4), // ARROK ready
            0x4000_7C08 => self.lptim_ier,
            0x4000_7C10 => self.lptim_cr,
            0x4000_7C18 => self.lptim_arr,
            // SYSCFG
            0x4001_0000..=0x4001_003C => self.syscfg_regs[((addr - 0x4001_0000) >> 2) as usize],
            // ADC1
            0x4001_2400 => self.adc_sr,
            0x4001_2404 => self.adc_cr1,
            0x4001_2408 => self.adc_cr2,
            0x4001_2428 => self.adc_htr,
            0x4001_242C => self.adc_ltr,
            0x4001_2438 => self.adc_sqr3,
            0x4001_243C => self.adc_jsqr,
            0x4001_2440..=0x4001_244C => self.adc_jdr[((addr - 0x4001_2440) >> 2) as usize],
            0x4001_2450 => {
                self.adc_sr &= !(1 << 1); // reading DR clears EOC
                self.adc_dr
            }
            // SPI1
            0x4001_3000 => self.spi1_cr1,
            0x4001_3004 => self.spi1_cr2,
            0x4001_3008 => (1 << 1) | u32::from(self.spi1_rxne),
            0x4001_300C => {
                self.spi1_rxne = false;
                self.spi1_rx as u32
            }
            // USART1
            0x4001_3800 => {
                let mut sr = (1 << 7) | (1 << 6); // TXE | TC
                if self.usart1_rx_dr.is_some() {
                    sr |= 1 << 5; // RXNE
                }
                sr
            }
            0x4001_3804 => self.usart1_rx_dr.take().unwrap_or(0) as u32,
            0x4001_3808 => self.usart1_brr,
            0x4001_380C => self.usart1_cr1,
            0x4001_3814 => self.usart1_cr3,
            // TIM6 (0x4000_1000), TIM7 (0x4000_1400), TIM15 (0x4001_4000) audio TRGO timers
            0x4000_1000 => self.tim6_cr1,
            0x4000_1004 => self.tim6_cr2,
            0x4000_1010 => self.tim6_sr,
            0x4000_1028 => self.tim6_psc,
            0x4000_102C => self.tim6_arr,
            0x4000_1400 => self.tim7_cr1,
            0x4000_1404 => self.tim7_cr2,
            0x4000_1428 => self.tim7_psc,
            0x4000_142C => self.tim7_arr,
            0x4001_4000 => self.tim15_cr1,
            0x4001_4028 => self.tim15_psc,
            0x4001_402C => self.tim15_arr,
            // CTC (Clock Trimming Controller @ 0x4000_6C00)
            0x4000_6C00 => self.ctc_cr,
            0x4000_6C04 => self.ctc_ctl,
            0x4000_6C08 => (1 << 0) | (1 << 1), // CKOKF | CKSF ready
            // COMP1..3 (@ 0x4001_0200) & OPA1..3 (@ 0x4001_0300)
            0x4001_0200 => self.comp_csr[0],
            0x4001_0210 => self.comp_csr[1],
            0x4001_0220 => self.comp_csr[2],
            0x4001_0300 => self.opa_cr[0],
            0x4001_0310 => self.opa_cr[1],
            0x4001_0320 => self.opa_cr[2],
            // DAC1 (PA4 @ 0x4000_7400)
            0x4000_7400 => self.dac_cr,
            0x4000_7408 => self.dac_dhr12r1,
            0x4000_742C => self.dac_dor1,
            // USART3 (`PHY6235SC` BLE on UV-K10 Pro)
            0x4000_4800 => {
                let mut sr = (1 << 7) | (1 << 6); // TXE | TC
                if self.ble.powered && !self.ble.rx_fifo.is_empty() {
                    sr |= 1 << 5; // RXNE
                }
                sr
            }
            0x4000_4804 => self.ble.pop_to_mcu().unwrap_or(0) as u32,
            0x4000_4808 => self.usart3_brr,
            0x4000_480C => self.usart3_cr1,
            0x4000_4814 => self.usart3_cr3,
            // DMA1 (0x4002_0000 ..= 0x4002_0093)
            0x4002_0000 => self.dma_isr,
            0x4002_0008..=0x4002_0093 => {
                let off = addr - 0x4002_0008;
                let ch = (off / 0x14) as usize;
                let reg = off % 0x14;
                if ch < 7 {
                    match reg {
                        0x00 => self.dma[ch].ccr,
                        0x04 => self.dma[ch].cndtr,
                        0x08 => self.dma[ch].cpar,
                        0x0C => self.dma[ch].cmar,
                        _ => 0,
                    }
                } else {
                    0
                }
            }
            // RCC
            0x4002_1000 => self.rcc_cr,
            0x4002_1004 => self.rcc_icscr,
            0x4002_1008 => self.rcc_cfgr,
            0x4002_100C => self.rcc_pllcfgr,
            0x4002_1034 => self.rcc_iopenr,
            0x4002_1038 => self.rcc_ahbenr,
            0x4002_103C => self.rcc_apb1enr,
            0x4002_1040 => self.rcc_apb2enr,
            0x4002_1054 => self.rcc_ccipr,
            0x4002_105C => self.rcc_bdcr,
            0x4002_1060 => self.rcc_csr,
            // EXTI
            0x4002_1800 => self.exti_rtsr,
            0x4002_1804 => self.exti_ftsr,
            0x4002_180C => self.exti_pr,
            0x4002_1880 => self.exti_imr,
            // FLASH controller (SR bit 16 BSY = 0)
            0x4002_2000 => self.flash_acr,
            0x4002_2010 => self.flash_sr,
            0x4002_2014 => self.flash_cr,
            // CRC32
            0x4002_3000 => self.crc_dr,
            0x4002_3004 => self.crc_idr as u32,
            // DIV (Hardware 32-bit Divider @ 0x4002_3800)
            0x4002_3800 => self.div_dend,
            0x4002_3804 => self.div_sor,
            0x4002_3808 => self.div_quot,
            0x4002_380C => self.div_rema,
            0x4002_3810 => self.div_sign,
            0x4002_3814 => self.div_stat,
            // GPIO Ports (0x5000_0000 .. 0x5000_17FF)
            0x5000_0000..=0x5000_17FF => {
                let port_idx = ((addr - 0x5000_0000) >> 10) as usize;
                let off = addr & 0x3FF;
                if port_idx >= self.gpio.len() {
                    return 0;
                }
                let p = &self.gpio[port_idx];
                let mut idr = p.base_idr();
                let k10_col_low = |gpio: &[GpioPort; 6]| -> u8 {
                    let pin_low = |port: &GpioPort, pin: u32| -> bool {
                        ((port.moder >> (pin * 2)) & 0b11) == 0b01 && ((port.odr >> pin) & 1) == 0
                    };
                    let mut col_low = 0u8;
                    if pin_low(&gpio[5], 8) {
                        col_low |= 1 << 0;
                    } // PF8
                    if pin_low(&gpio[1], 4) {
                        col_low |= 1 << 1;
                    } // PB4
                    if pin_low(&gpio[1], 3) {
                        col_low |= 1 << 2;
                    } // PB3
                    if pin_low(&gpio[0], 14) {
                        col_low |= 1 << 3;
                    } // PA14
                    col_low
                };
                if port_idx == 0 && self.is_k10pro {
                    // GPIOA: overlay PA8 (KB_ROW5: A/B, V/M, Band) on UV-K10 Pro
                    idr = self
                        .keypad
                        .overlay_k10pro_gpioa_idr(idr, k10_col_low(&self.gpio));
                } else if port_idx == 1 {
                    // GPIOB: overlay keypad rows/PTT, PB7 power sense (K10 Pro), and PB9 SDA
                    if self.is_k10pro {
                        idr = self
                            .keypad
                            .overlay_k10pro_gpiob_idr(idr, k10_col_low(&self.gpio));
                        if self.powered {
                            idr |= 1 << 7; // PB7 POWER_SENSE = HIGH when knob ON
                        } else {
                            idr &= !(1 << 7);
                        }
                        if ((p.moder >> 18) & 0b11) == 0b00 {
                            if self.bk1080.sda_level() && self.si4732.sda_level() {
                                idr |= 1 << 9;
                            } else {
                                idr &= !(1 << 9);
                            }
                        }
                    } else {
                        idr = self.keypad.overlay_gpiob_idr(idr, p.moder, p.odr);
                        if ((p.moder >> 18) & 0b11) == 0b00 {
                            if self.bk4829.sda_level() {
                                idr |= 1 << 9;
                            } else {
                                idr &= !(1 << 9);
                            }
                        }
                    }
                } else if port_idx == 2 && self.is_k10pro {
                    // GPIOC: PC13 = active-low PTT (bit 18) on UV-K10 Pro
                    if (self.keypad.held_mask & (1 << 18)) != 0 {
                        idr &= !(1 << 13);
                    } else {
                        idr |= 1 << 13;
                    }
                } else if port_idx == 5 {
                    // GPIOF: PF6 = BK4829 SDA (K10 Pro) or BK1080 SDA (K1/K5)
                    if ((p.moder >> 12) & 0b11) == 0b00 {
                        let sda = if self.is_k10pro {
                            self.bk4829.sda_level()
                        } else {
                            self.bk1080.sda_level()
                        };
                        if sda {
                            idr |= 1 << 6;
                        } else {
                            idr &= !(1 << 6);
                        }
                    }
                }
                p.read(off, idr)
            }
            // Cortex-M0+ System Control Space
            0xE000_E010 => {
                let v = self.syst_csr;
                self.syst_csr &= !(1 << 16); // reading CSR clears COUNTFLAG
                v
            }
            0xE000_E014 => self.syst_rvr,
            0xE000_E018 => {
                // Guarantee forward progress on tight polling loops (`delay_us`)
                self.step_cycles(4);
                self.syst_cvr & 0x00FF_FFFF
            }
            0xE000_E100 | 0xE000_E180 => self.nvic_iser,
            0xE000_E200 | 0xE000_E280 => self.nvic_ispr,
            0xE000_E400..=0xE000_E41C => {
                let i = (addr - 0xE000_E400) as usize;
                u32::from_le_bytes(self.nvic_ipr[i..i + 4].try_into().unwrap())
            }
            0xE000_ED00 => 0x410C_C601, // Cortex-M0+ r0p1 CPUID
            0xE000_ED04 => {
                let mut icsr = 0u32;
                if self.pendsv_pending {
                    icsr |= 1 << 28;
                }
                if self.systick_pending {
                    icsr |= 1 << 26;
                }
                icsr
            }
            0xE000_ED08 => self.scb_vtor,
            0xE000_ED0C => 0xFA05_0000,
            0xE000_ED10 => self.scb_scr,
            0xE000_ED1C => self.scb_shpr2,
            0xE000_ED20 => self.scb_shpr3,
            0xE000_EDF0 => 0, // DHCSR: no debugger attached
            _ => 0,
        }
    }

    #[inline]
    pub fn write_u8(&mut self, addr: u32, val: u8) {
        match addr {
            0x2000_0000..=0x2000_3FFF => {
                self.sram[(addr - SRAM_BASE) as usize] = val;
                self.check_watchpoint(addr, 1, val as u32, true);
            }
            0x4001_300C => {
                // SPI1 8-bit TX -> ST7565 LCD when PB2 (LCD_CS) is LOW
                if !self.gpio[1].pin_out_high(2) {
                    let dc_high = self.lcd_dc_high();
                    self.lcd.spi_byte(dc_high, val);
                }
                self.spi1_rx = 0xFF;
                self.spi1_rxne = true;
            }
            0x4000_380C => {
                // SPI2 8-bit TX -> PY25Q16 Flash
                self.spi2_rx = self.spiflash.transfer(val);
                self.spi2_rxne = true;
            }
            0x4002_3004 => self.crc_idr = val,
            0x4000_5C00..=0x4000_63FF => self.usbd_regs[(addr - 0x4000_5C00) as usize] = val,
            0xE000_E400..=0xE000_E41F => self.nvic_ipr[(addr - 0xE000_E400) as usize] = val,
            _ => {
                let shift = (addr & 3) * 8;
                let cur = self.read_u32(addr & !3);
                let next = (cur & !(0xFF << shift)) | ((val as u32) << shift);
                self.write_u32(addr & !3, next);
            }
        }
    }

    #[inline]
    pub fn write_u16(&mut self, addr: u32, val: u16) {
        if (0x2000_0000..=0x2000_3FFE).contains(&addr) {
            let i = (addr - SRAM_BASE) as usize;
            let b = val.to_le_bytes();
            self.sram[i] = b[0];
            self.sram[i + 1] = b[1];
            self.check_watchpoint(addr, 2, val as u32, true);
            return;
        }
        let b = val.to_le_bytes();
        self.write_u8(addr, b[0]);
        self.write_u8(addr.wrapping_add(1), b[1]);
    }

    pub fn write_u32(&mut self, addr: u32, val: u32) {
        match addr {
            // Internal Flash programming & page/sector erase (0x0800_2800..=0x0801_FFFC)
            0x0800_0000..=0x0801_FFFC => {
                let off = (addr - FLASH_BASE) as usize;
                if (self.flash_cr & (1 << 31)) != 0 || off < APP_FLASH_OFFSET {
                    self.flash_sr |= 1 << 4; // WRPERR: locked or bootloader region protected
                } else if (self.flash_cr & (1 << 11)) != 0 {
                    // SER: 4 KB sector erase
                    let base = off & !0xFFF;
                    let end = (base + 4096).min(FLASH_LEN);
                    self.flash[base..end].fill(0xFF);
                    self.flash_sr |= 1 << 0; // EOP
                } else if (self.flash_cr & (1 << 1)) != 0 {
                    // PER: 128 B page erase
                    let base = off & !0x7F;
                    let end = (base + 128).min(FLASH_LEN);
                    self.flash[base..end].fill(0xFF);
                    self.flash_sr |= 1 << 0; // EOP
                } else if (self.flash_cr & (1 << 0)) != 0 {
                    // PG: 32-bit word program (NOR bitwise AND)
                    let bytes = val.to_le_bytes();
                    for i in 0..4 {
                        self.flash[off + i] &= bytes[i];
                    }
                    self.flash_sr |= 1 << 0; // EOP
                }
            }
            0x2000_0000..=0x2000_3FFC => {
                let i = (addr - SRAM_BASE) as usize;
                self.sram[i..i + 4].copy_from_slice(&val.to_le_bytes());
                self.check_watchpoint(addr, 4, val, true);
            }
            // TIM2
            0x4000_0000 => {
                let was_en = (self.tim2_cr1 & 1) != 0;
                let now_en = (val & 1) != 0;
                if was_en && !now_en {
                    self.tim2_cnt_offset = self.read_tim2_cnt();
                } else if !was_en && now_en {
                    self.tim2_cnt_base_us = self.virtual_us;
                }
                self.tim2_cr1 = val;
            }
            0x4000_0014 => {
                if (val & 1) != 0 {
                    // EGR_UG resets counter
                    self.tim2_cnt_offset = 0;
                    self.tim2_cnt_base_us = self.virtual_us;
                }
            }
            0x4000_0024 => {
                self.tim2_cnt_offset = val;
                self.tim2_cnt_base_us = self.virtual_us;
            }
            0x4000_0028 => self.tim2_psc = val,
            0x4000_002C => self.tim2_arr = val,
            0x4000_0034 => self.tim2_ccr1 = val,
            // TIM1 (RGB Red)
            0x4001_2C2C => self.tim1_arr = val.max(1),
            0x4001_2C3C => self.tim1_ccr3 = val,
            // TIM16 (K1 PF8 PWM)
            0x4001_4400 => self.tim16_cr1 = val,
            0x4001_442C => self.tim16_arr = val.max(1),
            0x4001_4434 => self.tim16_ccr1 = val,
            // RTC / Backup domain
            0x4000_2800..=0x4000_287C => {
                let idx = ((addr - 0x4000_2800) >> 2) as usize;
                if idx < self.rtc_bkp.len() {
                    if idx == 1 {
                        self.rtc_bkp[1] = val | (1 << 5) | (1 << 3); // RTOFF | RSF always ready
                    } else {
                        self.rtc_bkp[idx] = val;
                    }
                }
            }
            // SPI2
            0x4000_3800 => self.spi2_cr1 = val,
            0x4000_3804 => {
                self.spi2_cr2 = val;
                self.run_dma_bursts();
            }
            0x4000_380C => {
                self.spi2_rx = self.spiflash.transfer((val & 0xFF) as u8);
                self.spi2_rxne = true;
            }
            // PWR
            0x4000_7000 => self.pwr_cr1 = val,
            // LPTIM1
            0x4000_7C04 => self.lptim_isr &= !val, // ICR
            0x4000_7C08 => self.lptim_ier = val,
            0x4000_7C10 => self.lptim_cr = val,
            0x4000_7C18 => self.lptim_arr = val,
            // SYSCFG
            0x4001_0000..=0x4001_003C => {
                self.syscfg_regs[((addr - 0x4001_0000) >> 2) as usize] = val;
            }
            // ADC1
            0x4001_2400 => self.adc_sr &= val, // rc_w0
            0x4001_2404 => self.adc_cr1 = val,
            0x4001_2408 => {
                // Clear CAL (bit 31), SWSTART (bit 22), & JSWSTART (bit 21) immediately
                self.adc_cr2 = val & !((1 << 31) | (1 << 22) | (1 << 21));
                if (val & (1 << 22)) != 0 {
                    let ch = self.adc_sqr3 & 0x1F;
                    self.adc_dr = self.adc_sample_channel(ch);
                    self.adc_sr |= 1 << 1; // SR_EOC
                }
                if (val & (1 << 21)) != 0 {
                    let jl = (self.adc_jsqr >> 20) & 0x03;
                    for i in 0..=jl {
                        let shift = (3 - jl + i) * 5;
                        let ch = (self.adc_jsqr >> shift) & 0x1F;
                        self.adc_jdr[i as usize] = self.adc_sample_channel(ch);
                    }
                    self.adc_sr |= 1 << 2; // SR_JEOC
                }
            }
            0x4001_2428 => self.adc_htr = val & 0x0FFF,
            0x4001_242C => self.adc_ltr = val & 0x0FFF,
            0x4001_2438 => self.adc_sqr3 = val & 0x1F,
            0x4001_243C => self.adc_jsqr = val & 0x003F_FFFF,
            // TIM6 / TIM7 / TIM15 audio TRGO timers
            0x4000_1000 => self.tim6_cr1 = val,
            0x4000_1004 => self.tim6_cr2 = val,
            0x4000_1010 => self.tim6_sr &= val,
            0x4000_1028 => self.tim6_psc = val & 0xFFFF,
            0x4000_102C => self.tim6_arr = (val & 0xFFFF).max(1),
            0x4000_1400 => self.tim7_cr1 = val,
            0x4000_1404 => self.tim7_cr2 = val,
            0x4000_1428 => self.tim7_psc = val & 0xFFFF,
            0x4000_142C => self.tim7_arr = (val & 0xFFFF).max(1),
            0x4001_4000 => self.tim15_cr1 = val,
            0x4001_4028 => self.tim15_psc = val & 0xFFFF,
            0x4001_402C => self.tim15_arr = (val & 0xFFFF).max(1),
            // CTC (Clock Trimming Controller @ 0x4000_6C00)
            0x4000_6C00 => self.ctc_cr = val,
            0x4000_6C04 => self.ctc_ctl = val,
            // COMP1..3 (@ 0x4001_0200) & OPA1..3 (@ 0x4001_0300)
            0x4001_0200 => self.comp_csr[0] = val,
            0x4001_0210 => self.comp_csr[1] = val,
            0x4001_0220 => self.comp_csr[2] = val,
            0x4001_0300 => self.opa_cr[0] = val,
            0x4001_0310 => self.opa_cr[1] = val,
            0x4001_0320 => self.opa_cr[2] = val,
            // DAC1 (PA4 VOICE_DAC / BEEP)
            0x4000_7400 => self.dac_cr = val,
            0x4000_7404 => {
                if (val & 1) != 0 {
                    self.dac_dor1 = self.dac_dhr12r1 & 0x0FFF;
                }
            }
            0x4000_7408 => {
                self.dac_dhr12r1 = val & 0x0FFF;
                self.dac_dor1 = self.dac_dhr12r1;
            }
            0x4000_740C => {
                self.dac_dhr12r1 = (val >> 4) & 0x0FFF;
                self.dac_dor1 = self.dac_dhr12r1;
            }
            0x4000_7410 => {
                self.dac_dhr12r1 = (val & 0xFF) << 4;
                self.dac_dor1 = self.dac_dhr12r1;
            }
            // USART3 (`PHY6235SC` BLE on UV-K10 Pro)
            0x4000_4804 => {
                self.ble.push_from_mcu((val & 0xFF) as u8);
            }
            0x4000_4808 => self.usart3_brr = val,
            0x4000_480C => self.usart3_cr1 = val,
            0x4000_4814 => self.usart3_cr3 = val,
            // TIM3 & TIM14 PWM ARR/CCR writes
            0x4000_042C => self.tim3_arr = val.max(1),
            0x4000_0434 => self.tim3_ccr[0] = val,
            0x4000_0438 => self.tim3_ccr[1] = val,
            0x4000_043C => self.tim3_ccr[2] = val,
            0x4000_0440 => self.tim3_ccr[3] = val,
            0x4000_202C => self.tim14_arr = val.max(1),
            0x4000_2034 => self.tim14_ccr1 = val,
            // IWDG (Independent Watchdog @ 0x4000_3000)
            0x4000_3000 => match val & 0xFFFF {
                0xCCCC => self.iwdg_enabled = true,
                0xAAAA => self.iwdg_feeds = self.iwdg_feeds.wrapping_add(1),
                _ => {}
            },
            // SPI1
            0x4001_3000 => self.spi1_cr1 = val,
            0x4001_3004 => {
                self.spi1_cr2 = val;
                self.run_dma_bursts();
            }
            0x4001_300C => {
                let b = (val & 0xFF) as u8;
                if !self.gpio[1].pin_out_high(2) {
                    let dc_high = self.lcd_dc_high();
                    self.lcd.spi_byte(dc_high, b);
                }
                self.spi1_rx = 0xFF;
                self.spi1_rxne = true;
            }
            // USART1
            0x4001_3804 => {
                let b = (val & 0xFF) as u8;
                self.push_usart1_tx_byte(b);
            }
            0x4001_3808 => self.usart1_brr = val,
            0x4001_380C => self.usart1_cr1 = val,
            0x4001_3814 => {
                self.usart1_cr3 = val;
                if (val & (1 << 7)) != 0 {
                    self.run_dma_bursts();
                }
            }
            // DMA1 (0x4002_0000 ..= 0x4002_0093)
            0x4002_0004 => {
                // DMA_IFCR: GIFx clears GIFx | TCIFx | HTIFx | TEIFx for channel x
                let mut clr = val;
                for ch in 0..7 {
                    if (val & (1 << (ch * 4))) != 0 {
                        clr |= 0xF << (ch * 4);
                    }
                }
                self.dma_isr &= !clr;
            }
            0x4002_0008..=0x4002_0093 => {
                let off = addr - 0x4002_0008;
                let ch = (off / 0x14) as usize;
                let reg = off % 0x14;
                if ch < 7 {
                    match reg {
                        0x00 => {
                            self.dma[ch].ccr = val;
                            if (val & 1) != 0 {
                                self.run_dma_bursts();
                            }
                        }
                        0x04 => {
                            self.dma[ch].cndtr = val & 0xFFFF;
                            self.dma[ch].init_ndtr = val & 0xFFFF;
                        }
                        0x08 => self.dma[ch].cpar = val,
                        0x0C => {
                            self.dma[ch].cmar = val;
                            self.dma[ch].init_mar = val;
                        }
                        _ => {}
                    }
                }
            }
            // RCC
            0x4002_1000 => {
                let mut cr = val | (1 << 8) | (1 << 10); // HSION + HSIRDY
                if (val & (1 << 24)) != 0 {
                    cr |= 1 << 25; // PLLRDY mirrors PLLON immediately
                } else {
                    cr &= !(1 << 25);
                }
                self.rcc_cr = cr;
                self.resync_sysclk();
            }
            0x4002_1004 => {
                self.rcc_icscr = val;
                self.resync_sysclk();
            }
            0x4002_1008 => {
                let sw = val & 0x07;
                self.rcc_cfgr = (val & !0x38) | (sw << 3);
                self.resync_sysclk();
            }
            0x4002_100C => {
                self.rcc_pllcfgr = val;
                self.resync_sysclk();
            }
            0x4002_1024 => {
                // RCC_IOPRSTR: resets selected GPIO ports, clearing GPIO_LCKR locks
                for port_idx in 0..self.gpio.len() {
                    if (val & (1 << port_idx)) != 0 {
                        self.gpio[port_idx].lckr = 0;
                        self.gpio[port_idx].lck_step = 0;
                    }
                }
            }
            0x4002_1034 => self.rcc_iopenr = val,
            0x4002_1038 => self.rcc_ahbenr = val,
            0x4002_103C => self.rcc_apb1enr = val,
            0x4002_1040 => self.rcc_apb2enr = val,
            0x4002_1054 => self.rcc_ccipr = val,
            0x4002_105C => {
                let mut bd = val;
                if (val & 1) != 0 {
                    bd |= 2; // LSERDY
                }
                self.rcc_bdcr = bd;
            }
            0x4002_1060 => {
                if (val & (1 << 23)) != 0 {
                    // RMVF clears reset cause flags
                    self.rcc_csr &= 0x00FF_FFFF;
                }
                if (val & 1) != 0 {
                    self.rcc_csr |= 1 | 2; // LSION + LSIRDY
                } else {
                    self.rcc_csr &= !(1 | 2);
                }
            }
            // EXTI
            0x4002_1800 => self.exti_rtsr = val,
            0x4002_1804 => self.exti_ftsr = val,
            0x4002_180C => self.exti_pr &= !val, // W1C
            0x4002_1880 => self.exti_imr = val,
            // FLASH controller (ACR, KEYR, SR, CR)
            0x4002_2000 => self.flash_acr = val,
            0x4002_2008 => {
                if val == 0x4567_0123 {
                    self.flash_key_step = 1;
                } else if val == 0xCDEF_89AB && self.flash_key_step == 1 {
                    self.flash_cr &= !(1 << 31); // Unlock FLASH_CR
                    self.flash_key_step = 0;
                } else {
                    self.flash_key_step = 0;
                }
            }
            0x4002_2010 => self.flash_sr &= !val, // W1C
            0x4002_2014 => {
                if (self.flash_cr & (1 << 31)) == 0 {
                    self.flash_cr = val;
                }
            }
            // CRC32
            0x4002_3000 => {
                self.crc_dr = crc32_mpeg2_word(self.crc_dr, val);
            }
            0x4002_3004 => self.crc_idr = (val & 0xFF) as u8,
            0x4002_3008 => {
                if (val & 1) != 0 {
                    self.crc_dr = 0xFFFF_FFFF;
                }
            }
            // DIV (Hardware 32-bit Divider @ 0x4002_3800)
            0x4002_3800 => self.div_dend = val,
            0x4002_3804 => {
                self.div_sor = val;
                if val == 0 {
                    self.div_quot = 0;
                    self.div_rema = self.div_dend;
                    self.div_stat = 3; // STAT_DIV_END | STAT_DIV_ZERO
                } else if (self.div_sign & 1) != 0 {
                    let n = self.div_dend as i32;
                    let d = val as i32;
                    let (q, r) = if n == i32::MIN && d == -1 {
                        (i32::MIN, 0)
                    } else {
                        (n / d, n % d)
                    };
                    self.div_quot = q as u32;
                    self.div_rema = r as u32;
                    self.div_stat = 1; // STAT_DIV_END
                } else {
                    self.div_quot = self.div_dend / val;
                    self.div_rema = self.div_dend % val;
                    self.div_stat = 1; // STAT_DIV_END
                }
            }
            0x4002_3810 => self.div_sign = val & 1,
            // GPIO
            0x5000_0000..=0x5000_17FF => {
                let port_idx = ((addr - 0x5000_0000) >> 10) as usize;
                let off = addr & 0x3FF;
                if port_idx < self.gpio.len()
                    && self.gpio[port_idx].write(off, val).is_some()
                    && matches!(port_idx, 0 | 1 | 5)
                {
                    self.sync_gpio_side_effects();
                }
            }
            // Cortex-M0+ System Control Space
            0xE000_E010 => self.syst_csr = (self.syst_csr & (1 << 16)) | (val & 0x07),
            0xE000_E014 => self.syst_rvr = val & 0x00FF_FFFF,
            0xE000_E018 => {
                self.syst_cvr = self.syst_rvr & 0x00FF_FFFF;
                self.syst_csr &= !(1 << 16);
            }
            0xE000_E100 => self.nvic_iser |= val,
            0xE000_E180 => self.nvic_iser &= !val,
            0xE000_E200 => self.nvic_ispr |= val,
            0xE000_E280 => self.nvic_ispr &= !val,
            0xE000_E400..=0xE000_E41C => {
                let i = (addr - 0xE000_E400) as usize;
                self.nvic_ipr[i..i + 4].copy_from_slice(&val.to_le_bytes());
            }
            0xE000_ED04 => {
                if (val & (1 << 28)) != 0 {
                    self.pendsv_pending = true;
                }
                if (val & (1 << 27)) != 0 {
                    self.pendsv_pending = false;
                }
                if (val & (1 << 26)) != 0 {
                    self.systick_pending = true;
                }
                if (val & (1 << 25)) != 0 {
                    self.systick_pending = false;
                }
            }
            0xE000_ED08 => self.scb_vtor = val & !0x7F,
            0xE000_ED0C => {
                if (val >> 16) == 0x05FA && (val & (1 << 2)) != 0 {
                    self.warm_reset_requested = true;
                }
            }
            0xE000_ED10 => self.scb_scr = val,
            0xE000_ED1C => self.scb_shpr2 = val,
            0xE000_ED20 => self.scb_shpr3 = val,
            _ => {}
        }
    }
}

