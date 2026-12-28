//! Platform-Agnostic Coprocessor Abstraction Traits & Declarative Classes for Farad.
//!
//! Models auxiliary MCUs, wireless SoCs, DSPs, and external serial/SPI smart modules
//! (e.g., `PHY6235SC` RISC-V BLE 5.4 / 2.4 GHz on UV-K10 Pro, external K-plug Bluetooth/TNC
//! dongles on UV-K1/K5, or future ESP32-C3/C6, nRF52, CH582, SX1262 LoRa, or voice-DSP chips)
//! as thin, capability-declared hardware peripherals — never as a second full OS.
//!
//! # Zero Internal-Flash Overhead Architecture
//! The resident microkernel only provides the minimal bus transport (`CoprocLink`).
//! All rich UIs, pairing PIN dialogs, 2.4 GHz scanners, HID remotes, and OTA wizards live
//! in hot-loadable `.mod` daemons and `.krx` userland apps on external SPI NOR Flash.
//! Boards without a coprocessor bind [`NoCoproc`] (a Zero-Sized Type, `0 B` Flash/SRAM).

/// Bitmask of 16 orthogonal functional classes a coprocessor may expose.
///
/// Mirrors `board.toml`'s `[[coproc]].hw_classes` and `stock_classes` lists so `.krx` apps
/// and `.mod` daemons discover capabilities dynamically — and distinguish between what the
/// **silicon can do** (`hw_classes`) vs. what the **currently loaded firmware** provides
/// (`stock_classes` vs. modded `Farad-Coproc` runtime capabilities).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct CoprocClass(pub u32);

impl CoprocClass {
    pub const NONE: Self = Self(0);
    /// Bidirectional byte-stream / packet bearer (BLE NUS/GATT, SPP, Wi-Fi TCP, serial bridge).
    pub const TRANSPORT: Self = Self(1 << 0);
    /// Raw 2.4 GHz ISM packet radio (GFSK mesh, BLE adv/scan observer, 1 dB RSSI sweep).
    pub const RADIO_2G4: Self = Self(1 << 1);
    /// Auxiliary sub-GHz RF coprocessor (LoRa SX1262/SX1278, RNode/Meshtastic, FSK/OOK).
    pub const RADIO_SUBGHZ: Self = Self(1 << 2);
    /// Host/Central peripheral hub (wireless BLE PTT fobs, external sensors, radio auto-discovery).
    pub const PERIPH_HUB: Self = Self(1 << 3);
    /// Wireless HID gadget (radio keypad as Bluetooth keyboard, media, camera shutter, or PTT keyer).
    pub const HID_GADGET: Self = Self(1 << 4);
    /// Voice/baseband audio streaming & codec offload (ULAW/ADPCM/Codec2/M17/AMBE, HFP/SCO).
    pub const AUDIO_DSP: Self = Self(1 << 5);
    /// Hardware cryptography offload (AES-128/256, SHA, ECC, TRNG, bonded key vault).
    pub const CRYPTO: Self = Self(1 << 6);
    /// General compute & loadable tiny coprocessor applets (packet filters, beacons, TNC framing).
    pub const COMPUTE: Self = Self(1 << 7);
    /// IP networking stack offload (Wi-Fi/Thread/6LoWPAN, APRS-IS, M17/DMR reflector, NTP).
    pub const NETWORK_IP: Self = Self(1 << 8);
    /// Auxiliary GNSS positioning, 1 PPS timing, geofencing, or autonomous APRS beaconing.
    pub const GNSS_TIMING: Self = Self(1 << 9);
    /// Auxiliary sensor & I/O bridge (ADC, PWM, IMU/man-down, barometer, external relays).
    pub const SENSOR_IO: Self = Self(1 << 10);
    /// Low-power autonomous mailbox / packet spooler while main MCU sleeps in STOP mode.
    pub const SPOOL: Self = Self(1 << 11);
    /// Native pairing & link security (BLE SMP 6-digit passkey, numeric comparison, OOB, bonding).
    pub const SECURITY_PAIR: Self = Self(1 << 12);
    /// Field update & recovery (BLE OTA hold, UART/SPI bootloader flash, golden rollback).
    pub const DFU: Self = Self(1 << 13);
    /// Compatibility shim for unmodified OEM/legacy modules (stock K10 `0xFF12`, K-plug SPP/TNC).
    pub const BRIDGE_LEGACY: Self = Self(1 << 14);
    /// Smart power management (wake-on-BLE, wake-on-RF, coulomb counting, sleep orchestration).
    pub const POWER_PMU: Self = Self(1 << 15);

    #[inline(always)]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline(always)]
    pub const fn contains(self, required: Self) -> bool {
        (self.0 & required.0) == required.0
    }

    #[inline(always)]
    pub const fn missing_from(self, active: Self) -> Self {
        Self(self.0 & !active.0)
    }

    #[inline(always)]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Firmware provenance tier running on a coprocessor.
///
/// Lets `.krx` apps distinguish an unmodified factory module from modded `Farad-Coproc`
/// or third-party homebrew firmware so UIs can cleanly explain upgradeable capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CoprocTier {
    /// No coprocessor detected or powered off.
    Absent = 0,
    /// Unmodified factory OEM firmware (e.g. stock Quansheng `PHY6235SC` `0xFF12` bridge).
    StockOem = 1,
    /// Open-source `Farad-Coproc` (`CPRC`) runtime unlocking full `hw_classes`.
    FaradModded = 2,
    /// Community / custom homebrew coprocessor firmware exposing a subset of `CPRC`.
    Homebrew = 3,
    /// Volatile SRAM applet/hook loaded over ROM/bus loader (zero Flash writes; power-off restores OEM).
    RamApplet = 4,
}

/// 32-byte (`2^5`) power-of-two header for volatile coprocessor SRAM applets (`/sys/coproc/*.cpa`).
///
/// Allows host `.mod` daemons to load small, unbrickable RAM hooks or feature applets
/// (fast-link MTU/interval hooks, 2.4 GHz RSSI sweepers, hardware AES/TRNG offload,
/// BLE scanners/beacons) without ever erasing or flashing the coprocessor's internal Flash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct RamAppletHeader {
    /// Format identifier (`b"CPRA"`).
    pub ident: [u8; 4],
    /// Target silicon FourCC (e.g. `b"P623"` for `PHY6235SC`, `b"E3C6"` for `ESP32-C6`).
    pub chip_id: [u8; 4],
    /// Coprocessor SRAM load address (4-byte aligned).
    pub load_addr: u32,
    /// Entry offset from `load_addr`.
    pub entry_off: u32,
    /// `CoprocClass` bitmask unlocked while this volatile applet is resident in SRAM.
    pub classes_mask: u32,
    /// CRC-32 of the raw applet payload immediately following this 32 B header.
    pub crc32: u32,
    /// Payload length in bytes.
    pub payload_len: u16,
    /// Applet flags (`bit 0 = patches stock ROM stack`, `bit 1 = standalone applet`).
    pub flags: u16,
    /// Reserved (must be 0).
    pub reserved: u32,
}

const _: () = assert!(core::mem::size_of::<RamAppletHeader>() == 32);

impl RamAppletHeader {
    pub const IDENT: [u8; 4] = *b"CPRA";
    pub const FLAG_PATCH_STOCK: u16 = 1 << 0;
    pub const FLAG_STANDALONE: u16 = 1 << 1;

    #[inline(always)]
    pub const fn is_valid(&self) -> bool {
        self.ident[0] == b'C'
            && self.ident[1] == b'P'
            && self.ident[2] == b'R'
            && self.ident[3] == b'A'
            && (self.load_addr & 3) == 0
            && self.payload_len >= 4
    }
}

/// Coprocessor CPU instruction-set family (for `.xfw` target matching & DFU).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CoprocIsa {
    Unknown = 0,
    Rv32Imac = 1,
    Rv32Imacb = 2,
    ArmV6M = 3,
    ArmV7EM = 4,
    Xtensa = 5,
    /// Fixed-function / non-programmable external module (e.g. legacy SPP dongle, KISS TNC).
    FixedFunction = 6,
}

/// Physical interconnect between the host MCU and the coprocessor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CoprocBusKind {
    None = 0,
    Uart = 1,
    Spi = 2,
    I2c = 3,
    Sdio = 4,
    /// External pluggable accessory port (e.g. Kenwood K-plug serial or USB-C accessory).
    ExternalPort = 5,
}

/// Native wire protocol spoken by a coprocessor (declared in `board.toml`).
///
/// Native Farad coprocessors reuse **RigWire (`CH_COPROC = 0x05`)** for **0 B** extra
/// framer/CRC overhead on the host MCU. Legacy/stock/third-party modules (`StockOem`,
/// `Nmea`, `Kiss`, `At`, `Raw`) are translated inside 0-internal-Flash `.mod` daemons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CoprocProtocol {
    /// Standard Farad RigWire (`WireHeader` 8 B + `CH_COPROC = 0x05`; 0 B extra MCU framer).
    RigWire = 0,
    /// Unmodified vendor OEM framing (e.g. stock UV-K10 Pro `AB CD ... DC BA` BLE bridge).
    StockOem = 1,
    /// NMEA-0183 / UBX / CASIC GNSS sentence stream.
    Nmea = 2,
    /// Amateur radio KISS TNC framing (AX.25 / APRS / LoRa RNode).
    Kiss = 3,
    /// Hayes AT command modem (legacy BT SPP, LTE/NB-IoT, Wi-Fi AT).
    At = 4,
    /// Raw register/byte stream (SPI DSP, FPGA, custom homebrew).
    Raw = 5,
}

/// 32-byte ($2^5$) `const`-constructible declarative coprocessor descriptor.
///
/// Generated from or kept in lockstep with `board.toml` `[[coproc]]` entries.
/// Explicitly separates `hw_classes` (silicon + PCB capability) from `stock_classes`
/// (factory OEM firmware capability) so userland `.krx` apps know whether a missing feature
/// is absent in hardware or unlockable by flashing `Farad-Coproc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct CoprocDescriptor {
    /// FourCC hardware identifier (e.g. `b"P623"` for `PHY6235SC`, `b"SX62"` for LoRa, `b"NONE"`).
    pub chip_id: [u8; 4],
    /// Classes physically supported by the silicon + PCB wiring (`CoprocClass` bitmask).
    pub hw_classes: u32,
    /// Classes exposed by the unmodified factory OEM firmware (`CoprocClass` bitmask).
    pub stock_classes: u32,
    /// Boot / fallback bus speed in bps (e.g. `115_200` or `9_600` for GNSS).
    pub baud_boot: u32,
    /// Negotiated high-speed bus rate in bps when running `Farad-Coproc` (e.g. `921_600`).
    pub baud_fast: u32,
    /// Coprocessor internal Flash capacity in KiB (`0` if OTP/ROM-only or fixed-function).
    pub flash_kb: u16,
    /// Coprocessor SRAM capacity in KiB.
    pub sram_kb: u16,
    /// Instruction-set family (`CoprocIsa as u8`).
    pub isa: u8,
    /// Physical bus type (`CoprocBusKind as u8`).
    pub bus: u8,
    /// Coprocessor slot index (`0..3`).
    pub slot: u8,
    /// Hardware flags (power-gate, hi-Z on off, stock wireless OTA, hotpluggable).
    pub hw_flags: u8,
    /// Preferred wire protocol (`CoprocProtocol as u8`; `RigWire` = 0 B extra MCU framer).
    pub protocol: u8,
    /// Reserved for future expansion (always zeroed).
    pub reserved: [u8; 3],
}

const _: () = assert!(core::mem::size_of::<CoprocDescriptor>() == 32);

impl CoprocDescriptor {
    pub const HW_FLAG_POWER_GATE: u8 = 1 << 0;
    pub const HW_FLAG_HIZ_ON_OFF: u8 = 1 << 1;
    pub const HW_FLAG_STOCK_WIRELESS_OTA: u8 = 1 << 2;
    pub const HW_FLAG_HOTPLUGGABLE: u8 = 1 << 3;

    pub const NONE: Self = Self {
        chip_id: *b"NONE",
        hw_classes: 0,
        stock_classes: 0,
        baud_boot: 0,
        baud_fast: 0,
        flash_kb: 0,
        sram_kb: 0,
        isa: CoprocIsa::Unknown as u8,
        bus: CoprocBusKind::None as u8,
        slot: 0,
        hw_flags: 0,
        protocol: CoprocProtocol::RigWire as u8,
        reserved: [0; 3],
    };

    #[inline(always)]
    pub const fn hw_classes(&self) -> CoprocClass {
        CoprocClass(self.hw_classes)
    }

    #[inline(always)]
    pub const fn stock_classes(&self) -> CoprocClass {
        CoprocClass(self.stock_classes)
    }

    /// Classes that exist in silicon/PCB but require modded `Farad-Coproc` firmware to unlock.
    #[inline(always)]
    pub const fn unlockable_classes(&self) -> CoprocClass {
        CoprocClass(self.hw_classes & !self.stock_classes)
    }

    #[inline(always)]
    pub const fn is_present(&self) -> bool {
        self.bus != CoprocBusKind::None as u8
    }
}

/// Low-level hardware transport contract implemented by a board's BSP.
///
/// Enforces board-specific electrical invariants (such as switching `USART3` TX/RX to hi-Z
/// before cutting `BK4829 GPIO5` / `Q800` `BT_3V` on UV-K10 Pro) so the kernel and `.mod`
/// daemons stay 100% chip-agnostic.
pub trait CoprocLink {
    /// Static hardware metadata for this coprocessor slot.
    const DESC: CoprocDescriptor;

    /// Power the coprocessor rail on or off with safe pin hygiene.
    fn set_power(&mut self, on: bool);

    /// Change the host-side bus clock / baud rate (e.g. `115_200` -> `921_600`).
    fn set_baud(&mut self, baud: u32);

    /// Non-blocking write of raw bytes to the coprocessor bus. Returns bytes accepted.
    fn write(&mut self, data: &[u8]) -> usize;

    /// Non-blocking read of one byte from the coprocessor RX ring.
    fn try_read_byte(&mut self) -> Option<u8>;
}

/// 32-byte (`2^5`) non-proprietary, chip-agnostic raw RF modem configuration
/// (`CprcClass::Radio2g4` / `CprcClass::RadioSubGhz`, `radio_op::SET_MODEM_CFG`).
///
/// Gives applications full low-level control over arbitrary FSK, GFSK, 4-FSK, MSK, OOK,
/// and CW links (sync word, deviation, bitrate, CRC, FEC, whitening, promiscuous mode)
/// without hardcoding any vendor or proprietary protocol into the kernel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct RawRfModemConfig {
    /// Center carrier frequency in kHz (e.g. `2_402_000` ISM, `2_400_100` 13 cm / QO-100, `433_920` sub-GHz).
    pub freq_khz: u32,
    /// Symbol / bit rate in bps (`1_200..=2_000_000`).
    pub bitrate_bps: u32,
    /// FSK frequency deviation in Hz (`0` for CW/OOK).
    pub deviation_hz: u32,
    /// Arbitrary 1..4 byte sync / access word.
    pub sync_word: [u8; 4],
    /// Receiver IF bandwidth in kHz (`0` = auto from bitrate + deviation).
    pub rx_bw_khz: u16,
    /// Sync word length in bytes (`0..=4`; `0` = raw unframed bitstream).
    pub sync_len: u8,
    /// Preamble length in bytes (`0..=32`).
    pub preamble_bytes: u8,
    /// Modulation: `0=FSK2`, `1=GFSK(BT0.5)`, `2=GFSK(BT1.0)`, `3=FSK4`, `4=MSK`, `5=OOK`, `6=CW`.
    pub modulation: u8,
    /// Hardware/software CRC: `0=None`, `1=CRC16-CCITT`, `2=CRC16-IBM`, `3=CRC24-BLE`, `4=CRC32`.
    pub crc_mode: u8,
    /// Forward error correction: `0=None`, `1=Golay(24,12)`, `2=Conv(1/2,K=7)`, `3=Manchester`.
    pub fec_mode: u8,
    /// Framing flags: `bit0=Whiten`, `bit1=VarLen`, `bit2=LsbFirst`, `bit3=Promiscuous`, `bit4=AutoAck`.
    pub frame_flags: u8,
    /// Output transmit power in dBm.
    pub tx_dbm: i8,
    /// Maximum packet payload length in bytes (`1..=255`).
    pub max_payload: u8,
    /// Reserved alignment padding.
    pub reserved: [u8; 6],
}

const _: () = assert!(core::mem::size_of::<RawRfModemConfig>() == 32);

impl RawRfModemConfig {
    pub const MOD_FSK2: u8 = 0;
    pub const MOD_GFSK_BT05: u8 = 1;
    pub const MOD_GFSK_BT10: u8 = 2;
    pub const MOD_FSK4: u8 = 3;
    pub const MOD_MSK: u8 = 4;
    pub const MOD_OOK: u8 = 5;
    pub const MOD_CW: u8 = 6;

    pub const CRC_NONE: u8 = 0;
    pub const CRC_16_CCITT: u8 = 1;
    pub const CRC_16_IBM: u8 = 2;
    pub const CRC_24_BLE: u8 = 3;
    pub const CRC_32: u8 = 4;

    pub const FEC_NONE: u8 = 0;
    pub const FEC_GOLAY_24_12: u8 = 1;
    pub const FEC_CONV_HALF_K7: u8 = 2;
    pub const FEC_MANCHESTER: u8 = 3;

    pub const FLAG_WHITENING: u8 = 1 << 0;
    pub const FLAG_VAR_LEN: u8 = 1 << 1;
    pub const FLAG_LSB_FIRST: u8 = 1 << 2;
    pub const FLAG_PROMISCUOUS: u8 = 1 << 3;
    pub const FLAG_AUTO_ACK: u8 = 1 << 4;
}

/// 32-byte (`2^5`) BLE Central scan result / broadcast telemetry record (`hub_op::SCAN_RESULT_IND`).
///
/// Allows any app (environmental sensor telemetry, Meshtastic node discovery, wireless PTT
/// fobs, external GNSS, or peer radios) to inspect nearby peripherals or passive broadcasts
/// (e.g. BTHome, RuuviTag, GATT `0x181A`) with zero heap allocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct BleScanEntry {
    /// 6-byte peer Bluetooth device address (big-endian display order).
    pub mac: [u8; 6],
    /// Address type (`0 = Public`, `1 = Random`).
    pub addr_type: u8,
    /// Received signal strength in dBm.
    pub rssi_dbm: i8,
    /// Advertising flags (`bit0=Connectable`, `bit1=Scannable`, `bit2=HasServiceData`, `bit3=HasMfgData`).
    pub adv_flags: u8,
    /// Length of UTF-8 name or raw service payload stored in `data`.
    pub data_len: u8,
    /// Primary advertised 16-bit GATT Service UUID (e.g. `0x181A` Env Sensing, `0x1812` HID; `0` if 128-bit/none).
    pub service_uuid16: u16,
    /// Bluetooth SIG Manufacturer ID (e.g. `0x0499` Ruuvi, `0x038F` Xiaomi; `0` if none).
    pub mfg_id: u16,
    /// Reserved alignment padding.
    pub reserved: [u8; 2],
    /// Short device name or compact broadcast service/manufacturer payload.
    pub data: [u8; 16],
}

const _: () = assert!(core::mem::size_of::<BleScanEntry>() == 32);

/// Optional facet: raw 2.4 GHz GFSK packet radio, spectrum sweep, direct carrier & raw sniffing
/// (`CoprocClass::RADIO_2G4`).
///
/// Chip-agnostic contract: simpler chips implement only packet/sweep methods while advanced
/// fractional-N transceivers (e.g. `PHY6235SC` / `nRF52` / `SX1280`) also expose direct
/// carrier synthesis (CW / WSPR / FT8 / FSK) and promiscuous raw GFSK/ESB sniffing.
pub trait CoprocRadio2g4 {
    fn configure_2g4(&mut self, freq_mhz: u16, rate_kbps: u16, tx_dbm: i8) -> Result<(), ()>;
    fn tx_packet_2g4(&mut self, payload: &[u8], encrypted: bool) -> Result<(), ()>;
    fn start_rssi_sweep(&mut self, start_mhz: u16, end_mhz: u16) -> Result<(), ()>;

    /// Optional direct synthesizer carrier/tone control (`freq_khz` supports sub-MHz precision
    /// for CW, WSPR, FT8, narrowband FSK, or out-of-band licensed 13 cm experiments).
    fn set_carrier(&mut self, _freq_khz: u32, _tx_dbm: i8, _enable: bool) -> Result<(), ()> {
        Err(())
    }

    /// Optional raw promiscuous packet sniffer (arbitrary sync word, whitening/CRC disabled).
    fn set_sniff(
        &mut self,
        _freq_khz: u32,
        _rate_kbps: u16,
        _sync_word: &[u8],
        _raw: bool,
    ) -> Result<(), ()> {
        Err(())
    }
}

/// Platform-agnostic GNSS constellation bitmask (independent of receiver vendor/protocol).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct GnssConstellation(pub u8);

impl GnssConstellation {
    pub const NONE: Self = Self(0);
    pub const GPS: Self = Self(1 << 0);
    pub const BEIDOU: Self = Self(1 << 1);
    pub const GLONASS: Self = Self(1 << 2);
    pub const GALILEO: Self = Self(1 << 3);
    pub const QZSS: Self = Self(1 << 4);
    pub const SBAS: Self = Self(1 << 5);

    #[inline(always)]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    #[inline(always)]
    pub const fn contains(self, required: Self) -> bool {
        (self.0 & required.0) == required.0
    }
}

/// 32-byte ($2^5$) fixed-point, zero-float, receiver-agnostic GNSS solution.
///
/// Shared across `hal-traits`, `kernel`, `drivers::gnss`, and `.mod`/`.krx` modules so any
/// GNSS backend (internal UART/muxed `ATGM336H`, external K-plug NMEA/u-blox receiver,
/// BLE-bridged phone GNSS, or simulator) publishes the exact same zero-copy geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct GnssFix {
    /// Latitude in degrees × 10^7 (signed: negative = South).
    pub lat_e7: i32,
    /// Longitude in degrees × 10^7 (signed: negative = West).
    pub lon_e7: i32,
    /// Altitude in decimeters (0.1 m) above mean sea level.
    pub alt_dm: i32,
    /// UTC time encoded as `HH * 10000 + MM * 100 + SS`.
    pub utc_hhmmss: u32,
    /// UTC date encoded as `DD * 10000 + MM * 100 + YY`.
    pub date_ddmmyy: u32,
    /// Ground speed in cm/s (converted from knots when parsed from RMC).
    pub speed_cms: u16,
    /// Course over ground in 0.01 degrees (`0..35999`).
    pub course_cdeg: u16,
    /// Horizontal Dilution of Precision × 100 (`9999` = unknown; `< 150` = strong sky, `> 500` = degraded).
    pub hdop_e2: u16,
    /// Satellites currently used in fix (`0..=99`).
    pub sats: u8,
    /// NMEA fix quality (`0` = invalid, `1` = GPS/SPS, `2` = DGPS/SBAS).
    pub fix_quality: u8,
    /// Active / observed constellations bitmask ([`GnssConstellation`]).
    pub constellations: u8,
    /// Strongest tracked satellite C/N0 in dB-Hz (`0` if GSV not parsed).
    pub peak_cn0_db: u8,
    /// Non-zero once RMC `A` (valid) or GGA `fix_quality > 0` has been decoded.
    pub valid: bool,
    /// Reserved alignment padding.
    pub reserved: u8,
}

const _: () = assert!(core::mem::size_of::<GnssFix>() == 32);

impl GnssFix {
    /// Converts a valid GNSS UTC fix (`date_ddmmyy` + `utc_hhmmss`) to Unix UTC seconds.
    ///
    /// Maps two-digit NMEA years `00..=99` to `2000..=2099` using Howard Hinnant's O(1)
    /// zero-float Gregorian civil-to-days algorithm. Returns `None` if `!self.valid` or
    /// any calendar/time field is missing or out of range.
    pub const fn to_unix_epoch(&self) -> Option<u32> {
        if !self.valid || self.date_ddmmyy == 0 {
            return None;
        }
        let day = (self.date_ddmmyy / 10_000) as u8;
        let month = ((self.date_ddmmyy / 100) % 100) as u8;
        let year = 2000 + (self.date_ddmmyy % 100) as u16;

        let hour = (self.utc_hhmmss / 10_000) as u8;
        let min = ((self.utc_hhmmss / 100) % 100) as u8;
        let sec = (self.utc_hhmmss % 100) as u8;

        if month < 1 || month > 12 || hour > 23 || min > 59 || sec > 59 {
            return None;
        }
        let is_leap = (year % 4 == 0) && ((year % 100 != 0) || (year % 400 == 0));
        let dim = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => {
                if is_leap {
                    29
                } else {
                    28
                }
            }
            _ => return None,
        };
        if day < 1 || day > dim {
            return None;
        }

        let y = (year as i32) - if month <= 2 { 1 } else { 0 };
        let era = if y >= 0 { y } else { y - 399 } / 400;
        let yoe = (y - era * 400) as u32;
        let m = month as u32;
        let d = day as u32;
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        let days = (era * 146_097 + (doe as i32) - 719_468) as i64;
        let secs = days * 86_400 + (hour as i64) * 3600 + (min as i64) * 60 + (sec as i64);
        if secs < 0 || secs > u32::MAX as i64 {
            None
        } else {
            Some(secs as u32)
        }
    }
}

/// Optional facet: platform-agnostic GNSS receiver & 1 PPS timing (`CoprocClass::GNSS_TIMING`).
///
/// Implemented by `.mod` daemons (e.g. `gnss.mod` over NMEA/CASIC/UBX) or smart coprocessors.
/// Volatile mode changes MUST NOT burn receiver NVM/flash unless explicitly confirmed.
pub trait CoprocGnss {
    fn set_constellations(&mut self, mask: GnssConstellation) -> Result<(), ()>;
    fn set_update_rate_hz(&mut self, hz: u8) -> Result<(), ()>;
    fn cold_start(&mut self) -> Result<(), ()>;
    fn poll_fix(&mut self) -> Option<GnssFix>;
}

/// Optional facet: BLE Central & HID peripheral hub (`CoprocClass::PERIPH_HUB` / `HID_GADGET`).
pub trait CoprocPeriphHub {
    fn set_scan(&mut self, enable: bool) -> Result<(), ()>;
    fn connect_peer(&mut self, mac: &[u8; 6]) -> Result<(), ()>;
    fn send_hid_report(&mut self, report: &[u8]) -> Result<(), ()>;
}

/// Zero-Sized Type coprocessor for boards without an onboard auxiliary chip
/// (`UV-K1`, `UV-K5v3`, `DP32G030`). Costs `0 B` of Flash and `0 B` of SRAM.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoCoproc;

const _: () = assert!(core::mem::size_of::<NoCoproc>() == 0);

impl CoprocLink for NoCoproc {
    const DESC: CoprocDescriptor = CoprocDescriptor::NONE;

    #[inline(always)]
    fn set_power(&mut self, _on: bool) {}

    #[inline(always)]
    fn set_baud(&mut self, _baud: u32) {}

    #[inline(always)]
    fn write(&mut self, _data: &[u8]) -> usize {
        0
    }

    #[inline(always)]
    fn try_read_byte(&mut self) -> Option<u8> {
        None
    }
}
