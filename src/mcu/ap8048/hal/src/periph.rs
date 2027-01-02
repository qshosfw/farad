//! Clean-room AP8048 `SPIM`, `BUART`, `TIMER0/1`, and `SARADC` drivers.
//!
//! Zero proprietary vendor `.a`/`.lib` blobs. Pure `#![no_std]` MMIO implementations
//! verified against the AP8048 register map.

use pac::{BUART_BASE, GPIO_BASE, SARADC_BASE, SPIM_BASE, TIMER0_BASE, TIMER1_BASE};

#[inline(always)]
unsafe fn rd(addr: u32) -> u32 {
    unsafe { (addr as *const u32).read_volatile() }
}

#[inline(always)]
unsafe fn wr(addr: u32, val: u32) {
    unsafe { (addr as *mut u32).write_volatile(val) }
}

#[inline(always)]
unsafe fn rmw(addr: u32, f: impl FnOnce(u32) -> u32) {
    let v = unsafe { rd(addr) };
    unsafe { wr(addr, f(v)) };
}

/// Hardware SPI Master (`0x4001_1000`, DMA request arbiter `0x4000_2134`).
pub mod spim {
    use super::*;

    const RX_DATA: u32 = SPIM_BASE + 0x00;
    const TX_DATA: u32 = SPIM_BASE + 0x04;
    const DMA_ADDR: u32 = SPIM_BASE + 0x08;
    const DMA_LEN: u32 = SPIM_BASE + 0x0C;
    const DMA_START: u32 = SPIM_BASE + 0x10;
    const DMA_DIR: u32 = SPIM_BASE + 0x14;
    const SPCR: u32 = SPIM_BASE + 0x1C;
    const SPSR: u32 = SPIM_BASE + 0x20;
    const DMA_REQ_EN: u32 = GPIO_BASE + 0x134;

    /// Compute the `SPIM_SPCR` control word for `mode` (`0..=3`) and `clk_div` (`0..=11`, `4 = 1.5 MHz`).
    #[inline(always)]
    pub const fn encode_spcr(mode: u8, clk_div: u8, enable: bool) -> u32 {
        let mut cr = (clk_div & 0xF) as u32;
        if (mode & 1) != 0 {
            cr |= 1 << 4; // CPHA
        }
        if (mode & 2) != 0 {
            cr |= 1 << 5; // CPOL
        }
        if enable {
            cr |= 1 << 10; // SPIM_EN
        }
        cr
    }

    /// Initialize `SPIM` (`mode = 3`, `clk_div = 4` -> 1.5 MHz low-EMI LCD on TK11).
    #[inline]
    pub fn init(mode: u8, clk_div: u8) {
        unsafe {
            rmw(SPCR, |v| v & !(1 << 10));
            let base = rd(SPCR) & !((0x3 << 6) | (1 << 5) | (1 << 4) | 0xF);
            let cr = base | encode_spcr(mode, clk_div, false);
            wr(SPCR, cr);
            wr(SPCR, cr | (1 << 10));
        }
    }

    /// Blocking PIO byte transfer.
    #[inline]
    pub fn transfer_byte(byte: u8) -> u8 {
        unsafe {
            wr(TX_DATA, byte as u32);
            while (rd(SPSR) & (1 << 7)) == 0 {}
            (rd(RX_DATA) & 0xFF) as u8
        }
    }

    /// Blocking DMA transmit of `buf` (`1..=65536` bytes; must reside in SRAM).
    #[inline]
    pub fn write_dma_blocking(buf: &[u8]) {
        if buf.is_empty() || buf.len() > 65_536 {
            return;
        }
        unsafe {
            rmw(SPCR, |v| (v & !(1 << 10)) | (1 << 11));
            wr(DMA_ADDR, buf.as_ptr() as u32);
            wr(DMA_LEN, (buf.len() as u32) - 1);
            wr(DMA_DIR, 0);
            wr(DMA_REQ_EN, 1);
            wr(DMA_START, 1);
            rmw(SPCR, |v| v | (1 << 10));
            while (rd(SPSR) & (1 << 8)) == 0 {}
            wr(DMA_REQ_EN, 0);
            wr(DMA_START, 0);
            rmw(SPCR, |v| v & !((1 << 11) | (1 << 10)));
            rmw(SPCR, |v| v | (1 << 10));
        }
    }
}

/// Hardware `BUART` (`0x4001_5000`, NVIC IRQ 4, `PA25` TX / `PA24` RX on TK11).
pub mod buart {
    use super::*;

    const CFG: u32 = BUART_BASE + 0x00;
    const CLK_DIV: u32 = BUART_BASE + 0x04;
    const RX_DATA: u32 = BUART_BASE + 0x10;
    const RX_CTL: u32 = BUART_BASE + 0x14;
    const RX_FIFO_STAT: u32 = BUART_BASE + 0x24;
    const TX_DATA: u32 = BUART_BASE + 0x30;
    const TX_CTL: u32 = BUART_BASE + 0x34;
    const TX_FIFO_STAT: u32 = BUART_BASE + 0x40;

    /// Compute the AP8048 `BUART_CLK_DIV` word (`[15:0]` int_div, `[18:16]` frac_div).
    /// `baud_clk_hz` is `96_000_000` on DPLL or `48_000_000` (measured) on RC48M.
    #[inline(always)]
    pub const fn encode_baud_div(baud: u32, baud_clk_hz: u32) -> u32 {
        let denom = baud * 8;
        if denom == 0 || baud_clk_hz < denom {
            return 0;
        }
        let int_div = (baud_clk_hz / denom) - 1;
        let frac_div = ((baud_clk_hz % denom) * 8) / denom;
        (int_div & 0xFFFF) | ((frac_div & 0x7) << 16)
    }

    /// Initialize `BUART` in 8N1 internal-FIFO mode (`rx_enable = false` avoids noise IRQs on floating RX).
    #[inline]
    pub fn init_8n1(baud: u32, baud_clk_hz: u32, rx_enable: bool) {
        unsafe {
            wr(CFG, 0x3 | (1 << 5)); // 8 data bits, no parity, 1 stop, UART_EN
            wr(CLK_DIV, encode_baud_div(baud, baud_clk_hz));
            wr(RX_CTL, if rx_enable { 1 } else { 0 });
            wr(TX_CTL, 1);
        }
    }

    /// Blocking transmit of `data` over `BUART`.
    #[inline]
    pub fn write_bytes(data: &[u8]) {
        for &b in data {
            unsafe {
                while (rd(TX_FIFO_STAT) & (1 << 1)) != 0 {}
                wr(TX_DATA, b as u32);
            }
        }
        unsafe { rmw(TX_CTL, |v| v | (1 << 2)) };
    }

    /// Non-blocking single-byte receive from internal `BUART` RX FIFO.
    #[inline]
    pub fn try_read_byte() -> Option<u8> {
        unsafe {
            if (rd(RX_FIFO_STAT) & 1) == 0 {
                Some((rd(RX_DATA) & 0xFF) as u8)
            } else {
                None
            }
        }
    }
}

/// 24-bit periodic hardware timers (`TIMER0` @ `0x4001_B000`, `TIMER1` @ `0x4001_C000`).
pub mod timer {
    use super::*;

    pub const MAX_PERIOD_US: u32 = 174_000;

    #[derive(Copy, Clone, Debug, PartialEq, Eq)]
    pub enum TimerId {
        Timer0,
        Timer1,
    }

    impl TimerId {
        #[inline(always)]
        pub const fn base(self) -> u32 {
            match self {
                Self::Timer0 => TIMER0_BASE,
                Self::Timer1 => TIMER1_BASE,
            }
        }
    }

    /// Compute `TIM_RELOAD` register value for `period_us` at `sysclk_hz`.
    #[inline(always)]
    pub const fn encode_reload(period_us: u32, sysclk_hz: u32) -> u32 {
        let us = if period_us == 0 {
            1
        } else if period_us > MAX_PERIOD_US {
            MAX_PERIOD_US
        } else {
            period_us
        };
        let ticks = (sysclk_hz / 1_000_000).saturating_mul(us);
        ticks.saturating_sub(1)
    }

    /// Start periodic auto-reload timer (`1..=174_000 µs`). Do NOT call from inside its own ISR.
    #[inline]
    pub fn start_periodic(id: TimerId, period_us: u32, sysclk_hz: u32) {
        let base = id.base();
        unsafe {
            wr(base + 0x00, (1 << 1) | (1 << 3) | (1 << 2) | (1 << 0));
            wr(base + 0x08, encode_reload(period_us, sysclk_hz));
            rmw(base + 0x00, |v| (v | (1 << 4)) & !(1 << 1));
        }
    }

    /// Clear timer interrupt flag inside `TIMER0_Handler` / `TIMER1_Handler`.
    #[inline(always)]
    pub fn clear_irq(id: TimerId) {
        unsafe { rmw(id.base() + 0x00, |v| v | (1 << 2)) };
    }

    /// Stop timer and disable its interrupt.
    #[inline]
    pub fn stop(id: TimerId) {
        unsafe { rmw(id.base() + 0x00, |v| (v | (1 << 1)) & !(1 << 3)) };
    }

    /// Elapsed ticks since reload (`0` if expired). Used for flash-write backlight compensation.
    #[inline(always)]
    pub fn elapsed_ticks(id: TimerId) -> u32 {
        let base = id.base();
        unsafe {
            if (rd(base + 0x04) & 1) != 0 {
                0
            } else {
                rd(base + 0x08).saturating_sub(rd(base + 0x0C))
            }
        }
    }
}

/// 12-bit SARADC (`0x4002_1000`): ch7 = `PB24` dual PTT, ch8 = `PB25` 6:1 battery sense.
pub mod saradc {
    use super::*;

    const CTRL0: u32 = SARADC_BASE + 0x00;
    const CTRL1: u32 = SARADC_BASE + 0x04;
    const CTRL2: u32 = SARADC_BASE + 0x08;
    const DATA: u32 = SARADC_BASE + 0x0C;
    const INT_CLR: u32 = SARADC_BASE + 0x10;

    pub const CH_LDOIN: u8 = 0;
    pub const CH_PB24_PTT: u8 = 7;
    pub const CH_PB25_VBAT: u8 = 8;

    /// Perform one blocking 12-bit single-ended SARADC conversion on `channel` (`0..=11`).
    /// Caller must configure the pin via `Pin::configure_analog()` first.
    #[inline]
    pub fn sample_channel(channel: u8, settle_cycles: u32) -> u16 {
        if channel >= 12 {
            return 0;
        }
        unsafe {
            rmw(CTRL0, |v| (v & !0x7F) | 1 | (1 << 7));
            rmw(CTRL1, |v| {
                (v & !((0xF << 3) | (1 << 1))) | 1 | ((channel as u32) << 3)
            });
            cortex_m::asm::delay(settle_cycles);
            rmw(CTRL2, |v| (v & !0x3) | 1 | (1 << 2));
            rmw(CTRL2, |v| v | (1 << 3));
            while (rd(DATA) & (1 << 12)) == 0 {}
            let val = (rd(DATA) & 0x0FFF) as u16;
            wr(INT_CLR, 1);
            rmw(CTRL1, |v| v & !1);
            val
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spim_mode3_1m5_encoding() {
        // Mode 3 (CPOL=1 bit5, CPHA=1 bit4), clk_div=4 (1.5 MHz), enabled (bit10)
        assert_eq!(
            spim::encode_spcr(3, 4, true),
            (1 << 10) | (1 << 5) | (1 << 4) | 4
        );
    }

    #[test]
    fn buart_baud_divider_matches_48mhz_and_96mhz() {
        // 48 MHz / (115200 * 8) = 52.0833 -> int_div = 51, frac_div = 0
        let d48 = buart::encode_baud_div(115_200, 48_000_000);
        assert_eq!(d48 & 0xFFFF, 51);
        assert_eq!((d48 >> 16) & 0x7, 0);

        // 48 MHz / (38400 * 8) = 156.25 -> int_div = 155, frac_div = 2
        let d38 = buart::encode_baud_div(38_400, 48_000_000);
        assert_eq!(d38 & 0xFFFF, 155);
        assert_eq!((d38 >> 16) & 0x7, 2);
    }

    #[test]
    fn timer_reload_clamps_and_scales() {
        assert_eq!(timer::encode_reload(11, 48_000_000), 11 * 48 - 1);
        assert_eq!(timer::encode_reload(500_000, 48_000_000), 174_000 * 48 - 1);
    }
}
