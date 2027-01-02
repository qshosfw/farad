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
pub use platform_api::{audio_dma, clk, div, irq, rtc, swd, sysinfo, telemetry, time, uart, vault, wdt};
pub use uid::*;

#[cfg(feature = "target_k10pro")]
pub use bsp_uv_k10pro::ble;
