//! Hardware-enforced TK11 TX & Dual-PTT safety interlocks.
//!
//! 1. [`PttSerialGuard`]: Classifies the shared `PB24` ADC ch7 dual-PTT divider
//!    (`PTT2 < 670`, `PTT1 670..2600`, `Released >= 2600`) while rejecting false
//!    PTT triggers caused by `PA24` serial traffic (6 s config session guard,
//!    200 ms guard on 2-byte/40 ms non-zero bursts, plus physical release latch).
//! 2. [`Tk11TxGate`]: Revokes TX permission whenever `U200` (`RX1`) is active as
//!    an HF or 600 MHz converter local oscillator (because `U201` `RX0`'s 150 MHz IF
//!    falls inside the calibrated 2m TX band!) and scrubs `REG_30<3>`, `REG_33<5>`,
//!    and `REG_36<15:6>` on any unauthorized register write.

use crate::rx0_gpio;
use kern_platform_traits::radio::RfConversion;

/// Verified `PB24` (ADC ch7) thresholds for TK11 dual PTT.
pub const PTT2_ADC_MAX: u16 = 670;
pub const PTT1_ADC_MAX: u16 = 2_600;

/// Serial-to-PTT guard durations (milliseconds).
pub const SERIAL_CONFIG_GUARD_MS: u32 = 6_000;
pub const SERIAL_BURST_WINDOW_MS: u32 = 40;
pub const SERIAL_BURST_GUARD_MS: u32 = 200;

/// Physical state of the TK11's two independent PTT buttons (`PTT1` -> VFO A, `PTT2` -> VFO B).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PttState {
    Released,
    Ptt1VfoA,
    Ptt2VfoB,
}

impl PttState {
    /// Classify a 12-bit `PB24` SARADC sample (`0..=4095`).
    #[inline(always)]
    pub const fn from_adc(raw: u16) -> Self {
        if raw < PTT2_ADC_MAX {
            Self::Ptt2VfoB
        } else if raw < PTT1_ADC_MAX {
            Self::Ptt1VfoA
        } else {
            Self::Released
        }
    }
}

/// Stateful guard preventing serial RX activity on `PA24` from keying TX via `PB24`.
#[derive(Copy, Clone, Debug, Default)]
pub struct PttSerialGuard {
    config_block_until_ms: u32,
    burst_block_until_ms: u32,
    last_rx_byte_ms: u32,
    last_rx_byte: u8,
    has_prev_byte: bool,
    wait_release: bool,
}

impl PttSerialGuard {
    pub const fn new() -> Self {
        Self {
            config_block_until_ms: 0,
            burst_block_until_ms: 0,
            last_rx_byte_ms: 0,
            last_rx_byte: 0,
            has_prev_byte: false,
            wait_release: false,
        }
    }

    /// Record a valid RigWire / CHIRP serial configuration command at `now_ms`.
    pub fn on_serial_config(&mut self, now_ms: u32) {
        self.config_block_until_ms = now_ms.wrapping_add(SERIAL_CONFIG_GUARD_MS);
        self.wait_release = true;
    }

    /// Record a raw byte received on `PA24` (`BUART RX`).
    ///
    /// A lone `0x00` break can accompany a real PTT press, so only a 2-byte burst
    /// within 40 ms containing at least one non-zero byte arms the 200 ms guard.
    pub fn on_uart_rx_byte(&mut self, byte: u8, now_ms: u32) {
        if self.has_prev_byte
            && now_ms.wrapping_sub(self.last_rx_byte_ms) <= SERIAL_BURST_WINDOW_MS
            && (byte != 0 || self.last_rx_byte != 0)
        {
            self.burst_block_until_ms = now_ms.wrapping_add(SERIAL_BURST_GUARD_MS);
            self.wait_release = true;
        }
        self.last_rx_byte = byte;
        self.last_rx_byte_ms = now_ms;
        self.has_prev_byte = true;
    }

    /// Returns `true` while any serial collision guard window is active.
    #[inline]
    pub fn is_blocked(&self, now_ms: u32) -> bool {
        let cfg_active = (self.config_block_until_ms.wrapping_sub(now_ms) as i32) > 0;
        let burst_active = (self.burst_block_until_ms.wrapping_sub(now_ms) as i32) > 0;
        cfg_active || burst_active
    }

    /// Filter a live `PB24` ADC sample through the serial collision guard and release latch.
    pub fn sample(&mut self, adc_raw: u16, now_ms: u32) -> PttState {
        let raw_state = PttState::from_adc(adc_raw);
        if self.is_blocked(now_ms) {
            if raw_state != PttState::Released {
                self.wait_release = true;
            }
            return PttState::Released;
        }
        if self.wait_release {
            if raw_state == PttState::Released {
                self.wait_release = false;
            }
            return PttState::Released;
        }
        raw_state
    }
}

/// Last-line-of-defense TX gate for `U201` (`BK4829`).
#[derive(Copy, Clone, Debug, Default)]
pub struct Tk11TxGate {
    tx_granted: bool,
    converter_active: bool,
    max_bias: u8,
    max_gain: u8,
}

impl Tk11TxGate {
    pub const fn new() -> Self {
        Self {
            tx_granted: false,
            converter_active: false,
            max_bias: 0,
            max_gain: 0,
        }
    }

    /// Update converter state. Entering HF or 600 MHz conversion immediately revokes TX.
    pub fn set_conversion(&mut self, conv: RfConversion) {
        self.converter_active = !matches!(conv, RfConversion::Direct);
        if self.converter_active {
            self.tx_granted = false;
        }
    }

    /// Grant or revoke TX permission with the calibrated factory `(max_bias, max_gain)` ceiling.
    pub fn set_tx_grant(&mut self, granted: bool, max_bias: u8, max_gain: u8) {
        if granted && !self.converter_active && max_bias > 0 && max_gain <= 0x3F {
            self.tx_granted = true;
            self.max_bias = max_bias;
            self.max_gain = max_gain;
        } else {
            self.tx_granted = false;
            self.max_bias = 0;
            self.max_gain = 0;
        }
    }

    #[inline(always)]
    pub const fn can_transmit(&self) -> bool {
        self.tx_granted && !self.converter_active && self.max_bias > 0
    }

    /// Sanitize a `U201` (`BK4829`) register write before it hits the SPI bus.
    ///
    /// - When `!can_transmit()`: strips `REG_30<3>` (`PA_GAIN`), `REG_33<5>` (`5T_EN`),
    ///   and `REG_36<15:6>` (PA bias & enable).
    /// - When `can_transmit()`: clamps `REG_36` bias and gain to factory calibration ceilings.
    pub const fn sanitize_rx0_write(&self, reg: u8, val: u16) -> u16 {
        if !self.can_transmit() {
            match reg {
                0x30 => val & !(1 << 3),
                0x33 => val & !rx0_gpio::TX_5T_EN,
                0x36 => val & 0x003F,
                _ => val,
            }
        } else if reg == 0x36 {
            let raw_bias = (val >> 8) as u8;
            let raw_gain = (val & 0x3F) as u8;
            let bias = if raw_bias < self.max_bias {
                raw_bias
            } else {
                self.max_bias
            };
            let gain = if raw_gain < self.max_gain {
                raw_gain
            } else {
                self.max_gain
            };
            (val & 0x00C0) | ((bias as u16) << 8) | (gain as u16)
        } else {
            val
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kern_platform_traits::radio::ChainId;

    #[test]
    fn ptt_serial_guard_blocks_bursts_and_requires_release() {
        let mut g = PttSerialGuard::new();
        assert_eq!(g.sample(1340, 100), PttState::Ptt1VfoA);
        assert_eq!(g.sample(15, 110), PttState::Ptt2VfoB);
        assert_eq!(g.sample(3900, 120), PttState::Released);

        // A lone 0x00 break does NOT block real PTT.
        g.on_uart_rx_byte(0x00, 200);
        assert_eq!(g.sample(1340, 205), PttState::Ptt1VfoA);

        // A 2-byte burst within 40 ms with a non-zero byte blocks for 200 ms.
        g.on_uart_rx_byte(0xAB, 210);
        assert_eq!(g.sample(1340, 215), PttState::Released);
        // Even after 200 ms expires, held PTT stays blocked until physically released.
        assert_eq!(g.sample(1340, 500), PttState::Released);
        assert_eq!(g.sample(3900, 510), PttState::Released);
        assert_eq!(g.sample(1340, 520), PttState::Ptt1VfoA);
    }

    #[test]
    fn tx_gate_revokes_on_converter_and_scrubs_registers() {
        let mut gate = Tk11TxGate::new();
        gate.set_tx_grant(true, 160, 0x3F);
        assert!(gate.can_transmit());
        // Clamps excessive bias/gain.
        assert_eq!(gate.sanitize_rx0_write(0x36, 0xFFBF), 0xA0BF);

        // Switching to 600 MHz downconverter revokes TX immediately!
        gate.set_conversion(RfConversion::DownconvertIf {
            lo_hz: 450_000_000,
            lo_chain: ChainId(1),
        });
        assert!(!gate.can_transmit());
        assert_eq!(gate.sanitize_rx0_write(0x30, 0xC1FE), 0xC1F6);
        assert_eq!(gate.sanitize_rx0_write(0x33, 0x8024), 0x8004);
        assert_eq!(gate.sanitize_rx0_write(0x36, 0xA0BF), 0x003F);
    }
}
