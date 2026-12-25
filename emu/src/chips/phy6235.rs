//! PHY6235SC BLE 5.4 RISC-V Coprocessor (`U800` on UV-K10 Pro over `USART3`, `PB10`/`PB11`).
//!
//! Emulates boot readiness (`BLE CHIP RDY`), basic AT / link-status responses, and byte
//! queues for bidirectional host/firmware testing without requiring physical BLE silicon.

use std::collections::VecDeque;

#[derive(Clone, Debug)]
pub struct Phy6235Ble {
    pub powered: bool,
    pub connected: bool,
    pub tx_fifo: VecDeque<u8>,
    pub rx_fifo: VecDeque<u8>,
    line_buf: String,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

impl Phy6235Ble {
    pub fn new() -> Self {
        Self {
            powered: false,
            connected: false,
            tx_fifo: VecDeque::with_capacity(256),
            rx_fifo: VecDeque::with_capacity(256),
            line_buf: String::new(),
            rx_bytes: 0,
            tx_bytes: 0,
        }
    }

    pub fn set_powered(&mut self, on: bool) {
        if on && !self.powered {
            self.powered = true;
            for &b in b"BLE CHIP RDY\r\n" {
                self.rx_fifo.push_back(b);
            }
        } else if !on {
            self.powered = false;
            self.connected = false;
            self.line_buf.clear();
        }
    }

    /// Receive a byte transmitted by MCU `USART3_TX` (`PB10`).
    pub fn push_from_mcu(&mut self, b: u8) {
        if !self.powered {
            return;
        }
        self.rx_bytes = self.rx_bytes.saturating_add(1);
        if b == b'\n' || b == b'\r' {
            let cmd = self.line_buf.trim().to_ascii_uppercase();
            self.line_buf.clear();
            if cmd == "AT" {
                self.enqueue_reply(b"OK\r\n");
            } else if cmd == "AT+VER?" {
                self.enqueue_reply(b"+VER:PHY6235SC-EMU-1.0\r\nOK\r\n");
            } else if cmd == "AT+STAT?" {
                let s: &[u8] = if self.connected {
                    b"+STAT:CONNECTED\r\nOK\r\n"
                } else {
                    b"+STAT:ADVERTISING\r\nOK\r\n"
                };
                self.enqueue_reply(s);
            } else if !cmd.is_empty() {
                self.tx_fifo.extend(cmd.as_bytes());
                self.tx_fifo.push_back(b'\n');
            }
        } else if self.line_buf.len() < 128 && b.is_ascii() {
            self.line_buf.push(b as char);
        } else {
            self.tx_fifo.push_back(b);
        }
    }

    fn enqueue_reply(&mut self, s: &[u8]) {
        for &b in s {
            if self.rx_fifo.len() < 512 {
                self.rx_fifo.push_back(b);
            }
        }
    }

    /// Pop a byte ready for MCU `USART3_RX` (`PB11`).
    pub fn pop_to_mcu(&mut self) -> Option<u8> {
        if !self.powered {
            return None;
        }
        let b = self.rx_fifo.pop_front()?;
        self.tx_bytes = self.tx_bytes.saturating_add(1);
        Some(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drain(ble: &mut Phy6235Ble) -> String {
        let mut s = String::new();
        while let Some(b) = ble.pop_to_mcu() {
            s.push(b as char);
        }
        s
    }

    #[test]
    fn phy6235_power_ready_and_at_commands() {
        let mut ble = Phy6235Ble::new();
        assert_eq!(ble.pop_to_mcu(), None);
        ble.set_powered(true);
        assert!(drain(&mut ble).contains("BLE CHIP RDY"));

        for &b in b"AT+VER?\r\n" {
            ble.push_from_mcu(b);
        }
        assert!(drain(&mut ble).contains("+VER:PHY6235SC-EMU-1.0"));

        ble.connected = true;
        for &b in b"AT+STAT?\r\n" {
            ble.push_from_mcu(b);
        }
        assert!(drain(&mut ble).contains("+STAT:CONNECTED"));
    }
}
