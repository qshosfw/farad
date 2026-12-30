//! AP8048 NVIC interrupt table (16 peripheral IRQs).

/// Number of priority bits implemented by the AP8048 Cortex-M3 NVIC.
pub const NVIC_PRIO_BITS: u8 = 3;

#[allow(non_camel_case_types)]
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Interrupt {
    GPIO = 0,
    RTC = 1,
    IR = 2,
    FUART = 3,
    BUART = 4,
    PWC = 5,
    TIMER0 = 6,
    USB = 7,
    DMA_CH0 = 8,
    DMA_CH1 = 9,
    DECODER = 10,
    SPIS = 11,
    SD = 12,
    SPIM = 13,
    TIMER1 = 14,
    WATCHDOG = 15,
}

unsafe impl cortex_m::interrupt::InterruptNumber for Interrupt {
    #[inline(always)]
    fn number(self) -> u16 {
        self as u16
    }
}
