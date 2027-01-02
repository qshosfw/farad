//! Clean-room MVSilicon `AP8048CNF2` platform crate (`ap8048-platform`).
//!
//! Symmetric peer to `py32-platform`: provides the exact `bsp::*` zero-cost facade,
//! DMA-accelerated `Tk11LcdBus`, bit-band atomic `Tk11DualRadioBus` with hardware TX gating,
//! ultrasonic 32-level sigma-delta `Tk11Backlight`, write-fenced 2 MiB `Tk11FlashStorage`,
//! and canonical Stage-1 cold-boot bringup (`boot::init_stage1`).

#![no_std]

pub mod backlight;
pub mod boot;
pub mod buses;
pub mod platform_api;

pub use ap8048_hal as hal;
pub use ap8048_pac as pac;
pub use bsp_tk11 as board;
pub use bsp_tk11::{BOARD_CAPS, TARGET_GEOMETRY};

pub use backlight::Tk11Backlight;
pub use buses::{Tk11DualRadioBus, Tk11FlashStorage, Tk11LcdBus};
pub use platform_api::{clk, div, irq, swd, time, uart, wdt};
