//! Ultra-Lightweight Live Localization & External Font Service (`LNG1` / `FNT1`).
//!
//! Designed for minimum MCU Flash (< 1.5 KiB) and minimum static SRAM (`20 B`), offloading
//! BPE expansion, Bloom filter construction, and font quantile anchor precomputation to
//! `/apps/lang.mod` (KRX, 0 B MCU Flash), which writes flat `/pref/lang.active` and `128 B`
//! `/pref/lang.idx` once on language selection.

#[cfg(not(test))]
use gfx::media::{
    CachedGlyphSlot, FontGlyphEntry, bsearch_8b_streaming, draw_cached_glyph, fnv1a_32_short,
};
use gfx::media::{FontAnchors, fnv1a_32};

const STR_MISS_TAG: u8 = 0x7F;
const CACHE_UNALLOCATED: u16 = 0xFFFF;
const LANG_IDX_BYTES: usize = 128;

#[derive(Clone, Copy)]
#[repr(C)]
struct StrCacheSlot {
    key_hash: u32,
    len: u8,
    bytes: [u8; 27],
}

const _: () = assert!(core::mem::size_of::<StrCacheSlot>() == 32);

struct LangStrCache<const N: usize> {
    slots: [StrCacheSlot; N],
    next: u8,
}

impl<const N: usize> LangStrCache<N> {
    #[cfg(test)]
    const fn new() -> Self {
        Self {
            slots: [StrCacheSlot {
                key_hash: 0,
                len: 0,
                bytes: [0; 27],
            }; N],
            next: 0,
        }
    }

    #[cfg(test)]
    fn clear(&mut self) {
        for s in &mut self.slots {
            s.len = 0;
        }
        self.next = 0;
    }

    fn lookup<'a>(&self, h: u32, out: &'a mut [u8]) -> Option<Option<&'a str>> {
        for s in &self.slots {
            if s.len != 0 && s.key_hash == h {
                if s.len == STR_MISS_TAG {
                    return Some(None);
                }
                let n = s.len as usize;
                if n <= out.len() {
                    unsafe {
                        core::ptr::copy_nonoverlapping(s.bytes.as_ptr(), out.as_mut_ptr(), n);
                        return Some(Some(core::str::from_utf8_unchecked(out.get_unchecked(..n))));
                    }
                }
            }
        }
        None
    }

    fn insert(&mut self, h: u32, val: Option<&str>) {
        let idx = (self.next as usize) & (N - 1);
        self.next = ((idx + 1) & (N - 1)) as u8;
        let slot = unsafe { self.slots.get_unchecked_mut(idx) };
        slot.key_hash = h;
        match val {
            Some(s) if !s.is_empty() && s.len() <= slot.bytes.len() => {
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        s.as_bytes().as_ptr(),
                        slot.bytes.as_mut_ptr(),
                        s.len(),
                    );
                }
                slot.len = s.len() as u8;
            }
            None => slot.len = STR_MISS_TAG,
            _ => slot.len = 0,
        }
    }
}

#[derive(Clone, Copy)]
#[repr(C)]
struct LangBloom512 {
    bits: [u32; 16],
}

impl LangBloom512 {
    #[cfg(test)]
    const fn new() -> Self {
        Self { bits: [0u32; 16] }
    }

    #[cfg(test)]
    fn insert(&mut self, h: u32) {
        let b0 = (h & 0x1FF) as usize;
        let b1 = ((h >> 9) & 0x1FF) as usize;
        self.bits[b0 >> 5] |= 1u32 << (b0 & 31);
        self.bits[b1 >> 5] |= 1u32 << (b1 & 31);
    }

    #[inline(always)]
    fn may_contain(&self, h: u32) -> bool {
        let b0 = (h & 0x1FF) as usize;
        let b1 = ((h >> 9) & 0x1FF) as usize;
        ((self.bits[b0 >> 5] >> (b0 & 31)) & 1) != 0 && ((self.bits[b1 >> 5] >> (b1 & 31)) & 1) != 0
    }
}

#[cfg(not(test))]
struct RingGlyphCache<const N: usize> {
    slots: [CachedGlyphSlot; N],
    next: u8,
}

#[cfg(not(test))]
impl<const N: usize> RingGlyphCache<N> {
    fn peek(&self, cp: u16) -> Option<Option<&CachedGlyphSlot>> {
        for s in &self.slots {
            if s.valid != 0 && s.entry.codepoint == cp {
                return Some(if s.valid != 2 { Some(s) } else { None });
            }
        }
        None
    }

    fn alloc(&mut self) -> &mut CachedGlyphSlot {
        let idx = (self.next as usize) & (N - 1);
        self.next = ((idx + 1) & (N - 1)) as u8;
        unsafe { self.slots.get_unchecked_mut(idx) }
    }
}

/// Elastic Zone A localization cache (`<= 920 B`, `0 B` when English is active).
#[repr(C, align(4))]
struct LangArenaCache {
    os_bloom: LangBloom512,
    base_anchors: FontAnchors<31>,
    #[cfg(not(test))]
    glyph_cache: RingGlyphCache<16>,
    str_cache: LangStrCache<8>,
    os_bloom_ready: u8,
    _pad: [u8; 3],
}

const _: () = assert!(core::mem::size_of::<LangBloom512>() == 64);
const _: () = assert!(core::mem::size_of::<FontAnchors<31>>() == 64);
const LANG_CACHE_BYTES: usize = (core::mem::size_of::<LangArenaCache>() + 7) & !7;
const _: () = assert!(LANG_CACHE_BYTES <= 920);

impl LangArenaCache {
    #[inline(never)]
    fn load_idx(
        &mut self,
        storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
        idx_ino: u16,
    ) {
        self.os_bloom_ready = 0;
        self.base_anchors.count = 0;
        if idx_ino < 2 {
            return;
        }
        let dst = unsafe {
            core::slice::from_raw_parts_mut(self as *mut Self as *mut u8, LANG_IDX_BYTES)
        };
        if storage.read_ino_at(idx_ino, 0, dst).unwrap_or(0) == LANG_IDX_BYTES {
            self.os_bloom_ready = u8::from(self.os_bloom.bits.iter().any(|&w| w != 0));
        } else {
            self.base_anchors.count = 0;
        }
    }
}

struct ActiveLang {
    os_ino: u16,
    os_cnt: u16,
    base_ino: u16,
    base_cnt: u16,
    extra_ino: u16,
    extra_cnt: u16,
    idx_ino: u16,
    cache_off: u16,
    base_flags: u8,
    extra_flags: u8,
}

static mut ACTIVE_LANG: ActiveLang = ActiveLang {
    os_ino: 0,
    os_cnt: 0,
    base_ino: 0,
    base_cnt: 0,
    extra_ino: 0,
    extra_cnt: 0,
    idx_ino: 0,
    cache_off: CACHE_UNALLOCATED,
    base_flags: 0,
    extra_flags: 0,
};

#[inline(always)]
fn state_mut() -> &'static mut ActiveLang {
    unsafe { &mut *core::ptr::addr_of_mut!(ACTIVE_LANG) }
}

impl ActiveLang {
    #[inline(always)]
    fn cache_mut(&mut self) -> Option<&'static mut LangArenaCache> {
        if self.cache_off == CACHE_UNALLOCATED {
            None
        } else {
            Some(unsafe {
                &mut *(crate::data::arena::arena_base_ptr().add(self.cache_off as usize)
                    as *mut LangArenaCache)
            })
        }
    }
}

#[inline(always)]
pub fn zone_a_end_bytes() -> usize {
    let off = state_mut().cache_off;
    if off == CACHE_UNALLOCATED {
        0
    } else {
        (off as usize) + LANG_CACHE_BYTES
    }
}

pub fn reset_arena_cache() {
    state_mut().cache_off = CACHE_UNALLOCATED;
}

#[inline(never)]
fn open_pack(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    path: &str,
    ident: &[u8; 4],
) -> (u16, u16, u8) {
    let mut b = [0u8; 16];
    if !path.is_empty()
        && let Ok(ino) = storage.lookup_ino(path)
        && ino >= 2
        && storage.read_ino_at(ino, 0, &mut b).unwrap_or(0) == 16
        && b[0..4] == ident[..]
    {
        return (ino, u16::from_le_bytes([b[6], b[7]]), b[11]);
    }
    (0, 0, 0)
}

#[inline(never)]
fn sync_arena_cache(st: &mut ActiveLang) {
    #[cfg(feature = "krx_native")]
    let fg_loaded = crate::runtime::native_runner::slot_ref().is_loaded;
    #[cfg(not(feature = "krx_native"))]
    let fg_loaded = false;

    if st.os_ino == 0 {
        if !fg_loaded {
            st.cache_off = CACHE_UNALLOCATED;
        }
        return;
    }
    if st.cache_off == CACHE_UNALLOCATED && !fg_loaded {
        let off = crate::data::arena::zone_a_used_bytes();
        if off + LANG_CACHE_BYTES <= crate::data::arena::ZONE_A_MAX_BYTES {
            unsafe {
                core::ptr::write_bytes(
                    crate::data::arena::arena_base_ptr().add(off),
                    0,
                    LANG_CACHE_BYTES,
                );
            }
            st.cache_off = off as u16;
        }
    }
}

/// Reload the active OS language pack immediately (zero reboot) from flat `/pref/lang.active`
/// + precomputed `128 B` `/pref/lang.idx` + `/user/fonts/tiny5.fnt` + optional `/pref/lang.fnt`.
#[inline(never)]
pub fn reload_os(
    storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    sys: &crate::config::SystemConfig,
) {
    let st = state_mut();
    st.os_ino = 0;
    st.base_ino = 0;
    st.extra_ino = 0;
    st.idx_ino = 0;

    if sys.lang_active != 0 {
        let (ino, cnt, _) = open_pack(storage, "/pref/lang.active", b"LNG1");
        let (ino, cnt) = if ino != 0 {
            (ino, cnt)
        } else {
            let (i2, c2, _) = open_pack(storage, sys.lang_path_str(), b"LNG1");
            (i2, c2)
        };
        if ino != 0 && cnt != 0 {
            st.os_ino = ino;
            st.os_cnt = cnt;
            st.idx_ino = storage.lookup_ino("/pref/lang.idx").unwrap_or(0);
            let (bi, bc, bf) = open_pack(storage, "/user/fonts/tiny5.fnt", b"FNT1");
            st.base_ino = bi;
            st.base_cnt = bc;
            st.base_flags = bf;
            let (ei, ec, ef) = open_pack(storage, "/pref/lang.fnt", b"FNT1");
            st.extra_ino = ei;
            st.extra_cnt = ec;
            st.extra_flags = ef;
        }
    }

    if let Some(c) = st.cache_mut() {
        unsafe {
            core::ptr::write_bytes(c as *mut LangArenaCache as *mut u8, 0, LANG_CACHE_BYTES);
        }
    }
    sync_arena_cache(st);
    let idx_ino = st.idx_ino;
    if let Some(c) = st.cache_mut() {
        c.load_idx(storage, idx_ino);
    }
    if st.os_ino != 0 {
        gfx::text::set_localize_hook(Some(os_localize_hook));
        if st.base_ino != 0 || st.extra_ino != 0 {
            gfx::text::set_ext_font_hooks(Some(ext_glyph_draw_hook), Some(ext_glyph_width_hook));
        } else {
            gfx::text::set_ext_font_hooks(None, None);
        }
    } else {
        gfx::text::set_localize_hook(None);
        gfx::text::set_ext_font_hooks(None, None);
    }
}

pub fn bind_app(
    _storage: &mut kernfs::KernFS<'_, drivers::py25q16::Py25q16FlashDriver<bsp::FlashBus>>,
    _app_path: &str,
) {
}

pub fn unbind_app() {
    let st = state_mut();
    let was_unalloc = st.cache_off == CACHE_UNALLOCATED;
    sync_arena_cache(st);
    #[cfg(not(test))]
    if was_unalloc && st.cache_off != CACHE_UNALLOCATED {
        let idx_ino = st.idx_ino;
        if let Some(c) = st.cache_mut() {
            c.load_idx(crate::kern_fs(), idx_ino);
        }
    }
    #[cfg(test)]
    let _ = was_unalloc;
}

#[cfg(not(test))]
#[inline(never)]
fn os_localize_hook<'a>(key: &str, prefer_short: bool, out: &'a mut [u8]) -> Option<&'a str> {
    let st = state_mut();
    if st.os_ino < 2 {
        return None;
    }
    let full = fnv1a_32(key.as_bytes());
    let primary = if prefer_short {
        fnv1a_32_short(key.as_bytes())
    } else {
        full
    };
    if let Some(c) = st.cache_mut()
        && let Some(hit) = c.str_cache.lookup(primary, out)
    {
        return hit;
    }
    #[cfg(feature = "wire")]
    if crate::services::wire::is_write_transfer_active() {
        return None;
    }

    let fs = crate::kern_fs();
    let ino = st.os_ino;
    let cnt = st.os_cnt as usize;
    let bloom = st
        .cache_mut()
        .and_then(|c| (c.os_bloom_ready != 0).then_some(&c.os_bloom));
    let mut rf = |off: usize, dst: &mut [u8]| fs.read_ino_at(ino, off, dst).unwrap_or(0);
    let mut ent = [0u8; 8];
    let mut found: Option<&'a str> = None;

    let tries: [u32; 2] = [primary, full];
    let n_tries = if prefer_short { 2 } else { 1 };
    let mut t = 0usize;
    while t < n_tries {
        let h = tries[t];
        t += 1;
        if bloom.is_none_or(|b| b.may_contain(h))
            && bsearch_8b_streaming(16, 0, cnt, h, false, &mut rf, &mut ent)
        {
            let slen = ent[7] as usize;
            let soff = (u16::from_le_bytes([ent[4], ent[5]]) as usize) | ((ent[6] as usize) << 16);
            if slen > 0 && slen <= out.len() && rf(16 + (cnt << 3) + soff, &mut out[..slen]) == slen
            {
                found = Some(unsafe { core::str::from_utf8_unchecked(&out[..slen]) });
                break;
            }
        }
    }
    if let Some(c) = st.cache_mut() {
        c.str_cache.insert(primary, found);
    }
    found
}

#[cfg(test)]
fn os_localize_hook<'a>(_key: &str, _prefer_short: bool, _out: &'a mut [u8]) -> Option<&'a str> {
    None
}

#[cfg(not(test))]
#[inline(never)]
fn fetch_ext_glyph_into(
    cp: u16,
    fallback: &mut core::mem::MaybeUninit<CachedGlyphSlot>,
) -> Option<&CachedGlyphSlot> {
    let st = state_mut();
    if let Some(cache) = st.cache_mut()
        && let Some(hit) = cache.glyph_cache.peek(cp)
    {
        return hit.map(|s| unsafe { &*(s as *const CachedGlyphSlot) });
    }
    #[cfg(feature = "wire")]
    if crate::services::wire::is_write_transfer_active() {
        return None;
    }

    let order: [u8; 2] = if cp >= 0x1100 { [1, 0] } else { [0, 1] };
    let fs = crate::kern_fs();
    let mut ent = [0u8; 8];
    for pack_id in order {
        let (ino, cnt, flags) = if pack_id == 0 {
            (st.base_ino, st.base_cnt as usize, st.base_flags)
        } else {
            (st.extra_ino, st.extra_cnt as usize, st.extra_flags)
        };
        if ino < 2 || cnt == 0 {
            continue;
        }
        let (lo, hi) = if pack_id == 0
            && let Some(c) = st.cache_mut()
        {
            c.base_anchors.narrow(cp, cnt)
        } else {
            (0, cnt)
        };
        let mut rf = |off: usize, dst: &mut [u8]| fs.read_ino_at(ino, off, dst).unwrap_or(0);
        if bsearch_8b_streaming(16, lo, hi, cp as u32, true, &mut rf, &mut ent) {
            let g = FontGlyphEntry::from_bytes(&ent);
            let bit_packed = (flags & 1) != 0;
            let nbytes = g.bitmap_bytes_packed(bit_packed);
            if nbytes <= 22 {
                let dst: &mut CachedGlyphSlot = if let Some(c) = st.cache_mut() {
                    c.glyph_cache.alloc()
                } else {
                    unsafe { &mut *fallback.as_mut_ptr() }
                };
                if nbytes == 0
                    || rf(16 + (cnt << 3) + g.bitmap_offset(), &mut dst.bmp[..nbytes]) == nbytes
                {
                    dst.entry = g;
                    dst.pack_id = pack_id;
                    dst.valid = if bit_packed { 3 } else { 1 };
                    return Some(unsafe { &*(dst as *const CachedGlyphSlot) });
                }
                dst.valid = 0;
            }
        }
    }
    if let Some(c) = st.cache_mut() {
        let s = c.glyph_cache.alloc();
        s.entry.codepoint = cp;
        s.valid = 2;
    }
    None
}

fn ext_glyph_draw_hook(
    canvas: &mut gfx::Canvas,
    x: i16,
    y: i16,
    cp: u16,
    min_x: i16,
    max_x: i16,
    color: gfx::Color,
) -> Option<i16> {
    #[cfg(not(test))]
    {
        let mut fallback = core::mem::MaybeUninit::<CachedGlyphSlot>::uninit();
        return fetch_ext_glyph_into(cp, &mut fallback)
            .map(|slot| draw_cached_glyph(canvas, x, y + 1, slot, min_x, max_x, color));
    }
    #[cfg(test)]
    {
        let _ = (canvas, x, y, cp, min_x, max_x, color);
        None
    }
}

fn ext_glyph_width_hook(cp: u16) -> Option<i16> {
    #[cfg(not(test))]
    {
        let mut fallback = core::mem::MaybeUninit::<CachedGlyphSlot>::uninit();
        return fetch_ext_glyph_into(cp, &mut fallback).map(|slot| slot.entry.x_advance as i16);
    }
    #[cfg(test)]
    {
        let _ = cp;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn associative_lang_str_cache_avoids_conflicts_and_evicts_ring() {
        let mut cache = LangStrCache::<4>::new();
        let mut out = [0u8; 32];
        assert!(cache.lookup(0x1001, &mut out).is_none());

        cache.insert(0x1001, Some("Settings"));
        cache.insert(0x2001, Some("Radio"));
        cache.insert(0x1002, None);
        cache.insert(0x1003, Some("Audio"));
        assert_eq!(cache.lookup(0x1001, &mut out), Some(Some("Settings")));
        assert_eq!(cache.lookup(0x2001, &mut out), Some(Some("Radio")));
        assert_eq!(cache.lookup(0x1002, &mut out), Some(None));
        assert_eq!(cache.lookup(0x1003, &mut out), Some(Some("Audio")));

        cache.insert(0x1004, Some("Display"));
        assert!(cache.lookup(0x1001, &mut out).is_none());
        assert_eq!(cache.lookup(0x1004, &mut out), Some(Some("Display")));

        cache.clear();
        assert!(cache.lookup(0x1004, &mut out).is_none());
    }

    #[test]
    fn bloom512_zero_false_negatives_and_high_miss_rejection() {
        let mut bloom = LangBloom512::new();
        let mut inserted = [0u32; 120];
        for (i, slot) in inserted.iter_mut().enumerate() {
            let mut k = [b'u', b'i', b'_', b'0', b'0', b'0'];
            k[3] = b'0' + ((i / 100) as u8);
            k[4] = b'0' + (((i / 10) % 10) as u8);
            k[5] = b'0' + ((i % 10) as u8);
            let h = fnv1a_32(&k);
            *slot = h;
            bloom.insert(h);
        }
        for &h in &inserted {
            assert!(bloom.may_contain(h));
        }
        let mut rejected = 0usize;
        for i in 0..200usize {
            let mut k = [b'n', b'o', b'_', b'0', b'0', b'0'];
            k[3] = b'0' + ((i / 100) as u8);
            k[4] = b'0' + (((i / 10) % 10) as u8);
            k[5] = b'0' + ((i % 10) as u8);
            if !bloom.may_contain(fnv1a_32(&k)) {
                rejected += 1;
            }
        }
        assert!(
            rejected >= 140,
            "expected >=70% miss rejection, got {rejected}/200"
        );
    }
}
