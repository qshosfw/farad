//! Atomic bit-band GPIO driver for MVSilicon AP8048 (Banks A, B, C).

use pac::gpio as reg;

/// AP8048 GPIO bank identifier.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Port {
    A = 0,
    B = 1,
    C = 2,
}

impl Port {
    /// Base MMIO address of this GPIO bank.
    #[inline(always)]
    pub const fn base(self) -> u32 {
        match self {
            Self::A => reg::GPIOA_BASE,
            Self::B => reg::GPIOB_BASE,
            Self::C => reg::GPIOC_BASE,
        }
    }
}

/// Pull resistor / analog input configuration (`{PU, PD}` encoding in AP8048).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Pull {
    /// `{PU=0, PD=0}`: internal pull-up enabled.
    Up,
    /// `{PU=0, PD=1}`: high-Z analog input (AIN).
    Analog,
    /// `{PU=1, PD=0}`: floating digital input (no pull).
    None,
    /// `{PU=1, PD=1}`: internal pull-down enabled.
    Down,
}

/// Digital output drive strength (`OUTDS` bit).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DriveStrength {
    /// 8 mA low-EMI drive (recommended for SPI/LCD near RF front-end).
    Low8mA,
    /// 24 mA high drive.
    High24mA,
}

/// Lightweight, `Copy` handle to a single AP8048 GPIO pin.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub port: Port,
    pub bit: u8,
}

impl Pin {
    /// Construct a compile-time pin handle.
    #[inline(always)]
    pub const fn new(port: Port, bit: u8) -> Self {
        debug_assert!(bit < 32);
        Self { port, bit }
    }

    /// Peripheral bit-band alias address for a register offset in this pin's bank.
    #[inline(always)]
    pub const fn bitband_addr(self, reg_offset: u32) -> u32 {
        pac::bitband_periph_addr(self.port.base() + reg_offset, self.bit)
    }

    /// Atomically drive the pin output HIGH via Cortex-M3 bit-band alias.
    #[inline(always)]
    pub fn set_high(self) {
        let addr = self.bitband_addr(reg::OUT_OFFSET) as *mut u32;
        unsafe { addr.write_volatile(1) };
    }

    /// Atomically drive the pin output LOW via Cortex-M3 bit-band alias.
    #[inline(always)]
    pub fn set_low(self) {
        let addr = self.bitband_addr(reg::OUT_OFFSET) as *mut u32;
        unsafe { addr.write_volatile(0) };
    }

    /// Read the live digital input state of this pin.
    #[inline(always)]
    pub fn is_high(self) -> bool {
        let addr = (self.port.base() + reg::IN_OFFSET) as *const u32;
        ((unsafe { addr.read_volatile() } >> self.bit) & 1) != 0
    }

    /// Returns `true` when the pin input reads logic low.
    #[inline(always)]
    pub fn is_low(self) -> bool {
        !self.is_high()
    }

    /// Configure `{PU, PD}` bits via atomic bit-band stores.
    #[inline(always)]
    pub fn set_pull(self, pull: Pull) {
        let (pu, pd) = match pull {
            Pull::Up => (0u32, 0u32),
            Pull::Analog => (0u32, 1u32),
            Pull::None => (1u32, 0u32),
            Pull::Down => (1u32, 1u32),
        };
        unsafe {
            (self.bitband_addr(reg::PU_OFFSET) as *mut u32).write_volatile(pu);
            (self.bitband_addr(reg::PD_OFFSET) as *mut u32).write_volatile(pd);
        }
    }

    /// Configure this pin as a push-pull digital output with specified drive strength.
    #[inline(always)]
    pub fn configure_output(self, drive: DriveStrength) {
        let ds_val = match drive {
            DriveStrength::Low8mA => 0u32,
            DriveStrength::High24mA => 1u32,
        };
        unsafe {
            (self.bitband_addr(reg::IE_OFFSET) as *mut u32).write_volatile(0);
            (self.bitband_addr(reg::OUTDS_OFFSET) as *mut u32).write_volatile(ds_val);
            (self.bitband_addr(reg::OE_OFFSET) as *mut u32).write_volatile(1);
        }
    }

    /// Configure this pin as a digital input with the requested pull mode.
    #[inline(always)]
    pub fn configure_input(self, pull: Pull) {
        unsafe {
            (self.bitband_addr(reg::OE_OFFSET) as *mut u32).write_volatile(0);
        }
        self.set_pull(pull);
        unsafe {
            (self.bitband_addr(reg::IE_OFFSET) as *mut u32).write_volatile(1);
        }
    }

    /// Configure this pin as high-Z analog input (`IE=0, OE=0, PU=0, PD=1`).
    #[inline(always)]
    pub fn configure_analog(self) {
        unsafe {
            (self.bitband_addr(reg::OE_OFFSET) as *mut u32).write_volatile(0);
            (self.bitband_addr(reg::IE_OFFSET) as *mut u32).write_volatile(0);
        }
        self.set_pull(Pull::Analog);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_bitband_addresses_match_hardware() {
        let lcd_led = Pin::new(Port::A, 12);
        assert_eq!(lcd_led.bitband_addr(reg::OUT_OFFSET), 0x4204_00B0);

        let bk_sda = Pin::new(Port::B, 4);
        assert_eq!(bk_sda.bitband_addr(reg::OUT_OFFSET), 0x4204_0590);
        assert_eq!(bk_sda.bitband_addr(reg::IE_OFFSET), 0x4204_0610);
        assert_eq!(bk_sda.bitband_addr(reg::OE_OFFSET), 0x4204_0690);
    }
}
