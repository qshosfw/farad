//! Declarative `RegPatch` descriptors for BK4829 register programming.

/// Declarative masked register write descriptor (`4 B` naturally aligned).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(C)]
pub struct RegPatch {
    pub reg: u8,
    pub _pad: u8,
    pub mask: u16,
    pub val: u16,
}

impl RegPatch {
    pub const fn set(reg: u8, val: u16) -> Self {
        Self {
            reg,
            _pad: 0,
            mask: 0xFFFF,
            val,
        }
    }

    pub const fn masked(reg: u8, mask: u16, val: u16) -> Self {
        Self {
            reg,
            _pad: 0,
            mask,
            val,
        }
    }
}
