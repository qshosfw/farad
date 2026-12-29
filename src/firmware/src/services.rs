pub mod calibration;
#[cfg(all(feature = "filesystem", feature = "i18n"))]
pub mod lang;
#[cfg(not(all(feature = "filesystem", feature = "i18n")))]
pub mod lang {
    #[inline(always)]
    pub fn zone_a_end_bytes() -> usize {
        0
    }
    #[inline(always)]
    pub fn reset_arena_cache() {}
    #[inline(always)]
    pub fn reload_os<D: kernfs::BlockDevice>(
        _storage: &mut kernfs::KernFS<'_, D>,
        _sys: &crate::config::SystemConfig,
    ) {
    }
    #[inline(always)]
    pub fn bind_app<D: kernfs::BlockDevice>(_storage: &mut kernfs::KernFS<'_, D>, _path: &str) {}
    #[inline(always)]
    pub fn unbind_app() {}
}
pub mod melody;
pub mod power;
pub mod radio;
pub mod rtc;
pub mod telemetry;
pub mod trng;
#[cfg(feature = "wire")]
pub mod wire;

pub use crate::data::arena::staging_buf;
pub use calibration::*;
pub use melody::*;
pub use power::*;
pub use radio::*;
pub use telemetry::*;
#[cfg(feature = "wire")]
pub use wire::*;

pub use drivers::battery::SystemPower;
pub use kernfs::{
    ATTR_COMPRESSED, ATTR_ENCRYPTED, ATTR_HIDDEN, ATTR_READ_ONLY, ATTR_SYSTEM, ATTR_UNENCRYPTED,
    Fd, FsError, KernFS,
};

#[inline(always)]
pub fn config() -> &'static crate::config::MasterConfig {
    crate::master_config_ref()
}

#[inline(always)]
pub fn config_mut() -> &'static mut crate::config::MasterConfig {
    crate::master_config()
}

#[inline(always)]
pub fn storage_mut()
-> &'static mut KernFS<'static, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>> {
    crate::kern_fs()
}

#[inline(always)]
pub fn radio_mut()
-> &'static mut kernel::service::radio::Radio<drivers::bk4829::Bk4829<'static, bsp::RadioBus>> {
    &mut crate::kern_hw().radio
}

#[inline(always)]
pub fn radio_ref()
-> &'static kernel::service::radio::Radio<drivers::bk4829::Bk4829<'static, bsp::RadioBus>> {
    &crate::kern_hw().radio
}

#[inline(always)]
pub fn power() -> &'static SystemPower {
    crate::power_service()
}

/// Enqueue a high-level `SysEvent` onto the unified lock-free system `EventRing`.
#[inline(always)]
pub fn post_event(event: kernel::ipc::SysEvent) -> bool {
    crate::system::enqueue_event(kernel::event::Event::Sys(event))
}

/// Show an OS modal popup dialog on top of the active application.
#[inline(always)]
pub fn show_popup(tag: u8, title: &str, message: &str) {
    crate::orchestrator::compositor::active_modal_mut().show_popup(tag, title, message);
}

/// Show an OS modal confirmation dialog with Confirm/Cancel badges.
#[inline(always)]
pub fn show_confirm(
    tag: u8,
    title: &str,
    message: &str,
    confirm: &'static str,
    cancel: &'static str,
) {
    crate::orchestrator::compositor::active_modal_mut()
        .show_confirm(tag, title, message, confirm, cancel);
}

#[inline(always)]
pub fn wake_display() {
    #[cfg(not(test))]
    crate::kern_hw().backlight.wake();
}

/// Non-zero when the `PendSV` audio sequencer is disarmed (before boot handoff, during deep
/// sleep, or while Thread Mode holds exclusive access to `hw.radio` / `tone_seq` / `dac_seq`).
/// Starts at `1` so `SysTick` never touches uninitialized hardware before `enable_audio_irq()`.
#[cfg(all(not(test), target_arch = "arm"))]
static AUDIO_IRQ_LOCK: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(1);

/// Arm the lowest-priority `PendSV` audio sequencer after `KERN_HW` and `RADIO_STATE` are ready.
#[cfg(all(not(test), target_arch = "arm"))]
pub fn enable_audio_irq() {
    unsafe {
        // Set Cortex-M0+ PendSV (SHPR3[23:16]) to lowest priority (0xC0) so audio timing
        // never delays TIM16 PWM, USB, USART1, PVD, EXTI, or SysTick.
        let shpr3 = 0xE000_ED20 as *mut u32;
        shpr3.write_volatile((shpr3.read_volatile() & !(0xFF << 16)) | (0xC0 << 16));
    }
    audio_irq_unlock();
}

/// Nestable lock preventing `PendSV` from touching `tone_seq`, `dac_seq`, or `hw.radio`.
#[inline(never)]
pub fn audio_irq_lock() {
    #[cfg(all(not(test), target_arch = "arm"))]
    {
        let v = AUDIO_IRQ_LOCK.load(core::sync::atomic::Ordering::Relaxed);
        AUDIO_IRQ_LOCK.store(v.wrapping_add(1), core::sync::atomic::Ordering::Relaxed);
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
    }
}

/// Release one level of [`audio_irq_lock`].
#[inline(never)]
pub fn audio_irq_unlock() {
    #[cfg(all(not(test), target_arch = "arm"))]
    {
        core::sync::atomic::compiler_fence(core::sync::atomic::Ordering::SeqCst);
        let v = AUDIO_IRQ_LOCK.load(core::sync::atomic::Ordering::Relaxed);
        AUDIO_IRQ_LOCK.store(v.wrapping_sub(1), core::sync::atomic::Ordering::Relaxed);
    }
}

/// RAII scope guard for [`audio_irq_lock`] / [`audio_irq_unlock`].
pub struct AudioIrqGuard;

impl AudioIrqGuard {
    #[inline(always)]
    pub fn lock() -> Self {
        audio_irq_lock();
        Self
    }
}

impl Drop for AudioIrqGuard {
    #[inline(always)]
    fn drop(&mut self) {
        audio_irq_unlock();
    }
}

/// 1 kHz `SysTick` hook: pends lowest-priority `PendSV` only on the exact millisecond a
/// `ToneSequencer` or `DacTonePlayer` deadline expires (`0` bus I/O in `SysTick`).
#[cfg(all(not(test), target_arch = "arm"))]
#[inline(always)]
pub fn on_systick_audio(now: u32) {
    if AUDIO_IRQ_LOCK.load(core::sync::atomic::Ordering::Relaxed) != 0 {
        return;
    }
    let rs = crate::radio_state();
    if rs.tone_seq.is_due(now) || rs.dac_seq.is_due(now) {
        // SCB_ICSR.PENDSVSET (bit 28)
        unsafe { (py32_pac::SCB_ICSR as *mut u32).write_volatile(1 << 28) };
    }
}

/// Lowest-priority `PendSV` audio service: advances `ToneSequencer` and `DacTonePlayer`
/// with 1 ms precision even while Thread Mode is stalled in SPI Flash, KRX paging, or LCD blits.
#[cfg(all(not(test), target_arch = "arm"))]
pub fn on_pendsv_audio() {
    if AUDIO_IRQ_LOCK.load(core::sync::atomic::Ordering::Relaxed) != 0 {
        return;
    }
    let now = py32_hal::delay::millis();
    let rs = crate::radio_state();
    rs.tone_seq.tick(&mut crate::kern_hw().radio, now);
    if rs.dac_seq.is_active() {
        rs.dac_seq.tick(&mut BspDacVoice, now);
    }
}

/// Enqueue notes onto an owned `Radio` instance via its tone-generator facet.
pub fn enqueue_tones_on(
    radio: &mut kernel::service::radio::Radio<drivers::bk4829::Bk4829<'_, bsp::RadioBus>>,
    notes: &[melody::ToneNote],
) {
    let _g = AudioIrqGuard::lock();
    crate::radio_state().tone_seq.enqueue(radio, notes);
}

/// Advance the non-blocking `ToneSequencer` on an owned `Radio` instance (host/test fallback).
#[cfg(any(test, not(target_arch = "arm")))]
pub fn tick_tones_on(
    radio: &mut kernel::service::radio::Radio<drivers::bk4829::Bk4829<'_, bsp::RadioBus>>,
    now_ms: u32,
) {
    crate::radio_state().tone_seq.tick(radio, now_ms);
}

/// Abort any active tone sequence on an owned `Radio` instance.
pub fn abort_tones_on(
    radio: &mut kernel::service::radio::Radio<drivers::bk4829::Bk4829<'_, bsp::RadioBus>>,
) {
    let _g = AudioIrqGuard::lock();
    crate::radio_state().tone_seq.abort(radio);
}

/// Enqueue notes and block until playback completes (used by sleep/boot lockout paths).
#[inline(never)]
pub fn play_tones_blocking(
    radio: &mut kernel::service::radio::Radio<drivers::bk4829::Bk4829<'_, bsp::RadioBus>>,
    notes: &[melody::ToneNote],
) {
    let _g = AudioIrqGuard::lock();
    let seq = &mut crate::radio_state().tone_seq;
    seq.enqueue(radio, notes);
    seq.drain_blocking(radio);
}

/// Play a pooled note range on the active radio tone sequencer.
#[inline(never)]
fn play_pool_range(range: (u8, u8)) {
    enqueue_tones_on(radio_mut(), melody::pool_slice(range));
}

/// Play single keypress or system feedback beep (non-blocking via `ToneSequencer`).
pub fn play_beep(beep: BeepType) {
    play_pool_range(melody::BEEP_RANGES[beep as usize]);
}

/// Play a system dialog / notification sound (non-blocking via `ToneSequencer`).
pub fn play_dialog_sound(sound: melody::DialogSoundType) {
    if config().audio.volume > 0 {
        play_pool_range(melody::DIALOG_RANGES[sound as usize]);
    }
}

/// Play roger beep melody from file path with automatic fallback (non-blocking).
pub fn play_roger_path(path: &str) {
    let _g = AudioIrqGuard::lock();
    crate::radio_state()
        .tone_seq
        .enqueue_roger_file(radio_mut(), storage_mut(), path);
}

/// Play a built-in roger beep preset by mode ID (non-blocking via `ToneSequencer`).
#[inline(never)]
fn play_roger_preset(mode: u8) {
    let _g = AudioIrqGuard::lock();
    let notes = melody::MelodyEngine::roger_notes(melody::RogerType::from_u8(mode));
    crate::radio_state().tone_seq.enqueue_at(
        radio_mut(),
        kernel::service::AudioPriority::TxRoger,
        notes,
        py32_hal::delay::millis(),
    );
}

/// Play currently configured active roger beep (non-blocking).
/// Prefers the configured `/user/rogers/*.ton` file when present; falls back cleanly to built-in
/// `Tiny` (`2`) or `Classic` (`1`) presets.
pub fn play_active_roger() {
    let audio = &config().audio;
    let mode = audio.roger_beep;
    if mode == 0 {
        return;
    }
    let path = audio.roger_path_str();
    if !path.is_empty() && storage_mut().file_size(path).is_ok() {
        play_roger_path(path);
    } else {
        play_roger_preset(mode);
    }
}

/// Play customized frequency tone note (non-blocking via `ToneSequencer`).
pub fn play_tone(freq_hz: u16, duration_ms: u16) {
    let note = [melody::ToneNote::new(freq_hz, duration_ms)];
    enqueue_tones_on(radio_mut(), &note);
}

/// Longest single `DAC1` note accepted from userland (keeps a runaway app from latching the PA).
const DAC_NOTE_MAX_MS: u16 = 500;

/// Zero-sized `DAC1` tone voice bound directly to the board backend, shared speaker PA, and LED.
struct BspDacVoice;

impl melody::DacVoiceHw for BspDacVoice {
    #[inline(always)]
    fn is_capture_busy(&self) -> bool {
        #[cfg(feature = "audio_dma")]
        {
            py32_hal::audio_dma::is_dac_busy()
        }
        #[cfg(not(feature = "audio_dma"))]
        {
            crate::audio_capture_mut().is_capturing()
        }
    }
    #[inline(always)]
    fn start_tone(&mut self, freq_hz: u16) {
        kern_platform_traits::audio::DacToneOut::start_tone(&mut bsp::BspDacTone, freq_hz);
    }
    #[inline(always)]
    fn park(&mut self) {
        kern_platform_traits::audio::DacToneOut::park(&mut bsp::BspDacTone);
    }
    #[inline(always)]
    fn stop(&mut self) {
        kern_platform_traits::audio::DacToneOut::stop(&mut bsp::BspDacTone);
    }
    #[inline(always)]
    fn pa_is_enabled(&self) -> bool {
        kern_platform_traits::audio::AudioPa::is_enabled(&bsp::BspAudioPa)
    }
    #[inline(always)]
    fn pa_claim(&mut self) {
        kern_platform_traits::audio::AudioPa::claim(
            &mut bsp::BspAudioPa,
            kern_platform_traits::audio::pa_owner::DAC,
        );
    }
    #[inline(always)]
    fn pa_release(&mut self) {
        kern_platform_traits::audio::AudioPa::release(
            &mut bsp::BspAudioPa,
            kern_platform_traits::audio::pa_owner::DAC,
        );
    }
    #[inline(always)]
    fn set_led(&mut self, led: kern_platform_traits::display::StatusLed) {
        bsp::set_status_led(led);
    }
}

/// Play a non-blocking `DAC1` (`PA4` + `TIM7`) tone completely decoupled from the transceiver.
/// Keeps RF reception, RSSI and squelch undisturbed; refused while voice capture owns `PA4`.
pub fn play_dac_tone(freq_hz: u16, duration_ms: u16) {
    let _g = AudioIrqGuard::lock();
    crate::radio_state().dac_seq.play(
        &mut BspDacVoice,
        freq_hz,
        duration_ms.min(DAC_NOTE_MAX_MS),
        py32_hal::delay::millis(),
    );
}

/// Advance the `DAC1` tone voice sequencer (host/test fallback).
#[cfg(any(test, not(target_arch = "arm")))]
pub fn tick_dac_tone(now_ms: u32) {
    let seq = &mut crate::radio_state().dac_seq;
    if seq.is_active() {
        seq.tick(&mut BspDacVoice, now_ms);
    }
}

/// Immediately stop the `DAC1` tone voice and release its speaker PA claim.
pub fn abort_dac_tone() {
    let _g = AudioIrqGuard::lock();
    crate::radio_state().dac_seq.abort(&mut BspDacVoice);
}

/// System-wide PTT key event handler (`Momentary`, `Toggle`, `DoublePressLatch`, `DualPtt`,
/// `TriPtt`), including acoustic BCLO/TOT/battery refusal warnings and post-TX roger beep playback.
pub fn handle_system_ptt(state: kernel::event::KeyState) {
    handle_system_ptt_slot(None, state);
}

pub fn handle_system_ptt_slot(
    target_slot: Option<kernel::service::radio::VfoSlot>,
    state: kernel::event::KeyState,
) {
    use kernel::event::KeyState;
    use kernel::service::radio::{Actor, PttMode, PttOutcome, TxRefusal, VfoSlot};

    let pressed = match state {
        KeyState::Pressed => true,
        KeyState::Released => false,
        KeyState::Held => return,
    };
    let cfg = config();
    let mode = PttMode::from_u8(cfg.keys.ptt_mode);
    let eff_slot = match target_slot {
        Some(s) => Some(s),
        None if matches!(mode, PttMode::DualPtt | PttMode::TriPtt) => Some(VfoSlot::VfoA),
        None => None,
    };
    let key_beep = cfg.audio.key_beep;
    let roger_beep = cfg.audio.roger_beep;
    let now_ms = py32_hal::delay::millis();
    let env = radio::radio_env();
    let outcome = {
        let _g = AudioIrqGuard::lock();
        let r = radio_mut();
        if pressed {
            abort_tones_on(r);
            abort_dac_tone();
        }
        let out = r.handle_ptt_on_slot(eff_slot, mode, pressed, now_ms, Actor::INPUT, &env);
        crate::TX_ACTIVE_IRQ.store(r.is_tx(), core::sync::atomic::Ordering::Release);
        out
    };
    match outcome {
        PttOutcome::Started(refusal) if !refusal.is_granted() => {
            if refusal == TxRefusal::TxLocked && !crate::system::is_headless() {
                crate::orchestrator::compositor::active_modal_mut().show_toast("TX Lock", 900);
            }
            if matches!(
                refusal,
                TxRefusal::BusyChannel
                    | TxRefusal::TotPenalty
                    | TxRefusal::BatteryCritical
                    | TxRefusal::TxInhibited
                    | TxRefusal::TxLocked
                    | TxRefusal::ThermalCutoff
                    | TxRefusal::ModeRxOnly
            ) && key_beep != 0
            {
                play_dialog_sound(melody::DialogSoundType::Warning);
            }
        }
        PttOutcome::Stopped => {
            LAST_TX_MS.store(
                py32_hal::delay::millis() | 1,
                core::sync::atomic::Ordering::Relaxed,
            );
            let ch_roger = radio_mut().active().roger;
            if roger_beep != 0 {
                play_active_roger();
            } else if ch_roger != 0 {
                play_roger_preset(ch_roger);
            }
        }
        _ => {}
    }
}

static LAST_TX_MS: core::sync::atomic::AtomicU32 = core::sync::atomic::AtomicU32::new(0);

#[inline]
fn tx_rf_blanking_active() -> bool {
    #[cfg(all(feature = "radio", not(test)))]
    if crate::kern_hw().radio.is_tx() {
        LAST_TX_MS.store(
            py32_hal::delay::millis() | 1,
            core::sync::atomic::Ordering::Relaxed,
        );
        return true;
    }
    let last = LAST_TX_MS.load(core::sync::atomic::Ordering::Relaxed);
    last != 0 && py32_hal::delay::millis().wrapping_sub(last) < 1500
}

pub fn draw_status_bar_right_mode(canvas: &mut gfx::Canvas, inverted: bool, partial: bool) -> i16 {
    let headless = crate::system::is_headless();
    #[cfg(test)]
    let (is_usb, is_f, is_locked) = (false, false, false);
    #[cfg(not(test))]
    let (is_usb, is_f, is_locked) = {
        #[cfg(feature = "usb")]
        let usb_conn = !headless && crate::hardware::is_active_usb_connected();
        #[cfg(not(feature = "usb"))]
        let usb_conn = false;
        let orch = &crate::kern_hw().orchestrator;
        (usb_conn, orch.is_f_active(), orch.is_keypad_locked())
    };

    let serial_active = !headless && !tx_rf_blanking_active() && py32_hal::uart::is_active(800);
    let anim_step = ((py32_hal::delay::millis() >> 8) & 0xFF) as u8;
    let extra_flags = ((serial_active as u8) << 3)
        | ((is_f as u8) << 4)
        | ((is_locked as u8) << 5)
        | ((inverted as u8) << 6)
        | ((partial as u8) << 7);
    let cfg = config();

    draw_status_bar_right_for(
        canvas,
        power(),
        cfg.battery.battery_format,
        cfg.display.shading_mode,
        anim_step,
        is_usb,
        extra_flags,
        crate::orchestrator::status_tray().active_glyphs(),
    )
}

static mut STATUS_BAR_TRACKER: kernel::shell::status_bar::StatusBarDirtyTracker =
    kernel::shell::status_bar::StatusBarDirtyTracker::new();
static mut STATUS_BAR_LAST_LIMIT: u8 = 0;

#[inline(never)]
fn render_status_right_tracked(
    canvas: &mut gfx::Canvas,
    cfg: &gfx::views::StatusRightConfig<'_>,
) -> i16 {
    let digest = cfg.state_digest();
    let tracker = unsafe { &mut *core::ptr::addr_of_mut!(STATUS_BAR_TRACKER) };
    if cfg.is_partial() {
        if !tracker.check_digest(digest) {
            let last = unsafe { STATUS_BAR_LAST_LIMIT };
            return if last == 0 { 126 } else { last as i16 };
        }
    } else {
        tracker.invalidate();
        let _ = tracker.check_digest(digest);
    }
    let limit = cfg.render(canvas);
    unsafe { STATUS_BAR_LAST_LIMIT = limit.clamp(1, 128) as u8 };
    limit
}

#[allow(clippy::too_many_arguments)]
fn draw_status_bar_right_for(
    canvas: &mut gfx::Canvas,
    pwr: &drivers::battery::SystemPower,
    battery_format: u8,
    shading_mode: u8,
    anim_step: u8,
    is_usb: bool,
    extra_flags: u8,
    dynamic_glyphs: &[gfx::icons::StatusGlyph],
) -> i16 {
    let pct = pwr.battery_percentage();
    let flags = extra_flags
        | (pwr.is_charging() as u8)
        | (((pwr.is_low() || pct == 0) as u8) << 1)
        | ((is_usb as u8) << 2);
    let cfg = gfx::views::StatusRightConfig {
        percentage: pct,
        battery_format,
        shading_mode,
        anim_step,
        flags,
        voltage_mv: pwr.battery_voltage_mv(),
        temp_deci_c: pwr.mcu_temperature_deci_c(),
        dynamic_glyphs,
    };
    render_status_right_tracked(canvas, &cfg)
}

#[cfg(feature = "passcode")]
#[inline(always)]
pub fn draw_boot_status_right(canvas: &mut gfx::Canvas, battery_format: u8, is_usb: bool) -> i16 {
    let pwr = unsafe { &*core::ptr::addr_of!(crate::POWER_SERVICE) };
    draw_status_bar_right_for(
        canvas,
        pwr,
        battery_format,
        crate::master_config_ref().display.shading_mode,
        0,
        is_usb && !crate::system::is_headless(),
        gfx::views::chrome::STATUS_FLAG_INVERTED,
        &[],
    )
}

/// Composite hardware capability token set exposed by this firmware build.
pub const fn system_caps() -> ::abi::CapabilitySet {
    const BASE_CAPS: ::abi::CapabilitySet = ::abi::CapabilitySet::NONE
        .with(::abi::Cap::RadioRx)
        .with(::abi::Cap::RadioTx)
        .with(::abi::Cap::StorageRead)
        .with(::abi::Cap::StorageWrite)
        .with(::abi::Cap::AudioOutput)
        .with(::abi::Cap::DisplayDirect)
        .with(::abi::Cap::Keypad)
        .with(::abi::Cap::AudioCapture)
        .with(::abi::Cap::TaskControl)
        .with(::abi::Cap::ServiceRegistry)
        .with(::abi::Cap::SerialComm)
        .with(::abi::Cap::UsbComm)
        .with(::abi::Cap::HardwareCrc)
        .with(::abi::Cap::RealTimeClock)
        .with(::abi::Cap::PowerManage)
        .with(::abi::Cap::RawPeripheral)
        .with(::abi::Cap::BusAccess)
        .with(::abi::Cap::GpioAccess)
        .with(::abi::Cap::FactoryCalib)
        .with(::abi::Cap::Preferences);

    #[allow(unused_mut)]
    let mut c = BASE_CAPS;
    #[cfg(feature = "filesystem")]
    {
        c = c.with(::abi::Cap::StorageAdmin);
    }
    #[cfg(feature = "krx_native")]
    {
        c = c.with(::abi::Cap::BroadcastFm);
    }
    #[cfg(feature = "secure_fs")]
    {
        c = c.with(::abi::Cap::CryptoAead);
    }
    c
}
