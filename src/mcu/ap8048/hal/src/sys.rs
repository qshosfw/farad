//! Clean-room AP8048 Watchdog (`WDG`), Clock (`CLK`), Reset (`RST`), and Cache (`CACHE`) drivers.
//!
//! Zero proprietary vendor `.a`/`.lib` blobs. Implements the exact Stage-1 TK11 cold-boot
//! sequence: `wdg::disable()` -> `clk::set_sys_div(2)` -> `clk::enable_module_gates(...)`
//! -> `cache::init()` -> (after LCD init) `clk::switch_dpll_to_rc48m()` + `clk::close_dpll()`.

use pac::{CACHE_BASE, CLK_BASE, PMU_BASE, RST_WDG_BASE};

#[inline(always)]
unsafe fn rd(addr: u32) -> u32 {
    unsafe { (addr as *const u32).read_volatile() }
}

#[inline(always)]
unsafe fn wr(addr: u32, val: u32) {
    unsafe { (addr as *mut u32).write_volatile(val) }
}

#[inline(always)]
unsafe fn rmw(addr: u32, f: impl FnOnce(u32) -> u32) {
    let v = unsafe { rd(addr) };
    unsafe { wr(addr, f(v)) };
}

/// Hardware watchdog (`0x4002_010C..0x4002_0120`). Enabled by BootROM at cold boot.
pub mod wdg {
    use super::*;

    const CTL_KEY: u32 = RST_WDG_BASE + 0x10C;
    const EN: u32 = RST_WDG_BASE + 0x110;
    const DIS: u32 = RST_WDG_BASE + 0x114;
    const STEP: u32 = RST_WDG_BASE + 0x118;
    const FEED_KEY: u32 = RST_WDG_BASE + 0x11C;
    const FEED: u32 = RST_WDG_BASE + 0x120;

    #[derive(Copy, Clone, Debug, PartialEq, Eq)]
    #[repr(u32)]
    pub enum WdgStep {
        Sec1 = 0,
        Sec3 = 1,
        Sec4 = 2,
    }

    /// Disable the hardware watchdog (call immediately in `Reset_Handler` / early boot).
    #[inline]
    pub fn disable() {
        cortex_m::interrupt::free(|_| unsafe {
            wr(CTL_KEY, 1);
            wr(DIS, 1);
        });
    }

    /// Enable the hardware watchdog with the selected timeout step.
    #[inline]
    pub fn enable(step: WdgStep) {
        cortex_m::interrupt::free(|_| unsafe {
            rmw(STEP, |v| (v & !0x3) | (step as u32));
            wr(FEED_KEY, 1);
            wr(FEED, 1);
            wr(CTL_KEY, 1);
            wr(EN, 1);
        });
    }

    /// Feed/reload the watchdog counter.
    #[inline]
    pub fn feed() {
        cortex_m::interrupt::free(|_| unsafe {
            wr(FEED_KEY, 1);
            wr(FEED, 1);
        });
    }
}

/// Clock tree, module enables, module gates, and DPLL/RC48M switching (`0x4001_F000`).
pub mod clk {
    use super::*;

    const SYS_DIV: u32 = CLK_BASE + 0x00;
    const SYS_DIV_EN: u32 = CLK_BASE + 0x04;
    const MOD_EN0: u32 = CLK_BASE + 0x08;
    const MOD_EN1: u32 = CLK_BASE + 0x0C;
    const MOD_GATE: u32 = CLK_BASE + 0x10;
    const CLK_SEL: u32 = CLK_BASE + 0x14;
    const DPLL_PWR_CTRL: u32 = RST_WDG_BASE + 0x20;
    const PMU_LP_KEY: u32 = PMU_BASE + 0x00;

    /// `CLK_MOD_EN0` / `CLK_MOD_EN1` module enable bitflags.
    pub mod module {
        pub const BUART: u32 = 1 << 0;
        pub const FUART: u32 = 1 << 1;
        pub const DLUT: u32 = 1 << 2;
        pub const DMAC: u32 = 1 << 3;
        pub const IIS: u32 = 1 << 4;
        pub const LCDC: u32 = 1 << 5;
        pub const PHUB: u32 = 1 << 6;
        pub const SD: u32 = 1 << 7;
        pub const SPIM: u32 = 1 << 8;
        pub const SPIS: u32 = 1 << 9;
        pub const TIMER0: u32 = 1 << 10;
        pub const TIMER1: u32 = 1 << 11;
        pub const DECODER: u32 = 1 << 12;
        pub const SDRAM: u32 = 1 << 13;
        pub const FSHC: u32 = 1 << 14;
        pub const USB: u32 = 1 << 15;
        pub const CODEC: u32 = 1 << 16;
    }

    /// `CLK_MOD_GATE` dynamic clock gate bitflags (masked with `0x0003_F7D7`).
    pub mod gate {
        pub const MASK: u32 = 0x0003_F7D7;
        pub const CACHE: u32 = 1 << 0;
        pub const CM3: u32 = 1 << 1;
        pub const CODEC: u32 = 1 << 2;
        pub const PMEM: u32 = 1 << 7;
        pub const ROM: u32 = 1 << 8;
        pub const XMEM: u32 = 1 << 9;
        pub const VMEM: u32 = 1 << 10;
        pub const GPIO: u32 = 1 << 11;
    }

    /// Enable one or more peripheral module clocks (`module::*`).
    #[inline]
    pub fn enable_modules(mask: u32) {
        unsafe {
            rmw(MOD_EN0, |v| v | (mask & 0x0FFF));
            rmw(MOD_EN1, |v| v | (mask >> 12));
        }
    }

    /// Enable module clock gating bits (respects silicon safe mask `0x0003_F7D7`).
    #[inline]
    pub fn enable_gates(mask: u32) {
        unsafe {
            rmw(MOD_GATE, |v| v | (mask & gate::MASK));
        }
    }

    /// Set system clock divider (`1..=256`; only `1` or even divisors supported on AP8048).
    #[inline]
    pub fn set_sys_div(div: u32) {
        let d = if div < 1 {
            1
        } else if div > 256 {
            256
        } else {
            div
        };
        unsafe {
            wr(SYS_DIV_EN, 0);
            wr(SYS_DIV, d - 1);
            wr(SYS_DIV_EN, 1);
        }
    }

    /// Read the active system clock divider (`1..=256`).
    #[inline]
    pub fn get_sys_div() -> u32 {
        unsafe {
            if (rd(SYS_DIV_EN) & 1) == 0 {
                1
            } else {
                (rd(SYS_DIV) & 0xFF) + 1
            }
        }
    }

    /// Switch FSHC to `sysclk` and switch system clock source from DPLL to internal `RC48M`.
    #[inline]
    pub fn switch_dpll_to_rc48m() {
        unsafe {
            rmw(CLK_SEL, |v| (v & !(0x3 << 2)) | (1 << 2));
            rmw(CLK_SEL, |v| v & !1);
        }
    }

    /// Power down the 96 MHz DPLL to eliminate RF spurs during quiet reception.
    /// Call only after `switch_dpll_to_rc48m()` and `set_sys_div(1)`.
    #[inline]
    pub fn close_dpll() {
        cortex_m::interrupt::free(|_| unsafe {
            let need_unlock = rd(PMU_LP_KEY) != 0xFF;
            if need_unlock {
                wr(PMU_LP_KEY, 0xFF);
            }
            rmw(DPLL_PWR_CTRL, |v| v | (1 << 2));
            rmw(DPLL_PWR_CTRL, |v| v | (1 << 1));
            rmw(DPLL_PWR_CTRL, |v| v | (1 << 3));
            rmw(DPLL_PWR_CTRL, |v| v & !(1 << 0));
            if need_unlock {
                wr(PMU_LP_KEY, 0x00);
            }
        });
    }
}

/// 32 KiB XIP instruction cache controller (`0x4000_5000`).
pub mod cache {
    use super::*;

    const CTRL: u32 = CACHE_BASE + 0x00;
    const BMTX: u32 = CACHE_BASE + 0x08;

    #[inline]
    unsafe fn send_cmd(cmd: u32) {
        unsafe {
            rmw(CTRL, |v| (v & !(0x1F << 2)) | ((cmd & 0x1F) << 2));
            rmw(CTRL, |v| v | (1 << 1));
            while (rd(CTRL) & (1 << 7)) != 0 {}
        }
    }

    /// Disable and bypass the XIP instruction cache.
    #[inline]
    pub fn deinit() {
        unsafe {
            rmw(BMTX, |v| v & !(1 << 5));
            rmw(CTRL, |v| v & !(1 << 9));
            rmw(CTRL, |v| v & !(1 << 0));
        }
    }

    /// Invalidate and enable the 32 KiB XIP instruction cache.
    #[inline]
    pub fn init() {
        deinit();
        unsafe {
            send_cmd(0);
            send_cmd(1);
            rmw(CTRL, |v| v | (1 << 9));
            rmw(CTRL, |v| v | (1 << 0));
            rmw(BMTX, |v| v | (1 << 5));
        }
    }
}

/// GPIO alternate-function pinmux (`0x4000_20B4` / `0x4000_20B8`).
pub mod pinmux {
    use super::*;
    use pac::GPIO_BASE;

    const CFG2_SEL: u32 = GPIO_BASE + 0xB4;
    const CFG3_SEL: u32 = GPIO_BASE + 0xB8;

    /// Release SWD pins (`PC12` mic mux, `PC13` RX LED, `PC14` torch) for normal GPIO use.
    #[inline]
    pub fn release_swd_as_gpio() {
        unsafe { rmw(CFG3_SEL, |v| v & !(1 << 16)) };
    }

    /// Configure `SPIM` pin group (`1` = `PA20/PA21` LCD on TK11; `None` = disable).
    /// Note: on TK11, reconfigure `PA12` backlight GPIO *after* calling this.
    #[inline]
    pub fn configure_spim(group: Option<u8>) {
        unsafe {
            match group {
                Some(g) => rmw(CFG2_SEL, |v| {
                    (v & !(0x3 << 1)) | (1 << 0) | (((g & 0x3) as u32) << 1)
                }),
                None => rmw(CFG2_SEL, |v| v & !(1 << 0)),
            }
        }
    }

    /// Configure `BUART TX` pin group (`1` = `PA25` on TK11; `None` = disable).
    #[inline]
    pub fn configure_buart_tx(group: Option<u8>) {
        unsafe {
            match group {
                Some(g) => rmw(CFG2_SEL, |v| {
                    (v & !(0x3 << 11)) | (1 << 10) | (((g & 0x3) as u32) << 11)
                }),
                None => rmw(CFG2_SEL, |v| v & !(1 << 10)),
            }
        }
    }

    /// Configure `BUART RX` pin group (`1` = `PA24` on TK11; `None` = disable/GPIO).
    #[inline]
    pub fn configure_buart_rx(group: Option<u8>) {
        unsafe {
            match group {
                Some(g) => rmw(CFG2_SEL, |v| {
                    (v & !(0x3 << 8)) | (1 << 7) | (((g & 0x3) as u32) << 8)
                }),
                None => rmw(CFG2_SEL, |v| v & !(1 << 7)),
            }
        }
    }
}
