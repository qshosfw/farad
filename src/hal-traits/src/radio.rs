//! Radio transceiver bus abstraction.

/// Low-level register access to the BK4819/BK4829 radio IC.
pub trait RadioBus {
    /// Read a 16-bit register value.
    fn read_reg(&mut self, addr: u8) -> u16;
    /// Write a 16-bit register value.
    fn write_reg(&mut self, addr: u8, val: u16);
}

/// Pipelined Burst RSSI Sweep Hardware Trait.
pub trait RfBurstSweep {
    fn burst_sweep(&mut self, start_hz: u32, step_hz: u32, out_rssi: &mut [i16]) -> usize;
}

/// Cycle-accurate Symbol Modulation Hardware Trait.
pub trait RfSymbolModulator {
    fn emit_symbol_stream(&mut self, freq_words: &[u16], durations_us: &[u16]) -> Result<(), ()>;
}

/// Zero-cost physical RF chain index (elided on single-chain Tiny boards).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
#[repr(transparent)]
pub struct ChainId(pub u8);

/// Typed RF hardware / bus error (replaces silent zero / `()` failures).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RfError {
    BusFault = 1,
    Timeout = 2,
    Unsupported = 3,
    OutOfRange = 4,
    SafetyBlocked = 5,
    Busy = 6,
}

/// High-level RF silicon role for multi-chip band routing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum RfBackendKind {
    Transceiver = 0,
    BroadcastFm = 1,
    WidebandHf = 2,
    DigitalBaseband = 3,
}

/// Board-level RF transmit safety & hardware emergency cutoff contract (Blueprint Rev 2 §D).
///
/// Implementations must document whether `emergency_tx_off` is an independent hardware
/// PA-enable pin or depends on the transceiver serial bus.
pub trait BoardSafety {
    fn tx_inhibit_asserted(&self) -> bool;
    fn ptt_pressed(&self) -> bool;
    fn emergency_tx_off(&mut self);
    fn is_hardware_tx_off(&self) -> bool;
}

/// Bitflag capabilities advertised per physical RF chain ([`RfChainDescriptor::caps`]).
pub mod rf_cap {
    pub const RX: u16 = 1 << 0;
    pub const TX: u16 = 1 << 1;
    /// Independent simultaneous receiver (true dual-watch & live background panorama).
    pub const DUAL_RX: u16 = 1 << 2;
    /// Can act as a local oscillator (`LO_IN`) for an external superhet / downconverter mixer.
    pub const LO_GEN: u16 = 1 << 3;
    /// Receives intermediate frequency (IF) from an external HF / downconverter mixer.
    pub const HF_IF: u16 = 1 << 4;
    /// Dedicated broadcast WFM receiver (e.g. `RDA5807M`, `BK1080`).
    pub const WFM: u16 = 1 << 5;
    /// Wideband HF/SSB tuner (e.g. `Si4732`).
    pub const WIDEBAND_HF: u16 = 1 << 6;
    /// Hardware multi-band front-end filter matrix.
    pub const AUTO_FILTER: u16 = 1 << 7;
    /// High-power (10W-class) PA stage.
    pub const HIGH_POWER_PA: u16 = 1 << 8;
    /// Supports hardware frequency counter (`REG_32` / `REG_0D` / `REG_0E`).
    /// True on BK4829 (`0x4829`); false on BK4819N (`0x4839`) where `REG_0D<15>` never clears.
    pub const FREQ_COUNTER: u16 = 1 << 9;
}

/// 16-byte ($2^4$) declarative descriptor for a physical RF chain.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct RfChainDescriptor {
    pub id: ChainId,
    pub kind: RfBackendKind,
    pub caps: u16,
    pub min_hz: u32,
    pub max_hz: u32,
    pub reserved: u32,
}

const _: () = assert!(core::mem::size_of::<RfChainDescriptor>() == 16);

/// Platform-agnostic frequency-conversion routing for external mixers / transverters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RfConversion {
    /// Direct conversion on the active transceiver chain.
    Direct,
    /// High-side upconversion to fixed IF (`LO = freq_hz + if_hz`, RX tunes `if_hz`).
    /// Used by TK11 for 0.15–18 MHz HF reception (`if_hz` ≈ 21.4 MHz).
    UpconvertIf { if_hz: u32, lo_chain: ChainId },
    /// Low-side downconversion (`LO = lo_hz`, RX tunes `freq_hz - lo_hz`).
    /// Used by TK11 for 580–780 MHz downconverter bands.
    DownconvertIf { lo_hz: u32, lo_chain: ChainId },
}

/// Multi-transceiver register bus for boards with two or more RF ICs sharing SPI/I2C lines.
///
/// Costs 0 bytes of Flash on single-chain boards (`UV-K1`, `UV-K10Pro`).
pub trait MultiChainRadioBus {
    const CHAIN_COUNT: usize;

    fn select_chain(&mut self, chain: ChainId);
    fn read_reg_on(&mut self, chain: ChainId, addr: u8) -> u16;
    fn write_reg_on(&mut self, chain: ChainId, addr: u8, val: u16);
}

/// Static board RF topology contract.
///
/// Lets the kernel exploit simultaneous dual-RX, background spectrum/panorama sweeps,
/// auxiliary-LO superhet conversion, split-chip frequency counting, and dual-PTT
/// without any board-specific `#[cfg]` branches (0 B Flash on single-chain boards).
pub trait RfTopology {
    const CHAINS: &'static [RfChainDescriptor];
    const SIMULTANEOUS_RX: bool;
    const HAS_AUX_LO: bool;
    /// True when the board has two independent physical PTT keys (e.g. TK11 PTT1->VFO A, PTT2->VFO B).
    const DUAL_PTT: bool = false;
    /// Chain that implements hardware frequency counting (`None` if unsupported).
    const FREQ_COUNTER_CHAIN: Option<ChainId> = Some(ChainId(0));
    /// Optional secondary chain for simultaneous RSSI-delta confirmation during frequency counting.
    const COUNTER_VERIFY_CHAIN: Option<ChainId> = None;

    /// Resolve whether `freq_hz` uses direct conversion or an auxiliary LO mixer.
    fn conversion_for(freq_hz: u32, hf_if_hz: u32) -> RfConversion {
        let _ = (freq_hz, hf_if_hz);
        RfConversion::Direct
    }
}
