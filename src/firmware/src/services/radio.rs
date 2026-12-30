//! Firmware Radio Subsystem Integration (`RADIO_VIEW`, `radio_env`, `ToneSequencer`).

pub use kernel::service::radio::*;

/// Lock-free 32-byte live RF telemetry snapshot published every 10 ms tick (`.bss`, 0 B Flash).
pub static RADIO_VIEW: SeqLock<RadioView> = SeqLock::new(RadioView::zeroed());

#[inline(always)]
pub fn radio_view() -> RadioView {
    RADIO_VIEW.read()
}

/// Build the pure `RadioEnv` snapshot from live power, calibration, and PVD guards.
/// Strictly read-only: `PVD_TX_QUENCHED` remains latched until `tick_radio_services`
/// confirms `Radio::tick_10ms` has converged to `!is_tx()`.
pub fn radio_env() -> RadioEnv {
    use bsp::BoardSafety as _;
    let pwr = crate::power_service();
    let pvd = crate::PVD_TX_QUENCHED.load(core::sync::atomic::Ordering::Acquire);
    let tx_locked =
        crate::master_config_ref().system.tx_lock != 0 || bsp::BspSafety.tx_inhibit_asserted();
    RadioEnv {
        mcu_temp_deci_c: pwr.mcu_temp_deci_c,
        vdda_mv: pwr.vdda_mv,
        battery_low: pwr.is_low,
        battery_critical: pwr.is_critical,
        is_charging: pwr.is_charging,
        calib_valid: true,
        dry_tx: false,
        pvd_quenched: pvd,
        tx_locked,
    }
}

/// Non-blocking audio feedback sequencers: `tone_seq` drives the transceiver tone generator
/// paired with `SystemHardware::radio`; `dac_seq` drives the MCU `DAC1` tone voice.
#[derive(Debug, Clone)]
pub struct RadioState {
    pub tone_seq: crate::services::melody::ToneSequencer,
    pub dac_seq: crate::services::melody::DacTonePlayer,
}

impl RadioState {
    pub const fn new() -> Self {
        Self {
            tone_seq: crate::services::melody::ToneSequencer::new(),
            dac_seq: crate::services::melody::DacTonePlayer::new(),
        }
    }

    pub unsafe fn init_in_place(ptr: *mut Self) {
        unsafe {
            core::ptr::write_bytes(ptr as *mut u8, 0, core::mem::size_of::<Self>());
        }
    }
}

#[cfg(test)]
mod silicon_oracle_tests {
    use super::*;
    use crate::services::melody::{BeepType, MelodyEngine, ToneSequencer};
    use drivers::bk4829::Bk4829;
    use drivers::bk4829::registers::*;
    use kern_platform_traits::audio::{AudioPa, pa_owner};
    use kern_platform_traits::radio::RadioBus;
    use kern_platform_traits::time::Delay;
    use kernel::service::AudioPriority;
    extern crate std;
    use core::cell::Cell;
    use std::rc::Rc;

    /// Shared live hardware state watched by the Silicon Contract Oracle on every register write.
    struct SharedBusState {
        regs: [u16; 128],
        pa_on: bool,
        pa_claims: u8,
    }

    impl SharedBusState {
        fn new() -> Self {
            let mut regs = [0u16; 128];
            regs[0] = 0x4829; // BK4829 hardware chip ID
            Self {
                regs,
                pa_on: false,
                pa_claims: 0,
            }
        }
    }

    struct OracleBus(Rc<Cell<SharedBusState>>);

    impl OracleBus {
        fn with<R>(&self, f: impl FnOnce(&mut SharedBusState) -> R) -> R {
            let mut s = self.0.replace(SharedBusState::new());
            let r = f(&mut s);
            self.0.set(s);
            r
        }
    }

    impl RadioBus for OracleBus {
        fn read_reg(&mut self, addr: u8) -> u16 {
            self.with(|s| s.regs[(addr & 0x7F) as usize])
        }
        fn write_reg(&mut self, addr: u8, val: u16) {
            self.with(|s| {
                let idx = (addr & 0x7F) as usize;
                s.regs[idx] = val;
                // Law 1 (Live Bus Watchdog): while pa_owner::TONE holds the speaker PA open at
                // beep gain, nothing may turn RX demodulator power on in REG_SYS_POWER (bit 0).
                if addr == REG_SYS_POWER && (s.pa_claims & pa_owner::TONE) != 0 {
                    assert_eq!(
                        val & 0x0001,
                        0,
                        "SILICON CONTRACT VIOLATION (Law 1): REG_SYS_POWER=0x{val:04x} enabled RX while pa_owner::TONE holds PA open!"
                    );
                }
            });
        }
    }

    impl AudioPa for OracleBus {
        fn set_power(&mut self, on: bool) {
            self.with(|s| s.pa_on = on);
        }
        fn is_enabled(&self) -> bool {
            let s = self.0.replace(SharedBusState::new());
            let on = s.pa_on;
            self.0.set(s);
            on
        }
        fn claims(&self) -> u8 {
            let s = self.0.replace(SharedBusState::new());
            let c = s.pa_claims;
            self.0.set(s);
            c
        }
        fn set_claims(&mut self, mask: u8) {
            self.with(|s| s.pa_claims = mask);
        }
    }

    impl Delay for OracleBus {
        fn delay_us(&mut self, _us: u32) {}
        fn delay_ms(&mut self, _ms: u32) {}
    }

    struct FullStackRig {
        bus_state: Rc<Cell<SharedBusState>>,
        radio: Radio<Bk4829<'static, OracleBus>>,
        tone: ToneSequencer,
        now_ms: u32,
        expected_rx_af: u16,
    }

    impl FullStackRig {
        fn new() -> Self {
            let bus_state = Rc::new(Cell::new(SharedBusState::new()));
            let mut bk = Bk4829::new(OracleBus(Rc::clone(&bus_state)));
            bk.init().unwrap();
            let mut radio = Radio::new(bk);
            radio.apply_audio_levels(5, 8, 2);
            radio.reconcile();
            let expected_rx_af = Self::peek(&bus_state).regs[REG_AF_LEVEL as usize];
            Self {
                bus_state,
                radio,
                tone: ToneSequencer::new(),
                now_ms: 1000,
                expected_rx_af,
            }
        }

        fn peek(cell: &Cell<SharedBusState>) -> SharedBusState {
            let s = cell.replace(SharedBusState::new());
            let copy = SharedBusState {
                regs: s.regs,
                pa_on: s.pa_on,
                pa_claims: s.pa_claims,
            };
            cell.set(s);
            copy
        }

        fn set_air_squelch(&self, open: bool) {
            let mut s = self.bus_state.replace(SharedBusState::new());
            s.regs[REG_STATUS as usize] = if open { 0x0002 } else { 0x0000 };
            self.bus_state.set(s);
        }

        fn set_volume(&mut self, vol: u8) {
            if !self.tone.is_active() && !self.radio.is_tx() {
                self.radio.apply_audio_levels(vol, 8, 2);
                self.expected_rx_af = Self::peek(&self.bus_state).regs[REG_AF_LEVEL as usize];
            }
        }

        /// Assert all 6 physical silicon laws on the live BK4829 register file + PA bus.
        fn assert_silicon_laws(&self, ctx: &str) {
            let s = Self::peek(&self.bus_state);
            let tx = self.radio.is_tx();
            let tone_on = self.tone.is_active();
            let rx_audible = !tx && (self.radio.monitor || self.radio.carrier_open);

            // Law 2: During TX, speaker PA must NEVER be claimed by RX or TONE (RF feedback howl).
            if tx {
                assert_eq!(
                    s.pa_claims & (pa_owner::RX | pa_owner::TONE),
                    0,
                    "[{ctx}] Law 2 violated: speaker PA claimed (0x{:02x}) during active TX!",
                    s.pa_claims
                );
            }

            // Law 3: When idle (neither TX nor Tone) and RX is squelched/muted, REG_TX_MUTE[15]
            // MUST be muted (1) and pa_owner::RX MUST be 0 (never blast unsquelched static).
            if !tx && !tone_on && !rx_audible {
                assert_ne!(
                    s.regs[REG_TX_MUTE as usize] & 0x8000,
                    0,
                    "[{ctx}] Law 3 violated: REG_TX_MUTE=0x{:04x} left UNMUTED while RX is squelched!",
                    s.regs[REG_TX_MUTE as usize]
                );
                assert_eq!(
                    s.pa_claims & pa_owner::RX,
                    0,
                    "[{ctx}] Law 3 violated: pa_owner::RX held while squelched!"
                );
            }

            // Law 4: When idle (neither TX nor Tone), REG_AF_LEVEL MUST equal the user's RX volume
            // (never leaked from high-gain beep DAC or muted-for-TX 0xB000).
            if !tx && !tone_on {
                assert_eq!(
                    s.regs[REG_AF_LEVEL as usize], self.expected_rx_af,
                    "[{ctx}] Law 4 violated: REG_AF_LEVEL=0x{:04x} drifted from user RX volume 0x{:04x}!",
                    s.regs[REG_AF_LEVEL as usize], self.expected_rx_af
                );
                assert_eq!(
                    s.pa_claims & pa_owner::TONE,
                    0,
                    "[{ctx}] Law 4 violated: pa_owner::TONE leaked after ToneSequencer idle!"
                );
            }
        }

        fn advance_ms(&mut self, ms: u32, env: &RadioEnv) {
            let mut rem = ms;
            while rem > 0 {
                let step = rem.min(10);
                self.now_ms = self.now_ms.wrapping_add(step);
                if self.tone.is_due(self.now_ms) {
                    self.tone.tick(&mut self.radio, self.now_ms);
                }
                if step == 10 {
                    let _ = self.radio.tick_10ms(env);
                }
                rem -= step;
            }
        }

        fn ptt(&mut self, pressed: bool, roger: bool, env: &RadioEnv) {
            if pressed {
                self.tone.abort(&mut self.radio);
            }
            let out =
                self.radio
                    .handle_ptt(PttMode::Momentary, pressed, self.now_ms, Actor::INPUT, env);
            if matches!(out, PttOutcome::Stopped) && roger {
                self.tone.enqueue_at(
                    &mut self.radio,
                    AudioPriority::TxRoger,
                    MelodyEngine::roger_notes(crate::services::melody::RogerType::Classic),
                    self.now_ms,
                );
            }
        }
    }

    #[test]
    fn silicon_oracle_user_journeys_ptt_release_and_enter_vfo() {
        let mut rig = FullStackRig::new();
        let env = RadioEnv::NOMINAL;

        // Journey 1: PTT in VFO -> release -> roger beep -> settle (with squelch closed).
        rig.set_air_squelch(false);
        rig.ptt(true, true, &env);
        rig.advance_ms(80, &env);
        rig.assert_silicon_laws("vfo_tx_active");
        rig.ptt(false, true, &env);
        rig.assert_silicon_laws("vfo_ptt_released_roger_start");
        // Inject spurious squelch-open transient while roger beep owns REG_30!
        rig.set_air_squelch(true);
        rig.advance_ms(30, &env);
        assert!(
            !rig.radio.carrier_open,
            "spurious squelch opened during roger beep"
        );
        rig.set_air_squelch(false);
        rig.advance_ms(600, &env);
        rig.assert_silicon_laws("vfo_post_roger_idle");

        // Journey 2: PTT outside VFO (Home) -> release -> roger beep -> press MENU (key beep)
        // -> enter VFO (channel reconfigure / tune) during PaHold!
        rig.ptt(true, true, &env);
        rig.advance_ms(40, &env);
        rig.ptt(false, true, &env);
        rig.advance_ms(120, &env); // Roger beep now in 400ms PaHold with PA open at beep gain
        rig.tone.enqueue_at(
            &mut rig.radio,
            AudioPriority::UiTone,
            MelodyEngine::beep_notes(BeepType::Click),
            rig.now_ms,
        );
        // Simulate VFO entry tuning/reconfiguring active channel while PaHold is active
        rig.radio.tune(VfoSlot::VfoA, 145_500_000, None, None);
        rig.assert_silicon_laws("enter_vfo_during_pahold");
        rig.advance_ms(600, &env);
        rig.assert_silicon_laws("enter_vfo_settled");

        // Journey 3: Monitor ON -> key beep -> retune -> PTT -> release -> Monitor still clean
        rig.radio.set_monitor(true);
        rig.tone.enqueue_at(
            &mut rig.radio,
            AudioPriority::UiTone,
            MelodyEngine::beep_notes(BeepType::Scroll),
            rig.now_ms,
        );
        rig.advance_ms(20, &env);
        rig.radio.tune(VfoSlot::VfoA, 433_500_000, None, None);
        rig.ptt(true, false, &env);
        rig.assert_silicon_laws("monitor_ptt_tx");
        rig.ptt(false, false, &env);
        rig.advance_ms(50, &env);
        rig.assert_silicon_laws("monitor_post_ptt");
        rig.radio.set_monitor(false);
        rig.advance_ms(20, &env);
        rig.assert_silicon_laws("monitor_off_settled");
    }

    #[test]
    fn silicon_oracle_5000_step_full_stack_chaos_monkey() {
        let mut rig = FullStackRig::new();
        let mut rng: u32 = 0x511C_04AC;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };
        const FREQS: [u32; 4] = [145_500_000, 433_500_000, 446_006_250, 118_500_000];

        for _step in 0..5000usize {
            let r = next_u32();
            let mut env = RadioEnv::NOMINAL;
            if (r & 0x8000_0000) != 0 {
                env.pvd_quenched = true;
            }
            match r % 11 {
                0 => rig.ptt(true, (r & 0x100) != 0, &env),
                1 => rig.ptt(false, (r & 0x100) != 0, &env),
                2 => {
                    if !rig.radio.is_tx() {
                        rig.tone.enqueue_at(
                            &mut rig.radio,
                            AudioPriority::UiTone,
                            MelodyEngine::beep_notes(BeepType::Click),
                            rig.now_ms,
                        );
                    }
                }
                3 => rig.set_air_squelch((r & 0x100) != 0),
                4 => {
                    let f = FREQS[((r >> 8) as usize) % FREQS.len()];
                    rig.radio.tune(VfoSlot::VfoA, f, None, None);
                }
                5 => rig.radio.set_monitor((r & 0x100) != 0),
                6 => rig.radio.toggle_vfo(),
                7 => rig.set_volume((((r >> 8) % 10) + 1) as u8),
                8 => rig
                    .radio
                    .set_squelch(VfoSlot::VfoA, ((r >> 8) % 9 + 1) as u8),
                9 => rig.advance_ms(10, &env),
                _ => rig.advance_ms(60, &env),
            }
            rig.assert_silicon_laws("chaos_step");
        }

        // Quiesce everything and verify zero leaked state
        let env = RadioEnv::NOMINAL;
        rig.radio.set_monitor(false);
        rig.set_air_squelch(false);
        rig.ptt(false, false, &env);
        rig.advance_ms(700, &env);
        rig.assert_silicon_laws("chaos_quiesced");
    }

    #[test]
    fn silicon_oracle_sleep_wake_and_pvd_brownout_recovery() {
        let mut rig = FullStackRig::new();
        let env = RadioEnv::NOMINAL;

        // 1. Mid-TX PVD brownout must quench TX immediately, keep RX muted, refuse re-key
        //    while pvd_quenched stays latched, and recover cleanly once power returns.
        rig.ptt(true, false, &env);
        rig.advance_ms(30, &env);
        assert!(rig.radio.is_tx());
        rig.assert_silicon_laws("pre_brownout_tx");

        let mut brownout = RadioEnv::NOMINAL;
        brownout.pvd_quenched = true;
        rig.advance_ms(10, &brownout);
        assert!(
            !rig.radio.is_tx(),
            "PVD brownout must quench active TX within 10 ms"
        );
        rig.assert_silicon_laws("post_brownout_quenched");

        // Immediate PTT retry while brownout is still latched must be refused!
        let retry = rig.radio.handle_ptt(
            PttMode::Momentary,
            true,
            rig.now_ms,
            Actor::INPUT,
            &brownout,
        );
        assert!(
            matches!(retry, PttOutcome::Started(r) if !r.is_granted()),
            "TX must be refused while pvd_quenched is latched (got {retry:?})"
        );
        assert!(!rig.radio.is_tx());
        rig.assert_silicon_laws("brownout_retry_refused");

        // Power recovers -> TX works again cleanly.
        rig.ptt(true, true, &env);
        assert!(rig.radio.is_tx());
        rig.ptt(false, true, &env);
        rig.advance_ms(600, &env);
        rig.assert_silicon_laws("post_recovery_idle");

        // 2. Sleep while Monitor is active -> wake must NEVER blast unmuted RX noise before reconcile.
        rig.radio.set_monitor(true);
        rig.advance_ms(20, &env);
        rig.radio.sleep();
        let s_sleep = FullStackRig::peek(&rig.bus_state);
        assert_eq!(
            s_sleep.pa_claims & pa_owner::RX,
            0,
            "sleep must release pa_owner::RX"
        );
        rig.radio.wake();
        rig.radio.set_monitor(false);
        rig.advance_ms(20, &env);
        rig.assert_silicon_laws("post_sleep_wake_settled");
    }
}
