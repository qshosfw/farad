//! Orthogonal, zero-cost hardware capability bitmasks (`RfCaps`, `IoCaps`, `HwCaps`).
//!
//! Capabilities describe *what* a radio platform can do — never *which* chip or board model
//! implements it. Portable drivers, kernel services, and userland packages branch on these
//! bits (const-folded to `0 B` overhead at compile time or queried via `TargetGeometry` at
//! runtime) rather than on board names.

/// Orthogonal RF frontend & demodulation capability bitmask (`4 B`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct RfCaps(pub u32);

impl RfCaps {
    pub const NONE: Self = Self(0);
    /// Primary VHF/UHF FM/NFM transceiver.
    pub const VHF_UHF: Self = Self(1 << 0);
    /// Shortwave / HF reception (any architecture: dedicated IC, superhet, or SDR).
    pub const HF_RX: Self = Self(1 << 1);
    /// Broadcast WFM reception (64–108 MHz).
    pub const WFM_RX: Self = Self(1 << 2);
    /// Closed-loop PA power control / ALC feedback.
    pub const CLOSED_LOOP_PA: Self = Self(1 << 3);
    /// Buffered discriminator AF tap (APRS / DSP baseband input).
    pub const AF_DISC_TAP: Self = Self(1 << 4);
    /// Airband / AM demodulation.
    pub const AM_RX: Self = Self(1 << 5);
    /// Single-sideband (USB/LSB/CW) demodulation.
    pub const SSB_RX: Self = Self(1 << 6);
    /// Simultaneous independent dual-receiver hardware.
    pub const DUAL_RX: Self = Self(1 << 7);
    /// Hardware FSK / packet baseband modem.
    pub const FSK_MODEM: Self = Self(1 << 8);

    #[inline(always)]
    pub const fn bits(self) -> u32 {
        self.0
    }

    #[inline(always)]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    #[inline(always)]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline(always)]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Orthogonal I/O, input, display-aux, and power capability bitmask (`4 B`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(transparent)]
pub struct IoCaps(pub u32);

impl IoCaps {
    pub const NONE: Self = Self(0);
    /// Native USB device port (CDC / MSC / HID / WebUSB).
    pub const USB_DEVICE: Self = Self(1 << 0);
    /// External wired serial host link (e.g. K-plug UART).
    pub const UART_HOST: Self = Self(1 << 1);
    /// Wireless host/data link (BLE, Wi-Fi, etc.).
    pub const WIRELESS_LINK: Self = Self(1 << 2);
    /// On-board GNSS/GPS positioning receiver.
    pub const GNSS: Self = Self(1 << 3);
    /// Dedicated flashlight / torch LED.
    pub const TORCH: Self = Self(1 << 4);
    /// Multi-channel RGB backlight PWM.
    pub const RGB_BACKLIGHT: Self = Self(1 << 5);
    /// Multi-color RGB status indicator LED.
    pub const RGB_STATUS_LED: Self = Self(1 << 6);
    /// Battery-backed LSE hardware RTC domain retained across power-off.
    pub const VBAT_RTC: Self = Self(1 << 7);
    /// Rotary channel / tuning encoder.
    pub const ROTARY_ENCODER: Self = Self(1 << 8);
    /// Analog hardware volume potentiometer.
    pub const VOLUME_POT: Self = Self(1 << 9);
    /// Fixed/mobile external DC supply (no battery pack; hides battery UI & low-batt TX lock).
    pub const EXTERNAL_POWER: Self = Self(1 << 10);
    /// MCU-controlled soft power-off / STOP retention.
    pub const SOFT_POWER_OFF: Self = Self(1 << 11);
    /// Dedicated third programmable side key (e.g. blue APRS/function key).
    pub const SIDE_KEY_3: Self = Self(1 << 12);

    #[inline(always)]
    pub const fn bits(self) -> u32 {
        self.0
    }

    #[inline(always)]
    pub const fn from_bits(bits: u32) -> Self {
        Self(bits)
    }

    #[inline(always)]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline(always)]
    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Complete board hardware capability pair (`8 B` exact $2^3$).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(C)]
pub struct HwCaps {
    pub rf: RfCaps,
    pub io: IoCaps,
}

const _: () = assert!(core::mem::size_of::<HwCaps>() == 8);

impl HwCaps {
    #[inline(always)]
    pub const fn new(rf: RfCaps, io: IoCaps) -> Self {
        Self { rf, io }
    }

    #[inline(always)]
    pub const fn has_rf(self, cap: RfCaps) -> bool {
        self.rf.contains(cap)
    }

    #[inline(always)]
    pub const fn has_io(self, cap: IoCaps) -> bool {
        self.io.contains(cap)
    }
}
