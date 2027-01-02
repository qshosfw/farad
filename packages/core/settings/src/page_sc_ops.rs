//! P1 v2 Block 7 (`PAGE_SC_OPS`): Icon + Dashed-Divider Shortcut Target Picker & Saver.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{
    KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT, KRX_SYS_INFO_FLAG_HAS_RGB_BL, KrxApiTable, KrxSysInfo, icon,
    krx_entry, nth_packed_slice,
};
use shared::*;

const CTX_NAMES: &[u8] = b"Global\0VFO\0Home\0Settings\0Apps\0";
const BUILTIN_NAMES: &[u8] =
    b"None\0Torch\0Settings\0Lock Keys\0Home\0Sleep\0TX Lock\0Cycle Color\0";
const BUILTIN_ICONS: [u8; 8] = [
    0,
    icon::APP_TORCH,
    icon::APP_SETTINGS,
    icon::SECURITY,
    icon::HOME,
    icon::SLEEP,
    icon::SECURITY,
    icon::DISPLAY,
];

#[inline(never)]
fn builtin_mask(api: &KrxApiTable) -> u8 {
    let mut si = core::mem::MaybeUninit::<KrxSysInfo>::uninit();
    let fl = if api.sys_info(unsafe { si.assume_init_mut() }) {
        unsafe { si.assume_init_ref() }.flags
    } else {
        0
    };
    0x7D | if (fl & KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT) != 0 { 2 } else { 0 }
        | if (fl & KRX_SYS_INFO_FLAG_HAS_RGB_BL) != 0 { 0x80 } else { 0 }
}

/// Map picker row `p` (`0..builtin_cnt+app_n`) to a compact token:
/// `0..8` = built-in ID (System), `0x80 | i` = cached app/action index `i`, `0xFF` = none.
#[inline(never)]
fn resolve_pick_tok(sc: &ShortcutCache, p: usize, mask: u8) -> u8 {
    let mut seen = 0usize;
    let mut bid = 0usize;
    while bid < 8 {
        if (mask & (1u8 << bid)) != 0 {
            if seen == p {
                return bid as u8;
            }
            seen += 1;
        }
        bid += 1;
    }
    let app_n = (sc.app_n as usize).min(MAX_SC_APPS);
    let mut k = p - seen;
    let mut pass = 1u8;
    while pass <= 2 {
        let mut i = 0usize;
        while i < app_n {
            if ((sc.app_is_action & (1u16 << i)) != 0) == (pass == 1) {
                if k == 0 {
                    return 0x80 | (i as u8);
                }
                k -= 1;
            }
            i += 1;
        }
        pass += 1;
    }
    0xFF
}

#[inline(always)]
fn tok_target(sc: &ShortcutCache, tok: u8) -> u16 {
    if tok < 8 {
        tok as u16
    } else {
        unsafe { *sc.app_hashes.get_unchecked((tok & 0x7F) as usize) }
    }
}

#[inline(never)]
fn go_view(api: &KrxApiTable, st: &mut SharedState, total: u8, view: u8) {
    scroll_adjust(st, st.sel, total, false);
    let is_pick = view == VIEW_SC_PICK;
    enter_view(
        api,
        st,
        view,
        subslice(b"Shortcuts", 0, if is_pick { 8 } else { 9 }),
        if is_pick { 16 } else { -16 },
    );
}

fn sc_open(api: &KrxApiTable, st: &mut SharedState, row: u8, mask: u8) {
    if row == 0 {
        let tlen = copy_bytes(&mut st.sheet_title, 0, b"Scope");
        let olen = copy_bytes(&mut st.sheet_buf, 0, CTX_NAMES);
        api.show_sheet(
            MODAL_SHORTCUT_SCOPE,
            subslice(&st.sheet_title, 0, tlen),
            subslice(&st.sheet_buf, 0, olen),
            st.sc_scope,
            true,
        );
    } else if row >= 2 {
        let slot = row - 2;
        st.sc_slot = slot;
        let sc = unsafe { &*(st.sc() as *const ShortcutCache) };
        let (cur_act, _) = get_slot_action_override(&sc.keys_cfg, slot, st.sc_scope);
        let tcnt = 6u8 + ((mask >> 1) & 1) + (mask >> 7) + sc.app_n.min(MAX_SC_APPS as u8);
        let mut sel = 0u8;
        let mut i = 0usize;
        while i < tcnt as usize {
            let tok = resolve_pick_tok(sc, i, mask);
            if tok != 0xFF && tok_target(sc, tok) == cur_act {
                sel = i as u8;
                break;
            }
            i += 1;
        }
        st.sc_target_count = tcnt;
        st.sel = sel;
        go_view(api, st, tcnt, VIEW_SC_PICK);
    }
}

#[inline(never)]
fn sc_pick_render(api: &KrxApiTable, st: &mut SharedState, mask: u8) {
    let sy = st.cur_y;
    let sel = st.sel;
    let tcnt = st.sc_target_count;
    let sc = unsafe { &*(st.sc() as *const ShortcutCache) };
    let (cur_act, _) = get_slot_action_override(&sc.keys_cfg, st.sc_slot, st.sc_scope);

    let mut prev_grp = 0u8;
    let mut row = 0u8;
    while row < tcnt {
        let tok = resolve_pick_tok(sc, row as usize, mask);
        if tok != 0xFF {
            let h = tok_target(sc, tok);
            let (aic, lbl, grp) = if tok < 8 {
                (
                    unsafe { *BUILTIN_ICONS.get_unchecked(tok as usize) },
                    nth_packed_slice(BUILTIN_NAMES, tok),
                    0u8,
                )
            } else {
                let idx = (tok & 0x7F) as usize;
                (
                    unsafe { *sc.app_icons.get_unchecked(idx) },
                    cstr_slice(unsafe { sc.app_names.get_unchecked(idx) }),
                    if (sc.app_is_action & (1u16 << idx)) != 0 { 1 } else { 2 },
                )
            };
            let y = ROW_START_Y + (row as i16) * ROW_STEP_Y - sy;
            if row > 0 && grp != prev_grp && y >= 10 && y <= 63 {
                api.fill_rect(6, y - 1, 112, 1, 1);
            }
            prev_grp = grp;
            if y > -ROW_STEP_Y && y < 64 {
                let is_sel = row == sel;
                draw_row(api, y, lbl, b"", (aic as u16) | ((u16::from(is_sel)) << 8), st.anim_tick);
                draw_radio(api, 113, y + 2, h == cur_act, u8::from(!is_sel));
            }
        }
        row += 1;
    }
}

fn sc_apply_pick(api: &KrxApiTable, st: &mut SharedState, pick: u8, mask: u8) -> bool {
    let sc = unsafe { &*(st.sc() as *const ShortcutCache) };
    let tok = resolve_pick_tok(sc, pick as usize, mask);
    if tok == 0xFF {
        return false;
    }
    let target = tok_target(sc, tok);
    let slot = st.sc_slot;
    let scope = st.sc_scope;
    let b = target.to_le_bytes();
    let cfg = &mut st.sc_mut().keys_cfg;
    let goff = 10 + (slot as usize) * 2;
    let mut changed = false;
    if scope == 0 {
        set_byte(cfg, goff, b[0]);
        set_byte(cfg, goff + 1, b[1]);
        changed = true;
    } else {
        let clear = target == rd16(cfg, goff);
        let mut dst = 0usize;
        let mut o = 52usize;
        while o < 60 {
            let c = byte_at(cfg, o + 1);
            if byte_at(cfg, o) == slot && c == scope {
                dst = o;
                break;
            }
            if dst == 0 && c == 0 {
                dst = o;
            }
            o += 4;
        }
        if dst != 0 {
            let (sc_b, b0, b1) = if clear { (0, 0, 0) } else { (scope, b[0], b[1]) };
            set_byte(cfg, dst, slot);
            set_byte(cfg, dst + 1, sc_b);
            set_byte(cfg, dst + 2, b0);
            set_byte(cfg, dst + 3, b1);
            changed = true;
        } else if !clear {
            api.show_toast(b"Max 2 rules", 1200);
        }
    }
    st.sel = slot + 2;
    go_view(api, st, st.sc_rows, VIEW_SHORTCUTS);
    changed
}

fn page_entry(cmd: u32, api: &KrxApiTable, arg: *const ()) -> u32 {
    if arg.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(arg as *mut SharedState) };
    let mask = builtin_mask(api);
    let save = match cmd as u8 {
        CMD_SC_OPEN => {
            sc_open(api, st, st.arg0, mask);
            false
        }
        CMD_SC_APPLY_PICK => sc_apply_pick(api, st, st.arg0, mask),
        CMD_SC_TOGGLE_DRAWER => {
            let next = u8::from(byte_at(&st.sc().keys_cfg, 8) == 0);
            set_byte(&mut st.sc_mut().keys_cfg, 8, next);
            true
        }
        CMD_SC_PICK_RENDER => {
            sc_pick_render(api, st, mask);
            false
        }
        _ => false,
    };
    if save {
        save_cfg_crc(api, b"/pref/keys.cfg", &mut st.sc_mut().keys_cfg, 64);
    }
    0
}

krx_entry!(page_entry);
