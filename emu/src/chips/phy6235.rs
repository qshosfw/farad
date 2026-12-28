//! PHY6235SC BLE 5.4 RISC-V Coprocessor (`U800` on UV-K10 Pro over `USART3`, `PB10`/`PB11`).
//!
//! Full silicon & protocol emulation supporting:
//! - Stock Quansheng PHY6235SC binary framing (`0xAB 0xCD ... CRC16-X.25 ... 0xDC 0xBA`):
//!   - `0x0320` (`MSG_STARTUP_IND`): `version[16] + ble_mac[6]`
//!   - `0x0321` (`MSG_CONN_REQ`): `device_name[20]` -> updates advertising name & replies `0x0322`
//!   - `0x0322` (`MSG_CONN_RSP`): `status: u8`
//!   - `0x0323` (`MSG_BLE_CONN_IND`): `conn_flag: u8` (central connect / disconnect)
//!   - `0x0324` (`MSG_GATT_DATA`): GATT `0xFFF2`/`0xFFF3` payload bridge
//! - Enhanced `Farad-BT` (`FARAD-BT-2.0.0`) coprocessor mode unlocking `Full Radio`,
//!   `Audio Stream`, unthrottled MTU (`247 B`), and `2.4 GHz` `8 us` RSSI sweep (`2400..2483 MHz`).
//! - `5833FF01` PhyPlus wireless OTA flow (`5833FF02` cmd / `5833FF04` data -> upgrades Stock to `Farad-BT`).
//! - `P08 = HIGH` 80 KB ROM UART bootloader (`cmd>>:`).
//! - Stock safe-pacing timing monitor (`80 ms` RX quiet / `70 ms` TX gap) + CRC/framing fault counters.
//! - Backwards-compatible ASCII `BLE CHIP RDY` banner and `AT`/`AT+VER?`/`AT+STAT?`/`AT+NAME?` replies.

use std::collections::VecDeque;

pub const MSG_STARTUP_IND: u16 = 0x0320;
pub const MSG_CONN_REQ: u16 = 0x0321;
pub const MSG_CONN_RSP: u16 = 0x0322;
pub const MSG_BLE_CONN_IND: u16 = 0x0323;
pub const MSG_GATT_DATA: u16 = 0x0324;

pub const GATT_UUID_WRITE: u16 = 0xFFF2;
pub const GATT_UUID_OTA_CMD: u16 = 0xFF02;
pub const GATT_UUID_OTA_DATA: u16 = 0xFF04;

/// Active firmware image running inside the emulated `PHY6235SC` RISC-V core.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BleFirmwareMode {
    /// Factory Quansheng K10 Pro BLE firmware (`PHY6235SC-1.0.4`).
    StockOem,
    /// Volatile SRAM hook/applet loaded via `UXTDWU` + `uartbin` (`FARAD-RAM-1.0`, zero Flash writes).
    RamHook,
    /// Native enhanced `Farad-BT` coprocessor firmware (`FARAD-BT-2.0.0`).
    FaradBt,
    /// 80 KB mask ROM UART loader (`UXTDWU` or `P08 = HIGH`, `cmd>>:`).
    RomBootloader,
}

impl BleFirmwareMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "stock" | "oem" | "stock_oem" | "phy6235" => Some(Self::StockOem),
            "ram" | "ram_hook" | "hook" | "applet" => Some(Self::RamHook),
            "farad" | "farad_bt" | "farad-bt" | "enhanced" => Some(Self::FaradBt),
            "rom" | "boot" | "bootloader" => Some(Self::RomBootloader),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::StockOem => "stock",
            Self::RamHook => "ram_hook",
            Self::FaradBt => "farad_bt",
            Self::RomBootloader => "rom_boot",
        }
    }

    pub fn version_bytes(self) -> [u8; 16] {
        let mut out = [0u8; 16];
        let src: &[u8] = match self {
            Self::StockOem => b"PHY6235SC-1.0.4",
            Self::RamHook => b"CPRC-1.0",
            Self::FaradBt => b"CPRC-2.0",
            Self::RomBootloader => b"PHY-ROM-80K",
        };
        let n = src.len().min(16);
        out[..n].copy_from_slice(&src[..n]);
        out
    }

    pub fn default_mac(self) -> [u8; 6] {
        match self {
            Self::StockOem | Self::RamHook => [0xD4, 0xCA, 0x6E, 0x10, 0x20, 0x35],
            Self::FaradBt => [0xFA, 0xAD, 0x62, 0x35, 0x02, 0x00],
            Self::RomBootloader => [0x00, 0x00, 0x62, 0x35, 0x00, 0x00],
        }
    }
}

/// CRC-16/X.25 matching `packages/sys/bluetooth/src/page_ble.rs` (`poly = 0x8408`, init `0xFFFF`, final `!crc`).
pub fn crc16_x25(data: &[u8]) -> u16 {
    let mut crc = 0xFFFFu16;
    for &byte in data {
        crc ^= byte as u16;
        for _ in 0..8 {
            crc = if (crc & 1) != 0 {
                (crc >> 1) ^ 0x8408
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Build a framed Quansheng PHY6235SC packet:
/// `[0xAB, 0xCD, blen_lo, blen_hi, mtype_lo, mtype_hi, mlen_lo, mlen_hi, payload..., crc_lo, crc_hi, 0xDC, 0xBA]`
pub fn encode_frame(mtype: u16, payload: &[u8]) -> Vec<u8> {
    let blen = (4 + payload.len()) as u16;
    let mlen = payload.len() as u16;
    let mut frame = Vec::with_capacity(12 + payload.len());
    frame.push(0xAB);
    frame.push(0xCD);
    frame.extend_from_slice(&blen.to_le_bytes());
    frame.extend_from_slice(&mtype.to_le_bytes());
    frame.extend_from_slice(&mlen.to_le_bytes());
    frame.extend_from_slice(payload);
    let crc = crc16_x25(&frame[4..]);
    frame.extend_from_slice(&crc.to_le_bytes());
    frame.push(0xDC);
    frame.push(0xBA);
    frame
}

/// Emulated nearby BLE peripheral visible to BLE Central (`CprcClass::PeriphHub`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VirtualBlePeer {
    pub mac: [u8; 6],
    pub name: String,
    pub rssi_dbm: i8,
    pub service_uuid16: u16,
    pub mfg_id: u16,
    pub adv_payload: Vec<u8>,
    pub connectable: bool,
    pub connected: bool,
    pub subscribed_handles: Vec<u16>,
    pub gatt_chars: Vec<(u16, Vec<u8>)>,
}

/// Non-proprietary raw RF modem state matching `kern_platform_traits::coproc::RawRfModemConfig`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VirtualRawRfModem {
    pub freq_khz: u32,
    pub bitrate_bps: u32,
    pub deviation_hz: u32,
    pub sync_word: [u8; 4],
    pub sync_len: u8,
    pub preamble_bytes: u8,
    pub modulation: u8,
    pub crc_mode: u8,
    pub fec_mode: u8,
    pub frame_flags: u8,
    pub tx_dbm: i8,
    pub rx_bw_khz: u16,
    pub active: bool,
}

impl Default for VirtualRawRfModem {
    fn default() -> Self {
        Self {
            freq_khz: 2_402_000,
            bitrate_bps: 1_000_000,
            deviation_hz: 250_000,
            sync_word: [0xD6, 0xBE, 0x89, 0x8E],
            sync_len: 4,
            preamble_bytes: 1,
            modulation: 1, // GFSK BT=0.5
            crc_mode: 3,   // CRC24-BLE
            fec_mode: 0,
            frame_flags: 1, // Whitening
            tx_dbm: 0,
            rx_bw_khz: 1000,
            active: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Phy6235Ble {
    pub powered: bool,
    pub advertising: bool,
    pub connected: bool,
    pub mode: BleFirmwareMode,
    pub ble_mac: [u8; 6],
    pub adv_name: String,
    pub mtu: u16,
    pub rssi_dbm: i8,
    pub emit_ascii_banner: bool,
    pub strict_stock_pacing: bool,
    pub ota_active: bool,
    pub ota_bytes: u32,
    pub conn_interval_ms: u16,
    pub ram_hook_bytes: u16,
    rom_bin_rem: usize,
    rom_bin_sum: u32,
    rom_wait_sum: bool,
    rom_sum_buf: String,
    pub tx_fifo: VecDeque<u8>,
    pub rx_fifo: VecDeque<u8>,
    line_buf: String,
    bin_buf: Vec<u8>,
    bin_expect: usize,
    pub now_ms: u64,
    last_mcu_rx_ms: u64,
    last_chip_tx_ms: u64,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_frames: u64,
    pub tx_frames: u64,
    pub crc_errors: u64,
    pub framing_errors: u64,
    pub pacing_violations: u64,
    pub power_cycles: u64,
    pub gatt_rx_packets: u64,
    pub gatt_tx_packets: u64,
    /// Virtual BLE peripherals for Central scan/connect/GATT host testing (env sensors, Meshtastic, PTT).
    pub virtual_peers: Vec<VirtualBlePeer>,
    pub central_scanning: bool,
    /// Full non-proprietary raw FSK/GFSK/4-FSK/MSK/OOK/CW RF modem state.
    pub raw_rf: VirtualRawRfModem,
    pub raw_rf_tx_packets: Vec<Vec<u8>>,
    pub raw_rf_rx_queue: VecDeque<Vec<u8>>,
}

impl Phy6235Ble {
    pub fn new() -> Self {
        let mode = BleFirmwareMode::StockOem;
        Self {
            powered: false,
            advertising: false,
            connected: false,
            mode,
            ble_mac: mode.default_mac(),
            adv_name: "UV-K10Pro".to_string(),
            mtu: 148,
            rssi_dbm: -58,
            emit_ascii_banner: true,
            strict_stock_pacing: false,
            ota_active: false,
            ota_bytes: 0,
            conn_interval_ms: 45,
            ram_hook_bytes: 0,
            rom_bin_rem: 0,
            rom_bin_sum: 0,
            rom_wait_sum: false,
            rom_sum_buf: String::new(),
            tx_fifo: VecDeque::with_capacity(512),
            rx_fifo: VecDeque::with_capacity(1024),
            line_buf: String::new(),
            bin_buf: Vec::with_capacity(280),
            bin_expect: 0,
            now_ms: 0,
            last_mcu_rx_ms: 0,
            last_chip_tx_ms: 0,
            rx_bytes: 0,
            tx_bytes: 0,
            rx_frames: 0,
            tx_frames: 0,
            crc_errors: 0,
            framing_errors: 0,
            pacing_violations: 0,
            power_cycles: 0,
            gatt_rx_packets: 0,
            gatt_tx_packets: 0,
            virtual_peers: vec![
                // Environmental sensor broadcasting BTHome/0x181A telemetry (22.4 C, 48.5% RH, 1013.2 hPa, 94% bat)
                VirtualBlePeer {
                    mac: [0xA4, 0xC1, 0x38, 0x55, 0x12, 0x01],
                    name: "EnvSensor-01".to_string(),
                    rssi_dbm: -61,
                    service_uuid16: 0x181A,
                    mfg_id: 0x0499,
                    adv_payload: vec![0x40, 0x02, 0xC0, 0x08, 0x03, 0xF2, 0x12, 0x01, 0x5E],
                    connectable: true,
                    connected: false,
                    subscribed_handles: Vec::new(),
                    gatt_chars: vec![
                        (0x0010, vec![0xC0, 0x08]), // Temp 22.40 C (0.01 C LE)
                        (0x0012, vec![0xF2, 0x12]), // Humidity 48.50% (0.01% LE)
                    ],
                },
                // Meshtastic BLE node (ToRadio 0x0020 write, FromRadio 0x0022 read/notify, FromNum 0x0024 notify)
                VirtualBlePeer {
                    mac: [0xDE, 0xAD, 0xBE, 0xEF, 0xA4, 0xF2],
                    name: "Meshtastic_A4F2".to_string(),
                    rssi_dbm: -54,
                    service_uuid16: 0x180F,
                    mfg_id: 0,
                    adv_payload: b"MESH-NODE".to_vec(),
                    connectable: true,
                    connected: false,
                    subscribed_handles: Vec::new(),
                    gatt_chars: vec![
                        (0x0020, Vec::new()),            // ToRadio
                        (0x0022, b"NODEINFO:A4F2".to_vec()), // FromRadio
                        (0x0024, vec![0x01, 0x00, 0x00, 0x00]), // FromNum
                    ],
                },
                // Wireless BLE HID PTT fob
                VirtualBlePeer {
                    mac: [0x11, 0x22, 0x33, 0x44, 0x55, 0x66],
                    name: "PTT-Fob".to_string(),
                    rssi_dbm: -49,
                    service_uuid16: 0x1812,
                    mfg_id: 0,
                    adv_payload: vec![0x00],
                    connectable: true,
                    connected: false,
                    subscribed_handles: Vec::new(),
                    gatt_chars: vec![(0x0030, vec![0x00])],
                },
            ],
            central_scanning: false,
            raw_rf: VirtualRawRfModem::default(),
            raw_rf_tx_packets: Vec::new(),
            raw_rf_rx_queue: VecDeque::new(),
        }
    }

    /// BLE Central (`CprcClass::PeriphHub`): scan virtual nearby peripherals (env sensors, Meshtastic, PTT).
    pub fn central_scan(&mut self, uuid_filter: Option<u16>) -> Vec<VirtualBlePeer> {
        if !self.powered || self.mode == BleFirmwareMode::StockOem || self.mode == BleFirmwareMode::RomBootloader {
            return Vec::new();
        }
        self.central_scanning = true;
        self.virtual_peers
            .iter()
            .filter(|p| uuid_filter.is_none_or(|u| p.service_uuid16 == u))
            .cloned()
            .collect()
    }

    /// BLE Central: connect to a peer by MAC address.
    pub fn central_connect(&mut self, mac: [u8; 6]) -> bool {
        if !self.powered || self.mode == BleFirmwareMode::StockOem || self.mode == BleFirmwareMode::RomBootloader {
            return false;
        }
        if let Some(p) = self.virtual_peers.iter_mut().find(|p| p.mac == mac && p.connectable) {
            p.connected = true;
            return true;
        }
        false
    }

    /// BLE Central: read a GATT characteristic handle from a connected peer.
    pub fn central_gatt_read(&self, mac: [u8; 6], handle: u16) -> Option<Vec<u8>> {
        let p = self.virtual_peers.iter().find(|p| p.mac == mac && p.connected)?;
        p.gatt_chars.iter().find(|(h, _)| *h == handle).map(|(_, v)| v.clone())
    }

    /// BLE Central: write a GATT characteristic on a connected peer (e.g. Meshtastic `ToRadio`).
    pub fn central_gatt_write(&mut self, mac: [u8; 6], handle: u16, data: &[u8]) -> bool {
        let Some(p) = self.virtual_peers.iter_mut().find(|p| p.mac == mac && p.connected) else {
            return false;
        };
        if let Some((_, val)) = p.gatt_chars.iter_mut().find(|(h, _)| *h == handle) {
            *val = data.to_vec();
            // If writing to Meshtastic ToRadio (0x0020), synthesize an ACK on FromRadio (0x0022)
            if handle == 0x0020 {
                if let Some((_, from_radio)) = p.gatt_chars.iter_mut().find(|(h, _)| *h == 0x0022) {
                    let mut ack = b"ACK:".to_vec();
                    ack.extend_from_slice(data);
                    *from_radio = ack;
                }
            }
            return true;
        }
        false
    }

    /// BLE Central: subscribe to GATT notifications on a connected peer handle.
    pub fn central_gatt_subscribe(&mut self, mac: [u8; 6], handle: u16) -> bool {
        let Some(p) = self.virtual_peers.iter_mut().find(|p| p.mac == mac && p.connected) else {
            return false;
        };
        if !p.subscribed_handles.contains(&handle) {
            p.subscribed_handles.push(handle);
        }
        true
    }

    /// Configure full non-proprietary raw RF modem (FSK/GFSK/4-FSK/MSK/OOK/CW) on `CPRC` runtime.
    pub fn configure_raw_rf(&mut self, cfg: VirtualRawRfModem) -> bool {
        if !self.powered || self.mode == BleFirmwareMode::StockOem || self.mode == BleFirmwareMode::RomBootloader {
            return false;
        }
        // Validate realistic PHY6235SC frac-N VCO range (2300..2560 MHz) & bitrate (1.2 kbps..2 Mbps)
        if !(2_300_000..=2_560_000).contains(&cfg.freq_khz)
            || !(1_200..=2_000_000).contains(&cfg.bitrate_bps)
            || cfg.sync_len > 4
        {
            return false;
        }
        self.raw_rf = cfg;
        self.raw_rf.active = true;
        true
    }

    /// Transmit a raw packet using the active non-proprietary FSK/GFSK/MSK modem configuration.
    pub fn raw_rf_tx(&mut self, payload: &[u8]) -> bool {
        if !self.powered || !self.raw_rf.active || payload.is_empty() || payload.len() > 255 {
            return false;
        }
        self.raw_rf_tx_packets.push(payload.to_vec());
        true
    }

    /// Inject a simulated over-the-air raw RF packet into the active FSK/GFSK receiver queue.
    pub fn raw_rf_inject_rx(&mut self, payload: &[u8]) -> bool {
        if !self.powered || !self.raw_rf.active || payload.is_empty() || payload.len() > 255 {
            return false;
        }
        self.raw_rf_rx_queue.push_back(payload.to_vec());
        true
    }

    /// Pop the next received raw RF packet from the FSK/GFSK receiver queue.
    pub fn raw_rf_pop_rx(&mut self) -> Option<Vec<u8>> {
        if !self.powered || !self.raw_rf.active {
            return None;
        }
        self.raw_rf_rx_queue.pop_front()
    }

    pub fn set_mode(&mut self, mode: BleFirmwareMode) {
        self.mode = mode;
        self.ble_mac = mode.default_mac();
        self.mtu = match mode {
            BleFirmwareMode::FaradBt | BleFirmwareMode::RamHook => 247,
            BleFirmwareMode::StockOem => 148,
            BleFirmwareMode::RomBootloader => 64,
        };
        self.conn_interval_ms = match mode {
            BleFirmwareMode::FaradBt | BleFirmwareMode::RamHook => 15,
            BleFirmwareMode::StockOem => 45,
            BleFirmwareMode::RomBootloader => 0,
        };
    }

    pub fn set_powered(&mut self, on: bool) {
        if on && !self.powered {
            self.powered = true;
            self.connected = false;
            self.advertising = false;
            self.ota_active = false;
            self.ota_bytes = 0;
            self.rom_bin_rem = 0;
            self.rom_bin_sum = 0;
            self.rom_wait_sum = false;
            self.rom_sum_buf.clear();
            self.line_buf.clear();
            self.bin_buf.clear();
            self.bin_expect = 0;
            self.rx_fifo.clear();
            self.power_cycles = self.power_cycles.saturating_add(1);
            self.emit_boot_indication();
        } else if !on && self.powered {
            self.powered = false;
            self.connected = false;
            self.advertising = false;
            self.ota_active = false;
            self.rom_bin_rem = 0;
            self.rom_wait_sum = false;
            self.rom_sum_buf.clear();
            // Volatile SRAM hook is wiped on power-off -> chip returns cleanly to StockOem!
            if self.mode == BleFirmwareMode::RamHook {
                self.ram_hook_bytes = 0;
                self.set_mode(BleFirmwareMode::StockOem);
            }
            self.line_buf.clear();
            self.bin_buf.clear();
            self.bin_expect = 0;
            self.rx_fifo.clear();
        }
    }

    fn emit_boot_indication(&mut self) {
        match self.mode {
            BleFirmwareMode::RomBootloader => {
                self.enqueue_reply(b"cmd>>:");
            }
            BleFirmwareMode::StockOem | BleFirmwareMode::RamHook | BleFirmwareMode::FaradBt => {
                if self.emit_ascii_banner {
                    self.enqueue_reply(b"BLE CHIP RDY\r\n");
                }
                let mut payload = [0u8; 22];
                payload[..16].copy_from_slice(&self.mode.version_bytes());
                payload[16..22].copy_from_slice(&self.ble_mac);
                self.enqueue_frame(MSG_STARTUP_IND, &payload);
                self.advertising = true;
            }
        }
    }

    /// Advance virtual chip clock for pacing checks and realistic RSSI variation.
    pub fn tick_ms(&mut self, now_ms: u64) {
        self.now_ms = now_ms;
        if self.powered && self.connected {
            // Subtle +/- 4 dB indoor multipath ripple
            let phase = ((now_ms / 250) % 8) as i8;
            let delta = if phase < 4 { phase - 2 } else { 6 - phase };
            self.rssi_dbm = -58 + delta;
        }
    }

    /// Simulate a remote BLE Central (phone/PC) connecting or disconnecting.
    pub fn set_connected(&mut self, connected: bool) {
        if !self.powered || self.mode == BleFirmwareMode::RomBootloader {
            self.connected = false;
            return;
        }
        self.connected = connected;
        self.advertising = !connected;
        self.enqueue_frame(MSG_BLE_CONN_IND, &[u8::from(connected)]);
    }

    /// Inject raw bytes straight into `USART3_RX` (for corrupt-frame / fuzzing tests).
    pub fn inject_raw_to_mcu(&mut self, data: &[u8]) {
        if !self.powered {
            return;
        }
        self.enqueue_reply(data);
    }

    /// Simulate a remote BLE Central writing to a GATT characteristic (`0xFFF2`, `0xFF02`, `0xFF04`).
    pub fn inject_gatt_write(&mut self, char_uuid: u16, data: &[u8]) -> bool {
        if !self.powered || !self.connected {
            return false;
        }
        match char_uuid {
            GATT_UUID_WRITE => {
                self.gatt_rx_packets = self.gatt_rx_packets.saturating_add(1);
                let chunk = &data[..data.len().min(self.mtu as usize)];
                self.enqueue_frame(MSG_GATT_DATA, chunk);
                true
            }
            GATT_UUID_OTA_CMD => {
                if data.starts_with(&[0x01, 0x02]) {
                    self.ota_active = true;
                    self.ota_bytes = 0;
                    true
                } else if data.starts_with(&[0x01, 0x04]) && self.ota_active && self.ota_bytes > 0 {
                    // Wireless 5833FF01 OTA commit -> reboot chip into enhanced Farad-BT firmware!
                    self.ota_active = false;
                    self.connected = false;
                    self.set_mode(BleFirmwareMode::FaradBt);
                    self.emit_boot_indication();
                    true
                } else {
                    false
                }
            }
            GATT_UUID_OTA_DATA => {
                if !self.ota_active {
                    return false;
                }
                self.ota_bytes = self.ota_bytes.saturating_add(data.len() as u32);
                true
            }
            _ => false,
        }
    }

    /// Simulate `PHY6235SC` Table 21 `8 us` 7-bit RSSI sweep across `2400..2483 MHz` (84 channels).
    pub fn sweep_2g4_rssi(&self, out: &mut [i8; 84]) {
        for (ch, slot) in out.iter_mut().enumerate() {
            let mut dbm = -92i16;
            // Realistic Wi-Fi channel 1 (2412 MHz), 6 (2437 MHz), 11 (2462 MHz) spectral humps
            for &center in &[12i16, 37, 62] {
                let d = (ch as i16 - center).abs();
                if d <= 10 {
                    dbm = dbm.max(-52 - d * 3);
                }
            }
            // BLE advertising channels 37 (2402), 38 (2426), 39 (2480)
            if ch == 2 || ch == 26 || ch == 80 {
                dbm = dbm.max(-44);
            }
            *slot = dbm.clamp(-100, -20) as i8;
        }
    }

    /// Receive a byte transmitted by MCU `USART3_TX` (`PB10`).
    pub fn push_from_mcu(&mut self, b: u8) {
        if !self.powered {
            return;
        }
        self.rx_bytes = self.rx_bytes.saturating_add(1);

        if self.mode == BleFirmwareMode::RomBootloader {
            self.handle_rom_loader_byte(b);
            return;
        }

        // Track binary frame parser (`0xAB 0xCD ... 0xDC 0xBA`) first.
        if !self.bin_buf.is_empty() || b == 0xAB {
            self.push_binary_byte(b);
            return;
        }

        // Otherwise handle ASCII AT diagnostic commands (backwards-compatible with existing tests).
        if b == b'\n' || b == b'\r' {
            let cmd = self.line_buf.trim().to_ascii_uppercase();
            self.line_buf.clear();
            if cmd == "AT" {
                self.enqueue_reply(b"OK\r\n");
            } else if cmd == "AT+VER?" {
                let ver = self.version_str();
                let mut reply = format!("+VER:{ver}\r\nOK\r\n");
                if self.mode == BleFirmwareMode::StockOem {
                    reply = "+VER:PHY6235SC-EMU-1.0\r\nOK\r\n".to_string();
                }
                self.enqueue_reply(reply.as_bytes());
            } else if cmd == "AT+STAT?" {
                let s: &[u8] = if self.connected {
                    b"+STAT:CONNECTED\r\nOK\r\n"
                } else {
                    b"+STAT:ADVERTISING\r\nOK\r\n"
                };
                self.enqueue_reply(s);
            } else if cmd == "AT+NAME?" {
                let reply = format!("+NAME:{}\r\nOK\r\n", self.adv_name);
                self.enqueue_reply(reply.as_bytes());
            } else if cmd == "AT+RSSI?" {
                let reply = format!("+RSSI:{}\r\nOK\r\n", self.rssi_dbm);
                self.enqueue_reply(reply.as_bytes());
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

    fn handle_rom_loader_byte(&mut self, b: u8) {
        // Phase 1: Receiving raw binary SRAM applet bytes after `uartbin c0 <addr> <len> <addr>\r`
        if self.rom_bin_rem > 0 {
            self.rom_bin_sum = self.rom_bin_sum.wrapping_add(b as u32);
            self.rom_bin_rem -= 1;
            if self.rom_bin_rem == 0 {
                self.rom_wait_sum = true;
                self.rom_sum_buf.clear();
                let reply = format!("checksum is: 0x{:08x}\r\n", self.rom_bin_sum);
                self.enqueue_reply(reply.as_bytes());
            }
            return;
        }
        // Phase 2: Waiting for host to echo the 8-hex-digit checksum to jump into SRAM
        if self.rom_wait_sum {
            if b.is_ascii_hexdigit() {
                self.rom_sum_buf.push(b as char);
                if self.rom_sum_buf.len() == 8 {
                    self.rom_wait_sum = false;
                    let expected = format!("{:08x}", self.rom_bin_sum);
                    if self.rom_sum_buf.eq_ignore_ascii_case(&expected) {
                        self.enqueue_reply(b"#OK\r\n");
                        self.set_mode(BleFirmwareMode::RamHook);
                        self.emit_boot_indication();
                    } else {
                        self.ram_hook_bytes = 0;
                        self.enqueue_reply(b"#ER\r\ncmd>>:");
                    }
                    self.rom_sum_buf.clear();
                }
            }
            return;
        }

        if b == b'\n' || b == b'\r' {
            let cmd = self.line_buf.trim().to_ascii_lowercase();
            self.line_buf.clear();
            if cmd.is_empty() {
                return;
            }
            if cmd.starts_with("uxtdwu") || cmd == "ver" {
                self.enqueue_reply(b"OK PHY6235-ROM\r\ncmd>>:");
            } else if cmd.starts_with("rdrev") {
                self.enqueue_reply(b"6236RV06\r\ncmd>>:");
            } else if cmd.starts_with("uartrun ") {
                self.enqueue_reply(b"#OK>>:");
            } else if cmd.starts_with("uartbin ") {
                let parts: Vec<&str> = cmd.split_whitespace().collect();
                if parts.len() >= 4 {
                    if let Ok(len) = usize::from_str_radix(parts[3], 16) {
                        if len >= 4 && len <= 8192 {
                            self.rom_bin_rem = len;
                            self.rom_bin_sum = 0;
                            self.ram_hook_bytes = len as u16;
                            self.enqueue_reply(b"by hex mode:");
                            return;
                        }
                    }
                }
                self.enqueue_reply(b"#ER\r\ncmd>>:");
            } else if cmd.starts_with("rd ") {
                self.enqueue_reply(b"0x00000000\r\ncmd>>:");
            } else if cmd == "go" {
                self.set_mode(BleFirmwareMode::FaradBt);
                self.emit_boot_indication();
            } else {
                self.enqueue_reply(b"#ER\r\ncmd>>:");
            }
        } else if self.line_buf.len() < 128 && b.is_ascii() {
            self.line_buf.push(b as char);
            if self.line_buf.ends_with("UXTDWU") {
                self.line_buf.clear();
                self.enqueue_reply(b"cmd>>:");
            }
        }
    }

    fn push_binary_byte(&mut self, b: u8) {
        let pos = self.bin_buf.len();
        if pos == 0 {
            if b == 0xAB {
                self.bin_buf.push(b);
                self.bin_expect = 0;
            }
            return;
        }
        if pos == 1 {
            if b == 0xCD {
                self.bin_buf.push(b);
            } else {
                self.framing_errors = self.framing_errors.saturating_add(1);
                self.bin_buf.clear();
                if b == 0xAB {
                    self.bin_buf.push(0xAB);
                }
            }
            return;
        }

        self.bin_buf.push(b);
        if self.bin_buf.len() == 4 {
            let blen = u16::from_le_bytes([self.bin_buf[2], self.bin_buf[3]]) as usize;
            let total = 4 + blen + 4;
            if blen < 4 || total > 268 {
                self.framing_errors = self.framing_errors.saturating_add(1);
                self.bin_buf.clear();
                self.bin_expect = 0;
            } else {
                self.bin_expect = total;
            }
            return;
        }

        if self.bin_expect != 0 && self.bin_buf.len() >= self.bin_expect {
            let frame = std::mem::take(&mut self.bin_buf);
            let total = self.bin_expect;
            self.bin_expect = 0;

            if frame[total - 2] != 0xDC || frame[total - 1] != 0xBA {
                self.framing_errors = self.framing_errors.saturating_add(1);
                return;
            }
            let rx_crc = u16::from_le_bytes([frame[total - 4], frame[total - 3]]);
            let calc_crc = crc16_x25(&frame[4..total - 4]);
            if rx_crc != calc_crc {
                self.crc_errors = self.crc_errors.saturating_add(1);
                return;
            }

            // Stock PHY6235SC safe-pacing monitor (80 ms RX quiet / 70 ms TX gap).
            if self.mode == BleFirmwareMode::StockOem && self.now_ms > 0 {
                let since_rx = self.now_ms.saturating_sub(self.last_mcu_rx_ms);
                let since_tx = self.now_ms.saturating_sub(self.last_chip_tx_ms);
                if (self.last_mcu_rx_ms > 0 && since_rx < 70)
                    || (self.last_chip_tx_ms > 0 && since_tx < 80)
                {
                    self.pacing_violations = self.pacing_violations.saturating_add(1);
                    if self.strict_stock_pacing {
                        return;
                    }
                }
            }
            self.last_mcu_rx_ms = self.now_ms;
            self.rx_frames = self.rx_frames.saturating_add(1);

            let mtype = u16::from_le_bytes([frame[4], frame[5]]);
            let mlen = u16::from_le_bytes([frame[6], frame[7]]) as usize;
            let payload_end = (8 + mlen).min(total - 4);
            let payload = &frame[8..payload_end];
            self.handle_binary_frame(mtype, payload);
        }
    }

    fn handle_binary_frame(&mut self, mtype: u16, payload: &[u8]) {
        match mtype {
            MSG_CONN_REQ => {
                let end = payload.iter().position(|&c| c == 0).unwrap_or(payload.len());
                if end > 0 {
                    self.adv_name = String::from_utf8_lossy(&payload[..end]).into_owned();
                }
                if !self.connected {
                    self.advertising = true;
                }
                self.enqueue_frame(MSG_CONN_RSP, &[0x00]);
            }
            MSG_GATT_DATA => {
                self.gatt_tx_packets = self.gatt_tx_packets.saturating_add(1);
                self.tx_fifo.extend(payload);
            }
            _ => {
                self.tx_fifo.extend(payload);
            }
        }
    }

    pub fn version_str(&self) -> String {
        let v = self.mode.version_bytes();
        let end = v.iter().position(|&c| c == 0).unwrap_or(v.len());
        String::from_utf8_lossy(&v[..end]).into_owned()
    }

    pub fn mac_str(&self) -> String {
        format!(
            "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
            self.ble_mac[0],
            self.ble_mac[1],
            self.ble_mac[2],
            self.ble_mac[3],
            self.ble_mac[4],
            self.ble_mac[5]
        )
    }

    fn enqueue_frame(&mut self, mtype: u16, payload: &[u8]) {
        let frame = encode_frame(mtype, payload);
        self.tx_frames = self.tx_frames.saturating_add(1);
        self.last_chip_tx_ms = self.now_ms;
        self.enqueue_reply(&frame);
    }

    fn enqueue_reply(&mut self, s: &[u8]) {
        for &b in s {
            if self.rx_fifo.len() < 1024 {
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

    fn drain_bytes(ble: &mut Phy6235Ble) -> Vec<u8> {
        let mut out = Vec::new();
        while let Some(b) = ble.pop_to_mcu() {
            out.push(b);
        }
        out
    }

    fn extract_frames(raw: &[u8]) -> Vec<(u16, Vec<u8>)> {
        let mut out = Vec::new();
        let mut i = 0usize;
        while i + 12 <= raw.len() {
            if raw[i] == 0xAB && raw[i + 1] == 0xCD {
                let blen = u16::from_le_bytes([raw[i + 2], raw[i + 3]]) as usize;
                let total = 4 + blen + 4;
                if blen >= 4
                    && i + total <= raw.len()
                    && raw[i + total - 2] == 0xDC
                    && raw[i + total - 1] == 0xBA
                {
                    let crc = u16::from_le_bytes([raw[i + total - 4], raw[i + total - 3]]);
                    if crc == crc16_x25(&raw[i + 4..i + total - 4]) {
                        let mtype = u16::from_le_bytes([raw[i + 4], raw[i + 5]]);
                        let mlen = u16::from_le_bytes([raw[i + 6], raw[i + 7]]) as usize;
                        out.push((mtype, raw[i + 8..i + 8 + mlen].to_vec()));
                        i += total;
                        continue;
                    }
                }
            }
            i += 1;
        }
        out
    }

    #[test]
    fn phy6235_power_ready_and_at_commands() {
        let mut ble = Phy6235Ble::new();
        assert_eq!(ble.pop_to_mcu(), None);
        ble.set_powered(true);
        let boot = drain_bytes(&mut ble);
        assert!(String::from_utf8_lossy(&boot).contains("BLE CHIP RDY"));
        let frames = extract_frames(&boot);
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].0, MSG_STARTUP_IND);
        assert_eq!(frames[0].1.len(), 22);
        assert!(String::from_utf8_lossy(&frames[0].1[..16]).starts_with("PHY6235SC"));

        for &b in b"AT+VER?\r\n" {
            ble.push_from_mcu(b);
        }
        assert!(String::from_utf8_lossy(&drain_bytes(&mut ble)).contains("+VER:PHY6235SC-EMU-1.0"));

        ble.set_connected(true);
        let conn = extract_frames(&drain_bytes(&mut ble));
        assert_eq!(conn, vec![(MSG_BLE_CONN_IND, vec![1])]);

        for &b in b"AT+STAT?\r\n" {
            ble.push_from_mcu(b);
        }
        assert!(String::from_utf8_lossy(&drain_bytes(&mut ble)).contains("+STAT:CONNECTED"));
    }

    #[test]
    fn phy6235_binary_conn_req_name_sync_and_disconnect() {
        let mut ble = Phy6235Ble::new();
        ble.set_powered(true);
        let _ = drain_bytes(&mut ble);

        let mut name = [0u8; 20];
        name[..12].copy_from_slice(b"Farad-K10Pro");
        let req = encode_frame(MSG_CONN_REQ, &name);
        for &b in &req {
            ble.push_from_mcu(b);
        }
        assert_eq!(ble.adv_name, "Farad-K10Pro");
        let rsp = extract_frames(&drain_bytes(&mut ble));
        assert_eq!(rsp, vec![(MSG_CONN_RSP, vec![0x00])]);

        ble.set_connected(true);
        assert!(ble.connected && !ble.advertising);
        ble.set_connected(false);
        assert!(!ble.connected && ble.advertising);
        let events = extract_frames(&drain_bytes(&mut ble));
        assert_eq!(
            events,
            vec![(MSG_BLE_CONN_IND, vec![1]), (MSG_BLE_CONN_IND, vec![0])]
        );
    }

    #[test]
    fn phy6235_ota_5833ff01_upgrades_stock_to_farad_bt_and_rssi_sweep() {
        let mut ble = Phy6235Ble::new();
        ble.set_powered(true);
        let _ = drain_bytes(&mut ble);
        ble.set_connected(true);
        let _ = drain_bytes(&mut ble);

        assert!(ble.inject_gatt_write(GATT_UUID_OTA_CMD, &[0x01, 0x02]));
        assert!(ble.ota_active);
        for _ in 0..32 {
            assert!(ble.inject_gatt_write(GATT_UUID_OTA_DATA, &[0xAA; 128]));
        }
        assert_eq!(ble.ota_bytes, 4096);
        assert!(ble.inject_gatt_write(GATT_UUID_OTA_CMD, &[0x01, 0x04]));

        assert_eq!(ble.mode, BleFirmwareMode::FaradBt);
        assert_eq!(ble.mtu, 247);
        let boot = extract_frames(&drain_bytes(&mut ble));
        assert_eq!(boot.len(), 1);
        assert_eq!(boot[0].0, MSG_STARTUP_IND);
        assert!(String::from_utf8_lossy(&boot[0].1[..16]).starts_with("CPRC-2.0"));

        let mut sweep = [0i8; 84];
        ble.sweep_2g4_rssi(&mut sweep);
        assert!(sweep[2] > -50 && sweep[26] > -50 && sweep[80] > -50);
        assert!(sweep[50] < -80);
    }

    #[test]
    fn phy6235_fuzz_corrupt_truncated_and_interleaved_frames_recover_cleanly() {
        let mut ble = Phy6235Ble::new();
        ble.set_powered(true);
        let _ = drain_bytes(&mut ble);

        // Deterministic PRNG storm: 4,000 bytes of noise + bad CRCs + truncated headers + resyncs
        let mut seed = 0x1357_9BDFu32;
        for i in 0..4000u32 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let b = (seed >> 24) as u8;
            ble.push_from_mcu(b);
            if i % 200 == 0 {
                // Inject a frame with intentionally flipped CRC byte
                let mut bad = encode_frame(MSG_CONN_REQ, b"BadCrc\0\0\0\0\0\0\0\0\0\0\0\0\0\0");
                let idx = bad.len() - 3;
                bad[idx] ^= 0xFF;
                for &x in &bad {
                    ble.push_from_mcu(x);
                }
            }
        }
        assert!(ble.crc_errors >= 10, "expected CRC errors to be caught");
        let _ = drain_bytes(&mut ble);

        // Immediately after the fuzz storm, a valid frame MUST resync and succeed
        let mut name = [0u8; 20];
        name[..9].copy_from_slice(b"Recovered");
        for &b in &encode_frame(MSG_CONN_REQ, &name) {
            ble.push_from_mcu(b);
        }
        assert_eq!(ble.adv_name, "Recovered");
        let rsp = extract_frames(&drain_bytes(&mut ble));
        assert_eq!(rsp, vec![(MSG_CONN_RSP, vec![0])]);
    }

    #[test]
    fn phy6235_stock_pacing_guard_and_rom_bootloader() {
        let mut ble = Phy6235Ble::new();
        ble.strict_stock_pacing = true;
        ble.tick_ms(100);
        ble.set_powered(true);
        let _ = drain_bytes(&mut ble);

        // Too soon after startup TX (within 80 ms) -> pacing violation & dropped in strict mode
        ble.tick_ms(120);
        let frame = encode_frame(MSG_CONN_REQ, &[b'A'; 20]);
        for &b in &frame {
            ble.push_from_mcu(b);
        }
        assert_eq!(ble.pacing_violations, 1);
        assert!(extract_frames(&drain_bytes(&mut ble)).is_empty());

        // Wait > 80 ms -> accepted cleanly
        ble.tick_ms(220);
        for &b in &frame {
            ble.push_from_mcu(b);
        }
        assert_eq!(extract_frames(&drain_bytes(&mut ble)), vec![(MSG_CONN_RSP, vec![0])]);

        // Full hardware-verified `UXTDWU` -> `rdrev+` -> `uartrun` -> `uartbin` -> checksum -> volatile `RamHook`!
        ble.set_powered(false);
        ble.set_mode(BleFirmwareMode::RomBootloader);
        ble.set_powered(true);
        assert!(String::from_utf8_lossy(&drain_bytes(&mut ble)).contains("cmd>>:"));
        for &b in b"rdrev+\r" {
            ble.push_from_mcu(b);
        }
        assert!(String::from_utf8_lossy(&drain_bytes(&mut ble)).contains("6236RV06"));
        for &b in b"uartrun 1 1fff4000\r" {
            ble.push_from_mcu(b);
        }
        assert!(String::from_utf8_lossy(&drain_bytes(&mut ble)).contains("#OK>>:"));
        // 16-byte volatile RAM hook payload
        let payload = [0x13u8, 0x00, 0x00, 0x00, 0xAA, 0xBB, 0xCC, 0xDD, 1, 2, 3, 4, 5, 6, 7, 8];
        let sum: u32 = payload.iter().map(|&x| x as u32).sum();
        for &b in b"uartbin c0 1fff4000 10 1fff4000\r" {
            ble.push_from_mcu(b);
        }
        assert!(String::from_utf8_lossy(&drain_bytes(&mut ble)).contains("by hex mode:"));
        for &b in &payload {
            ble.push_from_mcu(b);
        }
        let csum_reply = String::from_utf8_lossy(&drain_bytes(&mut ble)).into_owned();
        assert!(csum_reply.contains(&format!("checksum is: 0x{:08x}", sum)));
        for &b in format!("{:08x}", sum).as_bytes() {
            ble.push_from_mcu(b);
        }
        assert_eq!(ble.mode, BleFirmwareMode::RamHook);
        assert_eq!(ble.mtu, 247);
        assert_eq!(ble.conn_interval_ms, 15);
        assert_eq!(ble.ram_hook_bytes, 16);
        let boot_frames = extract_frames(&drain_bytes(&mut ble));
        assert_eq!(boot_frames.len(), 1);
        assert!(String::from_utf8_lossy(&boot_frames[0].1[..16]).starts_with("CPRC-1.0"));

        // Power-off wipes volatile SRAM -> cleanly restores StockOem (zero brick risk!)
        ble.set_powered(false);
        assert_eq!(ble.mode, BleFirmwareMode::StockOem);
        assert_eq!(ble.mtu, 148);
        assert_eq!(ble.ram_hook_bytes, 0);
    }

    #[test]
    fn phy6235_ble_central_env_sensor_meshtastic_and_raw_fsk_modem() {
        let mut ble = Phy6235Ble::new();
        ble.set_powered(true);
        // Stock OEM cannot act as BLE Central or raw FSK modem
        assert!(ble.central_scan(None).is_empty());
        assert!(!ble.configure_raw_rf(VirtualRawRfModem::default()));

        // Switch to CPRC runtime (either volatile RAM hook or flashed runtime)
        ble.set_mode(BleFirmwareMode::RamHook);

        // 1. Passive BLE Central scan finds env sensor (0x181A), Meshtastic node, and PTT fob
        let all = ble.central_scan(None);
        assert_eq!(all.len(), 3);
        let env = ble.central_scan(Some(0x181A));
        assert_eq!(env.len(), 1);
        assert_eq!(env[0].name, "EnvSensor-01");
        assert!(ble.central_connect(env[0].mac));
        let temp_raw = ble.central_gatt_read(env[0].mac, 0x0010).unwrap();
        assert_eq!(u16::from_le_bytes([temp_raw[0], temp_raw[1]]), 2240); // 22.40 C

        // 2. Connect to Meshtastic BLE node, subscribe FromRadio, write ToRadio, read ACK
        let mesh_mac = [0xDE, 0xAD, 0xBE, 0xEF, 0xA4, 0xF2];
        assert!(ble.central_connect(mesh_mac));
        assert!(ble.central_gatt_subscribe(mesh_mac, 0x0022));
        assert!(ble.central_gatt_write(mesh_mac, 0x0020, b"PING-MESH"));
        assert_eq!(
            ble.central_gatt_read(mesh_mac, 0x0022).unwrap(),
            b"ACK:PING-MESH"
        );

        // 3. Configure complex non-proprietary 31.25 kbps GFSK + Golay FEC on 13 cm (2400.1 MHz)
        let cfg = VirtualRawRfModem {
            freq_khz: 2_400_100,
            bitrate_bps: 31_250,
            deviation_hz: 15_625,
            sync_word: [0x2D, 0xD4, 0x00, 0x00],
            sync_len: 2,
            preamble_bytes: 4,
            modulation: 1, // GFSK BT=0.5
            crc_mode: 1,   // CRC16-CCITT
            fec_mode: 1,   // Golay(24,12)
            frame_flags: 0x02, // VarLen, no proprietary whitening
            tx_dbm: 10,
            rx_bw_khz: 100,
            active: false,
        };
        assert!(ble.configure_raw_rf(cfg));
        assert!(ble.raw_rf_tx(b"CQ DE FARAD 13CM GFSK"));
        assert_eq!(ble.raw_rf_tx_packets.len(), 1);
        assert!(ble.raw_rf_inject_rx(b"RX 13CM GFSK OK"));
        assert_eq!(ble.raw_rf_pop_rx().unwrap(), b"RX 13CM GFSK OK");
    }
}
