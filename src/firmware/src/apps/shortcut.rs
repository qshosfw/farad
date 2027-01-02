//! Lean Contextual Key Shortcuts & Microkernel IPC Commands.
//!
//! Stores user bindings as compact 16-bit IDs (`0` = None, `1..=10` = Builtin,
//! `>= 0x8000` = 15-bit FNV-1a hash of `krx_path` + optional `action_id`), enabling
//! 64-byte `KeyConfig v3` blocks with up to 3 contextual override rules.

use crate::apps::launcher::catalog::{PackageCatalog, PackageCatalogEntry};
use crate::apps::{APP_ID_LAUNCHER, APP_ID_SETTINGS, APP_ID_VFO};
use crate::config::keys::KeyConfig;
#[cfg(test)]
use gfx::views::OptionSheet;
use gfx::views::ShortString;
use kernel::ipc::SysEvent;
#[cfg(any(test, not(feature = "krx_native")))]
use kernel::runtime::KrxExecType;

pub const KEY_SHORTCUT_COUNT: usize = 21;
pub const F_DRAWER_START_SLOT: usize = 5;
pub const F_DRAWER_END_SLOT: usize = 19;

/// Packed trigger slot labels shared by settings lists, rule picker, and F-key drawer.
pub const SLOT_OPTIONS: &str = "S1\0S1+\0S2\0S2+\0M+\0F+1\0F+2\0F+3\0F+4\0F+5\0F+6\0F+7\0F+8\0F+9\0F+0\0F+*\0F+M\0F+S1\0F+S2\0S3\0S3+\0";

/// Packed context scope labels shared by settings selector, shortcut engine, and F-key drawer.
pub const CTX_OPTIONS: &str = "Global\0VFO\0Home\0Prefs\0App\0";

pub fn slot_label(slot: usize) -> &'static str {
    utils::format::nth_cstr(
        SLOT_OPTIONS.as_bytes(),
        slot.min(KEY_SHORTCUT_COUNT - 1) as u8,
    )
}

#[inline(always)]
pub fn drawer_badge(slot: usize) -> &'static str {
    let s = slot_label(slot);
    if slot >= F_DRAWER_START_SLOT && s.len() > 2 {
        unsafe { core::str::from_utf8_unchecked(&s.as_bytes()[2..]) }
    } else {
        s
    }
}

/// Active screen/application context scopes for contextual shortcut overrides.
pub const CTX_GLOBAL: u8 = 0;
pub const CTX_VFO: u8 = 1;
pub const CTX_HOME: u8 = 2;
pub const CTX_SETTINGS: u8 = 3;
pub const CTX_APP: u8 = 4;

#[inline(never)]
pub fn active_context(app_id: usize) -> u8 {
    match app_id {
        APP_ID_VFO => CTX_VFO,
        APP_ID_LAUNCHER => CTX_HOME,
        APP_ID_SETTINGS => CTX_SETTINGS,
        _ => {
            #[cfg(feature = "krx_native")]
            if app_id >= crate::AppRegistry::count() {
                match crate::runtime::native_runner::active_pkg_path() {
                    "/apps/vfo.pkg" => return CTX_VFO,
                    "/apps/home.pkg" => return CTX_HOME,
                    "/apps/settings.pkg" => return CTX_SETTINGS,
                    _ => {}
                }
            }
            CTX_APP
        }
    }
}

/// Context scope label from `CTX_OPTIONS` shown in the contextual F-key drawer header.
#[inline(always)]
pub fn context_label(ctx: u8) -> &'static str {
    utils::format::nth_cstr(CTX_OPTIONS.as_bytes(), ctx.min(CTX_APP))
}

/// Collect up to 6 F-drawer slot bytes (`bit 7 = context override`, `bits 0..6 = slot index`)
/// in a single pass, placing screen-local overrides first. Returns `(slots, shown, total)`.
#[inline(never)]
pub fn collect_drawer_slots(keys: &KeyConfig, cur_ctx: u8) -> ([u8; 6], u8, u8) {
    let mut out = [0u8; 6];
    let mut prio = 0usize;
    let mut shown = 0usize;
    let mut total = 0u8;

    for slot in F_DRAWER_START_SLOT..F_DRAWER_END_SLOT {
        let (id, overridden) = resolve_slot_override(keys, slot, cur_ctx);
        if id == TARGET_NONE {
            continue;
        }
        total += 1;
        let entry = (slot as u8) | if overridden { 0x80 } else { 0 };
        if overridden && prio < 6 {
            let mut j = shown.min(5);
            while j > prio {
                out[j] = out[j - 1];
                j -= 1;
            }
            out[prio] = entry;
            prio += 1;
            if shown < 6 {
                shown += 1;
            }
        } else if shown < 6 {
            out[shown] = entry;
            shown += 1;
        }
    }
    (out, shown as u8, total)
}

/// Internal Microkernel IPC Command Enum (`SysEvent`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Shortcut {
    None = 0,
    Flashlight = 1,
    LockKeypad = 2,
    Sleep = 3,
    CloseApp = 4,
    LaunchApp(u8) = 5,
    LaunchPendingPkg = 6,
    TxLock = 7,
    CycleColor = 8,
}

impl From<Shortcut> for SysEvent {
    #[inline]
    fn from(val: Shortcut) -> Self {
        let (command, arg) = match val {
            Shortcut::None => (0, 0),
            Shortcut::Flashlight => (1, 0),
            Shortcut::LockKeypad => (2, 0),
            Shortcut::Sleep => (3, 0),
            Shortcut::CloseApp => (4, 0),
            Shortcut::LaunchApp(app_id) => (5, app_id as u16),
            Shortcut::LaunchPendingPkg => (6, 0),
            Shortcut::TxLock => (7, 0),
            Shortcut::CycleColor => (8, 0),
        };
        SysEvent {
            target: 0,
            command,
            arg,
        }
    }
}

impl From<SysEvent> for Shortcut {
    #[inline]
    fn from(evt: SysEvent) -> Self {
        match evt.command {
            1 => Shortcut::Flashlight,
            2 => Shortcut::LockKeypad,
            3 => Shortcut::Sleep,
            4 => Shortcut::CloseApp,
            5 => Shortcut::LaunchApp(evt.arg as u8),
            6 => Shortcut::LaunchPendingPkg,
            7 => Shortcut::TxLock,
            8 => Shortcut::CycleColor,
            _ => Shortcut::None,
        }
    }
}

pub const TARGET_NONE: u16 = 0;
pub const TARGET_FLASHLIGHT: u16 = 1;
pub const TARGET_SETTINGS: u16 = 2;
pub const TARGET_LOCK_KEYPAD: u16 = 3;
pub const TARGET_HOME: u16 = 4;
pub const TARGET_SLEEP: u16 = 5;
pub const TARGET_TX_LOCK: u16 = 6;
pub const TARGET_CYCLE_RGB: u16 = 7;

pub struct BuiltinTarget {
    pub cmd: Shortcut,
    /// `abi::icon` system glyph shown beside the target.
    pub icon_id: u8,
}

utils::static_bytes!(
    static BUILTIN_LABELS = b"Flashlight\0Settings\0Lock Keys\0Home\0Sleep\0TX Lock\0Cycle Color\0None\0Missing\0";
);

/// Pure OS built-in system shortcuts ordered 1..=7 matching `TARGET_FLASHLIGHT..=TARGET_CYCLE_RGB`.
pub static BUILTIN_TARGETS: [BuiltinTarget; 7] = [
    BuiltinTarget {
        cmd: Shortcut::Flashlight,
        icon_id: ::abi::icon::APP_TORCH,
    },
    BuiltinTarget {
        cmd: Shortcut::LaunchApp(APP_ID_SETTINGS as u8),
        icon_id: ::abi::icon::APP_SETTINGS,
    },
    BuiltinTarget {
        cmd: Shortcut::LockKeypad,
        icon_id: ::abi::icon::SECURITY,
    },
    BuiltinTarget {
        cmd: Shortcut::LaunchApp(APP_ID_LAUNCHER as u8),
        icon_id: ::abi::icon::HOME,
    },
    BuiltinTarget {
        cmd: Shortcut::Sleep,
        icon_id: ::abi::icon::SLEEP,
    },
    BuiltinTarget {
        cmd: Shortcut::TxLock,
        icon_id: ::abi::icon::SECURITY,
    },
    BuiltinTarget {
        cmd: Shortcut::CycleColor,
        icon_id: ::abi::icon::DISPLAY,
    },
];

pub const fn hash_app_action(path: &str, action_id: u16) -> u16 {
    ::abi::hash_app_action(path.as_bytes(), action_id)
}

#[inline(always)]
pub const fn hash_app(path: &str) -> u16 {
    hash_app_action(path, 0)
}

/// Resolve effective 16-bit target for `slot` under `cur_ctx`, returning `(id, overridden)`.
pub fn resolve_slot_override(keys: &KeyConfig, slot: usize, cur_ctx: u8) -> (u16, bool) {
    if slot >= KEY_SHORTCUT_COUNT {
        return (TARGET_NONE, false);
    }
    if cur_ctx != CTX_GLOBAL {
        for r in &keys.ctx_rules {
            if r.ctx == cur_ctx && r.slot as usize == slot {
                return (r.action, true);
            }
        }
    }
    (keys.actions[slot], false)
}

/// Resolve the effective 16-bit target for `slot` under active context `cur_ctx`.
#[inline(always)]
pub fn resolve_slot(keys: &KeyConfig, slot: usize, cur_ctx: u8) -> u16 {
    resolve_slot_override(keys, slot, cur_ctx).0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedShortcut<'a> {
    None,
    Builtin(Shortcut),
    App { path: &'a str, action_id: u16 },
}

#[inline(always)]
fn builtin_icon(icon_id: u8) -> &'static [u8; 8] {
    gfx::icons::system_icon(icon_id).unwrap_or(gfx::icons::ICON_FOLDER)
}

#[cfg(test)]
pub fn format_label_into(out: &mut ShortString, title: &str, suffix: &str) {
    out.set_str(title);
    if !suffix.is_empty() {
        out.push_byte(b':');
        out.push_str(suffix);
    }
}

fn find_dynamic<'a>(
    id: u16,
    cat: &'a PackageCatalog,
) -> Option<(&'a PackageCatalogEntry, u16, &'a str)> {
    #[cfg(all(feature = "krx_native", not(test)))]
    {
        let _ = (id, cat);
        return None;
    }
    #[cfg(any(test, not(feature = "krx_native")))]
    {
        for e in cat.entries.as_slice() {
            if e.is_valid && e.exec_type == KrxExecType::App && hash_app(e.path.as_str()) == id {
                return Some((e, 0, ""));
            }
        }
        for act in cat.actions.as_slice() {
            if let Some(e) = cat.entries.get(act.pkg_idx as usize) {
                if e.is_valid && hash_app_action(e.path.as_str(), act.action_id as u16) == id {
                    return Some((e, act.action_id as u16, act.label_str()));
                }
            }
        }
        None
    }
}

/// Stream `/apps/` on Flash to resolve a 15-bit dynamic shortcut hash (`id >= 0x8000`)
/// into `(path_len, action_id)` written into caller-provided `path_buf` (`[u8; 32]`).
///
/// - Zero heap, zero static SRAM, tiny 24 B stack buffer.
/// - Plain app launches (`hash_app_action(path, 0) == id`) match in 0 file reads.
/// - Declared `SECTION_ACTIONS` (`0x000B`) entries with `scope::SHORTCUT` are streamed
///   in 16 B chunks with no entry-count limit.
#[inline(never)]
pub fn resolve_dynamic_on_flash<D: kernfs::BlockDevice>(
    fs: &mut kernfs::KernFS<'_, D>,
    id: u16,
    path_buf: &mut [u8; 32],
) -> Option<(usize, u16)> {
    if (id & 0x8000) == 0 {
        return None;
    }
    #[inline(always)]
    fn rd16(b: &[u8], o: usize) -> u16 {
        unsafe { (*b.as_ptr().add(o) as u16) | ((*b.as_ptr().add(o + 1) as u16) << 8) }
    }
    let mut next_ino = 0u16;
    loop {
        let mut plen = 0usize;
        let mut found_ino = 0u16;
        let mut is_mod = false;
        let _ = fs.list_dir("/apps", next_ino, &mut |name, size, _perm, is_dir, ino| {
            next_ino = ino.wrapping_add(1);
            let b = name.as_bytes();
            let n = b.len();
            if is_dir || size < 64 || n < 5 || n > 26 {
                return true;
            }
            let dot = unsafe { *b.as_ptr().add(n - 4) };
            let last = unsafe { *b.as_ptr().add(n - 1) };
            if dot != b'.' || (last != b'g' && last != b'p' && last != b'd') {
                return true;
            }
            unsafe {
                core::ptr::copy_nonoverlapping(b"/apps/".as_ptr(), path_buf.as_mut_ptr(), 6);
                core::ptr::copy_nonoverlapping(b.as_ptr(), path_buf.as_mut_ptr().add(6), n);
            }
            plen = 6 + n;
            found_ino = ino;
            is_mod = last == b'd';
            false
        });
        if found_ino == 0 {
            return None;
        }
        let full = unsafe { core::slice::from_raw_parts(path_buf.as_ptr(), plen) };
        if !is_mod && ::abi::hash_app_action(full, 0) == id {
            return Some((plen, 0));
        }
        let mut hdr = [0u8; 24];
        let mut rd = |off: usize, dst: &mut [u8]| -> bool {
            fs.read_ino_at(found_ino, off, dst).unwrap_or(0) >= dst.len()
        };
        if rd(0, &mut hdr) && rd16(&hdr, 0) == 0xDEC0 && rd16(&hdr, 2) == 0xFE01 {
            let hdr_len = (rd16(&hdr, 8) as usize).min(2048);
            let mut off = 24usize;
            while off + 4 <= hdr_len && rd(off, &mut hdr[..4]) {
                let sid = rd16(&hdr, 0);
                let slen = rd16(&hdr, 2) as usize;
                if slen < 4 || off + slen > hdr_len {
                    break;
                }
                if sid == 0x000B && slen >= 36 {
                    let mut pos = off + 4;
                    let end = off + slen;
                    while pos + 32 <= end && rd(pos, &mut hdr[..8]) {
                        let aid = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u16;
                        if aid != 0
                            && (hdr[4] & ::abi::scope::SHORTCUT) != 0
                            && ::abi::hash_app_action(full, aid) == id
                        {
                            return Some((plen, aid));
                        }
                        pos += 32;
                    }
                    break;
                }
                off += slen;
            }
        }
        if next_ino == 0 {
            return None;
        }
    }
}

#[inline]
pub fn resolve_builtin(id: u16) -> ResolvedShortcut<'static> {
    if id == TARGET_NONE || (id & 0x8000) != 0 {
        return ResolvedShortcut::None;
    }
    BUILTIN_TARGETS
        .get((id as usize).wrapping_sub(1))
        .map_or(ResolvedShortcut::None, |b| ResolvedShortcut::Builtin(b.cmd))
}

pub fn resolve<'a>(id: u16, cat: &'a PackageCatalog) -> ResolvedShortcut<'a> {
    if (id & 0x8000) == 0 {
        return resolve_builtin(id);
    }
    match find_dynamic(id, cat) {
        Some((e, act, _)) => ResolvedShortcut::App {
            path: e.path.as_str(),
            action_id: act,
        },
        None => ResolvedShortcut::None,
    }
}

pub fn describe_into(
    id: u16,
    cat: &PackageCatalog,
    starred: bool,
    out: &mut ShortString,
) -> &'static [u8; 8] {
    out.set_str(if starred { "*:" } else { "" });
    let mut lbl_idx = 7u8;
    if id != TARGET_NONE {
        if (id & 0x8000) == 0 {
            let i = (id as usize).wrapping_sub(1);
            if let Some(b) = BUILTIN_TARGETS.get(i) {
                out.push_str(utils::format::nth_cstr(&BUILTIN_LABELS, i as u8));
                return builtin_icon(b.icon_id);
            }
        } else if let Some((e, _, suffix)) = find_dynamic(id, cat) {
            out.push_str(e.title.as_str());
            if !suffix.is_empty() {
                out.push_byte(b':');
                out.push_str(suffix);
            }
            return e.resolved_icon_8();
        } else {
            lbl_idx = 8;
        }
    }
    out.push_str(utils::format::nth_cstr(&BUILTIN_LABELS, lbl_idx));
    if lbl_idx == 8 {
        gfx::icons::ICON_FOLDER
    } else {
        gfx::icons::RADIO_OFF
    }
}

#[cfg(test)]
pub fn assign_rule(keys: &mut KeyConfig, cur_ctx: u8, slot: usize, target_id: u16) -> u8 {
    if slot >= KEY_SHORTCUT_COUNT {
        return 0;
    }
    if cur_ctx == 0 {
        if keys.actions[slot] != target_id {
            keys.actions[slot] = target_id;
            return 1;
        }
        return 0;
    }
    let clear = keys.actions[slot] == target_id;
    let mut free_idx = usize::MAX;
    for i in 0..keys.ctx_rules.len() {
        let r = &mut keys.ctx_rules[i];
        if r.ctx == cur_ctx && r.slot as usize == slot {
            r.ctx = if clear { 0 } else { cur_ctx };
            r.action = if clear { 0 } else { target_id };
            return 1;
        }
        if free_idx == usize::MAX && r.ctx == 0 {
            free_idx = i;
        }
    }
    if clear {
        return 0;
    }
    if free_idx < keys.ctx_rules.len() {
        keys.ctx_rules[free_idx] = crate::config::keys::CtxRule {
            ctx: cur_ctx,
            slot: slot as u8,
            action: target_id,
        };
        1
    } else {
        2
    }
}

#[cfg(test)]
pub fn describe(id: u16, cat: &PackageCatalog) -> (ShortString, &'static [u8; 8]) {
    let mut s = ShortString::empty();
    let icon = describe_into(id, cat, false, &mut s);
    (s, icon)
}

#[cfg(test)]
pub const MAX_PICKER_ITEMS: usize = 28;

#[cfg(test)]
#[repr(C)]
struct PickerScratch {
    ids: [u16; MAX_PICKER_ITEMS],
    packed: [u8; 512],
    packed_len: usize,
    count: usize,
}

#[cfg(test)]
const _: () = assert!(
    core::mem::size_of::<PickerScratch>()
        <= crate::data::arena::TRANSIENT_ARENA_BYTES - crate::data::arena::TRANSIENT_SCRATCH_OFFSET
);

#[cfg(test)]
#[inline(always)]
fn picker_scratch() -> &'static mut PickerScratch {
    unsafe {
        &mut *(crate::data::arena::scratch_tail_bytes_mut().as_mut_ptr() as *mut PickerScratch)
    }
}

#[cfg(test)]
fn push_entry(id: u16, _icon: &'static [u8; 8], title: &str, suffix: &str) {
    let ps = picker_scratch();
    let n = ps.count;
    if n < MAX_PICKER_ITEMS {
        let mut lbl = ShortString::empty();
        format_label_into(&mut lbl, title, suffix);
        let bytes = lbl.as_str().as_bytes();
        if ps.packed_len + bytes.len() + 1 <= ps.packed.len() {
            ps.ids[n] = id;
            ps.packed[ps.packed_len..ps.packed_len + bytes.len()].copy_from_slice(bytes);
            ps.packed[ps.packed_len + bytes.len()] = 0;
            ps.packed_len += bytes.len() + 1;
            ps.count = n + 1;
        }
    }
}

/// Populate `OptionSheet` inside transient tail scratch (`0 B` static `.bss`).
#[cfg(test)]
pub fn build_picker_sheet(
    title: &'static str,
    current_id: u16,
    catalog: &PackageCatalog,
) -> OptionSheet {
    let ps = picker_scratch();
    ps.count = 0;
    ps.packed_len = 0;

    push_entry(
        TARGET_NONE,
        gfx::icons::RADIO_OFF,
        utils::format::nth_cstr(&BUILTIN_LABELS, 7),
        "",
    );
    for (i, b) in BUILTIN_TARGETS.iter().enumerate() {
        push_entry(
            (i + 1) as u16,
            builtin_icon(b.icon_id),
            utils::format::nth_cstr(&BUILTIN_LABELS, i as u8),
            "",
        );
    }
    for (pkg_idx, e) in catalog.entries.iter().enumerate() {
        if !e.is_valid || e.exec_type != KrxExecType::App {
            continue;
        }
        let icon = e.resolved_icon_8();
        let t = e.title.as_str();
        let p = e.path.as_str();
        push_entry(hash_app(p), icon, t, "");
        for act in catalog.actions.iter() {
            if act.pkg_idx as usize == pkg_idx && (act.scope_mask & ::abi::scope::SHORTCUT) != 0 {
                push_entry(
                    hash_app_action(p, act.action_id as u16),
                    icon,
                    t,
                    act.label_str(),
                );
            }
        }
    }

    let n = ps.count;
    let mut selected = 0usize;
    for i in 0..n {
        if ps.ids[i] == current_id {
            selected = i;
            break;
        }
    }
    let packed_str = unsafe { core::str::from_utf8_unchecked(&ps.packed[..ps.packed_len]) };
    OptionSheet::new(
        title,
        gfx::views::SheetOptions::Packed(packed_str),
        selected,
    )
    .with_radio(true)
}

#[cfg(test)]
pub fn picker_target_at(idx: usize) -> Option<u16> {
    let ps = picker_scratch();
    if idx < ps.count {
        Some(ps.ids[idx])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::apps::launcher::catalog::{CatalogAction, PackageCatalogEntry};

    /// Serializes unit tests that share the global `PICKER_SCRATCH` buffer (`#![no_std]`-safe).
    struct PickerTestGuard;
    static PICKER_TEST_LOCK: core::sync::atomic::AtomicBool =
        core::sync::atomic::AtomicBool::new(false);
    impl PickerTestGuard {
        fn lock() -> Self {
            while PICKER_TEST_LOCK
                .compare_exchange_weak(
                    false,
                    true,
                    core::sync::atomic::Ordering::Acquire,
                    core::sync::atomic::Ordering::Relaxed,
                )
                .is_err()
            {
                core::hint::spin_loop();
            }
            Self
        }
    }
    impl Drop for PickerTestGuard {
        fn drop(&mut self) {
            PICKER_TEST_LOCK.store(false, core::sync::atomic::Ordering::Release);
        }
    }

    #[test]
    fn sleep_shortcut_uses_moon_glyph() {
        let sleep = &BUILTIN_TARGETS[(TARGET_SLEEP - 1) as usize];
        assert!(matches!(sleep.cmd, Shortcut::Sleep));
        assert_eq!(
            builtin_icon(sleep.icon_id).as_ptr(),
            gfx::icons::ICON_MOON.as_ptr()
        );
    }

    #[test]
    fn shortcut_ipc_roundtrip() {
        for sc in [
            Shortcut::None,
            Shortcut::Flashlight,
            Shortcut::LockKeypad,
            Shortcut::Sleep,
            Shortcut::TxLock,
            Shortcut::LaunchApp(42),
            Shortcut::CloseApp,
        ] {
            let evt: SysEvent = sc.into();
            assert_eq!(Shortcut::from(evt), sc);
        }
    }

    #[test]
    fn dynamic_shortcut_resolves_app_and_declared_action_with_icons() {
        use utils::format::InlineStr;
        let mut cat = PackageCatalog::new();
        let _ = cat.entries.push(PackageCatalogEntry {
            title: InlineStr::from_str("Tasks"),
            path: InlineStr::from_str("/apps/tasks.pkg"),
            exec_type: KrxExecType::App,
            icon_16_off: 0,
            icon_id: 29,
            is_valid: true,
            icon_8: [0; 8],
        });
        let mut label = [0u8; 24];
        label[..5].copy_from_slice(b"Sched");
        let _ = cat.actions.push(CatalogAction {
            pkg_idx: 0,
            scope_mask: ::abi::scope::SHORTCUT,
            action_id: 1,
            reserved: 0,
            label,
        });

        let id_app = hash_app("/apps/tasks.pkg");
        let id_act = hash_app_action("/apps/tasks.pkg", 1);
        assert_ne!(id_app, id_act);
        assert_eq!(
            resolve(id_app, &cat),
            ResolvedShortcut::App {
                path: "/apps/tasks.pkg",
                action_id: 0
            }
        );
        assert_eq!(
            resolve(id_act, &cat),
            ResolvedShortcut::App {
                path: "/apps/tasks.pkg",
                action_id: 1
            }
        );

        let (desc, icon) = describe(id_act, &cat);
        assert_eq!(desc.as_str(), "Tasks:Sched");
        assert_eq!(icon.as_ptr(), gfx::icons::ICON_APP_DIAG.as_ptr());

        let _guard = PickerTestGuard::lock();
        let sheet = build_picker_sheet("S1", id_act, &cat);
        assert_eq!(sheet.selected, sheet.options.len() - 1);
        assert_eq!(picker_target_at(sheet.selected), Some(id_act));
        assert_eq!(drawer_badge(5), "1");
        assert_eq!(drawer_badge(0), "S1");
    }

    #[test]
    fn drawer_prioritizes_context_overrides_and_reports_overflow() {
        let mut keys = KeyConfig::default();
        keys.actions = [TARGET_NONE; KEY_SHORTCUT_COUNT];
        // Bind 8 global F-key slots (F+1..=F+8)
        for slot in F_DRAWER_START_SLOT..(F_DRAWER_START_SLOT + 8) {
            keys.actions[slot] = TARGET_FLASHLIGHT;
        }
        // Add a VFO contextual override on slot F+9 (slot 13, normally off the 6-cell page!)
        keys.ctx_rules[0] = crate::config::keys::CtxRule {
            ctx: CTX_VFO,
            slot: (F_DRAWER_START_SLOT + 8) as u8,
            action: TARGET_SLEEP,
        };
        let (slots, shown, total) = collect_drawer_slots(&keys, CTX_VFO);
        assert_eq!(shown, 6);
        assert_eq!(total, 9);
        // Context override on F+9 must appear first with bit 7 (override) set!
        assert_eq!(slots[0], ((F_DRAWER_START_SLOT + 8) as u8) | 0x80);
        assert_eq!(slots[1] & 0x80, 0);
        assert_eq!(context_label(CTX_VFO), "VFO");
        assert_eq!(context_label(CTX_HOME), "Home");
        assert_eq!(context_label(CTX_SETTINGS), "Prefs");
    }

    #[test]
    fn active_context_recognizes_externalized_core_pkgs() {
        assert_eq!(active_context(APP_ID_VFO), CTX_VFO);
        assert_eq!(active_context(APP_ID_LAUNCHER), CTX_HOME);
        assert_eq!(active_context(APP_ID_SETTINGS), CTX_SETTINGS);

        let dyn_id = crate::AppRegistry::count();
        #[cfg(feature = "krx_native")]
        {
            crate::runtime::native_runner::slot_mut().is_loaded = true;
            for (path, expected) in [
                ("/apps/vfo.pkg", CTX_VFO),
                ("/apps/home.pkg", CTX_HOME),
                ("/apps/settings.pkg", CTX_SETTINGS),
                ("/apps/explorer.pkg", CTX_APP),
            ] {
                crate::runtime::fault::note_loaded_pkg(kernel::proc::Pid(7), path);
                assert_eq!(active_context(dyn_id), expected, "path={path}");
            }
            crate::runtime::native_runner::slot_mut().is_loaded = false;
        }
        assert_eq!(active_context(dyn_id), CTX_APP);
    }

    fn make_krx_with_actions(actions: &[(u16, u8, &[u8])]) -> heapless::Vec<u8, 512> {
        let mut img = heapless::Vec::<u8, 512>::new();
        let sec_len = 4 + actions.len() * 32;
        let hdr_len = 24 + sec_len;
        let _ = img.resize(hdr_len.max(64), 0);
        // KRX preamble: format_id = 0xDEC0, version = 0xFE01, header_len at +8
        img[0..2].copy_from_slice(&0xDEC0u16.to_le_bytes());
        img[2..4].copy_from_slice(&0xFE01u16.to_le_bytes());
        img[8..10].copy_from_slice(&(hdr_len as u16).to_le_bytes());
        // SECTION_ACTIONS (0x000B)
        img[24..26].copy_from_slice(&0x000Bu16.to_le_bytes());
        img[26..28].copy_from_slice(&(sec_len as u16).to_le_bytes());
        for (i, &(aid, smask, lbl)) in actions.iter().enumerate() {
            let off = 28 + i * 32;
            img[off..off + 4].copy_from_slice(&(aid as u32).to_le_bytes());
            img[off + 4] = smask;
            let n = lbl.len().min(24);
            img[off + 8..off + 8 + n].copy_from_slice(&lbl[..n]);
        }
        img
    }

    #[test]
    fn resolve_dynamic_on_flash_matches_apps_and_unbounded_actions() {
        use kernfs::{BlockDevice, FsError, KernFS};

        struct MemFlash([u8; 4096 * 16]);
        impl BlockDevice for MemFlash {
            const BLOCK_SIZE: usize = 4096;
            const TOTAL_BLOCKS: usize = 16;
            type BlockTable = [u8; 16];
            fn read(&mut self, addr: usize, buf: &mut [u8]) -> Result<(), FsError> {
                buf.copy_from_slice(&self.0[addr..addr + buf.len()]);
                Ok(())
            }
            fn program(&mut self, addr: usize, data: &[u8]) -> Result<(), FsError> {
                for (d, &s) in self.0[addr..addr + data.len()].iter_mut().zip(data) {
                    *d &= s;
                }
                Ok(())
            }
            fn erase_sector(&mut self, addr: usize) -> Result<(), FsError> {
                self.0[addr..addr + Self::BLOCK_SIZE].fill(0xFF);
                Ok(())
            }
        }

        let mut dev = MemFlash([0xFFu8; 4096 * 16]);
        let mut fs = KernFS::new(&mut dev);
        fs.format(None).unwrap();
        fs.mount().unwrap();
        fs.create_dir("/apps").unwrap();

        // Mirror vfo.pkg: 2 HOOK actions followed by 10 SHORTCUT|DRAWER actions (12 total)
        let vfo_actions: [(u16, u8, &[u8]); 12] = [
            (
                ::abi::fold_hook_16(::abi::hook_id(b"settings.radio")),
                ::abi::scope::HOOK,
                b"VFO & Radio",
            ),
            (
                ::abi::fold_hook_16(::abi::hook_id(b"settings.display")),
                ::abi::scope::HOOK,
                b"VFO Fonts",
            ),
            (
                1,
                ::abi::scope::SHORTCUT | ::abi::scope::DRAWER,
                b"Tone Sniff",
            ),
            (
                2,
                ::abi::scope::SHORTCUT | ::abi::scope::DRAWER,
                b"Bandscope",
            ),
            (
                3,
                ::abi::scope::SHORTCUT | ::abi::scope::DRAWER,
                b"Swap A/B",
            ),
            (
                4,
                ::abi::scope::SHORTCUT | ::abi::scope::DRAWER,
                b"VFO / Mem",
            ),
            (
                5,
                ::abi::scope::SHORTCUT | ::abi::scope::DRAWER,
                b"Cycle Band",
            ),
            (
                6,
                ::abi::scope::SHORTCUT | ::abi::scope::DRAWER,
                b"TX Power",
            ),
            (7, ::abi::scope::SHORTCUT | ::abi::scope::DRAWER, b"Reverse"),
            (8, ::abi::scope::SHORTCUT | ::abi::scope::DRAWER, b"Scan"),
            (9, ::abi::scope::SHORTCUT | ::abi::scope::DRAWER, b"Weather"),
            (
                10,
                ::abi::scope::SHORTCUT | ::abi::scope::DRAWER,
                b"Audio DSP",
            ),
        ];
        let vfo_img = make_krx_with_actions(&vfo_actions);
        let exp_img = make_krx_with_actions(&[]);
        let mod_img = make_krx_with_actions(&[(7, ::abi::scope::SHORTCUT, b"QuickAct")]);
        let dmn_img = make_krx_with_actions(&[(1, ::abi::scope::SHORTCUT, b"Ignored")]);
        let corrupt = [0xAAu8; 96];

        fs.write_file("/apps/corrupt.pkg", &corrupt).unwrap();
        fs.write_file("/apps/modald.dmn", &dmn_img).unwrap();
        fs.write_file("/apps/explorer.pkg", &exp_img).unwrap();
        fs.write_file("/apps/vfo.pkg", &vfo_img).unwrap();
        fs.write_file("/apps/tool.mod", &mod_img).unwrap();

        let mut pbuf = [0u8; 32];

        // 1. Plain app launches match with 0-read fast path
        for app in ["/apps/explorer.pkg", "/apps/vfo.pkg"] {
            let (plen, aid) = resolve_dynamic_on_flash(&mut fs, hash_app(app), &mut pbuf)
                .expect("plain app shortcut must resolve on flash");
            assert_eq!(&pbuf[..plen], app.as_bytes());
            assert_eq!(aid, 0);
        }

        // 2. ALL 10 VFO shortcut actions (including #4..=#10 beyond 80 B!) must resolve
        for aid in 1..=10u16 {
            let h = hash_app_action("/apps/vfo.pkg", aid);
            let (plen, got_aid) = resolve_dynamic_on_flash(&mut fs, h, &mut pbuf)
                .expect("VFO action shortcut must resolve on flash");
            assert_eq!(&pbuf[..plen], b"/apps/vfo.pkg");
            assert_eq!(got_aid, aid);
        }

        // 3. HOOK-only entries must NOT resolve as shortcuts
        let hook_h = hash_app_action(
            "/apps/vfo.pkg",
            ::abi::fold_hook_16(::abi::hook_id(b"settings.radio")),
        );
        assert_eq!(resolve_dynamic_on_flash(&mut fs, hook_h, &mut pbuf), None);

        // 4. `.mod` plain launch is excluded, but its declared SHORTCUT action resolves
        assert_eq!(
            resolve_dynamic_on_flash(&mut fs, hash_app("/apps/tool.mod"), &mut pbuf),
            None
        );
        let mod_act = hash_app_action("/apps/tool.mod", 7);
        let (plen, got_aid) = resolve_dynamic_on_flash(&mut fs, mod_act, &mut pbuf)
            .expect("module shortcut action must resolve on flash");
        assert_eq!(&pbuf[..plen], b"/apps/tool.mod");
        assert_eq!(got_aid, 7);

        // 5. `.dmn` background daemon is skipped; unknown hashes and built-in IDs return None
        assert_eq!(
            resolve_dynamic_on_flash(&mut fs, hash_app_action("/apps/modald.dmn", 1), &mut pbuf),
            None
        );
        assert_eq!(
            resolve_dynamic_on_flash(&mut fs, hash_app("/apps/nonexistent.pkg"), &mut pbuf),
            None
        );
        assert_eq!(
            resolve_dynamic_on_flash(&mut fs, TARGET_FLASHLIGHT, &mut pbuf),
            None
        );
    }

    #[test]
    fn picker_sheet_none_label_and_all_builtins_match() {
        let _guard = PickerTestGuard::lock();
        let cat = PackageCatalog::new();
        let sheet = build_picker_sheet("S1", TARGET_NONE, &cat);
        assert_eq!(sheet.selected, 0);
        assert_eq!(picker_target_at(0), Some(TARGET_NONE));
        assert_eq!(sheet.options.get(0), "None");
        assert_eq!(sheet.options.get(1), "Flashlight");
        assert_eq!(sheet.options.get(6), "TX Lock");
        assert_eq!(sheet.options.get(7), "Cycle Color");
    }

    #[test]
    fn contextual_rule_monkey_stress_no_duplicates_and_exact_precedence() {
        let mut keys = KeyConfig::default();
        let mut rng: u32 = 0x9E37_79B9;
        let mut next_u32 = || {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        for _ in 0..500 {
            let ctx = (next_u32() % 5) as u8;
            let slot = (next_u32() % (KEY_SHORTCUT_COUNT as u32)) as usize;
            let target = match next_u32() % 6 {
                0 => TARGET_NONE,
                1 => TARGET_FLASHLIGHT,
                2 => TARGET_SETTINGS,
                3 => TARGET_TX_LOCK,
                4 => hash_app("/apps/vfo.pkg"),
                _ => hash_app_action("/apps/vfo.pkg", ((next_u32() % 10) + 1) as u16),
            };
            let rc = assign_rule(&mut keys, ctx, slot, target);
            if rc == 1 {
                assert_eq!(resolve_slot(&keys, slot, ctx), target);
            }

            // Invariant 1: No duplicate active (ctx, slot) pairs ever exist in ctx_rules
            for i in 0..keys.ctx_rules.len() {
                if keys.ctx_rules[i].ctx == 0 {
                    continue;
                }
                for j in (i + 1)..keys.ctx_rules.len() {
                    if keys.ctx_rules[j].ctx == 0 {
                        continue;
                    }
                    assert!(
                        !(keys.ctx_rules[i].ctx == keys.ctx_rules[j].ctx
                            && keys.ctx_rules[i].slot == keys.ctx_rules[j].slot),
                        "duplicate contextual rule detected: {:?}",
                        keys.ctx_rules
                    );
                }
            }

            // Invariant 2: Drawer slots obey priority order (overrides first) and bounds
            let (slots, shown, total) = collect_drawer_slots(&keys, ctx);
            assert!(shown <= 6);
            assert!(shown <= total);
            let mut seen_non_override = false;
            for k in 0..shown as usize {
                let is_ovr = (slots[k] & 0x80) != 0;
                if is_ovr {
                    assert!(
                        !seen_non_override,
                        "override slot appeared after non-override slot"
                    );
                } else {
                    seen_non_override = true;
                }
            }
        }
    }
}
