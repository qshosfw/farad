//! Unified Property & Live Telemetry/Control Bus (`0x00..=0xFE`).

use super::{active_caller_pid, active_slot_scan};
use kernel::proc::abi::KRX_ABI_VERSION;
use kernel::service::PowerService;

static mut HOME_NAV_STATE: u32 = 0;

fn required_live_cap(id: u8) -> Option<::abi::Cap> {
    use ::abi::{Cap, prop};
    match id {
        prop::KEY_F_ACTIVE | prop::KEY_LOCKED => Some(Cap::Keypad),
        prop::AUD_PATH..=prop::AUD_CAPTURING => Some(Cap::AudioOutput),
        prop::MODAL_STATE..=prop::TRAY_ICON => Some(Cap::DisplayDirect),
        prop::EXT_PORT_MODE => Some(Cap::SerialComm),
        prop::RF_FREQ..=0xFE => Some(Cap::RadioRx),
        _ => None,
    }
}

/// Read any live scalar (`0xC0..=0xFE`) without redundant per-domain boilerplate.
#[inline(never)]
pub fn live_prop_get(id: u8) -> usize {
    use ::abi::prop;
    let p = crate::services::power();
    match id {
        prop::BATT_MV => p.battery_voltage_mv() as usize,
        prop::BATT_PCT => p.battery_percentage() as usize,
        prop::BATT_MA => p.battery_current_ma() as usize,
        prop::BATT_TYPE => p.battery_type() as usize,
        prop::BATT_ADC => p.raw_battery_adc() as usize,
        prop::MCU_TEMP => p.mcu_temperature_deci_c() as u16 as usize,
        prop::CHARGING => usize::from(p.is_charging),
        prop::BATT_LOW => usize::from(p.is_low()),
        prop::BATT_CRIT => usize::from(p.is_critical()),
        prop::OS_VERSION => KRX_ABI_VERSION as usize,
        prop::TICKS_MS => py32_hal::delay::millis() as usize,
        prop::CPU_HZ => py32_hal::rcc::sysclk_hz() as usize,
        prop::STACK_FREE => kernel::sys::SystemDiagnostics::stack_margin_bytes() as u16 as usize,
        prop::RAND32 => crate::services::trng::next_u32() as usize,
        prop::FLASHLIGHT => {
            if bsp::pins::HAS_FLASHLIGHT {
                bsp::pins::FLASHLIGHT.is_high() as usize
            } else {
                0
            }
        }
        prop::KEY_F_ACTIVE => crate::kern_hw().orchestrator.is_f_active() as usize,
        prop::KEY_LOCKED => crate::kern_hw().orchestrator.is_keypad_locked() as usize,
        prop::USB_CONNECTED => {
            #[cfg(feature = "usb")]
            {
                crate::kern_hw().usb.is_connected() as usize
            }
            #[cfg(not(feature = "usb"))]
            0
        }
        prop::AUD_PLAYING => crate::kern_hw().audio.is_active() as usize,
        prop::AUD_MIC_LEVEL | prop::RF_FREQ..=0xFE => super::super::radio::radio_prop_get(id),
        prop::AUD_CAPTURING => {
            #[cfg(feature = "audio_dma")]
            {
                py32_hal::audio_dma::is_rx_active() as usize
            }
            #[cfg(not(feature = "audio_dma"))]
            {
                crate::audio_capture_mut().is_capturing() as usize
            }
        }
        prop::MODAL_STATE => {
            let m = crate::orchestrator::compositor::active_modal_mut();
            (m.is_active() as usize) | ((m.is_animating() as usize) << 1)
        }
        prop::SELF_PID => active_caller_pid() as usize,
        prop::PROC_COUNT => active_slot_scan(u8::MAX).0 as usize,
        prop::FLASH_JEDEC => crate::services::storage_mut().dev.read_jedec_id() as usize,
        prop::HOME_NAV => unsafe { core::ptr::addr_of!(HOME_NAV_STATE).read() as usize },
        prop::EXT_PORT_STATE => sample_ext_port_state(),
        _ => 0,
    }
}

#[inline(never)]
fn sample_ext_port_state() -> usize {
    use ::abi::ext_port;
    let router = crate::hardware::serial_router_mut();
    let uart_mode = router.ports[kernel::service::PortId::Uart0 as usize].mode as u32;
    let usb_mode = router.ports[kernel::service::PortId::UsbCdc as usize].mode as u32;
    #[cfg(feature = "usb")]
    let usb_conn = crate::kern_hw().usb.is_connected();
    #[cfg(not(feature = "usb"))]
    let usb_conn = false;

    let paddle = if !usb_conn {
        bsp::Board::sample_usb_paddle_pins()
    } else {
        0
    };
    let usb_state = if usb_conn {
        ext_port::USB_HOST_CDC
    } else if crate::services::power().is_charging {
        ext_port::USB_CHARGER
    } else if paddle != 0 {
        ext_port::USB_PADDLE
    } else {
        ext_port::USB_NONE
    };
    const K1_MAP: [u8; 4] = [
        ext_port::K1_RIGWIRE as u8,
        ext_port::K1_RAW_LEASE as u8,
        ext_port::K1_RAW_LEASE as u8,
        ext_port::K1_BRIDGE as u8,
    ];
    let k1_state = K1_MAP[(uart_mode as usize) & 3] as u32;
    let bits = (usb_state & ext_port::USB_MASK)
        | ((k1_state & 0x0F) << ext_port::K1_SHIFT)
        | ((uart_mode & 3) << ext_port::UART_MODE_SHIFT)
        | ((usb_mode & 3) << ext_port::USB_MODE_SHIFT)
        | (if (paddle & 1) != 0 {
            ext_port::PADDLE_DIT
        } else {
            0
        })
        | (if (paddle & 2) != 0 {
            ext_port::PADDLE_DAH
        } else {
            0
        });
    bits as usize
}

/// Write any live control (`0xC0..=0xFE`); returns `0` on success (or status value where specified).
#[inline(never)]
pub fn live_prop_set(id: u8, val: usize) -> usize {
    use ::abi::prop;
    match id {
        prop::BL_WAKE => {
            crate::services::wake_display();
            0
        }
        prop::HOME_NAV => {
            unsafe { core::ptr::addr_of_mut!(HOME_NAV_STATE).write(val as u32) };
            0
        }
        prop::FLASHLIGHT => {
            if !bsp::pins::HAS_FLASHLIGHT {
                return ::abi::Status::Unsupported.to_raw();
            }
            let high = if val >= 2 {
                !bsp::pins::FLASHLIGHT.is_high()
            } else {
                val != 0
            };
            if high {
                bsp::pins::FLASHLIGHT.set_high();
            } else {
                bsp::pins::FLASHLIGHT.set_low();
            }
            0
        }
        prop::KEY_LOCKED => {
            let orch = &mut crate::kern_hw().orchestrator;
            if val >= 2 || (val != 0) != orch.is_keypad_locked() {
                orch.toggle_keypad_lock();
            }
            0
        }
        prop::AUD_PATH => {
            crate::kern_hw().audio.set_ext_path(val != 0);
            0
        }
        prop::MODAL_STATE => {
            if val == 0 {
                crate::orchestrator::sink_enter_keys();
                crate::orchestrator::compositor::active_modal_mut().close();
            }
            0
        }
        prop::MODAL_HOLD_MS => {
            crate::orchestrator::compositor::active_modal_mut().set_hold_ms(val as u16);
            0
        }
        prop::TRAY_ICON => super::super::ui::set_tray_icon(val as u8) as usize,
        prop::EXT_PORT_MODE => {
            use kernel::service::PortMode;
            let ext_p = (val >> 4) & 3;
            let port = if ext_p <= 1 { ext_p ^ 1 } else { ext_p };
            let mode = val & 3;
            let pid = active_caller_pid();
            let router = crate::hardware::serial_router_mut();
            let Some(slot) = router.ports.get_mut(port) else {
                return ::abi::Status::InvalidArg.to_raw();
            };
            if mode == 1 {
                let res = router.acquire_raw(port, pid).to_raw();
                #[cfg(feature = "target_k10pro")]
                if res == 0 && ext_p == ::abi::ext_port::PORT_K1 {
                    bsp::Board::set_bk_gpio(&mut bsp::RadioBus, bsp::pins::BK_GPIO_GPS_EN, false);
                    py32_hal::uart::set_baud(38_400);
                }
                return res;
            }
            if mode == 0 {
                return if slot.owner_pid == pid || pid == 0 {
                    #[cfg(feature = "target_k10pro")]
                    if ext_p == ::abi::ext_port::PORT_K1 && slot.mode == PortMode::GnssFeed {
                        bsp::Board::set_bk_gpio(
                            &mut bsp::RadioBus,
                            bsp::pins::BK_GPIO_GPS_EN,
                            false,
                        );
                        py32_hal::uart::set_baud(38_400);
                    }
                    *slot = kernel::service::PortLeaseState::rigwire();
                    0
                } else {
                    ::abi::Status::Busy.to_raw()
                };
            }
            if (slot.mode == PortMode::RawLease || slot.mode == PortMode::GnssFeed)
                && slot.owner_pid != pid
            {
                return ::abi::Status::Busy.to_raw();
            }
            slot.mode = if mode == 2 {
                #[cfg(feature = "target_k10pro")]
                if ext_p == ::abi::ext_port::PORT_K1 {
                    py32_hal::uart::set_baud(9_600);
                    bsp::Board::set_bk_gpio(&mut bsp::RadioBus, bsp::pins::BK_GPIO_GPS_EN, true);
                }
                PortMode::GnssFeed
            } else {
                #[cfg(feature = "target_k10pro")]
                if ext_p == ::abi::ext_port::PORT_K1 && slot.mode == PortMode::GnssFeed {
                    bsp::Board::set_bk_gpio(&mut bsp::RadioBus, bsp::pins::BK_GPIO_GPS_EN, false);
                    py32_hal::uart::set_baud(38_400);
                }
                slot.peer_port = (port ^ 1) as u8;
                PortMode::Bridge
            };
            slot.owner_pid = pid;
            0
        }
        prop::RF_FREQ..=0xFE => super::super::radio::radio_prop_set(id, val),
        _ => ::abi::Status::Unsupported.to_raw(),
    }
}

pub unsafe fn op_sys_prop(a0: usize, a1: usize, _a2: usize) -> usize {
    use ::abi::{prop, sub::sys_prop};
    let id = a0 as u8;
    let mode = (a0 >> 8) as u8;
    if id >= 0xC0 {
        if let Some(cap) = required_live_cap(id)
            && !super::super::has_cap(cap)
        {
            return ::abi::Status::PermissionDenied.to_raw();
        }
        if mode != sys_prop::GET
            && id == prop::RF_TX
            && a1 != 0
            && !super::super::has_cap(::abi::Cap::RadioTx)
        {
            return super::super::radio::RF_TX_DENIED;
        }
        return match mode {
            sys_prop::GET => live_prop_get(id),
            sys_prop::SET => live_prop_set(id, a1),
            _ => ::abi::Status::InvalidArg.to_raw(),
        };
    }

    let cfg = crate::services::config_mut();
    let val = a1 as u8;
    match mode {
        sys_prop::GET => cfg.prop_get(id) as usize,
        sys_prop::SET => {
            let granted = crate::runtime::native_runner::active_native_caps();
            let allowed = prop::CONTROL_CAP
                .get((id >> 5) as usize)
                .is_some_and(|&cap| granted.contains(cap));
            usize::from(!(allowed && cfg.control_set(id, val)))
        }
        sys_prop::PREF => {
            if !super::super::has_cap(::abi::Cap::Preferences) {
                return ::abi::Status::PermissionDenied.to_raw();
            }
            usize::from(!cfg.prop_set(id, val))
        }
        _ => ::abi::Status::InvalidArg.to_raw(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::abi::{Cap, ext_port, prop};

    #[test]
    fn ext_port_mode_requires_serial_cap_and_arbitrates_raw_and_bridge_leases() {
        assert_eq!(
            required_live_cap(prop::EXT_PORT_MODE),
            Some(Cap::SerialComm)
        );
        assert_eq!(required_live_cap(prop::EXT_PORT_STATE), None);

        // Acquire K1 UART0 (`PortId::Uart0 = 1`) for exclusive raw radio-to-radio protocol
        let raw_k1 = (ext_port::PORT_K1 << 4) | ext_port::MODE_RAW_LEASE;
        assert_eq!(live_prop_set(prop::EXT_PORT_MODE, raw_k1), 0);
        let st =
            crate::hardware::serial_router_mut().ports[kernel::service::PortId::Uart0 as usize];
        assert_eq!(st.mode, kernel::service::PortMode::RawLease);

        // Switch K1 UART0 into USB<->K1 Bridge mode (`PortId::UsbCdc = 0`)
        let bridge_k1 = (ext_port::PORT_K1 << 4) | ext_port::MODE_BRIDGE;
        assert_eq!(live_prop_set(prop::EXT_PORT_MODE, bridge_k1), 0);
        let st =
            crate::hardware::serial_router_mut().ports[kernel::service::PortId::Uart0 as usize];
        assert_eq!(st.mode, kernel::service::PortMode::Bridge);
        assert_eq!(st.peer_port, kernel::service::PortId::UsbCdc as u8);

        // Switch K1 UART0 into GNSS feed mode and verify clean release back to RigWire
        let gnss_k1 = (ext_port::PORT_K1 << 4) | ext_port::MODE_GNSS_FEED;
        assert_eq!(live_prop_set(prop::EXT_PORT_MODE, gnss_k1), 0);
        assert_eq!(
            crate::hardware::serial_router_mut().ports[kernel::service::PortId::Uart0 as usize]
                .mode,
            kernel::service::PortMode::GnssFeed
        );

        // Release back to RigWire
        let rel_k1 = (ext_port::PORT_K1 << 4) | ext_port::MODE_RIGWIRE;
        assert_eq!(live_prop_set(prop::EXT_PORT_MODE, rel_k1), 0);
        assert_eq!(
            crate::hardware::serial_router_mut().ports[kernel::service::PortId::Uart0 as usize]
                .mode,
            kernel::service::PortMode::RigWire
        );
    }

    #[test]
    fn home_nav_preserves_index_and_scroll_position() {
        let packed = (7u32) | (4u32 << 16);
        assert_eq!(live_prop_set(prop::HOME_NAV, packed as usize), 0);
        let got = live_prop_get(prop::HOME_NAV) as u32;
        assert_eq!(got & 0xFFFF, 7);
        assert_eq!(got >> 16, 4);
    }
}
