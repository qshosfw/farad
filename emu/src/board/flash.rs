//! External SPI NOR Flash model (PY25Q16 / 25Q32) with persistence & fault injection.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::{FLASH_SIZE, FlashInitMode, SECTOR_SIZE, expand_default_calibration};

#[derive(Clone, Copy, PartialEq, Eq)]
enum FlashSpiState {
    Idle,
    CmdJEDEC(u8),
    CmdStatus,
    Addr { cmd: u8, step: u8, addr: u32 },
    Reading { addr: u32 },
    Programming { addr: u32 },
}

pub struct Py25q16Flash {
    pub data: Vec<u8>,
    backing_path: Option<PathBuf>,
    ephemeral: bool,
    pub dirty: bool,
    /// Cumulative 4 KB/32 KB/64 KB/chip erase count for wear-leveling tests.
    pub erases: u64,
    /// Cumulative bytes programmed via SPI `0x02` for write-amplification tests.
    pub program_bytes: u64,
    /// Deterministic power-cut fault injector: drops writes/erases once remaining ops hit `0`.
    pub power_cut_after_writes: Option<u32>,
    pub power_cut_triggered: bool,
    wel: bool,
    power_down: bool,
    cs_low: bool,
    state: FlashSpiState,
}

impl Py25q16Flash {
    pub fn new(backing: Option<&Path>, ephemeral: bool, mode: FlashInitMode) -> io::Result<Self> {
        let mut data = vec![0xFFu8; FLASH_SIZE];
        match mode {
            FlashInitMode::Normal => {
                if let Some(p) = backing
                    && p.is_file()
                {
                    let raw = fs::read(p)?;
                    let copy_len = raw.len().min(FLASH_SIZE);
                    data[..copy_len].copy_from_slice(&raw[..copy_len]);
                } else {
                    let cal = expand_default_calibration();
                    data[0x010000..0x010200].copy_from_slice(&cal);
                    if !ephemeral && let Some(p) = backing {
                        if let Some(parent) = p.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        fs::write(p, &data)?;
                    }
                }
            }
            FlashInitMode::BlankWithCalib => {
                let cal = expand_default_calibration();
                data[0x010000..0x010200].copy_from_slice(&cal);
            }
            FlashInitMode::BlankNoCalib => {}
            FlashInitMode::Corrupt => {
                // Non-0xFF garbage in LittleFS superblock pair (0x0000 and 0x1000) + valid factory calib at 0x010000
                for off in [0usize, 0x1000usize] {
                    for i in 0..256 {
                        data[off + i] = ((i as u8).wrapping_mul(37)) ^ 0xA5;
                    }
                }
                let cal = expand_default_calibration();
                data[0x010000..0x010200].copy_from_slice(&cal);
            }
        }

        Ok(Self {
            data,
            backing_path: if ephemeral {
                None
            } else {
                backing.map(Path::to_path_buf)
            },
            ephemeral,
            dirty: false,
            erases: 0,
            program_bytes: 0,
            power_cut_after_writes: None,
            power_cut_triggered: false,
            wel: false,
            power_down: false,
            cs_low: false,
            state: FlashSpiState::Idle,
        })
    }

    /// Arm deterministic battery-pull simulation after `writes_before_cut` byte programs/erases.
    pub fn arm_power_cut(&mut self, writes_before_cut: u32) {
        self.power_cut_after_writes = Some(writes_before_cut);
        self.power_cut_triggered = false;
    }

    pub fn clear_power_cut(&mut self) {
        self.power_cut_after_writes = None;
        self.power_cut_triggered = false;
    }

    #[inline(always)]
    fn consume_write_budget(&mut self) -> bool {
        if let Some(rem) = self.power_cut_after_writes {
            if rem == 0 {
                self.power_cut_triggered = true;
                return false;
            }
            self.power_cut_after_writes = Some(rem - 1);
        }
        true
    }

    pub fn set_cs(&mut self, low: bool) {
        if self.cs_low && !low {
            // Rising edge completes command
            if matches!(self.state, FlashSpiState::Programming { .. }) {
                self.wel = false;
            }
            self.state = FlashSpiState::Idle;
        }
        self.cs_low = low;
    }

    pub fn transfer(&mut self, tx: u8) -> u8 {
        if !self.cs_low {
            return 0xFF;
        }
        if self.power_down && tx != 0xAB {
            return 0xFF;
        }
        match self.state {
            FlashSpiState::Idle => match tx {
                0xAB => {
                    self.power_down = false;
                    0xFF
                }
                0xB9 => {
                    self.power_down = true;
                    0xFF
                }
                0x06 => {
                    self.wel = true;
                    0xFF
                }
                0x04 => {
                    self.wel = false;
                    0xFF
                }
                0x05 => {
                    self.state = FlashSpiState::CmdStatus;
                    0xFF
                }
                0x9F => {
                    self.state = FlashSpiState::CmdJEDEC(0);
                    0xFF
                }
                0x03 | 0x02 | 0x20 | 0x52 | 0xD8 => {
                    self.state = FlashSpiState::Addr {
                        cmd: tx,
                        step: 0,
                        addr: 0,
                    };
                    0xFF
                }
                0x60 | 0xC7 => {
                    if self.wel {
                        self.data.fill(0xFF);
                        self.dirty = true;
                        self.wel = false;
                    }
                    0xFF
                }
                _ => 0xFF,
            },
            FlashSpiState::CmdStatus => if self.wel { 0x02 } else { 0x00 },
            FlashSpiState::CmdJEDEC(idx) => {
                let out = match idx {
                    0 => 0x85, // Puya Semiconductor
                    1 => 0x20,
                    2 => 0x15, // PY25Q16 (16 Mbit / 2 MiB)
                    _ => 0xFF,
                };
                self.state = FlashSpiState::CmdJEDEC(idx.saturating_add(1));
                out
            }
            FlashSpiState::Addr { cmd, step, addr } => {
                let next_addr = (addr << 8) | (tx as u32);
                if step < 2 {
                    self.state = FlashSpiState::Addr {
                        cmd,
                        step: step + 1,
                        addr: next_addr,
                    };
                } else {
                    match cmd {
                        0x03 => self.state = FlashSpiState::Reading { addr: next_addr },
                        0x02 => self.state = FlashSpiState::Programming { addr: next_addr },
                        0x20 => {
                            if self.wel && self.consume_write_budget() {
                                let base = (next_addr as usize) & !(SECTOR_SIZE - 1);
                                if base + SECTOR_SIZE <= self.data.len() {
                                    self.data[base..base + SECTOR_SIZE].fill(0xFF);
                                    self.dirty = true;
                                    self.erases += 1;
                                }
                                self.wel = false;
                            }
                            self.state = FlashSpiState::Idle;
                        }
                        0x52 => {
                            if self.wel && self.consume_write_budget() {
                                let base = (next_addr as usize) & !(32768 - 1);
                                let end = (base + 32768).min(self.data.len());
                                if base < end {
                                    self.data[base..end].fill(0xFF);
                                    self.dirty = true;
                                    self.erases += 1;
                                }
                                self.wel = false;
                            }
                            self.state = FlashSpiState::Idle;
                        }
                        0xD8 => {
                            if self.wel && self.consume_write_budget() {
                                let base = (next_addr as usize) & !(65536 - 1);
                                let end = (base + 65536).min(self.data.len());
                                if base < end {
                                    self.data[base..end].fill(0xFF);
                                    self.dirty = true;
                                    self.erases += 1;
                                }
                                self.wel = false;
                            }
                            self.state = FlashSpiState::Idle;
                        }
                        _ => self.state = FlashSpiState::Idle,
                    }
                }
                0xFF
            }
            FlashSpiState::Reading { addr } => {
                let idx = (addr as usize) % self.data.len();
                let b = self.data[idx];
                self.state = FlashSpiState::Reading {
                    addr: addr.wrapping_add(1),
                };
                b
            }
            FlashSpiState::Programming { addr } => {
                if self.wel && self.consume_write_budget() {
                    let idx = addr as usize;
                    if idx < self.data.len() {
                        self.data[idx] &= tx;
                        self.dirty = true;
                        self.program_bytes += 1;
                    }
                    // Page program wraps within 256-byte page
                    let next_in_page = (addr & !0xFF) | (addr.wrapping_add(1) & 0xFF);
                    self.state = FlashSpiState::Programming { addr: next_in_page };
                }
                0xFF
            }
        }
    }

    pub fn flush(&mut self) {
        if !self.dirty || self.ephemeral {
            return;
        }
        if let Some(p) = &self.backing_path {
            let tmp = p.with_extension("img.tmp");
            if fs::write(&tmp, &self.data).is_ok() {
                let _ = fs::rename(&tmp, p);
                self.dirty = false;
            }
        }
    }
}

