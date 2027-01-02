//! Hardware Abstraction Layer for the MVSilicon AP8048 (ARM Cortex-M3).
//!
//! Thin, `#![no_std]`, zero-allocation, clean-room wrappers over `ap8048-pac` registers
//! and on-chip BootROM routines (zero proprietary vendor `.a`/`.lib` blobs).

#![no_std]

pub use pac;

pub mod flash;
pub mod gpio;
pub mod periph;
pub mod sys;
