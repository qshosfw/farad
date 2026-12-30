//! Hardware Abstraction Layer for the MVSilicon AP8048 (ARM Cortex-M3).
//!
//! Thin, `#![no_std]`, zero-allocation wrappers over `ap8048-pac` registers.

#![no_std]

pub use pac;

pub mod gpio;
