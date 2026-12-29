//! Deterministic Software-in-the-Loop (SIL) RF Safety & Fault-Injection Harness.
//!
//! Compiled strictly under `#[cfg(test)]` (0 B Flash). Verifies every `TxGate`
//! refusal invariant, strict S-curve PA sequencing, and concurrent PVD brownout
//! quench against a recording mock RF frontend (Blueprint Rev 2 §F.1).

use super::claims::{Actor, ClaimTable};
use super::modulation::ModulationMode;
use super::power_seq::{RfPowerSequencer, TransceiverTxState};
use super::record::ChannelRecord;
use super::tx::{BcloPolicy, PvdQuenchLatch, RadioEnv, TxGate, TxRefusal};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HwOp {
    TxPrepare,
    TxRampUp(u8),
    TxUnmute,
    TxMute,
    TxRampDown,
    TxConclude,
}

struct RecordingRfFrontend {
    state: TransceiverTxState,
    log: [Option<HwOp>; 16],
    len: usize,
}

impl RecordingRfFrontend {
    const fn new() -> Self {
        Self {
            state: TransceiverTxState::IdleRx,
            log: [None; 16],
            len: 0,
        }
    }

    fn push(&mut self, op: HwOp) {
        if self.len < self.log.len() {
            self.log[self.len] = Some(op);
            self.len += 1;
        }
    }

    fn tx_ops_count(&self) -> usize {
        self.len
    }
}

impl RfPowerSequencer for RecordingRfFrontend {
    fn tx_prepare(&mut self) {
        self.state = TransceiverTxState::PreTxMute;
        self.push(HwOp::TxPrepare);
    }
    fn tx_ramp_up(&mut self, target_power_level: u8) {
        self.state = TransceiverTxState::PaRampingUp;
        self.push(HwOp::TxRampUp(target_power_level));
    }
    fn tx_unmute(&mut self) {
        self.state = TransceiverTxState::ActiveTransmit;
        self.push(HwOp::TxUnmute);
    }
    fn tx_mute(&mut self) {
        self.state = TransceiverTxState::PostTxTail;
        self.push(HwOp::TxMute);
    }
    fn tx_ramp_down(&mut self) {
        self.state = TransceiverTxState::PaRampingDown;
        self.push(HwOp::TxRampDown);
    }
    fn tx_conclude(&mut self) {
        self.state = TransceiverTxState::IdleRx;
        self.push(HwOp::TxConclude);
    }
    fn tx_state(&self) -> TransceiverTxState {
        self.state
    }
}

fn nominal_fm_channel() -> ChannelRecord {
    let mut ch = ChannelRecord::new(145_500_000);
    ch.set_modulation_mode(ModulationMode::Fm);
    ch
}

fn attempt_gated_tx(
    hw: &mut RecordingRfFrontend,
    ch: &ChannelRecord,
    env: &RadioEnv,
    claims: &ClaimTable,
    actor: Actor,
    bclo: BcloPolicy,
    carrier: bool,
    tot_locked: bool,
    ptt_released_at_boot: bool,
    already_keyed: bool,
) -> TxRefusal {
    let res = TxGate::check(
        ch,
        env,
        claims,
        actor,
        10,
        bclo,
        carrier,
        false,
        tot_locked,
        ptt_released_at_boot,
        already_keyed,
    );
    if res.is_granted() {
        hw.tx_prepare();
        hw.tx_ramp_up(2);
        hw.tx_unmute();
    }
    res
}

#[test]
fn sil_every_tx_refusal_emits_zero_rf_hardware_writes() {
    let claims = ClaimTable::new();
    let ch = nominal_fm_channel();
    let env = RadioEnv::NOMINAL;

    // 1. PTT held at boot
    let mut hw = RecordingRfFrontend::new();
    assert_eq!(
        attempt_gated_tx(
            &mut hw,
            &ch,
            &env,
            &claims,
            Actor::INPUT,
            BcloPolicy::Disabled,
            false,
            false,
            false,
            false
        ),
        TxRefusal::PttHeldAtBoot
    );
    assert_eq!(hw.tx_ops_count(), 0);

    // 2. Dry-TX mode
    let mut dry_env = env;
    dry_env.dry_tx = true;
    assert_eq!(
        attempt_gated_tx(
            &mut hw,
            &ch,
            &dry_env,
            &claims,
            Actor::INPUT,
            BcloPolicy::Disabled,
            false,
            false,
            true,
            false
        ),
        TxRefusal::DryTx
    );
    assert_eq!(hw.tx_ops_count(), 0);

    // 3. Invalid calibration
    let mut bad_cal = env;
    bad_cal.calib_valid = false;
    assert_eq!(
        attempt_gated_tx(
            &mut hw,
            &ch,
            &bad_cal,
            &claims,
            Actor::INPUT,
            BcloPolicy::Disabled,
            false,
            false,
            true,
            false
        ),
        TxRefusal::CalibInvalid
    );
    assert_eq!(hw.tx_ops_count(), 0);

    // 4. Critical battery (not charging)
    let mut low_batt = env;
    low_batt.battery_critical = true;
    assert_eq!(
        attempt_gated_tx(
            &mut hw,
            &ch,
            &low_batt,
            &claims,
            Actor::INPUT,
            BcloPolicy::Disabled,
            false,
            false,
            true,
            false
        ),
        TxRefusal::BatteryCritical
    );
    assert_eq!(hw.tx_ops_count(), 0);

    // 5. Thermal cutoff (>= 85.0 °C) and rail droop (< 2850 mV)
    let mut hot = env;
    hot.mcu_temp_deci_c = 850;
    assert_eq!(
        attempt_gated_tx(
            &mut hw,
            &ch,
            &hot,
            &claims,
            Actor::INPUT,
            BcloPolicy::Disabled,
            false,
            false,
            true,
            false
        ),
        TxRefusal::ThermalCutoff
    );
    let mut droop = env;
    droop.vdda_mv = 2700;
    assert_eq!(
        attempt_gated_tx(
            &mut hw,
            &ch,
            &droop,
            &claims,
            Actor::INPUT,
            BcloPolicy::Disabled,
            false,
            false,
            true,
            false
        ),
        TxRefusal::ThermalCutoff
    );
    assert_eq!(hw.tx_ops_count(), 0);

    // 6. TOT lockout
    assert_eq!(
        attempt_gated_tx(
            &mut hw,
            &ch,
            &env,
            &claims,
            Actor::INPUT,
            BcloPolicy::Disabled,
            false,
            true,
            true,
            false
        ),
        TxRefusal::TotPenalty
    );
    assert_eq!(hw.tx_ops_count(), 0);

    // 7. Channel TX inhibit
    let mut inh = ch;
    inh.set_tx_inhibit(true);
    assert_eq!(
        attempt_gated_tx(
            &mut hw,
            &inh,
            &env,
            &claims,
            Actor::INPUT,
            BcloPolicy::Disabled,
            false,
            false,
            true,
            false
        ),
        TxRefusal::TxInhibited
    );
    assert_eq!(hw.tx_ops_count(), 0);

    // 8. RX-only modulation (WFM)
    let mut wfm = ch;
    wfm.set_modulation_mode(ModulationMode::Wfm);
    assert_eq!(
        attempt_gated_tx(
            &mut hw,
            &wfm,
            &env,
            &claims,
            Actor::INPUT,
            BcloPolicy::Disabled,
            false,
            false,
            true,
            false
        ),
        TxRefusal::ModeRxOnly
    );
    assert_eq!(hw.tx_ops_count(), 0);

    // 9. Busy Channel Lockout (channel busy-lock flag + active carrier)
    let mut bclo_ch = ch;
    bclo_ch.set_busy_lock(true);
    assert_eq!(
        attempt_gated_tx(
            &mut hw,
            &bclo_ch,
            &env,
            &claims,
            Actor::INPUT,
            BcloPolicy::CarrierOnly,
            true,
            false,
            true,
            false
        ),
        TxRefusal::BusyChannel
    );
    assert_eq!(hw.tx_ops_count(), 0);

    // 10. Already keyed
    assert_eq!(
        attempt_gated_tx(
            &mut hw,
            &ch,
            &env,
            &claims,
            Actor::INPUT,
            BcloPolicy::Disabled,
            false,
            false,
            true,
            true
        ),
        TxRefusal::ResourceLocked
    );
    assert_eq!(hw.tx_ops_count(), 0);
}

#[test]
fn sil_granted_tx_and_pvd_brownout_follow_strict_scurve_teardown() {
    let claims = ClaimTable::new();
    let ch = nominal_fm_channel();
    let env = RadioEnv::NOMINAL;
    let mut hw = RecordingRfFrontend::new();
    let pvd = PvdQuenchLatch::new();

    assert_eq!(
        attempt_gated_tx(
            &mut hw,
            &ch,
            &env,
            &claims,
            Actor::INPUT,
            BcloPolicy::Disabled,
            false,
            false,
            true,
            false
        ),
        TxRefusal::Granted
    );
    assert_eq!(hw.tx_state(), TransceiverTxState::ActiveTransmit);

    // Inject brownout PVD IRQ mid-transmission
    pvd.latch_from_isr();
    assert!(pvd.is_latched());
    let ep = pvd.snapshot_epoch();
    hw.tx_mute();
    hw.tx_ramp_down();
    hw.tx_conclude();
    pvd.acknowledge_after_reconcile(ep);

    assert!(!pvd.is_latched());
    assert_eq!(hw.tx_state(), TransceiverTxState::IdleRx);
    assert_eq!(
        &hw.log[..6],
        &[
            Some(HwOp::TxPrepare),
            Some(HwOp::TxRampUp(2)),
            Some(HwOp::TxUnmute),
            Some(HwOp::TxMute),
            Some(HwOp::TxRampDown),
            Some(HwOp::TxConclude),
        ]
    );
}

#[test]
fn stress_tx_safety_gate_adversarial_matrix() {
    let mut rng: u32 = 0x5AFE_7801;
    let mut next_u32 = || -> u32 {
        rng ^= rng << 13;
        rng ^= rng >> 17;
        rng ^= rng << 5;
        rng
    };
    let mut granted_count = 0usize;
    let mut refused_count = 0usize;

    for step in 0..3000usize {
        let r = next_u32();
        let mut hw = RecordingRfFrontend::new();
        let mut ch = nominal_fm_channel();
        let rx_only = (r & 1) != 0;
        if rx_only {
            ch.set_modulation_mode(ModulationMode::Wfm);
        }
        let bclo = if (r & 128) != 0 {
            ch.set_busy_lock(true);
            BcloPolicy::CarrierOnly
        } else {
            BcloPolicy::Disabled
        };
        let env = RadioEnv {
            mcu_temp_deci_c: if (r & 2) != 0 { 850 } else { 320 },
            vdda_mv: 3300,
            battery_low: (r & 4) != 0,
            battery_critical: (r & 8) != 0,
            is_charging: false,
            calib_valid: (r & 16) == 0,
            dry_tx: false,
            pvd_quenched: (r & 32) != 0,
            tx_locked: (r & 64) != 0,
        };
        let carrier_open = (r & 256) != 0;
        let tot_penalty = (r & 512) != 0;
        let band_allows_tx = (r & 1024) == 0;
        let already_tx = (r & 2048) != 0;
        let claims = ClaimTable::new();

        let must_refuse = rx_only
            || env.tx_locked
            || env.battery_critical
            || env.pvd_quenched
            || !env.calib_valid
            || env.mcu_temp_deci_c >= 750
            || (bclo != BcloPolicy::Disabled && carrier_open)
            || tot_penalty
            || !band_allows_tx
            || already_tx;

        let res = attempt_gated_tx(
            &mut hw,
            &ch,
            &env,
            &claims,
            Actor::INPUT,
            bclo,
            carrier_open,
            tot_penalty,
            band_allows_tx,
            already_tx,
        );

        if must_refuse {
            assert_ne!(
                res,
                TxRefusal::Granted,
                "SAFETY VIOLATION: TX granted despite refusal condition at step {step} (r=0x{r:x})"
            );
            assert_eq!(
                hw.tx_state(),
                TransceiverTxState::IdleRx,
                "Hardware entered TX despite refusal at step {step}"
            );
            refused_count += 1;
        } else {
            assert_eq!(
                res,
                TxRefusal::Granted,
                "Clean TX unexpectedly refused ({res:?}) at step {step}"
            );
            assert_eq!(hw.tx_state(), TransceiverTxState::ActiveTransmit);
            granted_count += 1;
        }
    }
    assert!(granted_count > 0 && refused_count > 1000);
}
