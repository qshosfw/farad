//! P1 v2 Block 26 (`PAGE_PTT`): Orthogonal Userland PTT Arbitration, TX Refusal Toasts,
//! Over-the-Air TX Roger Tone Sequencer (`.ton` + Built-in Presets) & Hear-Own-Roger Monitor.
//!
//! Runs 100% in userland using standard microkernel ABI (`prop::RF_TX`, `Op::RfTune::TONES_HZ`,
//! `Op::Aud::TONE`) — zero resident ROM Flash and zero extra `VfoState` SRAM overhead!
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, key, krx_entry, nth_packed_slice, prop, sub};
use shared::*;

const TX_REFUSAL_MSGS: &[u8] =
    b"Channel Busy\0TX Inhibited\0TOT Cooldown\0Low Battery\0Overheat\0RX Only\0TX Locked\0";
// Map TxRefusal (0..=11) -> 1-based index into TX_REFUSAL_MSGS (0 = silent).
const REF_IDX: [u8; 12] = [0, 1, 0, 2, 3, 4, 5, 6, 0, 0, 0, 7];

/// 12-byte aligned PTT/Roger metadata mapped inside `VfoState::io_buf[108..120]` (`0 B` extra `.bss`!).
#[repr(C)]
struct PttMeta {
    ptt_last_ms: u32,
    roger_rem_ms: u16,
    roger_idx: u8,
    roger_len: u8,
    vfo_tx_active: u8,
    ptt_toggle: u8,
    _pad: [u8; 2],
}

#[inline(always)]
fn meta_mut(st: &mut VfoState) -> &mut PttMeta {
    unsafe { &mut *(st.io_buf.as_mut_ptr().add(108) as *mut PttMeta) }
}

#[inline(always)]
const fn pack_note(freq_hz: u16, dur_ms: u16) -> u32 {
    (freq_hz as u32) | ((dur_ms as u32) << 16)
}

#[inline(always)]
fn roger_slot_mut(st: &mut VfoState, idx: usize) -> &mut u32 {
    unsafe { &mut *(st.io_buf.as_mut_ptr().add(128) as *mut u32).add(idx & 7) }
}

#[inline(always)]
fn roger_slot(st: &VfoState, idx: usize) -> u32 {
    unsafe { *(st.io_buf.as_ptr().add(128) as *const u32).add(idx & 7) }
}

#[inline(never)]
fn emit_tx_tone(api: &KrxApiTable, freq_hz: u16) {
    let a1 = if freq_hz > 0 {
        (freq_hz as usize) | (85usize << 16)
    } else {
        0
    };
    let _ = api.call_op(Op::RfTune, sub::rf_tune::TONES_HZ as usize, a1, 0);
}

#[inline(never)]
fn play_note_for_phase(api: &KrxApiTable, phase: u8, packed: u32) -> u16 {
    let freq = (packed & 0xFFFF) as u16;
    let dur = ((packed >> 16) as u16).max(16);
    if phase == 1 {
        emit_tx_tone(api, freq);
    } else if freq > 0 {
        let _ = api.call_op(
            Op::Aud,
            (sub::aud::TONE as usize) | ((freq as usize) << 8),
            dur as usize,
            0,
        );
    }
    dur
}

#[inline(never)]
fn resolve_roger_notes(api: &KrxApiTable, st: &mut VfoState) -> u8 {
    let mut mode = api.prop_get(prop::ROGER_BEEP);
    if mode != 0 && api.read_file_at(b"/pref/audio.cfg", 0, &mut st.io_buf[..88]) >= 88 {
        mode = st.io_buf[4];
        if mode != 0 && st.io_buf[20] != 0 {
            let mut plen = 0usize;
            while plen < 32 && st.io_buf[20 + plen] != 0 {
                plen += 1;
            }
            let mut path = [0u8; 32];
            let mut i = 0usize;
            while i < plen {
                path[i] = st.io_buf[20 + i];
                i += 1;
            }
            let n = api.read_file_at(&path[..plen], 0, &mut st.io_buf[..36]);
            if n >= 8 && st.io_buf[0] == b'K' && st.io_buf[1] == b'T' && st.io_buf[2] == 1 {
                let raw_cnt = if st.io_buf[3] > 0 {
                    st.io_buf[3] as usize
                } else {
                    (n - 4) >> 2
                };
                let cnt = raw_cnt.min(8).min((n - 4) >> 2);
                let mut k = 0usize;
                while k < cnt {
                    let o = 4 + (k << 2);
                    let f = u16::from_be_bytes([st.io_buf[o], st.io_buf[o + 1]]);
                    let d = u16::from_be_bytes([st.io_buf[o + 2], st.io_buf[o + 3]]).min(1500);
                    *roger_slot_mut(st, k) = pack_note(f, d);
                    k += 1;
                }
                if cnt > 0 {
                    return cnt as u8;
                }
            }
        }
    }
    let preset = if mode != 0 { mode } else { active_ch(st).roger };
    match preset {
        0 => 0,
        2 => {
            *roger_slot_mut(st, 0) = pack_note(1568, 16);
            *roger_slot_mut(st, 1) = pack_note(0, 8);
            *roger_slot_mut(st, 2) = pack_note(2093, 18);
            3
        }
        3 => {
            *roger_slot_mut(st, 0) = pack_note(1200, 35);
            *roger_slot_mut(st, 1) = pack_note(0, 12);
            *roger_slot_mut(st, 2) = pack_note(1800, 45);
            3
        }
        _ => {
            *roger_slot_mut(st, 0) = pack_note(1318, 40);
            *roger_slot_mut(st, 1) = pack_note(1760, 50);
            2
        }
    }
}

#[inline(never)]
fn on_ptt_key(api: &KrxApiTable, st: &mut VfoState, state: u8) -> u32 {
    let st32 = u32::from(state);
    if st32 == key::STATE_HELD {
        return 1;
    }
    let pressed = st32 == key::STATE_PRESSED;
    let ptt_mode = api.prop_get(prop::PTT_MODE);
    let now_ms = api.ticks_ms();
    let m = meta_mut(st);

    let want_tx: i8 = match ptt_mode {
        1 => {
            if pressed {
                if m.vfo_tx_active != 0 {
                    m.ptt_toggle = 0;
                    0
                } else {
                    m.ptt_toggle = 1;
                    1
                }
            } else {
                -1
            }
        }
        2 => {
            if pressed {
                if m.ptt_toggle != 0 && m.vfo_tx_active != 0 {
                    m.ptt_toggle = 0;
                    0
                } else if now_ms.wrapping_sub(m.ptt_last_ms) <= 400 {
                    m.ptt_toggle = 1;
                    if m.vfo_tx_active != 0 { -1 } else { 1 }
                } else {
                    m.ptt_last_ms = now_ms;
                    1
                }
            } else if m.ptt_toggle != 0 {
                -1
            } else {
                0
            }
        }
        _ => i8::from(pressed),
    };

    if want_tx == 1 {
        if st.roger_phase == 1 && api.prop_get(prop::RF_TX) != 0 {
            st.roger_phase = 0;
            meta_mut(st).vfo_tx_active = 1;
            emit_tx_tone(api, 0);
            return 1;
        }
        st.roger_phase = 0;
        st.scanning = 0;
        // Raw SysProp write returns 0 on Granted or `(TxRefusal as usize) + 1` on Refusal.
        let rc = api.call_op(Op::SysProp, (prop::RF_TX as usize) | 0x100, 1, 0);
        if rc == 0 {
            meta_mut(st).vfo_tx_active = 1;
            st.dirty_mask = DIRTY_ALL;
        } else {
            let m = meta_mut(st);
            m.vfo_tx_active = 0;
            m.ptt_toggle = 0;
            let refusal = (rc - 1).min(11);
            let ri = unsafe { *REF_IDX.get_unchecked(refusal) };
            if ri != 0 {
                api.show_toast(nth_packed_slice(TX_REFUSAL_MSGS, ri - 1), 1000);
                if api.prop_get(prop::KEY_BEEP) != 0 {
                    let _ = api.call_op(Op::Aud, (sub::aud::BEEP as usize) | (4usize << 8), 0, 0);
                }
            }
        }
        return 1;
    }

    if want_tx == 0 {
        if meta_mut(st).vfo_tx_active == 0 || api.prop_get(prop::RF_TX) == 0 {
            meta_mut(st).vfo_tx_active = 0;
            return 1;
        }
        meta_mut(st).vfo_tx_active = 0;
        let cnt = resolve_roger_notes(api, st);
        if cnt > 0 {
            st.roger_phase = 1;
            let rem = play_note_for_phase(api, 1, roger_slot(st, 0));
            let m = meta_mut(st);
            m.roger_idx = 0;
            m.roger_len = cnt;
            m.roger_rem_ms = rem;
        } else {
            let _ = api.prop_set(prop::RF_TX, 0);
        }
    }
    1
}

#[inline(never)]
fn tick_roger(api: &KrxApiTable, st: &mut VfoState) -> u32 {
    if st.roger_phase == 0 {
        return 0;
    }
    if st.roger_phase == 1 && api.prop_get(prop::RF_TX) == 0 {
        st.roger_phase = 0;
        return 1;
    }
    let dt = st.tick_dt;
    let m = meta_mut(st);
    if m.roger_rem_ms > dt {
        m.roger_rem_ms -= dt;
        return 0;
    }
    let next = m.roger_idx + 1;
    let len = m.roger_len;
    if next < len {
        m.roger_idx = next;
        let note = roger_slot(st, next as usize);
        let rem = play_note_for_phase(api, st.roger_phase, note);
        meta_mut(st).roger_rem_ms = rem;
        return 0;
    }
    if st.roger_phase == 1 {
        emit_tx_tone(api, 0);
        let _ = api.prop_set(prop::RF_TX, 0);
        if api.prop_get(prop::ROGER_MONITOR) != 0 && len > 0 {
            st.roger_phase = 2;
            let rem = play_note_for_phase(api, 2, roger_slot(st, 0));
            let m = meta_mut(st);
            m.roger_idx = 0;
            m.roger_rem_ms = rem;
        } else {
            st.roger_phase = 0;
        }
        return 1;
    }
    st.roger_phase = 0;
    0
}

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut VfoState) };
    match cmd as u8 {
        0 => on_ptt_key(api, st, st.op_arg),
        1 => tick_roger(api, st),
        _ => {
            if (st.sniffing_tone & 0x80) != 0 {
                push_channel_to_radio(api, st, st.active_slot);
            }
            st.sniffing_tone = 0;
            if st.roger_phase == 1 {
                emit_tx_tone(api, 0);
            }
            st.roger_phase = 0;
            let m = meta_mut(st);
            m.vfo_tx_active = 0;
            m.ptt_toggle = 0;
            let _ = api.prop_set(prop::RF_TX, 0);
            0
        }
    }
}

krx_entry!(entry);
