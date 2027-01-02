#![no_std]

pub mod board;
pub mod entropy;
pub mod hw;
pub mod pins;
pub mod platform_api;
pub mod uid;

pub use board::*;
pub use entropy::*;
pub use hw::*;
pub use pins::*;
pub use platform_api::{
    audio_dma, clk, div, irq, rtc, swd, sysinfo, telemetry, time, uart, vault, wdt,
};
pub use uid::*;

#[cfg(not(feature = "target_k10pro"))]
pub use bsp_uv_k1::{BOARD_CAPS, TARGET_GEOMETRY};
#[cfg(feature = "target_k10pro")]
pub use bsp_uv_k10pro::{BOARD_CAPS, TARGET_GEOMETRY, ble};
