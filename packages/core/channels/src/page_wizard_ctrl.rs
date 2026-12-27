//! P1 v2 Block 9 (`PAGE_WIZARD_CTRL`): 5-Step New Channel Wizard Input Controller.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, Op, key, krx_entry, sub};
use shared::*;

fn entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() { return 0; }
    let st = unsafe { &mut *(arg as *mut ChState) };
    if cmd as u8 == CMD_SUB_ACTION {
        let raw = unsafe { core::slice::from_raw_parts_mut(&mut st.cur as *mut ChannelRec as *mut u8, 64) };
        let mut i = 0usize;
        while i < 64 { raw[i] = 0; i += 1; }
        let _ = api.call_op(Op::RfVfo, sub::rf_vfo::GET_CHANNEL as usize, 0, &mut st.cur as *mut ChannelRec as usize);
        if st.cur.rx_frequency_hz < 18_000_000 {
            st.cur.rx_frequency_hz = 145_500_000;
            st.cur.tx_frequency_hz = 145_500_000;
        }
        if st.cur.power_mw == 0 { st.cur.power_mw = 2000; }
        if st.cur.zone_mask == 0 { st.cur.zone_mask = 1; }
        st.cur.name = [0; 16];
        return 1;
    }
    let k = st.op_arg & 0x3F;
    if ((st.op_arg >> 6) as u32) != key::STATE_PRESSED { return 1; }

    match k {
        key::KEY4 | key::STAR => {
            if st.wiz_step > 0 {
                st.wiz_step -= 1;
                st.wiz_sub = 0;
                st.slide_q4 = -(24 << 4);
            }
        }
        key::KEY6 | key::HASH => {
            if st.wiz_step < 4 {
                st.wiz_step += 1;
                st.wiz_sub = 0;
                st.slide_q4 = 24 << 4;
            }
        }
        key::UP | key::KEY2 | key::DOWN | key::KEY8 => {
            let up = k == key::UP || k == key::KEY2;
            match st.wiz_step {
                0 => {
                    let step = 25_000u32;
                    let f = if up {
                        st.cur.rx_frequency_hz.saturating_add(step).min(1_300_000_000)
                    } else {
                        st.cur.rx_frequency_hz.saturating_sub(step).max(18_000_000)
                    };
                    if st.cur.tx_frequency_hz == st.cur.rx_frequency_hz { st.cur.tx_frequency_hz = f; }
                    st.cur.rx_frequency_hz = f;
                }
                2 => {
                    let raw = rec_icon_raw(&st.cur);
                    let next = if up { (raw + 15) & 15 } else { (raw + 1) & 15 };
                    rec_set_icon(&mut st.cur, next);
                }
                3 => st.wiz_sub = if up { (st.wiz_sub + 2) % 3 } else { (st.wiz_sub + 1) % 3 },
                4 => st.wiz_sub ^= 1,
                _ => {}
            }
        }
        key::MENU => match st.wiz_step {
            0 => {
                let khz = api.udivmod(st.cur.rx_frequency_hz, 1_000) as i32;
                api.prompt_number(MODAL_FREQ_RX, b"RX Freq (kHz)", b"kHz", khz, 18_000, 1_300_000, 5, 0);
            }
            1 => {
                let nl = name_len(&st.cur.name);
                api.prompt_text(MODAL_RENAME_CH, b"Channel Name", &st.cur.name[..nl], 16);
            }
            2 => {
                st.icon_ret_view = VIEW_WIZARD;
                st.icon_sel = rec_icon_raw(&st.cur);
                st.view = VIEW_ICONS;
                api.set_status_title(b"Pick Icon");
            }
            3 => match st.wiz_sub {
                0 => st.cur.modulation = (st.cur.modulation + 1) % 11,
                1 => st.cur.power_mw = if st.cur.power_mw < 1500 { 2000 } else if st.cur.power_mw < 4000 { 5000 } else { 500 },
                _ => {
                    st.cur.tx_frequency_hz = if st.cur.tx_frequency_hz == st.cur.rx_frequency_hz {
                        st.cur.rx_frequency_hz.saturating_add(600_000)
                    } else if st.cur.tx_frequency_hz > st.cur.rx_frequency_hz {
                        st.cur.rx_frequency_hz.saturating_sub(600_000)
                    } else {
                        st.cur.rx_frequency_hz
                    };
                }
            },
            _ => {
                if st.wiz_sub == 0 {
                    let next = ((st.cur.zone_mask & 15) + 1) & 15;
                    st.cur.zone_mask = (st.cur.zone_mask & !15) | next.max(1);
                } else {
                    queue_blk(st, PAGE_STORE, CMD_STO_COMMIT_WIZ, 0);
                    st.view = VIEW_LIST;
                    st.slide_q4 = -(20 << 4);
                    api.set_status_title(b"Channels");
                }
            }
        },
        key::KEY5 if st.wiz_step == 4 => {
            rec_toggle_fav(&mut st.cur);
        }
        key::EXIT => {
            st.view = VIEW_LIST;
            st.exit_swallow = 1;
            api.set_status_title(b"Channels");
        }
        _ => {}
    }
    1
}

krx_entry!(entry);
