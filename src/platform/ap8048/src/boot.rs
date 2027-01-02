//! Canonical Stage-1 Cold-Boot Bringup Sequence for Quansheng TK11 (`AP8048CNF2`).
//!
//! Encodes every hardware-verified ordering invariant in one zero-allocation routine:
//! 1. Disable BootROM watchdog immediately (`wdg::disable`).
//! 2. Divide 96 MHz DPLL -> 48 MHz (`clk::set_sys_div(2)`).
//! 3. Enable GPIO + 128 KiB SRAM (`XMEM | VMEM | PMEM`) clock gates + 32 KiB XIP I-cache.
//! 4. Release SWD pins (`PC12/13/14`) unless `feature = "swd_debug"`, and drive safe Port C LOW.
//! 5. Put all shared Port B / Port A RF + keypad + I2C pins into safe idle HIGH/analog states.
//! 6. Init `SPIM1` (Mode 3, 1.5 MHz, 8 mA low-EMI) *before* configuring `PA12` backlight.
//! 7. Switch `DPLL -> RC48M` and close DPLL (eliminates RF spurs), then init `BUART`.

use ap8048_hal::gpio::{DriveStrength, Pull};
use ap8048_hal::periph::{buart, spim};
use ap8048_hal::sys::{cache, clk, pinmux, wdg};

use crate::platform_api::{clk as clk_api, time};

/// Execute Stage-1 hardware initialization on TK11 cold boot.
///
/// Must be called after `Reset_Handler` has loaded `MSP` into low `XMEM`,
/// copied `.data`, zeroed `.bss`, and unmasked IRQs (`cpsie i; cpsie f`).
pub fn init_stage1(buart_baud: u32, enable_buart_rx: bool) {
    // 1. Watchdog is left enabled by AP8048 OTP BootROM.
    wdg::disable();
    time::reset_ticks();

    // 2. Drop 96 MHz DPLL -> 48 MHz so XIP FSHC feeds the core reliably.
    if clk::get_sys_div() == 1 {
        clk::set_sys_div(2);
    }

    // 3. Enable GPIO + full 128 KiB SRAM (XMEM + VMEM + PMEM) gates and 32 KiB XIP cache.
    clk::enable_gates(clk::gate::GPIO | clk::gate::XMEM | clk::gate::VMEM | clk::gate::PMEM);
    cache::init();

    // 4. Release SWD pins (PC12 mic mux, PC13 RX LED, PC14 torch) unless SWD debugging is active.
    #[cfg(not(feature = "swd_debug"))]
    {
        pinmux::release_swd_as_gpio();
        bsp_tk11::RX_LED.set_low();
        bsp_tk11::RX_LED.configure_output(DriveStrength::Low8mA);
        bsp_tk11::FLASHLIGHT.set_low();
        bsp_tk11::FLASHLIGHT.configure_output(DriveStrength::Low8mA);
    }
    // Always hold audio PA off and mic coupling gate LOW (mandatory for TX mic audio).
    bsp_tk11::AUDIO_PA_EN.set_low();
    bsp_tk11::AUDIO_PA_EN.configure_output(DriveStrength::Low8mA);
    bsp_tk11::MIC_AUDIO_MUX.set_low();
    bsp_tk11::MIC_AUDIO_MUX.configure_output(DriveStrength::Low8mA);

    // 5. Safe idle states for dual BK CS, shared keypad/SPI/I2C lines, and analog PTT/VBAT.
    bsp_tk11::BK0_CSN.set_high();
    bsp_tk11::BK0_CSN.configure_output(DriveStrength::Low8mA);
    bsp_tk11::BK1_CSN.set_high();
    bsp_tk11::BK1_CSN.configure_output(DriveStrength::Low8mA);

    for col in bsp_tk11::KB_COLS {
        col.set_high();
        col.configure_output(DriveStrength::Low8mA);
    }
    for row in bsp_tk11::KB_ROWS {
        row.configure_input(Pull::Up);
    }
    bsp_tk11::PTT_ADC_PIN.configure_analog();
    bsp_tk11::VBAT_ADC_PIN.configure_analog();

    // 6. SPIM1 LCD (Mode 3, 1.5 MHz, 8 mA low-EMI on PA20/PA21) BEFORE PA12 backlight!
    bsp_tk11::LCD_CS.set_high();
    bsp_tk11::LCD_CS.configure_output(DriveStrength::Low8mA);
    bsp_tk11::LCD_A0.set_low();
    bsp_tk11::LCD_A0.configure_output(DriveStrength::Low8mA);

    clk::enable_modules(
        clk::module::SPIM | clk::module::BUART | clk::module::TIMER0 | clk::module::TIMER1,
    );
    pinmux::configure_spim(Some(1));
    bsp_tk11::LCD_SCK.configure_output(DriveStrength::Low8mA);
    bsp_tk11::LCD_MOSI.configure_output(DriveStrength::Low8mA);
    spim::init(3, 4);

    // Reclaim PA12 backlight AFTER configure_spim(Some(1)) (keep default drive strength!).
    bsp_tk11::LCD_BACKLIGHT.set_low();
    bsp_tk11::LCD_BACKLIGHT.configure_output(DriveStrength::High24mA);

    // 7. Kill 96 MHz DPLL to eliminate RF spurs, switch to RC48M/1 (~48 MHz), and init BUART.
    clk::switch_dpll_to_rc48m();
    clk::set_sys_div(1);
    clk::close_dpll();
    clk_api::set_measured_sysclk_hz(48_000_000);

    pinmux::configure_buart_tx(Some(1));
    if enable_buart_rx {
        pinmux::configure_buart_rx(Some(1));
    } else {
        pinmux::configure_buart_rx(None);
        bsp_tk11::BUART_RX.configure_input(Pull::None);
    }
    buart::init_8n1(buart_baud, clk_api::sysclk_hz(), enable_buart_rx);
}
