//! Block 7: `/pref/app/home.cfg` Persistence & `home.quick` Extension Hook Scanner.
#![no_std]
#![no_main]

mod shared;

use kern_sdk::{KrxApiTable, hook_id, krx_entry, prop, scan_hooks_step};
use shared::*;

fn init_defaults(api: &KrxApiTable, st: &mut State) {
    let style = api.prop_get(prop::LAUNCHER_STYLE);
    st.cfg = HomeConfig {
        fourcc: CFG_FOURCC,
        version: 1,
        view_mode: u8::from(style != 0),
        grid_density: GRID_3X2,
        anim_style: 0,
        page_trans: 0,
        live_badges: 1,
        icon_bob: 1,
        _pad: 0,
        crc32: 0,
    };
}

fn save_cfg(api: &KrxApiTable, st: &mut State) {
    st.cfg.fourcc = CFG_FOURCC;
    st.cfg.version = 1;
    let sz = core::mem::size_of::<HomeConfig>();
    let bytes =
        unsafe { core::slice::from_raw_parts_mut(&mut st.cfg as *mut HomeConfig as *mut u8, sz) };
    st.cfg.crc32 = api.crc32(&bytes[..sz - 4]);
    let _ = api.write_file(CFG_PATH, bytes);
}

fn load_cfg(api: &KrxApiTable, st: &mut State) {
    init_defaults(api, st);
    let sz = core::mem::size_of::<HomeConfig>();
    let mut cfg_u = core::mem::MaybeUninit::<HomeConfig>::uninit();
    let raw = unsafe { core::slice::from_raw_parts_mut(cfg_u.as_mut_ptr() as *mut u8, sz) };
    if api.read_file(CFG_PATH, raw) == sz {
        let cfg = unsafe { &*cfg_u.as_ptr() };
        if cfg.fourcc == CFG_FOURCC
            && cfg.version == 1
            && cfg.crc32 == api.crc32(&raw[..sz - 4])
        {
            st.cfg = *cfg;
        }
    }
    // Always honor OS Settings -> Apps -> Home Style (`prop::LAUNCHER_STYLE`) as authoritative
    st.cfg.view_mode = api.prop_get(prop::LAUNCHER_STYLE).min(VIEW_CARDS);
    let mut si = core::mem::MaybeUninit::<kern_sdk::KrxSysInfo>::uninit();
    st.has_torch = if api.sys_info(unsafe { si.assume_init_mut() }) {
        u8::from((unsafe { si.assume_init_ref() }.flags & kern_sdk::KRX_SYS_INFO_FLAG_HAS_FLASHLIGHT) != 0)
    } else {
        1
    };
}

fn scan_quick_hooks(api: &KrxApiTable, st: &mut State) {
    let mut hbuf = [0u8; 64];
    let (found, _, _, _) = scan_hooks_step(
        api,
        hook_id(b"home.quick"),
        0,
        &mut st.quick_hooks,
        &mut hbuf,
        true,
        0,
        64,
    );
    st.quick_hook_cnt = found.min(MAX_QUICK_HOOKS) as u8;
    st.hooks_loaded = 1;
}

fn refresh_badges(api: &KrxApiTable, st: &mut State) -> u32 {
    let mut changed = 0u32;
    let mut i = 0usize;
    let n = (st.win_len as usize).min(MAX_WIN);
    while i < n {
        let b = kern_sdk::notify::get_badge(api, cstr(&st.items[i].file));
        if st.items[i].badge != b {
            st.items[i].badge = b;
            changed = 1;
        }
        i += 1;
    }
    changed
}

fn block_entry(cmd: u32, api: &KrxApiTable, param: *const ()) -> u32 {
    if param.is_null() {
        return 0;
    }
    let st = unsafe { &mut *(param as *mut State) };
    match cmd & 0xFF {
        CMD_SET_LOAD => load_cfg(api, st),
        CMD_SCAN_HOOKS => scan_quick_hooks(api, st),
        CMD_SET_SAVE => save_cfg(api, st),
        CMD_SET_RESET => {
            init_defaults(api, st);
            save_cfg(api, st);
        }
        CMD_REFRESH_BADGES => return refresh_badges(api, st),
        _ => {}
    }
    0
}

krx_entry!(block_entry);
