//! Platform-Agnostic Coprocessor (`CPRC`) Contract over RigWire `CH_COPROC (0x05)`,
//! Runtime Capability Model, Module-Owned UI Overlay Lease & 7-Gate Zero-Brick OTA.
//!
//! # Zero Extra Framer & Zero Kernel UI Bloat
//! - **Transport**: Native Farad coprocessors (Bluetooth, LoRa, Wi-Fi, Voice DSP, GNSS,
//!   Sensor Hub, FPGA, or K-plug TNC) reuse **RigWire (`WireHeader` 8 B, `CH_COPROC = 0x05`)**
//!   directly — **0 B** duplicate framer/CRC/parser in internal MCU Flash. Legacy/stock
//!   protocols (`StockOem`, `Nmea`, `Kiss`, `At`) are translated by `.mod` daemons on SPI NOR.
//! - **UI Ownership**: All dialogs, PIN/passkey prompts, toasts, banners, device scanners,
//!   waterfalls, and OTA wizards are drawn directly by `.mod` daemons and `.krx` apps via
//!   [`UiOverlayLease`] — never hardcoded in the kernel.

use crate::wire::header::{WireHeader, CH_COPROC, WIRE_IDENT_V2};

/// Version prefix emitted by standard `CPRC` coprocessor runtimes (`"CPRC-"`).
/// Legacy `"FARAD-CP"` / `"FARAD-BT"` prefixes remain accepted for backwards compatibility.
pub const CPRC_BANNER_PREFIX: &[u8] = b"CPRC-";
pub const FARAD_COPROC_BANNER_PREFIX: &[u8] = b"FARAD-CP";
pub const FARAD_BT_BANNER_ALIAS: &[u8] = b"FARAD-BT";

/// Version prefix emitted by community homebrew `CPRC` firmware (`"HBRW-"`).
pub const HOMEBREW_COPROC_BANNER_PREFIX: &[u8] = b"HBRW-";

/// `CPRC` logical classes carried inside RigWire `CH_COPROC (0x05)` `op` byte:
/// `op = (class << 4) | sub_op` (16 classes × 16 opcodes = 256 zero-overhead RPCs!).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CprcClass {
    Control = 0,
    Transport = 1,
    Radio2g4 = 2,
    RadioSubGhz = 3,
    PeriphHub = 4,
    HidGadget = 5,
    AudioDsp = 6,
    Crypto = 7,
    Compute = 8,
    NetworkIp = 9,
    GnssTiming = 10,
    SensorIo = 11,
    Spool = 12,
    SecurityAuth = 13,
    Dfu = 14,
    PowerPmu = 15,
}

impl CprcClass {
    #[inline(always)]
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Control),
            1 => Some(Self::Transport),
            2 => Some(Self::Radio2g4),
            3 => Some(Self::RadioSubGhz),
            4 => Some(Self::PeriphHub),
            5 => Some(Self::HidGadget),
            6 => Some(Self::AudioDsp),
            7 => Some(Self::Crypto),
            8 => Some(Self::Compute),
            9 => Some(Self::NetworkIp),
            10 => Some(Self::GnssTiming),
            11 => Some(Self::SensorIo),
            12 => Some(Self::Spool),
            13 => Some(Self::SecurityAuth),
            14 => Some(Self::Dfu),
            15 => Some(Self::PowerPmu),
            _ => None,
        }
    }

    /// Pack `(class, sub_op)` into a single RigWire `WireHeader::op` byte (`sub_op` in `0..=15`).
    #[inline(always)]
    pub const fn pack_op(self, sub_op: u8) -> u8 {
        ((self as u8) << 4) | (sub_op & 0x0F)
    }

    /// Unpack a RigWire `CH_COPROC` `op` byte into `(CprcClass, sub_op)`.
    #[inline(always)]
    pub const fn unpack_op(op: u8) -> (Self, u8) {
        let cls = match Self::from_u8(op >> 4) {
            Some(c) => c,
            None => Self::Control,
        };
        (cls, op & 0x0F)
    }

    /// Construct a standard 8-byte RigWire `WireHeader` on `CH_COPROC (0x05)`.
    #[inline(always)]
    pub const fn wire_header(self, sub_op: u8, seq: u16, flags: u8, len: u16) -> WireHeader {
        WireHeader {
            ident_ver: WIRE_IDENT_V2,
            flags,
            channel: CH_COPROC,
            op: self.pack_op(sub_op),
            seq,
            len,
        }
    }
}

/// Canonical `CPRC` control sub-opcodes (`CprcClass::Control`, `0..=15`).
pub mod ctrl_op {
    pub const HELLO_IND: u8 = 0x01;
    pub const NEGOTIATE_REQ: u8 = 0x02;
    pub const NEGOTIATE_RSP: u8 = 0x03;
    pub const LINK_STATE_IND: u8 = 0x04;
    pub const SET_NAME_REQ: u8 = 0x05;
    pub const SET_BAUD_REQ: u8 = 0x06;
    pub const FLOW_CREDITS: u8 = 0x07;
}

/// Canonical `CPRC` peripheral-hub & BLE Central/GATT host sub-opcodes (`CprcClass::PeriphHub`, `0..=15`).
///
/// Enables any app to scan passive telemetry broadcasts (BTHome, RuuviTag, GATT `0x181A`),
/// connect as a BLE Central to arbitrary GATT peripherals (Meshtastic nodes, environmental
/// sensors, wireless PTT fobs, external GNSS), and read/write/subscribe characteristics.
pub mod hub_op {
    pub const SCAN_SET: u8 = 0x01;
    pub const SCAN_RESULT_IND: u8 = 0x02;
    pub const PEER_CONNECT: u8 = 0x03;
    pub const REMOTE_PTT_IND: u8 = 0x04;
    pub const SENSOR_SAMPLE_IND: u8 = 0x05;
    pub const PEER_DISCONNECT: u8 = 0x06;
    /// Discover 16-bit or 128-bit GATT services and characteristics on a connected peer.
    pub const GATT_DISCOVER: u8 = 0x07;
    /// Read a GATT characteristic handle (`peer_handle`, `attr_handle`).
    pub const GATT_READ: u8 = 0x08;
    /// Write a GATT characteristic (`peer_handle`, `attr_handle`, `with_response`, payload).
    pub const GATT_WRITE: u8 = 0x09;
    /// Enable/disable GATT CCCD notifications or indications on a characteristic handle.
    pub const GATT_SUBSCRIBE: u8 = 0x0A;
    /// Asynchronous GATT read response, notification, or indication payload from a peer.
    pub const GATT_DATA_IND: u8 = 0x0B;
    /// Configure passive scan filter (service UUID, manufacturer ID, minimum RSSI).
    pub const ADV_FILTER_SET: u8 = 0x0C;
}

/// Canonical `CPRC` authentication / pairing sub-opcodes (`CprcClass::SecurityAuth`, `0..=15`).
pub mod auth_op {
    /// Coprocessor -> Host `.mod`: request user confirmation / PIN display / PIN entry / OOB.
    pub const PROMPT_IND: u8 = 0x01;
    /// Host `.mod` -> Coprocessor: user accepted/rejected or entered 6-digit passkey.
    pub const RESPONSE_REQ: u8 = 0x02;
    /// Coprocessor -> Host `.mod`: authentication/pairing completed.
    pub const RESULT_IND: u8 = 0x03;
    /// Host `.mod` -> Coprocessor: list or clear trusted peer credentials.
    pub const TRUST_STORE_CMD: u8 = 0x04;
}

/// Canonical `CPRC` radio packet & agile-modem sub-opcodes (`Radio2g4` / `RadioSubGhz`, `0..=15`).
pub mod radio_op {
    pub const CONFIGURE: u8 = 0x01;
    pub const PACKET_TX: u8 = 0x02;
    pub const PACKET_RX_IND: u8 = 0x03;
    pub const RSSI_SWEEP_REQ: u8 = 0x04;
    pub const RSSI_SWEEP_IND: u8 = 0x05;
    /// Direct synthesizer carrier / tone control (CW, WSPR, FT8, narrowband FSK, direct-FM).
    pub const CARRIER_CTL: u8 = 0x06;
    /// Raw promiscuous packet sniffer (arbitrary sync word, whitening/CRC bypass).
    pub const SNIFF_CTL: u8 = 0x07;
    /// Query dynamic RF modem limits (VCO min/max MHz, PA min/max dBm, rate range, RSSI period).
    pub const MODEM_CAPS_REQ: u8 = 0x08;
    /// Response carrying [`RadioModemCaps`] (`16 B`).
    pub const MODEM_CAPS_RSP: u8 = 0x09;
    /// Apply a full non-proprietary 32-byte [`kern_platform_traits::coproc::RawRfModemConfig`].
    pub const SET_MODEM_CFG: u8 = 0x0A;
    /// Read back the active 32-byte [`kern_platform_traits::coproc::RawRfModemConfig`].
    pub const GET_MODEM_CFG: u8 = 0x0B;
}

/// Canonical `CPRC` GNSS & timing sub-opcodes (`CprcClass::GnssTiming`, `0..=15`).
///
/// Transport- and vendor-agnostic: works identically whether backed by an internal NMEA/CASIC
/// module (`gnss.mod`), an external u-blox K-plug receiver, or a BLE-bridged companion GNSS.
pub mod gnss_op {
    /// Push updated 32-byte [`kern_platform_traits::coproc::GnssFix`].
    pub const FIX_IND: u8 = 0x01;
    /// Request volatile constellation mask (`GnssConstellation`; never burns module flash).
    pub const SET_CONSTELLATION: u8 = 0x02;
    /// Set fix output rate in Hz (`1..=10`).
    pub const SET_RATE: u8 = 0x03;
    /// Query receiver chip/firmware/active-mode identity.
    pub const GET_INFO: u8 = 0x04;
    /// Receiver identity text response (`IC=`, `SW=`, `MO=`).
    pub const INFO_RSP: u8 = 0x05;
    /// Trigger volatile cold start (clears ephemeris/almanac without touching NVM).
    pub const COLD_START: u8 = 0x06;
    /// Push 16-byte [`GnssSatSummary`] per-constellation satellite & C/N0 diagnostics.
    pub const SAT_SUMMARY_IND: u8 = 0x07;
    /// Optional raw NMEA/protocol line stream for diagnostic terminal apps (`gnss-diag.krx`).
    pub const RAW_SENTENCE_IND: u8 = 0x08;
}

/// Canonical `CPRC` DFU sub-opcodes (`CprcClass::Dfu`, `0..=15`).
pub mod dfu_op {
    pub const ENTER_BOOTLOADER: u8 = 0x01;
    pub const ENTER_WIRELESS_OTA_HOLD: u8 = 0x02;
    pub const FLASH_PAGE_REQ: u8 = 0x03;
    pub const FLASH_PAGE_RSP: u8 = 0x04;
    pub const VERIFY_AND_REBOOT: u8 = 0x05;
    pub const CONFIRM_BOOT: u8 = 0x06;
}

/// Operating mode negotiated by Farad / a coprocessor `.mod` daemon.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum CoprocMode {
    /// Rail powered down and bus pins hi-Z to prevent back-powering.
    Off = 0,
    /// Rail powered on; awaiting startup banner or RigWire `CH_COPROC::HELLO_IND`.
    Booting = 1,
    /// Unmodified factory OEM or legacy module (only `stock_classes` active).
    StockCompat = 2,
    /// Native `Farad-Coproc` firmware speaking RigWire `CH_COPROC` (full `hw_classes`).
    Native = 3,
    /// Community homebrew `CPRC` firmware (dynamic subset of `hw_classes`).
    Homebrew = 4,
    /// Host holds bus quiet & sleep inhibited while external peer flashes coprocessor wirelessly.
    DfuWirelessHold = 5,
    /// Zero-copy `SerialRouter` `PortMode::Bridge` (`USB CDC <-> Coproc bus`) for direct flash/debug.
    DfuBusBridge = 6,
}

/// 16-byte ($2^4$) live coprocessor capability & status snapshot published to `.krx` apps.
///
/// Explicitly separates `hw_classes` (silicon + PCB capability) from `active_classes`
/// (what the currently running stock or modded firmware provides).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct CoprocRuntimeCaps {
    /// Silicon + PCB capability bitmask (`CoprocClass`).
    pub hw_classes: u32,
    /// Currently active firmware capability bitmask (`CoprocClass`).
    pub active_classes: u32,
    /// Current [`CoprocMode`] (`u8`).
    pub mode: u8,
    /// Coprocessor firmware tier (`0=Absent, 1=StockOem, 2=FaradModded, 3=Homebrew`).
    pub tier: u8,
    /// Number of trusted/bonded peers stored.
    pub trusted_count: u8,
    /// Last link RSSI in dBm (`0` when disconnected or non-RF).
    pub rssi_dbm: i8,
    /// Active link state (`0=idle, 1=discovering/ready, 2=connected, 3=authenticated`).
    pub link_state: u8,
    /// Coprocessor slot index (`0..3`).
    pub slot: u8,
    /// Reserved alignment padding.
    pub reserved: [u8; 2],
}

const _: () = assert!(core::mem::size_of::<CoprocRuntimeCaps>() == 16);

impl CoprocRuntimeCaps {
    /// Returns `true` if `required_mask` is physically supported by silicon/PCB, but requires
    /// upgrading from stock OEM firmware to native `Farad-Coproc`.
    #[inline]
    pub const fn needs_coproc_mod(&self, required_mask: u32) -> bool {
        (self.hw_classes & required_mask) == required_mask
            && (self.active_classes & required_mask) != required_mask
    }
}

/// 16-byte ($2^4$) dynamic RF modem capability report returned by `radio_op::MODEM_CAPS_RSP`.
///
/// Allows `.krx` apps (spectrum waterfall, 2.4 GHz mesh, beacon exciter, sniffer) to adapt
/// dynamically to any auxiliary RF chip (`PHY6235SC`, `SX1262`, `nRF52`, `ESP32-C6`) with
/// zero hardcoded chip assumptions in the kernel or apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct RadioModemCaps {
    /// Minimum tunable frequency in MHz (e.g. `2360` or `2400` for 2.4 GHz, `150` for sub-GHz).
    pub min_freq_mhz: u16,
    /// Maximum tunable frequency in MHz (e.g. `2520` or `2484` for 2.4 GHz, `960` for sub-GHz).
    pub max_freq_mhz: u16,
    /// Minimum supported symbol rate in kbps (e.g. `31` for `PHY6235SC` `31.25 kbps` GFSK).
    pub min_rate_kbps: u16,
    /// Maximum supported symbol rate in kbps (e.g. `2000` for BLE 2M PHY).
    pub max_rate_kbps: u16,
    /// Minimum TX power in dBm (e.g. `-20`).
    pub min_tx_dbm: i8,
    /// Maximum TX power in dBm (e.g. `+10` nominal, `+12` overdrive).
    pub max_tx_dbm: i8,
    /// RSSI hardware sampling period in microseconds (e.g. `8` for `PHY6235SC` `125 kS/s`).
    pub rssi_period_us: u16,
    /// Feature bitmask (`bit 0`: GFSK, `bit 1`: direct CW/frac-N, `bit 2`: raw sniff,
    /// `bit 3`: ESB/nRF24 framing, `bit 4`: LoRa CSS, `bit 5`: BLE 5.x concurrent).
    pub modem_flags: u32,
}

const _: () = assert!(core::mem::size_of::<RadioModemCaps>() == 16);

impl RadioModemCaps {
    pub const FLAG_GFSK: u32 = 1 << 0;
    pub const FLAG_DIRECT_CARRIER: u32 = 1 << 1;
    pub const FLAG_RAW_SNIFF: u32 = 1 << 2;
    pub const FLAG_ESB_NRF24: u32 = 1 << 3;
    pub const FLAG_LORA_CSS: u32 = 1 << 4;
    pub const FLAG_BLE_CONCURRENT: u32 = 1 << 5;
}

/// 16-byte ($2^4$) per-constellation GNSS reception summary (`gnss_op::SAT_SUMMARY_IND`).
///
/// Enables instant antenna/interference diagnostics (e.g. detecting pinched-cable GPS/GLONASS
/// deafness or confirming SBAS EGNOS/WAAS lock) in `gnss-diag.krx` with zero kernel UI code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct GnssSatSummary {
    /// Tracked satellites per constellation: `[GPS, BeiDou, GLONASS, Galileo, QZSS, SBAS]`.
    pub tracked: [u8; 6],
    /// Strongest C/N0 (dB-Hz) per constellation: `[GPS, BeiDou, GLONASS, Galileo, QZSS, SBAS]`.
    pub peak_cn0_db: [u8; 6],
    /// Bitmask of constellations currently enabled (`GnssConstellation`).
    pub active_mask: u8,
    /// Bitmask of constellations confirmed receiving >= 25 dB-Hz (`GnssConstellation`).
    pub healthy_mask: u8,
    /// Current HDOP × 100 (`9999` = unknown).
    pub hdop_e2: u16,
}

const _: () = assert!(core::mem::size_of::<GnssSatSummary>() == 16);

/// Transport-agnostic authentication / pairing method (BLE SMP, Wi-Fi WPS, LoRa key exchange, RigWire).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum AuthMethod {
    JustWorks = 0,
    /// Radio displays a 6-digit PIN/code (`000000..999999`) for the user to enter on the peer.
    PasskeyDisplay = 1,
    /// User enters a 6-digit PIN/code shown on the peer using the radio's keypad.
    PasskeyEntry = 2,
    /// Both devices display a 6-digit number; user presses `MENU` (Confirm) or `EXIT` (Reject).
    NumericComparison = 3,
    /// Out-of-Band key exchange (QR code on LCD, short-range RF, or physical contact).
    OutOfBand = 4,
}

/// 16-byte ($2^4$) IPC event passed from a `.mod` daemon to its UI overlay/app for authentication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct AuthPrompt {
    /// 6-digit PIN/passkey (`0..=999_999`), or `0` for `PasskeyEntry` / `JustWorks`.
    pub passkey: u32,
    /// Peer 6-byte identifier (BLE MAC, LoRa node ID, Wi-Fi BSSID, etc.).
    pub peer_id: [u8; 6],
    /// [`AuthMethod`] (`u8`).
    pub method: u8,
    /// Coprocessor slot (`0..3`).
    pub slot: u8,
    /// Remaining timeout in seconds before auto-rejecting.
    pub timeout_sec: u8,
    /// Flags (bit 0: MITM required, bit 1: persist trust/bond, bit 2: authenticated AEAD/LESC).
    pub flags: u8,
    pub reserved: [u8; 2],
}

const _: () = assert!(core::mem::size_of::<AuthPrompt>() == 16);

/// Generic overlay layer requested by a `.mod` daemon or `.krx` app so userland modules draw
/// their own modals, notifications, toasts, and status banners with **0 B** kernel UI bloat.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum UiOverlayKind {
    /// Non-blocking bottom/top toast banner (auto-dismisses after `ttl_ms`; does not steal keys).
    Toast = 0,
    /// Interactive modal dialog (e.g. 6-digit Pairing PIN, OTA Confirm); receives keypad focus.
    Modal = 1,
    /// Persistent compact status badge (e.g. wireless PTT active, LoRa RX, BLE linked).
    StatusBadge = 2,
    /// Fullscreen takeover (e.g. live OTA progress / recovery screen).
    Fullscreen = 3,
}

/// 8-byte ($2^3$) lease token granting a `.mod` daemon or `.krx` app permission to render an
/// overlay on top of the active foreground app and optionally capture keypad events.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct UiOverlayLease {
    /// Process / package ID owning this overlay (`0` = unleased).
    pub owner_pid: u16,
    /// [`UiOverlayKind`] (`u8`).
    pub kind: u8,
    /// Priority (`0` = low/toast, `128` = normal modal, `255` = critical safety/OTA).
    pub priority: u8,
    /// Flags (bit 0: capture keypad focus, bit 1: dim/invert backdrop, bit 2: dismiss on EXIT).
    pub flags: u8,
    /// Reserved alignment byte.
    pub reserved: u8,
    /// Auto-dismiss time-to-live in milliseconds (`0` = manual release).
    pub ttl_ms: u16,
}

const _: () = assert!(core::mem::size_of::<UiOverlayLease>() == 8);

impl UiOverlayLease {
    pub const FLAG_CAPTURE_KEYS: u8 = 1 << 0;
    pub const FLAG_DIM_BACKDROP: u8 = 1 << 1;
    pub const FLAG_DISMISS_ON_EXIT: u8 = 1 << 2;
}

/// High-level lifecycle state for zero-bootloader-modification wireless OTA radio flashing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RadioOtaStage {
    Idle = 0,
    StagingToExtFlash = 1,
    Verifying = 2,
    ReadyToCommit = 3,
    Rejected = 4,
}

/// 7-Gate Zero-Brick Pre-Flight Checklist enforced by `dfu.mod` before erasing internal Flash.
///
/// Every single gate bit MUST be set (`ALL_REQUIRED`) before the `< 512 B` SRAM trampoline
/// is permitted to touch `app_origin..app_limit`. The factory bootloader (`< app_origin`) is
/// unconditionally write-fenced and never modified.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct OtaPreflightGates(pub u16);

impl OtaPreflightGates {
    pub const DIGEST_OK: u16 = 1 << 0;
    pub const AUTH_OK: u16 = 1 << 1;
    pub const TARGET_OK: u16 = 1 << 2;
    pub const ROLLBACK_OK: u16 = 1 << 3;
    pub const VECTORS_OK: u16 = 1 << 4;
    pub const POWER_OK: u16 = 1 << 5;
    pub const GOLDEN_BACKUP_OK: u16 = 1 << 6;

    pub const ALL_REQUIRED: u16 = Self::DIGEST_OK
        | Self::AUTH_OK
        | Self::TARGET_OK
        | Self::ROLLBACK_OK
        | Self::VECTORS_OK
        | Self::POWER_OK
        | Self::GOLDEN_BACKUP_OK;

    #[inline(always)]
    pub const fn is_safe_to_commit(self) -> bool {
        (self.0 & Self::ALL_REQUIRED) == Self::ALL_REQUIRED
    }
}

/// Classify a coprocessor's startup banner into its active [`CoprocMode`].
#[inline]
pub fn classify_banner(version: &[u8]) -> CoprocMode {
    if (version.len() >= FARAD_COPROC_BANNER_PREFIX.len()
        && &version[..FARAD_COPROC_BANNER_PREFIX.len()] == FARAD_COPROC_BANNER_PREFIX)
        || (version.len() >= FARAD_BT_BANNER_ALIAS.len()
            && &version[..FARAD_BT_BANNER_ALIAS.len()] == FARAD_BT_BANNER_ALIAS)
    {
        CoprocMode::Native
    } else if version.len() >= HOMEBREW_COPROC_BANNER_PREFIX.len()
        && &version[..HOMEBREW_COPROC_BANNER_PREFIX.len()] == HOMEBREW_COPROC_BANNER_PREFIX
    {
        CoprocMode::Homebrew
    } else {
        CoprocMode::StockCompat
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cprc_structs_preserve_power_of_two_geometries() {
        assert_eq!(core::mem::size_of::<CoprocRuntimeCaps>(), 16);
        assert_eq!(core::mem::size_of::<RadioModemCaps>(), 16);
        assert_eq!(core::mem::size_of::<GnssSatSummary>(), 16);
        assert_eq!(core::mem::size_of::<AuthPrompt>(), 16);
        assert_eq!(core::mem::size_of::<UiOverlayLease>(), 8);
    }

    #[test]
    fn cprc_reuses_rigwire_ch_coproc_header_cleanly() {
        let hdr = CprcClass::SecurityAuth.wire_header(auth_op::PROMPT_IND, 42, 0, 16);
        assert_eq!(hdr.channel, CH_COPROC);
        assert_eq!(
            CprcClass::unpack_op(hdr.op),
            (CprcClass::SecurityAuth, auth_op::PROMPT_IND)
        );
        assert_eq!(hdr.seq, 42);
        assert_eq!(hdr.len, 16);
    }

    #[test]
    fn banner_classification_handles_generic_bt_and_homebrew() {
        assert_eq!(
            classify_banner(b"UVK-BT.1.2.3\0\0\0\0"),
            CoprocMode::StockCompat
        );
        assert_eq!(classify_banner(b"FARAD-CP-LORA\0\0\0"), CoprocMode::Native);
        assert_eq!(classify_banner(b"FARAD-BT-0.1.0\0\0"), CoprocMode::Native);
        assert_eq!(
            classify_banner(b"HBRW-MESH-1.0\0\0\0"),
            CoprocMode::Homebrew
        );
    }

    #[test]
    fn runtime_caps_detect_upgradeable_stock_features() {
        let stock = CoprocRuntimeCaps {
            hw_classes: (1 << 0) | (1 << 1) | (1 << 12),
            active_classes: 1 << 0,
            mode: CoprocMode::StockCompat as u8,
            tier: 1,
            trusted_count: 0,
            rssi_dbm: 0,
            link_state: 1,
            slot: 0,
            reserved: [0; 2],
        };
        assert!(!stock.needs_coproc_mod(1 << 0));
        assert!(stock.needs_coproc_mod(1 << 1));
        assert!(!stock.needs_coproc_mod(1 << 8));
    }

    #[test]
    fn ota_preflight_requires_all_seven_gates() {
        assert!(
            !OtaPreflightGates(OtaPreflightGates::ALL_REQUIRED & !OtaPreflightGates::POWER_OK)
                .is_safe_to_commit()
        );
        assert!(OtaPreflightGates(OtaPreflightGates::ALL_REQUIRED).is_safe_to_commit());
    }
}
