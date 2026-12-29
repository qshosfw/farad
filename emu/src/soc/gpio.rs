//! PY32F071 GPIO port register block with LCKR lock-sequence modeling.

#[derive(Clone, Copy, Default)]
pub struct GpioPort {
    pub moder: u32,
    pub otyper: u32,
    pub ospeedr: u32,
    pub pupdr: u32,
    pub odr: u32,
    pub lckr: u32,
    pub lck_step: u8,
    pub afrl: u32,
    pub afrh: u32,
}

impl GpioPort {
    fn lock_mask_1b(&self) -> u32 {
        if (self.lckr & (1 << 16)) != 0 {
            self.lckr & 0xFFFF
        } else {
            0
        }
    }

    fn lock_mask_2b(&self) -> u32 {
        let m = self.lock_mask_1b();
        if m == 0 {
            return 0;
        }
        let mut out = 0u32;
        for p in 0..16u32 {
            if (m & (1 << p)) != 0 {
                out |= 0b11 << (p * 2);
            }
        }
        out
    }

    fn lock_mask_4b(&self, hi: bool) -> u32 {
        let m = self.lock_mask_1b();
        if m == 0 {
            return 0;
        }
        let base = if hi { 8 } else { 0 };
        let mut out = 0u32;
        for i in 0..8u32 {
            if (m & (1 << (base + i))) != 0 {
                out |= 0xF << (i * 4);
            }
        }
        out
    }

    pub fn read(&self, off: u32, idr: u32) -> u32 {
        match off {
            0x00 => self.moder,
            0x04 => self.otyper,
            0x08 => self.ospeedr,
            0x0C => self.pupdr,
            0x10 => idr,
            0x14 => self.odr & 0xFFFF,
            0x1C => self.lckr,
            0x20 => self.afrl,
            0x24 => self.afrh,
            _ => 0,
        }
    }

    pub fn write(&mut self, off: u32, val: u32) -> Option<(u32, u32)> {
        match off {
            0x00 => {
                let m = self.lock_mask_2b();
                self.moder = (self.moder & m) | (val & !m);
                None
            }
            0x04 => {
                let m = self.lock_mask_1b();
                self.otyper = (self.otyper & m) | ((val & 0xFFFF) & !m);
                None
            }
            0x08 => {
                let m = self.lock_mask_2b();
                self.ospeedr = (self.ospeedr & m) | (val & !m);
                None
            }
            0x0C => {
                let m = self.lock_mask_2b();
                self.pupdr = (self.pupdr & m) | (val & !m);
                None
            }
            0x14 => {
                let prev = self.odr;
                self.odr = val & 0xFFFF;
                Some((prev, self.odr))
            }
            0x18 => {
                let prev = self.odr;
                let set = val & 0xFFFF;
                let rst = (val >> 16) & 0xFFFF;
                self.odr = ((self.odr | set) & !rst) & 0xFFFF;
                Some((prev, self.odr))
            }
            0x1C => {
                // PY32F071 GPIO_LCKR lock-key sequence: WR LCKK=1 -> WR LCKK=0 -> WR LCKK=1
                if (self.lckr & (1 << 16)) == 0 {
                    let pins = val & 0xFFFF;
                    let lckk = (val & (1 << 16)) != 0;
                    match self.lck_step {
                        0 if lckk => {
                            self.lckr = pins;
                            self.lck_step = 1;
                        }
                        1 if !lckk && pins == (self.lckr & 0xFFFF) => {
                            self.lck_step = 2;
                        }
                        2 if lckk && pins == (self.lckr & 0xFFFF) => {
                            self.lckr = (1 << 16) | pins;
                            self.lck_step = 3;
                        }
                        _ => {
                            self.lckr = pins;
                            self.lck_step = u8::from(lckk);
                        }
                    }
                }
                None
            }
            0x20 => {
                let m = self.lock_mask_4b(false);
                self.afrl = (self.afrl & m) | (val & !m);
                None
            }
            0x24 => {
                let m = self.lock_mask_4b(true);
                self.afrh = (self.afrh & m) | (val & !m);
                None
            }
            0x28 => {
                let prev = self.odr;
                self.odr &= !(val & 0xFFFF);
                Some((prev, self.odr))
            }
            _ => None,
        }
    }

    pub fn pin_out_high(&self, pin: u8) -> bool {
        ((self.odr >> pin) & 1) != 0
    }

    pub fn base_idr(&self) -> u32 {
        // Output pins reflect ODR; input pins with pull-up read 1, pull-down read 0
        let mut idr = 0u32;
        for p in 0..16u32 {
            let mode = (self.moder >> (p * 2)) & 0b11;
            let pull = (self.pupdr >> (p * 2)) & 0b11;
            let high = match mode {
                0b01 | 0b10 => ((self.odr >> p) & 1) != 0,
                0b00 => pull != 0b10, // default high unless pull-down
                _ => false,
            };
            if high {
                idr |= 1 << p;
            }
        }
        idr
    }
}

