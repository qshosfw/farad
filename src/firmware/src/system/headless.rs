//! Headless node mode.
//!
//! A headless node is an unattended radio (junction box, mast, remote site) whose only
//! control plane is the RigWire link over USB CDC or UART. While headless:
//!
//! * the panel sleeps, the backlight is latched dark (`BacklightController::hold_dark`),
//!   the flashlight is forced off, and the local speaker amplifier stays disabled (tones
//!   route to the RigWire audio ring instead);
//! * physical input events (keypad presses, app key syscalls, boot chords, boot prompts)
//!   are discarded — wire-injected keys remain the single source of interaction, except
//!   for the deliberate physical escape chord (`MENU + EXIT` held for 3 seconds);
//! * deep sleep / APO and on-screen low-battery modal popups are inhibited, because STOP
//!   mode severs USB and unattended nodes report battery state via telemetry.
//!
//! The mode survives warm resets through `BackupCrashTag::FLAG_HEADLESS` (valid before
//! storage is mounted) and total power loss through `/pref/keys.cfg` (`KeyConfig::headless`).

use crate::boot::backup;
use crate::hardware::SystemHardware;
use kernel::boot::BackupCrashTag;

/// Deliberate physical escape chord hold duration (`MENU + EXIT` held simultaneously).
pub const ESCAPE_HOLD_MS: u16 = 3_000;
/// Switch-bounce / scan-glitch grace window during the physical escape hold.
pub const ESCAPE_GRACE_MS: u16 = 120;
/// Timed auto-confirmation window in seconds after the physical escape chord fires
/// (cancellable locally with `EXIT` or remotely over RigWire / Farad Dock).
pub const ESCAPE_CONFIRM_SECS: u8 = 10;

/// Single packed state block so Cortex-M0+ addresses all headless flags/timers/ring indices
/// off one base pointer with 2-byte Thumb-1 immediate offsets.
#[repr(C)]
struct HeadlessState {
    active: bool,
    needs_save: bool,
    wake_render: bool,
    wait_release: bool,
    confirm_secs: u8,
    tone_head: u8,
    tone_tail: u8,
    _pad: u8,
    hold_accum_ms: u16,
    hold_miss_ms: u16,
    confirm_sub_ms: u16,
}

static mut STATE: HeadlessState = HeadlessState {
    active: false,
    needs_save: false,
    wake_render: false,
    wait_release: false,
    confirm_secs: 0,
    tone_head: 0,
    tone_tail: 0,
    _pad: 0,
    hold_accum_ms: 0,
    hold_miss_ms: 0,
    confirm_sub_ms: 0,
};

#[inline(always)]
fn state() -> &'static mut HeadlessState {
    unsafe { &mut *core::ptr::addr_of_mut!(STATE) }
}

/// Fixed 8-slot (32 B) zero-alloc ring buffer for headless audio/beep routing over RigWire.
/// Each slot packs `freq_hz | (duration_ms << 16)` in a single `u32` for 1-instruction Thumb-1 I/O.
const HEADLESS_TONE_CAP: usize = 8;
static mut HEADLESS_TONE_RING: [u32; HEADLESS_TONE_CAP] = [0; HEADLESS_TONE_CAP];

/// Queue tone/melody notes for RigWire playback instead of driving the local speaker.
pub fn push_headless_notes(notes: &[drivers::audio::ToneNote]) {
    let s = state();
    for n in notes {
        let head = s.tone_head;
        let next = (head + 1) & ((HEADLESS_TONE_CAP as u8) - 1);
        if next == s.tone_tail {
            // Drop oldest note if host is not draining so ring never stalls.
            s.tone_tail = (s.tone_tail + 1) & ((HEADLESS_TONE_CAP as u8) - 1);
        }
        let packed = (n.freq_hz as u32) | ((n.duration_ms as u32) << 16);
        unsafe {
            HEADLESS_TONE_RING[head as usize] = packed;
        }
        s.tone_head = next;
    }
}

/// Drain queued headless audio notes into `out` as packed `(u16 freq_hz LE, u16 duration_ms LE)` tuples.
pub fn drain_headless_notes(out: &mut [u8]) -> usize {
    let s = state();
    let mut pos = 0usize;
    while pos + 4 <= out.len() {
        let tail = s.tone_tail;
        if tail == s.tone_head {
            break;
        }
        let packed = unsafe { HEADLESS_TONE_RING[tail as usize] };
        s.tone_tail = (tail + 1) & ((HEADLESS_TONE_CAP as u8) - 1);
        unsafe {
            core::ptr::write_unaligned(out.as_mut_ptr().add(pos) as *mut u32, packed.to_le());
        }
        pos += 4;
    }
    pos
}

#[inline(always)]
pub fn is_headless() -> bool {
    state().active
}

/// True while a physical `MENU + EXIT` escape is awaiting timed auto-confirmation
/// (panel temporarily awake; cancellable locally via `EXIT` or remotely via RigWire/Dock).
#[inline(always)]
pub fn is_exit_confirm_pending() -> bool {
    state().confirm_secs != 0
}

/// Wire telemetry state byte for `SysMetricsWire`: `0` = normal, `1` = headless,
/// `2` = headless with pending physical exit confirmation.
#[inline(always)]
pub fn wire_state_code() -> u8 {
    let s = state();
    if !s.active {
        0
    } else if s.confirm_secs != 0 {
        2
    } else {
        1
    }
}

/// Physical keys, chords and panel prompts are honoured only on an attended radio.
#[inline(always)]
pub fn admits_physical_input() -> bool {
    !state().active
}

/// Latch the in-memory flag and the backup-domain bit without touching peripherals.
fn latch(enable: bool) {
    state().active = enable;
    let bit = BackupCrashTag::FLAG_HEADLESS;
    backup::update(if enable { bit } else { 0 }, bit);
}

/// Pure state step for the physical escape chord (`MENU + EXIT` held for `ESCAPE_HOLD_MS`)
/// with a brief `ESCAPE_GRACE_MS` bounce-tolerance window so single-sample scan glitches
/// do not reset a sustained 3-second hold.
#[inline(always)]
pub(super) fn step_physical_escape(
    accum_ms: &mut u16,
    miss_ms: &mut u16,
    dt_ms: u16,
    combo_held: bool,
) -> bool {
    if combo_held {
        *miss_ms = 0;
        *accum_ms = accum_ms.saturating_add(dt_ms);
        if *accum_ms >= ESCAPE_HOLD_MS {
            *accum_ms = 0;
            return true;
        }
    } else if *accum_ms > 0 {
        *miss_ms = miss_ms.saturating_add(dt_ms);
        if *miss_ms > ESCAPE_GRACE_MS {
            *accum_ms = 0;
            *miss_ms = 0;
        }
    }
    false
}

/// Advance the physical escape chord timer while headless.
/// Returns `true` once `MENU + EXIT` has been held continuously for `ESCAPE_HOLD_MS`.
pub(super) fn poll_physical_escape(dt_ms: u16, combo_held: bool) -> bool {
    let s = state();
    let fired = step_physical_escape(&mut s.hold_accum_ms, &mut s.hold_miss_ms, dt_ms, combo_held);
    if fired {
        s.wait_release = true;
    }
    fired
}

/// Cancel a pending physical exit confirmation (local `EXIT` or remote RigWire/Dock veto)
/// and immediately return the panel to dark headless mode. Returns `true` if a pending
/// confirmation was active and cancelled.
#[inline(never)]
pub fn cancel_exit_confirm(hw: &mut SystemHardware) -> bool {
    if !is_exit_confirm_pending() {
        return false;
    }
    engage(hw, true, false);
    true
}

/// Pure countdown step for the timed exit auto-confirmation.
/// Returns `(expired, sec_changed)`.
#[inline(always)]
pub(super) fn step_exit_confirm(secs: &mut u8, sub_ms: &mut u16, dt_ms: u16) -> (bool, bool) {
    if *secs == 0 {
        return (false, false);
    }
    let mut acc = sub_ms.saturating_add(dt_ms);
    let mut changed = false;
    while acc >= 1000 && *secs > 0 {
        acc -= 1000;
        *secs -= 1;
        changed = true;
    }
    *sub_ms = if *secs == 0 { 0 } else { acc };
    (*secs == 0, changed)
}

/// Handle all physical keypad polling while headless:
/// - tracks the 3-second `MENU + EXIT` escape chord (with 120 ms bounce grace),
/// - arms the 10-second timed auto-confirmation overlay (cancellable locally via `EXIT`
///   or remotely via RigWire / Farad Dock), and
/// - auto-exits headless mode once the countdown reaches zero.
#[inline(never)]
pub(super) fn poll_headless_keypad(
    hw: &mut SystemHardware,
    dt: u16,
    raw_mask: u32,
    release_guard: bool,
) {
    let s = state();
    let sound = if s.confirm_secs != 0 {
        let exit_bit = drivers::keyboard::key_to_bit(kernel::event::KeyCode::Exit);
        if !release_guard && (raw_mask & exit_bit) != 0 {
            engage(hw, true, false);
            return;
        }
        let (expired, sec_changed) =
            step_exit_confirm(&mut s.confirm_secs, &mut s.confirm_sub_ms, dt);
        if sec_changed {
            s.wake_render = true;
        }
        if !expired {
            return;
        }
        set_headless(hw, false);
        super::wake_and_notify_activity(hw);
        crate::services::melody::DialogSoundType::Unlock
    } else {
        let combo = drivers::keyboard::key_to_bit(kernel::event::KeyCode::Menu)
            | drivers::keyboard::key_to_bit(kernel::event::KeyCode::Exit);
        if !poll_physical_escape(dt, (raw_mask & combo) == combo) {
            return;
        }
        s.confirm_secs = ESCAPE_CONFIRM_SECS;
        s.confirm_sub_ms = 0;
        // Wake the panel for the countdown WITHOUT clearing BackupCrashTag::FLAG_HEADLESS,
        // so a power glitch or watchdog reset during the 10s window still reboots headless.
        engage(hw, false, true);
        crate::services::melody::DialogSoundType::Warning
    };
    crate::services::enqueue_tones_on(
        &mut hw.radio,
        crate::services::melody::MelodyEngine::dialog_notes(sound),
    );
}

/// Render the timed headless-exit confirmation overlay onto `canvas`.
/// Routes through `modald.dmn` (`SVC_MODAL` `kind == 4`, `mode == 4`) when loaded,
/// falling back seamlessly to the compact built-in `draw_modal_frame`.
#[inline(never)]
pub fn render_exit_confirm_overlay(canvas: &mut gfx::Canvas) {
    let secs = state().confirm_secs;
    if secs == 0 {
        return;
    }
    let mut sub = *b"Auto 10s EX=No";
    if secs < 10 {
        sub[5] = b' ';
        sub[6] = b'0' + secs;
    }
    let title = "Exit Headless?";
    let sub_str = unsafe { core::str::from_utf8_unchecked(&sub) };
    #[cfg(all(feature = "krx_native", not(test)))]
    {
        let lv = crate::orchestrator::compositor::KrxLockView {
            y_offset: 0,
            icon_id: kernel::ui::Icon::Lock as u8,
            pct: secs.saturating_mul(10).min(100),
            flags: 1,
            title_ptr: title.as_ptr() as u32,
            title_len: title.len() as u16,
            msg_len: sub_str.len() as u16,
            msg_ptr: sub_str.as_ptr() as u32,
        };
        let anim = u8::from(crate::master_config_ref().display.animations_enabled());
        if crate::orchestrator::compositor::try_render_modal_hook_raw(
            4,
            4,
            anim,
            &raw const lv as *const (),
        ) != 0
        {
            return;
        }
    }
    crate::orchestrator::compositor::draw_modal_frame(canvas, 18, 28, title, sub_str);
}

/// Swallow residual key events right after a physical escape chord until all keys are released,
/// preventing `MENU` or `EXIT` from triggering UI actions as the user lifts their fingers.
#[inline(always)]
pub(super) fn waiting_escape_release(any_key_down: bool) -> bool {
    let s = state();
    if !s.wait_release {
        return false;
    }
    if !any_key_down {
        s.wait_release = false;
        return false;
    }
    true
}

/// Single transition point: latch the mode and drive the panel to match it. Leaving
/// headless wakes the panel and schedules a top-level frame repaint (`wake_render`)
/// rather than invoking `hw.render_frame()` inside a deep RigWire / keypad stack frame.
#[inline(never)]
fn engage(hw: &mut SystemHardware, enable: bool, wake_panel: bool) {
    let s = state();
    s.hold_accum_ms = 0;
    s.hold_miss_ms = 0;
    if enable {
        latch(true);
        s.confirm_secs = 0;
        s.confirm_sub_ms = 0;
        hw.backlight.hold_dark(true);
        hw.lcd.enter_sleep();
        hw.audio.shutdown();
        bsp::pins::FLASHLIGHT.set_low();
        hw.key_scanner.clear();
    } else {
        // When arming exit confirmation (`confirm_secs != 0`), keep headless latched in SRAM
        // and backup domain while waking the panel so remote RigWire/Dock stays in control.
        if s.confirm_secs == 0 {
            latch(false);
            s.tone_tail = s.tone_head;
            hw.key_scanner.clear();
        }
        hw.backlight.hold_dark(false);
        if wake_panel {
            hw.lcd.exit_sleep();
            hw.lcd.turn_on();
            crate::system_canvas().mark_all_dirty();
            hw.backlight.wake();
            s.wake_render = true;
        }
    }
}

/// Enter or leave headless mode at runtime.
///
/// Warm-reset durability is latched immediately in `BackupCrashTag::FLAG_HEADLESS` (0 stack),
/// while KernFS `/pref/keys.cfg` persistence and panel repaint are deferred to the top-level
/// event loop (`service_deferred`) so entering/leaving headless while inside a KRX app never
/// stacks filesystem writes or guest `KRX_OP_RENDER` frames onto `dispatch_wire_record`.
pub fn set_headless(hw: &mut SystemHardware, enable: bool) {
    let s = state();
    let was = s.active;
    s.confirm_secs = 0;
    s.confirm_sub_ms = 0;
    let cfg = crate::master_config();
    if cfg.keys.headless != enable as u8 {
        cfg.keys.headless = enable as u8;
        cfg.mark_keys_dirty();
        s.needs_save = true;
    }
    engage(hw, enable, was);
}

/// Execute deferred `/pref/keys.cfg` flush and wake-render flag at top-level main-loop stack depth.
pub(super) fn service_deferred(hw: &mut SystemHardware, dirty_render: &mut bool) {
    let s = state();
    if s.needs_save {
        s.needs_save = false;
        let _ = crate::master_config().flush_dirty(hw.filesystem);
    }
    if s.wake_render {
        s.wake_render = false;
        *dirty_render = true;
    }
}

/// Earliest boot stage (storage not yet mounted): honour the warm-reset backup bit so boot
/// chords and prompts are already locked out before `/pref` is readable.
pub fn restore_from_backup(hw: &mut SystemHardware) {
    if backup::has(BackupCrashTag::FLAG_HEADLESS) {
        state().active = true;
        hw.backlight.hold_dark(true);
    }
}

/// After `/pref` is loaded: `keys.cfg` is the durable source of truth.
pub fn restore_from_config(hw: &mut SystemHardware) {
    engage(hw, crate::master_config_ref().keys.headless != 0, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_latch_mirrors_into_backup_domain_and_back() {
        let before = backup::read();
        latch(true);
        assert!(is_headless());
        assert!(!admits_physical_input());
        assert_ne!(backup::read().flags & BackupCrashTag::FLAG_HEADLESS, 0);

        latch(false);
        assert!(admits_physical_input());
        let tag = backup::read();
        assert_eq!(tag.flags & BackupCrashTag::FLAG_HEADLESS, 0);
        // Crash bookkeeping in the same register is left untouched.
        assert_eq!(tag.strikes, before.strikes);
    }

    #[test]
    fn headless_audio_ring_round_trips_notes() {
        let mut scratch = [0u8; 64];
        let _ = drain_headless_notes(&mut scratch);
        let notes = [
            drivers::audio::ToneNote::new(880, 40),
            drivers::audio::ToneNote::new(1320, 60),
        ];
        push_headless_notes(&notes);
        let n = drain_headless_notes(&mut scratch);
        assert_eq!(n, 8);
        assert_eq!(u16::from_le_bytes([scratch[0], scratch[1]]), 880);
        assert_eq!(u16::from_le_bytes([scratch[2], scratch[3]]), 40);
        assert_eq!(u16::from_le_bytes([scratch[4], scratch[5]]), 1320);
        assert_eq!(u16::from_le_bytes([scratch[6], scratch[7]]), 60);
        assert_eq!(drain_headless_notes(&mut scratch), 0);
    }

    #[test]
    fn physical_escape_chord_requires_sustained_hold_with_glitch_grace() {
        let mut accum = 0u16;
        let mut miss = 0u16;
        // Brief presses never exit headless mode.
        assert!(!step_physical_escape(&mut accum, &mut miss, 500, true));
        assert_eq!(accum, 500);
        // Brief bounce (< ESCAPE_GRACE_MS) does not reset the sustained hold.
        assert!(!step_physical_escape(&mut accum, &mut miss, 60, false));
        assert_eq!(accum, 500);
        assert_eq!(miss, 60);
        // Resuming combo clears miss counter.
        assert!(!step_physical_escape(&mut accum, &mut miss, 500, true));
        assert_eq!(accum, 1000);
        assert_eq!(miss, 0);
        // Releasing longer than ESCAPE_GRACE_MS resets the accumulator.
        assert!(!step_physical_escape(
            &mut accum,
            &mut miss,
            ESCAPE_GRACE_MS + 1,
            false
        ));
        assert_eq!(accum, 0);
        assert_eq!(miss, 0);
        // Holding right up to threshold does not fire early.
        assert!(!step_physical_escape(
            &mut accum,
            &mut miss,
            ESCAPE_HOLD_MS - 1,
            true
        ));
        assert_eq!(accum, ESCAPE_HOLD_MS - 1);
        // Reaching threshold fires once and resets accumulator.
        assert!(step_physical_escape(&mut accum, &mut miss, 1, true));
        assert_eq!(accum, 0);
    }

    #[test]
    fn timed_exit_confirm_countdown_and_wire_state() {
        latch(true);
        state().confirm_secs = 0;
        assert_eq!(wire_state_code(), 1);
        assert!(!is_exit_confirm_pending());

        state().confirm_secs = ESCAPE_CONFIRM_SECS;
        assert_eq!(wire_state_code(), 2);
        assert!(is_exit_confirm_pending());

        let mut secs = ESCAPE_CONFIRM_SECS;
        let mut sub = 0u16;
        let (exp, sec) = step_exit_confirm(&mut secs, &mut sub, 500);
        assert!(!exp && !sec);
        assert_eq!(secs, ESCAPE_CONFIRM_SECS);
        let (exp, sec) = step_exit_confirm(&mut secs, &mut sub, 500);
        assert!(!exp && sec);
        assert_eq!(secs, ESCAPE_CONFIRM_SECS - 1);

        let (exp, _sec) = step_exit_confirm(&mut secs, &mut sub, 10_000);
        assert!(exp);
        assert_eq!(secs, 0);

        // Render overlay smoke test with active countdown.
        let mut canvas = gfx::Canvas::new();
        render_exit_confirm_overlay(&mut canvas);
        assert_ne!(canvas.dirty, 0);

        state().confirm_secs = 0;
        latch(false);
        assert_eq!(wire_state_code(), 0);
    }

    #[test]
    fn escape_release_guard_blocks_until_keys_released() {
        let s = state();
        s.hold_accum_ms = 0;
        s.hold_miss_ms = 0;
        s.wait_release = false;
        assert!(!waiting_escape_release(true));
        assert!(poll_physical_escape(ESCAPE_HOLD_MS, true));
        // Still holding MENU+EXIT after escape: events stay suppressed.
        assert!(waiting_escape_release(true));
        // Once all keys are released, normal keypad input resumes.
        assert!(!waiting_escape_release(false));
        assert!(!waiting_escape_release(true));
    }

    #[test]
    fn deferred_headless_flags_clear_atomically() {
        let s = state();
        s.needs_save = true;
        s.wake_render = true;
        assert!(s.needs_save);
        s.needs_save = false;
        assert!(!s.needs_save);
        assert!(s.wake_render);
        s.wake_render = false;
        assert!(!s.wake_render);
    }

    #[test]
    fn monkey_test_headless_escape_and_audio_ring() {
        let mut accum: u16 = 0;
        let mut miss: u16 = 0;
        let mut held_ms: u32 = 0;
        let mut rng: u32 = 0x4EAD_1E55;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };
        let mut scratch = [0u8; 64];
        let _ = drain_headless_notes(&mut scratch);

        for step in 0..3000usize {
            let r = next_u32();
            let chord_held = (r & 0xF) < 11;
            let dt = (((r >> 8) % 250) + 1) as u16;
            if chord_held {
                held_ms = held_ms.saturating_add(dt as u32);
            } else if miss.saturating_add(dt) > ESCAPE_GRACE_MS {
                held_ms = 0;
            }
            let fired = step_physical_escape(&mut accum, &mut miss, dt, chord_held);
            if fired {
                assert!(
                    chord_held && held_ms >= ESCAPE_HOLD_MS as u32,
                    "escape chord fired prematurely at step {step} (held={held_ms}ms)"
                );
                assert_eq!(accum, 0);
                held_ms = 0;
            } else {
                assert!(accum < ESCAPE_HOLD_MS);
            }

            if (r & 0x30) == 0 {
                let note = [drivers::audio::ToneNote::new(
                    ((r >> 16) as u16).max(200),
                    ((r >> 24) as u16).max(5),
                )];
                push_headless_notes(&note);
            } else if (r & 0x30) == 0x10 {
                let n = drain_headless_notes(&mut scratch);
                assert!(n <= scratch.len());
                assert_eq!(n % 4, 0);
            }
        }
        let _ = drain_headless_notes(&mut scratch);
    }
}
