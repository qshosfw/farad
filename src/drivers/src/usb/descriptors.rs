//! USB 2.0 Standard and Class Descriptors for PY32F071.
//!
//! Provides compile-time generated, feature-gated descriptor sets for:
//! - Standalone USB CDC ACM (Virtual COM Port)
//! - Standalone USB MSC (Mass Storage Class / Disk)
//! - Composite USB Device (CDC ACM + Mass Storage Class)

// ── Standard Descriptor Types ───────────────────────────────────────────────
pub const DESC_TYPE_DEVICE: u8 = 1;
pub const DESC_TYPE_CONFIGURATION: u8 = 2;
pub const DESC_TYPE_STRING: u8 = 3;
pub const DESC_TYPE_INTERFACE: u8 = 4;
pub const DESC_TYPE_ENDPOINT: u8 = 5;
pub const DESC_TYPE_DEVICE_QUALIFIER: u8 = 6;
pub const DESC_TYPE_INTERFACE_ASSOCIATION: u8 = 11;
pub const DESC_TYPE_CS_INTERFACE: u8 = 0x24;

// ── Endpoint Definitions ───────────────────────────────────────────────────
pub const EP0_SIZE: u8 = 64;

// CDC Endpoints
pub const CDC_EP_NOTIF: u8 = 0x83; // EP3 IN Interrupt
pub const CDC_NOTIF_SIZE: u8 = 16;

pub const CDC_EP_IN: u8 = 0x81; // EP1 IN Bulk (DeltaFW / F4HWN standard)
pub const CDC_EP_OUT: u8 = 0x02; // EP2 OUT Bulk

pub const CDC_DATA_SIZE: u8 = 64;

// ── Standard Device Descriptor ──────────────────────────────────────────────
pub static DEVICE_DESCRIPTOR: [u8; 18] = [
    18,               // bLength
    DESC_TYPE_DEVICE, // bDescriptorType
    0x00,
    0x02, // bcdUSB: USB 2.0
    #[cfg(feature = "usb_cdc")]
    0xEF, // bDeviceClass: Miscellaneous (IAD) - standard for modern CDC & Composite
    #[cfg(not(feature = "usb_cdc"))]
    0x00, // bDeviceClass: Defined at interface level
    0x02, // bDeviceSubClass: Common Class
    0x01, // bDeviceProtocol: Interface Association
    EP0_SIZE, // bMaxPacketSize0 (64 bytes)
    0xB7,
    0x36, // idVendor (0x36B7 - Puya / Farad)
    0xFF,
    0xFF, // idProduct (0xFFFF - matches DeltaFW & standard Puya CDC tools)
    0x00,
    0x01, // bcdDevice (1.00)
    1,    // iManufacturer (String index 1)
    2,    // iProduct (String index 2)
    3,    // iSerialNumber (String index 3)
    1,    // bNumConfigurations
];

// ── Configuration Descriptor ────────────────────────────────────────────────
#[cfg(feature = "usb_cdc")]
pub static CONFIG_DESCRIPTOR: [u8; 9 + 8 + 9 + 5 + 5 + 4 + 5 + 7 + 9 + 7 + 7] = [
    // 1. Configuration Header (9 bytes)
    9,
    DESC_TYPE_CONFIGURATION,
    (9 + 8 + 9 + 5 + 5 + 4 + 5 + 7 + 9 + 7 + 7) as u8,
    0,
    2,    // bNumInterfaces: 2
    1,    // bConfigurationValue
    5,    // iConfiguration: String 5 (Live Power Telemetry e.g. "Supply: 8.12v")
    0xC0, // bmAttributes: Self-Powered
    50,   // bMaxPower: 100mA
    // 2. IAD
    8,
    DESC_TYPE_INTERFACE_ASSOCIATION,
    0,
    2,
    0x02,
    0x02,
    0x01,
    4, // iFunction: String 4 ("Serial")
    // 3. CDC Comm Interface 0
    9,
    DESC_TYPE_INTERFACE,
    0,
    0,
    1,
    0x02,
    0x02,
    0x01,
    4, // iInterface: String 4 ("Serial")
    5,
    DESC_TYPE_CS_INTERFACE,
    0x00,
    0x10,
    0x01,
    5,
    DESC_TYPE_CS_INTERFACE,
    0x01,
    0x00,
    1,
    4,
    DESC_TYPE_CS_INTERFACE,
    0x02,
    0x02,
    5,
    DESC_TYPE_CS_INTERFACE,
    0x06,
    0,
    1,
    7,
    DESC_TYPE_ENDPOINT,
    CDC_EP_NOTIF,
    0x03,
    CDC_NOTIF_SIZE,
    0,
    10,
    // 4. CDC Data Interface 1
    9,
    DESC_TYPE_INTERFACE,
    1,
    0,
    2,
    0x0A,
    0x00,
    0x00,
    6, // iInterface: String 6 (Hardware MAC e.g. "MAC: 02:4A:...")
    7,
    DESC_TYPE_ENDPOINT,
    CDC_EP_OUT,
    0x02,
    CDC_DATA_SIZE,
    0,
    0,
    7,
    DESC_TYPE_ENDPOINT,
    CDC_EP_IN,
    0x02,
    CDC_DATA_SIZE,
    0,
    0,
];

// Fallback if CDC is disabled (base USB)
#[cfg(not(feature = "usb_cdc"))]
pub static CONFIG_DESCRIPTOR: [u8; 9] = [9, DESC_TYPE_CONFIGURATION, 9, 0, 0, 1, 0, 0xC0, 50];

// ── Standard String Descriptors ─────────────────────────────────────────────
pub static STRING_LANGID: [u8; 4] = [
    4,
    DESC_TYPE_STRING,
    0x09,
    0x04, // 0x0409 English (US)
];
