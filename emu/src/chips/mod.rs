//! Board-level peripheral IC models.
//!
//! - [`atgm336h`]: ATGM336H-5N31 GNSS receiver (UV-K10 Pro `USART1` mux via `BK4829` `GPIO6`)
//! - [`si4732`]: Si4732-A10 all-band AM/FM/SW/SSB receiver (UV-K10 Pro shared `I2C1` @ `0x11`)
//! - [`phy6235`]: PHY6235SC BLE 5.4 RISC-V coprocessor (UV-K10 Pro `USART3` @ `PB10`/`PB11`)
//! - Core UV-K1/K5/K10Pro ICs (`St7565Panel`, `Py25q16Flash`, `Bk4829Chip`, `Bk1080Chip`, `KeypadMatrix`)
//!   are re-exported from [`crate::board`].

pub mod atgm336h;
pub mod phy6235;
pub mod si4732;

pub use atgm336h::Atgm336hGnss;
pub use phy6235::{BleFirmwareMode, Phy6235Ble};
pub use si4732::Si4732Chip;
