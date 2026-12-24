//! PY32F071 Board Peripheral Adapters: Keypad Matrix, USB Full-Speed Bus, Voice ADC and DAC Tone.

use crate::pins as board_pins;
use py32_hal as hal;

// --- Board Keypad Matrix Scanner (PY32F071 GPIOB / K10 Pro) ---

#[derive(Clone, Copy, Default)]
pub struct BspKeyMatrix;

impl BspKeyMatrix {
    const GPIOB_BASE: u32 = py32_pac::gpio::GPIOB_BASE;
    #[cfg(not(feature = "target_k10pro"))]
    const BSRR_OFFSET: u32 = py32_pac::gpio::BSRR_OFFSET;
    const IDR_OFFSET: u32 = py32_pac::gpio::IDR_OFFSET;
    #[cfg(not(feature = "target_k10pro"))]
    const PIN_MASK_COLS: u32 = (1 << 6) | (1 << 5) | (1 << 4) | (1 << 3);
    const PIN_MASK_ROWS: u32 = (1 << 15) | (1 << 14) | (1 << 13) | (1 << 12);
    const ROW5_BIT: u32 = 1 << 8;
    const IDLE_ROWS_MASK: u32 = if board_pins::HAS_EXTRA_KEY_ROW {
        Self::PIN_MASK_ROWS | Self::ROW5_BIT
    } else {
        Self::PIN_MASK_ROWS
    };

    #[inline(always)]
    fn set_cols_high() {
        #[cfg(not(feature = "target_k10pro"))]
        {
            let bsrr = (Self::GPIOB_BASE + Self::BSRR_OFFSET) as *mut u32;
            unsafe {
                bsrr.write_volatile(Self::PIN_MASK_COLS);
            }
        }
        #[cfg(feature = "target_k10pro")]
        {
            for (idx, col) in board_pins::KB_COLS.iter().enumerate() {
                #[cfg(feature = "swd_debug")]
                if idx == 3 {
                    continue;
                }
                let _ = idx;
                col.set_high();
            }
        }
    }

    #[inline(always)]
    fn clear_col(col_idx: usize) {
        #[cfg(not(feature = "target_k10pro"))]
        {
            let pin = 6 - col_idx;
            let bsrr = (Self::GPIOB_BASE + Self::BSRR_OFFSET) as *mut u32;
            unsafe {
                bsrr.write_volatile(1 << (pin + 16));
            }
        }
        #[cfg(feature = "target_k10pro")]
        {
            #[cfg(feature = "swd_debug")]
            if col_idx == 3 {
                return;
            }
            board_pins::KB_COLS[col_idx].set_low();
        }
    }

    #[inline(always)]
    fn read_rows_raw() -> u32 {
        let idr = (Self::GPIOB_BASE + Self::IDR_OFFSET) as *const u32;
        let base = unsafe { idr.read_volatile() & Self::PIN_MASK_ROWS };
        if let Some(row5) = board_pins::KB_ROW5 {
            base | if row5.is_high() { Self::ROW5_BIT } else { 0 }
        } else {
            base
        }
    }

    #[inline(always)]
    fn read_ptt_raw() -> bool {
        #[cfg(not(feature = "target_k10pro"))]
        {
            let idr = (Self::GPIOB_BASE + Self::IDR_OFFSET) as *const u32;
            unsafe { (idr.read_volatile() & (1 << 10)) == 0 }
        }
        #[cfg(feature = "target_k10pro")]
        {
            board_pins::PTT.is_low()
        }
    }

    #[inline(always)]
    fn set_all_cols_low() {
        #[cfg(not(feature = "target_k10pro"))]
        {
            let bsrr = (Self::GPIOB_BASE + Self::BSRR_OFFSET) as *mut u32;
            unsafe {
                bsrr.write_volatile(Self::PIN_MASK_COLS << 16);
            }
        }
        #[cfg(feature = "target_k10pro")]
        {
            for (idx, col) in board_pins::KB_COLS.iter().enumerate() {
                #[cfg(feature = "swd_debug")]
                if idx == 3 {
                    continue;
                }
                let _ = idx;
                col.set_low();
            }
        }
    }

    /// Scan the keypad matrix and dedicated PTT pin into an active-key bitmask.
    pub fn scan_raw_mask() -> u32 {
        let settle_2us = (hal::rcc::sysclk_hz() >> 19) + 5;

        // Fast idle check: pull all matrix columns low at once. If all row pull-ups remain high
        // and PTT is inactive, zero keys (matrix, side keys, extra row, or PTT) are pressed.
        Self::set_all_cols_low();
        cortex_m::asm::delay(settle_2us);
        let any_row_low = Self::read_rows_raw() != Self::IDLE_ROWS_MASK;
        let ptt_down = Self::read_ptt_raw();
        if !any_row_low {
            Self::set_cols_high();
            return if ptt_down { 1 << 18 } else { 0 };
        }

        let settle_1us = (settle_2us >> 1).max(16);
        let mut mask: u32 = 0;

        let mut side_keys = 0u32;
        for j in 0..5 {
            Self::set_cols_high();
            if j > 0 {
                Self::clear_col(j - 1);
            }

            cortex_m::asm::delay(settle_2us);

            let mut reg = 0u32;
            let mut i = 0usize;
            let mut k = 0usize;
            while i < 3 && k < 12 {
                cortex_m::asm::delay(settle_1us);
                let reg2 = Self::read_rows_raw();
                if reg == reg2 {
                    i += 1;
                } else {
                    i = 0;
                    reg = reg2;
                }
                k += 1;
            }

            if i >= 2 {
                let row_bits = (!reg >> 12) & 0x0F;
                let rev = ((row_bits & 1) << 3)
                    | ((row_bits & 2) << 1)
                    | ((row_bits & 4) >> 1)
                    | ((row_bits & 8) >> 3);
                if j == 0 {
                    if board_pins::HAS_EXTRA_KEY_ROW {
                        side_keys = rev & 0x07;
                        mask |= side_keys & 0x03;
                        if (side_keys & 0x04) != 0 {
                            mask |= 1 << 19; // Side3 (PB13)
                        }
                    } else {
                        side_keys = rev & 0x03;
                        mask |= side_keys;
                    }
                } else {
                    let col_rev = rev & !side_keys;
                    mask |= col_rev << (4 * j - 2);
                    if board_pins::HAS_EXTRA_KEY_ROW && (reg & Self::ROW5_BIT) == 0 {
                        match j {
                            1 => mask |= 1 << 20, // A/B  (Col 0 / PF8  + PA8)
                            2 => mask |= 1 << 21, // V/M  (Col 1 / PB4  + PA8)
                            4 => mask |= 1 << 22, // Band (Col 3 / PA14 + PA8)
                            _ => {}
                        }
                    }
                }
            }
        }

        Self::set_cols_high();

        if Self::read_ptt_raw() {
            mask |= 1 << 18;
        }

        mask
    }

    pub fn reset_gpio_pins() {
        for col in &board_pins::KB_COLS {
            col.configure_output(py32_pac::gpio::SPEED_HIGH);
            col.set_high();
        }
        for row in &board_pins::KB_ROWS {
            row.configure_input(py32_pac::gpio::PULL_UP);
        }
        if let Some(row5) = board_pins::KB_ROW5 {
            row5.configure_input(py32_pac::gpio::PULL_UP);
        }
        board_pins::PTT.configure_input(py32_pac::gpio::PULL_UP);
    }
}

impl kern_platform_traits::input::KeyMatrix for BspKeyMatrix {
    #[inline(always)]
    fn poll_raw_mask(&self) -> u32 {
        Self::scan_raw_mask()
    }

    #[inline(always)]
    fn reset_pins(&self) {
        Self::reset_gpio_pins();
    }

    #[inline(always)]
    fn now_ms(&self) -> u32 {
        py32_hal::delay::millis()
    }
}

/// Zero-sized board USB 2.0 Full-Speed Device Controller bus for `PY32F071xB`.
#[derive(Clone, Copy, Default)]
pub struct BspUsbBus;

impl kern_platform_traits::usb::UsbBus for BspUsbBus {
    #[inline(always)]
    fn reg_read(&self, off: usize) -> u8 {
        unsafe { ((py32_pac::usbd::USBD_BASE as *const u8).add(off)).read_volatile() }
    }

    #[inline(always)]
    fn reg_write(&self, off: usize, val: u8) {
        unsafe { ((py32_pac::usbd::USBD_BASE as *mut u8).add(off)).write_volatile(val) }
    }

    #[inline(always)]
    fn reg_read16(&self, off: usize) -> u16 {
        unsafe { ((py32_pac::usbd::USBD_BASE as *const u8).add(off) as *const u16).read_volatile() }
    }

    #[inline(always)]
    fn fifo_read_byte(&self, ep: u8) -> u8 {
        unsafe { py32_pac::usbd::fifo_ep_u8(ep).read_volatile() }
    }

    #[inline(always)]
    fn fifo_write_byte(&self, ep: u8, b: u8) {
        unsafe { py32_pac::usbd::fifo_ep_u8(ep).write_volatile(b) }
    }

    #[inline(always)]
    fn millis(&self) -> u32 {
        py32_hal::delay::millis()
    }

    #[inline(always)]
    fn enable_usbd(&self) {
        py32_hal::rcc::enable_usbd();
    }

    #[inline(always)]
    fn disable_usbd(&self) {
        py32_hal::rcc::disable_usbd();
    }

    #[inline(always)]
    fn ensure_48mhz(&self) {
        if py32_hal::rcc::sysclk_hz() != 48_000_000 {
            py32_hal::rcc::set_sysclk_48mhz();
        }
    }

    #[inline(always)]
    fn set_nvic(&self, enable: bool) {
        #[cfg(all(not(test), target_arch = "arm"))]
        unsafe {
            let irq = py32_pac::Interrupt::USB as u8;
            py32_pac::nvic_clear_pending(irq);
            if enable {
                py32_pac::nvic_enable(irq);
            } else {
                py32_pac::nvic_disable(irq);
            }
        }
        #[cfg(not(all(not(test), target_arch = "arm")))]
        let _ = enable;
    }

    #[inline(always)]
    fn mark_serial_activity(&self) {
        py32_hal::uart::mark_activity();
    }

    #[inline(always)]
    fn fill_device_identity(&self, mac: &mut [u8; 6], crock: &mut [u8; 15]) {
        crate::uid::fill_device_identity(mac, crock);
    }

    #[inline(always)]
    fn default_product_name(&self) -> &'static str {
        crate::pins::BOARD_SPEC.usb_product_default
    }
}

// --- On-Chip Voice ADC/DAC Frontend (PA4 / ADC1 CH4 + DAC1 CH1) ---

#[derive(Clone, Copy, Default)]
pub struct BspVoiceAdc;

impl BspVoiceAdc {
    #[cfg(target_arch = "arm")]
    unsafe fn adc_convert_single(cr2: u32) -> i32 {
        use py32_pac as pac;
        unsafe {
            pac::adc::ADC_SR.write_volatile(!pac::adc::SR_EOC);
            pac::adc::ADC_CR2.write_volatile(cr2 | pac::adc::CR2_EXTTRIG | pac::adc::CR2_SWSTART);
            let mut timeout = 2000;
            while (pac::adc::ADC_SR.read_volatile() & pac::adc::SR_EOC) == 0 && timeout > 0 {
                timeout -= 1;
            }
            (pac::adc::ADC_DR.read_volatile() & 0x0FFF) as i32
        }
    }

    #[cfg(target_arch = "arm")]
    unsafe fn adc_select_channel(ch: u32) {
        use py32_pac as pac;
        unsafe {
            pac::adc::ADC_SQR1.write_volatile(0);
            pac::adc::ADC_SQR3.write_volatile(ch);
        }
    }
}

impl kern_platform_traits::time::Delay for BspVoiceAdc {
    #[inline(always)]
    fn delay_us(&mut self, us: u32) {
        hal::delay::delay_us(us);
    }
    #[inline(always)]
    fn delay_ms(&mut self, ms: u32) {
        hal::delay::delay_ms(ms);
    }
}

#[cfg(target_arch = "arm")]
#[inline(always)]
const fn adc_sample_time_code(st: kern_platform_traits::audio::AdcSampleTime) -> u8 {
    use kern_platform_traits::audio::AdcSampleTime;
    match st {
        AdcSampleTime::Auto => 2,        // 13.5 cycles balanced
        AdcSampleTime::Fast1_5 => 0,     // 1.5 cycles ultra-fast
        AdcSampleTime::Fast7_5 => 1,     // 7.5 cycles fast audio
        AdcSampleTime::Balanced13_5 => 2, // 13.5 cycles DMA audio default
        AdcSampleTime::Medium28_5 => 3,  // 28.5 cycles
        AdcSampleTime::Medium55_5 => 5,  // 55.5 cycles
        AdcSampleTime::Slow239_5 => 7,   // 239.5 cycles high-Z precision
    }
}

impl kern_platform_traits::audio::VoiceAdcBackend for BspVoiceAdc {
    fn begin_voice_bias(&mut self) {
        #[cfg(target_arch = "arm")]
        unsafe {
            board_pins::VOICE_DAC.configure_analog();
            hal::audio_dma::set_dac_bias(2048, true);
            let mut cr2 = py32_pac::adc::ADC_CR2.read_volatile();
            if (cr2 & py32_pac::adc::CR2_ADON) == 0 {
                cr2 |= py32_pac::adc::CR2_ADON | py32_pac::adc::CR2_EXTSEL_SWSTART;
                py32_pac::adc::ADC_CR2.write_volatile(cr2);
                hal::delay::delay_us(150);
            }
            Self::adc_select_channel(4);
            hal::delay::delay_us(50);
        }
    }

    #[inline(always)]
    fn select_voice_channel(&mut self) {
        #[cfg(target_arch = "arm")]
        unsafe {
            Self::adc_select_channel(4);
        }
    }

    #[inline(always)]
    fn read_voice_sample(&mut self) -> i32 {
        #[cfg(target_arch = "arm")]
        unsafe {
            let cr2 = py32_pac::adc::ADC_CR2.read_volatile();
            Self::adc_convert_single(cr2)
        }
        #[cfg(not(target_arch = "arm"))]
        2048
    }

    fn end_voice_bias(&mut self) {
        #[cfg(target_arch = "arm")]
        unsafe {
            hal::audio_dma::set_dac_bias(2048, false);
            Self::adc_select_channel(8);
        }
    }

    #[inline(always)]
    fn should_abort(&self) -> bool {
        BspKeyMatrix::scan_raw_mask() != 0
    }
}

impl kern_platform_traits::audio::AdcControl for BspVoiceAdc {
    fn read_channel_raw(
        &mut self,
        channel: u8,
        sample_time: kern_platform_traits::audio::AdcSampleTime,
    ) -> u16 {
        #[cfg(target_arch = "arm")]
        {
            if channel == 4 {
                board_pins::VOICE_DAC.configure_analog();
            }
            let code = adc_sample_time_code(sample_time);
            hal::adc::Adc::read_channel_raw(channel, code)
        }
        #[cfg(not(target_arch = "arm"))]
        {
            let _ = (channel, sample_time);
            2048
        }
    }

    fn read_rail_and_temp(&mut self) -> (u16, i16) {
        #[cfg(target_arch = "arm")]
        {
            let adc = hal::adc::Adc;
            let (_, vdda_mv, temp_deci_c) = adc.sample_injected_telemetry();
            (vdda_mv, temp_deci_c)
        }
        #[cfg(not(target_arch = "arm"))]
        (3300, 250)
    }

    fn start_dma_capture(
        &mut self,
        sysclk_hz: u32,
        channel: u8,
        rate_hz: u32,
        sample_time: kern_platform_traits::audio::AdcSampleTime,
    ) {
        #[cfg(target_arch = "arm")]
        {
            if channel == 4 {
                board_pins::VOICE_DAC.configure_analog();
            }
            let code = adc_sample_time_code(sample_time);
            hal::audio_dma::start_rx_dma_channel(sysclk_hz, channel, rate_hz, code);
        }
        #[cfg(not(target_arch = "arm"))]
        let _ = (sysclk_hz, channel, rate_hz, sample_time);
    }

    fn stop_dma_capture(&mut self) {
        #[cfg(target_arch = "arm")]
        hal::audio_dma::stop_rx_dma();
    }

    fn arm_watchdog(&mut self, channel: u8, low: u16, high: u16, enable: bool) {
        #[cfg(target_arch = "arm")]
        hal::adc::Adc::arm_watchdog(channel, low, high, enable);
        #[cfg(not(target_arch = "arm"))]
        let _ = (channel, low, high, enable);
    }

    fn poll_watchdog(&mut self, clear: bool) -> bool {
        #[cfg(target_arch = "arm")]
        {
            hal::adc::Adc::poll_watchdog(clear)
        }
        #[cfg(not(target_arch = "arm"))]
        {
            let _ = clear;
            false
        }
    }

    fn comparator_ctl(&mut self, id: u8, enable: bool, hyst: u8, vref_idx: u8) -> Option<bool> {
        #[cfg(target_arch = "arm")]
        {
            use hal::comp::{AnalogComparator, ComparatorHysteresis, InvertingInput};
            let h = match hyst & 0x03 {
                0 => ComparatorHysteresis::None,
                1 => ComparatorHysteresis::Low,
                2 => ComparatorHysteresis::Medium,
                _ => ComparatorHysteresis::High,
            };
            let inm = match vref_idx & 0x03 {
                0 => InvertingInput::Vref1_4,
                1 => InvertingInput::Vref1_2,
                2 => InvertingInput::Vref3_4,
                _ => InvertingInput::VrefInt,
            };
            match (id, enable) {
                (1, false) => {
                    AnalogComparator::disable_comp1();
                    Some(false)
                }
                (1, true) => {
                    AnalogComparator::enable_comp1(inm, h);
                    Some(AnalogComparator::read_comp1())
                }
                (2, false) => {
                    AnalogComparator::disable_comp2();
                    Some(false)
                }
                (2, true) => {
                    AnalogComparator::enable_comp2(inm, h);
                    Some(AnalogComparator::read_comp2())
                }
                _ => None,
            }
        }
        #[cfg(not(target_arch = "arm"))]
        {
            let _ = (id, enable, hyst, vref_idx);
            None
        }
    }

    #[inline(always)]
    fn is_ext_channel_allowed(&self, channel: u8) -> bool {
        // UV-K1/K5v3 PCB safety: PA0..PA3 = SPI2 Flash, PA5..PA7 = SPI1 LCD, PB0 = VBAT divider.
        // Only PB1 (ADC1_IN9) is an unshared external analog pin.
        channel == 9
    }

    #[inline(always)]
    fn voice_channel(&self) -> u8 {
        4
    }
}

// --- On-Chip DAC1 Dynamic Waveform & Analog Output (PA4 / DAC1 CH1 + TIM7 + DMA1_Ch7) ---

/// MCU `DAC1` baseband waveform & analog generator, fully decoupled from the RF transceiver.
///
/// Shares `PA4` / `DAC1` with [`BspVoiceAdc`]; firmware arbitrates all modes through [`DacLease`].
#[derive(Clone, Copy, Default)]
pub struct BspDacTone;

impl kern_platform_traits::audio::DacToneOut for BspDacTone {
    fn start_tone(&mut self, freq_hz: u16) {
        #[cfg(target_arch = "arm")]
        hal::audio_dma::start_dac_tone_hz(freq_hz, hal::rcc::sysclk_hz());
        #[cfg(not(target_arch = "arm"))]
        let _ = freq_hz;
    }

    fn park(&mut self) {
        #[cfg(target_arch = "arm")]
        hal::audio_dma::mute_dac_tone();
    }

    fn stop(&mut self) {
        #[cfg(target_arch = "arm")]
        hal::audio_dma::stop_dac_tone();
    }
}

impl kern_platform_traits::audio::DacOutput for BspDacTone {
    fn set_dc(&mut self, code12: u16, buffered: bool) {
        #[cfg(target_arch = "arm")]
        hal::audio_dma::start_dac_dc(code12, buffered);
        #[cfg(not(target_arch = "arm"))]
        let _ = (code12, buffered);
    }

    fn write_code(&mut self, code12: u16) {
        #[cfg(target_arch = "arm")]
        hal::audio_dma::write_dac_code(code12);
        #[cfg(not(target_arch = "arm"))]
        let _ = code12;
    }

    fn start_triangle(&mut self, freq_hz: u32, amplitude: u16, dc_offset: u16, buffered: bool) {
        #[cfg(target_arch = "arm")]
        hal::audio_dma::start_dac_hw_wave(
            false,
            freq_hz,
            hal::rcc::sysclk_hz(),
            amplitude,
            dc_offset,
            buffered,
        );
        #[cfg(not(target_arch = "arm"))]
        let _ = (freq_hz, amplitude, dc_offset, buffered);
    }

    fn start_noise(&mut self, rate_hz: u32, amplitude: u16, dc_offset: u16, buffered: bool) {
        #[cfg(target_arch = "arm")]
        hal::audio_dma::start_dac_hw_wave(
            true,
            rate_hz,
            hal::rcc::sysclk_hz(),
            amplitude,
            dc_offset,
            buffered,
        );
        #[cfg(not(target_arch = "arm"))]
        let _ = (rate_hz, amplitude, dc_offset, buffered);
    }

    fn start_wave_dma_slice(
        &mut self,
        samples: &[u16],
        sysclk_hz: u32,
        rate_hz: u32,
        buffered: bool,
    ) {
        #[cfg(target_arch = "arm")]
        hal::audio_dma::start_wave_dma_slice(samples, sysclk_hz, rate_hz, buffered);
        #[cfg(not(target_arch = "arm"))]
        let _ = (samples, sysclk_hz, rate_hz, buffered);
    }

    fn write_tx_dma_samples(&mut self, offset: usize, src: &[u16]) -> usize {
        #[cfg(target_arch = "arm")]
        {
            hal::audio_dma::write_tx_dma_samples(offset, src)
        }
        #[cfg(not(target_arch = "arm"))]
        {
            if offset >= 64 {
                0
            } else {
                src.len().min(64 - offset)
            }
        }
    }

    fn start_pcm_dma(&mut self, sysclk_hz: u32, rate_hz: u32, buffered: bool) {
        #[cfg(target_arch = "arm")]
        hal::audio_dma::start_tx_dma(sysclk_hz, rate_hz, buffered);
        #[cfg(not(target_arch = "arm"))]
        let _ = (sysclk_hz, rate_hz, buffered);
    }

    fn retune_rate(&mut self, sysclk_hz: u32, freq_hz: u32, amplitude: u16, dc_offset: u16) {
        #[cfg(target_arch = "arm")]
        {
            let _ = (amplitude, dc_offset);
            hal::audio_dma::retune_dac_trgo(sysclk_hz, freq_hz, dc_offset);
        }
        #[cfg(not(target_arch = "arm"))]
        let _ = (sysclk_hz, freq_hz, amplitude, dc_offset);
    }

    fn read_code(&self) -> u16 {
        #[cfg(target_arch = "arm")]
        {
            hal::audio_dma::read_dac_dor()
        }
        #[cfg(not(target_arch = "arm"))]
        2048
    }

    #[inline(always)]
    fn hw_caps(&self) -> u32 {
        // abi::dac_hw_cap::PY32F071_DEFAULT
        (1 << 0)
            | (1 << 1)
            | (1 << 2)
            | (1 << 3)
            | (1 << 4)
            | (1 << 5)
            | (1 << 6)
            | (1 << 7)
            | (1 << 8)
    }
}
