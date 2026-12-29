//! KernFS v2 Extent Allocation, CoW Partial Updates, Mount, Format & Garbage Collection.

use crate::device::{BlockDevice, FsError};
use crate::format::*;
use crate::fs::{KernFS, MetaQuery};

impl<'a, D: BlockDevice> KernFS<'a, D> {
    pub(crate) fn has_free_room_for_new(&mut self) -> bool {
        self.has_space_for((RESERVE_BLOCKS * DATA_PAGES_PER_BLOCK + 3) * PAGE_SIZE)
    }

    /// Fast page allocation without triggering GC (used by metadata commits & live-page relocation).
    #[inline(never)]
    pub(crate) fn alloc_page_no_gc(&mut self) -> Result<u16, FsError> {
        if self.low_power {
            return Err(FsError::LowPower);
        }
        for _attempt in 0..D::TOTAL_BLOCKS {
            let b = self.cur_alloc_block as usize;
            let p = self.cur_alloc_page as usize;
            if b >= FIRST_DATA_BLOCK
                && b < D::TOTAL_BLOCKS
                && self.block_table[b] != BLOCK_TBL_BAD
                && p >= 1
                && p <= DATA_PAGES_PER_BLOCK
                && (self.block_table[b] >> 4) > 0
            {
                let free = (self.block_table[b] >> 4) - 1;
                let obs = self.block_table[b] & 0x0F;
                self.block_table[b] = (free << 4) | obs;
                self.cur_alloc_page += 1;
                return Ok(make_phys_page(b, p));
            }

            let next_b = self.pick_next_alloc_block();
            if next_b != 0 {
                self.cur_alloc_block = next_b;
                self.cur_alloc_page = 1;
                continue;
            }
            return Err(FsError::CapacityFull);
        }
        Err(FsError::CapacityFull)
    }

    #[inline(never)]
    pub(crate) fn erased_block_count(&self) -> usize {
        let mut n = 0usize;
        for b in FIRST_DATA_BLOCK..D::TOTAL_BLOCKS {
            if self.block_table[b] == BLOCK_TBL_ERASED {
                n += 1;
            }
        }
        n
    }

    #[inline(never)]
    pub(crate) fn alloc_page(&mut self, allow_gc: bool) -> Result<u16, FsError> {
        if !allow_gc || self.in_gc {
            return self.alloc_page_no_gc();
        }
        if self.low_power {
            return Err(FsError::LowPower);
        }
        // Maintain at least RESERVE_BLOCKS erased blocks so GC live-page relocation never starves,
        // even when abandoned partial blocks inflate raw free_pages counts.
        for _ in 0..RESERVE_BLOCKS + 2 {
            if self.erased_block_count() >= RESERVE_BLOCKS
                || !matches!(self.gc_reclaim_one(), Ok(true))
            {
                break;
            }
        }
        let mut scrubbed = false;
        loop {
            match self.alloc_page_no_gc() {
                Err(FsError::CapacityFull) => {
                    if self.gc_reclaim_one()? {
                        continue;
                    }
                    if !scrubbed && self.scrub_orphans() {
                        scrubbed = true;
                        continue;
                    }
                    return Err(FsError::CapacityFull);
                }
                res => return res,
            }
        }
    }

    #[inline(never)]
    fn read_block_ec(&mut self, block: usize) -> u32 {
        let mut h = [0u32; 4];
        let b = unsafe { core::slice::from_raw_parts_mut(h.as_mut_ptr() as *mut u8, 16) };
        if self.dev.read(block * D::BLOCK_SIZE, b).is_ok()
            && h[0] == FOURCC_BLOCK_V2
            && ((h[3] >> 16) as u8) != BLOCK_KIND_BAD
        {
            return h[2];
        }
        0
    }

    fn pick_next_alloc_block(&mut self) -> u16 {
        loop {
            let mut best_erased = 0usize;
            let mut best_ec = u32::MAX;
            for b in FIRST_DATA_BLOCK..D::TOTAL_BLOCKS {
                if self.block_table[b] != BLOCK_TBL_ERASED {
                    continue;
                }
                let ec = self.read_block_ec(b);
                if ec < best_ec {
                    best_ec = ec;
                    best_erased = b;
                }
            }
            if best_erased == 0 {
                return 0;
            }
            self.block_seq = self.block_seq.wrapping_add(1);
            let bs = self.block_seq.to_le_bytes();
            let meta_bytes = [bs[0], bs[1], BLOCK_KIND_ACTIVE, 0xFF];
            if self
                .dev
                .program(best_erased * D::BLOCK_SIZE + 12, &meta_bytes)
                .is_ok()
            {
                return best_erased as u16;
            }
            self.retire_block(best_erased);
        }
    }

    pub(crate) fn retire_block(&mut self, block: usize) {
        if block < FIRST_DATA_BLOCK || block >= D::TOTAL_BLOCKS {
            return;
        }
        self.block_table[block] = BLOCK_TBL_BAD;
        let _ = self
            .dev
            .program(block * D::BLOCK_SIZE + 14, &[BLOCK_KIND_BAD]);
    }

    fn erase_and_init_block(&mut self, block: usize, prev_ec: u32) -> Result<(), FsError> {
        let addr = block * D::BLOCK_SIZE;
        if self.dev.erase_sector(addr).is_err() {
            self.retire_block(block);
            return Err(FsError::IoError);
        }
        let hdr = BlockHeader::new(
            self.format_epoch,
            prev_ec.saturating_add(1),
            0xFFFF,
            BLOCK_KIND_ERASED,
        );
        if self.dev.program(addr, hdr.as_bytes()).is_err() {
            self.retire_block(block);
            return Err(FsError::IoError);
        }
        self.block_table[block] = BLOCK_TBL_ERASED;
        self.total_erases = self.total_erases.saturating_add(1);
        Ok(())
    }

    /// Returns `true` if `block` contains any uncommitted page belonging to an active
    /// `write_at` batch (`generation > self.cur_inode.generation`).
    #[inline(never)]
    fn block_has_uncommitted(&mut self, block: usize) -> bool {
        if !self.in_write_batch || self.cur_inode.ino == 0 {
            return false;
        }
        let ino = self.cur_inode.ino;
        let cur_gen = self.cur_inode.generation;
        for s in 1..PAGES_PER_BLOCK {
            if self.read_tag(make_phys_page(block, s)).is_ok()
                && self.cur_tag.state == TAG_STATE_COMMITTED
                && self.cur_tag.ino == ino
                && self.cur_tag.generation > cur_gen
            {
                return true;
            }
        }
        false
    }

    /// Reclaim one block via GC (or static wear leveling every 256 erases). Returns `true` if a block was erased.
    #[inline(never)]
    pub(crate) fn gc_reclaim_one(&mut self) -> Result<bool, FsError> {
        let mut best_block = 0usize;
        let mut best_ec = 0u32;
        let mut best_score = 0u32;
        let mut cold_block = 0usize;
        let mut cold_ec = u32::MAX;
        let mut max_ec = 0u32;
        let static_wl = (self.total_erases & 0xFF) == 0
            && self.total_erases >= D::TOTAL_BLOCKS as u32
            && self.erased_block_count() >= RESERVE_BLOCKS;

        for b in FIRST_DATA_BLOCK..D::TOTAL_BLOCKS {
            let v = self.block_table[b];
            if v == BLOCK_TBL_BAD
                || v == BLOCK_TBL_ERASED
                || (b == self.cur_alloc_block as usize && (v >> 4) > 0)
            {
                continue;
            }
            let obs = (v & 0x0F) as u32;
            let free = (v >> 4) as u32;
            let reclaimable = obs + free;
            if reclaimable == 0 && !static_wl {
                continue;
            }
            let ec = self.read_block_ec(b);
            if ec > max_ec {
                max_ec = ec;
            }
            if reclaimable == 0 {
                if ec < cold_ec && !self.block_has_uncommitted(b) {
                    cold_ec = ec;
                    cold_block = b;
                }
                continue;
            }
            // Full 16-bit wear-cycle differentiation (up to 65,535 erases/block) instead of saturating at 100.
            let score = (reclaimable << 16) | 0xFFFFu32.saturating_sub(ec.min(0xFFFF));
            if score > best_score && !self.block_has_uncommitted(b) {
                best_score = score;
                best_block = b;
                best_ec = ec;
            }
        }

        // Static wear leveling: rotate the coldest full block whenever wear spread exceeds 8 cycles.
        if static_wl && cold_block != 0 && cold_ec.saturating_add(8) < max_ec {
            best_block = cold_block;
            best_ec = cold_ec;
        }

        if best_block == 0 {
            return Ok(false);
        }

        self.in_gc = true;
        let mut res = Ok(true);
        for s in 1..PAGES_PER_BLOCK {
            let phys = make_phys_page(best_block, s);
            if let Err(e) = self.read_tag(phys) {
                res = Err(e);
                break;
            }
            if self.cur_tag.state == TAG_STATE_COMMITTED
                && let Err(e) = self.relocate_if_live(phys)
            {
                res = Err(e);
                break;
            }
        }
        if res.is_ok()
            && let Err(e) = self.erase_and_init_block(best_block, best_ec)
        {
            res = Err(e);
        }
        self.in_gc = false;
        res
    }

    /// Allocates a CoW L1 index page with `slot = new_ptr` during GC relocation.
    fn cow_set_idx_slot(
        &mut self,
        ino_l2: u32,
        old_slot: u32,
        new_ptr: u16,
    ) -> Result<u16, FsError> {
        let new_p = self.alloc_page_no_gc()?;
        let old_idx_p = old_slot as u16;
        let slot = (old_slot >> 16) as usize;
        self.load_page_or_zero(old_idx_p)?;
        self.invalidate_cache();
        write_idx_u16(&mut self.page_buf, slot, new_ptr);
        self.program_page_buf(new_p, ino_l2 as u16, (ino_l2 >> 16) as u16, TAG_KIND_INDEX1)
    }

    /// Checks whether `phys` (whose `PageTag` is loaded in `self.cur_tag`) is still referenced
    /// by a live metadata/inode tree, populating `inode` for `DATA`/`INDEX1` pages.
    #[inline(never)]
    fn is_page_live(&mut self, phys: u16, inode: &mut Inode) -> Result<bool, FsError> {
        let ino = self.cur_tag.ino;
        let idx = self.cur_tag.page_idx as usize;
        let kind = self.cur_tag.kind;
        match kind {
            TAG_KIND_META => Ok(idx < MAX_META_GROUPS && self.meta_pages[idx] == phys),
            TAG_KIND_DATA | TAG_KIND_INDEX1 => {
                if !self.read_inode(ino, Some(inode))? {
                    return Ok(false);
                }
                let expected = if kind == TAG_KIND_INDEX1 {
                    inode.l1_page(idx)
                } else {
                    self.resolve_inode_page(Some(inode), idx)?
                };
                Ok(expected == phys)
            }
            _ => Ok(false),
        }
    }

    /// Scans active blocks for unreferenced `TAG_STATE_COMMITTED` orphan pages (e.g. left by
    /// prior power cuts or aborted writes) and marks them `TAG_STATE_OBSOLETE` so GC can reclaim them.
    #[inline(never)]
    pub fn scrub_orphans(&mut self) -> bool {
        if !self.mounted || self.low_power {
            return false;
        }
        let mut found = false;
        let mut inode_uninit = core::mem::MaybeUninit::<Inode>::uninit();
        let inode = unsafe { &mut *inode_uninit.as_mut_ptr() };
        for b in FIRST_DATA_BLOCK..D::TOTAL_BLOCKS {
            let v = self.block_table[b];
            if v == BLOCK_TBL_BAD || v == BLOCK_TBL_ERASED || b == self.cur_alloc_block as usize {
                continue;
            }
            for s in 1..PAGES_PER_BLOCK {
                let phys = make_phys_page(b, s);
                if self.read_tag(phys).is_ok()
                    && self.cur_tag.state == TAG_STATE_COMMITTED
                    && (self.cur_tag.ino != self.cur_inode.ino
                        || self.cur_tag.generation <= self.cur_inode.generation)
                    && matches!(self.is_page_live(phys, inode), Ok(false))
                    && self.set_tag_state(phys, TAG_STATE_OBSOLETE).is_ok()
                {
                    found = true;
                }
            }
        }
        found
    }

    #[inline(never)]
    fn relocate_if_live(&mut self, phys: u16) -> Result<(), FsError> {
        let ino = self.cur_tag.ino;
        let page_idx = self.cur_tag.page_idx;
        let kind = self.cur_tag.kind;
        let idx = page_idx as usize;
        let mut inode_uninit = core::mem::MaybeUninit::<Inode>::uninit();
        let inode = unsafe { &mut *inode_uninit.as_mut_ptr() };
        if !self.is_page_live(phys, inode)? {
            return Ok(());
        }

        let new_p = self.alloc_page_no_gc()?;
        self.load_page(phys)?;
        self.program_page_buf(new_p, ino, page_idx, kind)?;

        if kind == TAG_KIND_META {
            self.meta_pages[idx] = new_p;
            let _ = self.set_tag_state(phys, TAG_STATE_OBSOLETE);
            return Ok(());
        }

        let mut obs = [phys, 0u16];
        let (slot, old_val, new_val) = if kind == TAG_KIND_INDEX1 || inode.depth == DEPTH_DIRECT {
            (idx, phys, new_p)
        } else {
            let l2_idx = idx >> 7;
            let old_l1 = inode.l1_page(l2_idx);
            let new_l1 = self.cow_set_idx_slot(
                (inode.ino as u32) | ((l2_idx as u32) << 16),
                (old_l1 as u32) | (((idx & 0x7F) as u32) << 16),
                new_p,
            )?;
            obs[1] = old_l1;
            (l2_idx, old_l1, new_l1)
        };
        inode.set_l1_page(slot, new_val);
        if self.cur_inode.ino == inode.ino
            && self.cur_inode.depth == inode.depth
            && self.cur_inode.l1_page(slot) == old_val
        {
            self.cur_inode.set_l1_page(slot, new_val);
        }
        self.commit_inode(inode, &obs)
    }

    /// Background idle maintenance hook: reclaims 1 dirty/obsolete block if pre-erased pool < 4.
    pub fn tick_idle(&mut self) -> Result<bool, FsError> {
        if !self.mounted || self.low_power {
            return Ok(false);
        }
        if self.erased_block_count() < 4 {
            return self.gc_reclaim_one();
        }
        Ok(false)
    }

    fn spill_inline_to_page(&mut self, len: usize, kind: u8) -> Result<u16, FsError> {
        let phys = self.alloc_page(true)?;
        self.invalidate_cache();
        self.page_buf.fill(0);
        unsafe {
            core::ptr::copy_nonoverlapping(
                self.cur_inode.inline_data.as_ptr(),
                self.page_buf.as_mut_ptr(),
                len.min(MAX_INLINE_LEN),
            );
        }
        self.program_page_buf(phys, self.cur_inode.ino, 0, kind)?;
        self.cur_inode.inline_data = [0; MAX_INLINE_LEN];
        self.cur_inode.set_l1_page(0, phys);
        Ok(phys)
    }

    /// Writes `data` at `offset` using batched CoW L1 index updates (up to 8 contiguous pages
    /// per L1/inode commit) to minimize flash write amplification and GC erases.
    pub(crate) fn write_pages_at(&mut self, offset: usize, data: &[u8]) -> Result<(), FsError> {
        let ino = self.cur_inode.ino;
        if self.cur_inode.is_inline() {
            if self.cur_inode.size > 0 {
                let ilen = (self.cur_inode.size as usize).min(MAX_INLINE_LEN);
                self.spill_inline_to_page(ilen, TAG_KIND_DATA)?;
            } else {
                self.cur_inode.inline_data = [0; MAX_INLINE_LEN];
            }
            self.cur_inode.flags &= !INODE_FLAG_INLINE;
            self.cur_inode.depth = DEPTH_DIRECT;
        }

        let res = self.write_at_inner(ino, offset, data);
        self.in_write_batch = false;
        res
    }

    #[inline(never)]
    fn write_at_inner(&mut self, ino: u16, offset: usize, data: &[u8]) -> Result<(), FsError> {
        let mut pos = 0usize;
        while pos < data.len() {
            let start_lpage = (offset + pos) >> 8;
            if start_lpage >= MAX_L1_ROOTS * INDEX_PTRS_PER_PAGE {
                return Err(FsError::CapacityFull);
            }
            let l2_idx = start_lpage >> 7;
            let base_l1 = start_lpage & 0x7F;
            let mut max_run = (INDEX_PTRS_PER_PAGE - base_l1).min(8);
            if self.cur_inode.depth == DEPTH_DIRECT && start_lpage < MAX_L1_ROOTS {
                max_run = max_run.min(MAX_L1_ROOTS - start_lpage);
            }

            self.in_write_batch = true;
            let mut new_pages = [0u16; 8];
            let mut run_cnt = 0usize;
            while pos < data.len() && run_cnt < max_run {
                let abs_pos = offset + pos;
                let lpage = (start_lpage + run_cnt) as u16;
                let in_page = abs_pos & 0xFF;
                let chunk = (data.len() - pos).min(PAGE_SIZE - in_page);

                let new_p = self.alloc_page(true)?;
                if in_page != 0 || chunk < PAGE_SIZE {
                    let old_p = self.resolve_data_page(lpage)?;
                    self.load_page_or_zero(old_p)?;
                }
                self.invalidate_cache();
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        data.as_ptr().add(pos),
                        self.page_buf.as_mut_ptr().add(in_page),
                        chunk,
                    );
                }
                self.program_page_buf(new_p, ino, lpage, TAG_KIND_DATA)?;
                new_pages[run_cnt] = new_p;
                run_cnt += 1;
                pos += chunk;
                let new_end = (abs_pos + chunk) as u32;
                if new_end > self.cur_inode.size {
                    self.cur_inode.size = new_end;
                }
            }

            let mut obs_batch = [0u16; 10];
            let mut obs_cnt = 0usize;
            if self.cur_inode.depth == DEPTH_DIRECT && start_lpage + run_cnt <= MAX_L1_ROOTS {
                for k in 0..run_cnt {
                    let old_p = self.cur_inode.l1_page(start_lpage + k);
                    if old_p != 0 && old_p != new_pages[k] {
                        obs_batch[obs_cnt] = old_p;
                        obs_cnt += 1;
                    }
                    self.cur_inode.set_l1_page(start_lpage + k, new_pages[k]);
                }
            } else {
                if self.cur_inode.depth == DEPTH_DIRECT {
                    self.spill_inline_to_page(MAX_INLINE_LEN, TAG_KIND_INDEX1)?;
                    self.cur_inode.depth = DEPTH_SINGLE_INDIRECT;
                }
                let new_l1 = self.alloc_page(true)?;
                let old_l1 = self.cur_inode.l1_page(l2_idx);
                self.load_page_or_zero(old_l1)?;
                self.invalidate_cache();
                for k in 0..run_cnt {
                    let prev = read_idx_u16(&self.page_buf, base_l1 + k);
                    if prev != 0 && prev != new_pages[k] {
                        obs_batch[obs_cnt] = prev;
                        obs_cnt += 1;
                    }
                    write_idx_u16(&mut self.page_buf, base_l1 + k, new_pages[k]);
                }
                self.program_page_buf(new_l1, ino, l2_idx as u16, TAG_KIND_INDEX1)?;
                self.cur_inode.set_l1_page(l2_idx, new_l1);
                self.cur_inode.depth = DEPTH_SINGLE_INDIRECT;
                if old_l1 != 0 {
                    obs_batch[obs_cnt] = old_l1;
                    obs_cnt += 1;
                }
            }

            self.commit_cur_inode(&obs_batch[..obs_cnt])?;
            self.in_write_batch = false;
        }
        Ok(())
    }

    pub(crate) fn mark_tree_obsolete(&mut self, depth: u8, ptrs: &[u8; MAX_INLINE_LEN]) {
        if depth == 0 {
            return;
        }
        for s in 0..MAX_L1_ROOTS {
            let p = unsafe {
                u16::from_le_bytes([*ptrs.get_unchecked(s * 2), *ptrs.get_unchecked(s * 2 + 1)])
            };
            if p != 0 {
                if depth == DEPTH_SINGLE_INDIRECT && self.load_page(p).is_ok() {
                    for i in 0..INDEX_PTRS_PER_PAGE {
                        let dp = read_idx_u16(&self.page_buf, i);
                        if dp != 0 {
                            let _ = self.set_tag_state(dp, TAG_STATE_OBSOLETE);
                        }
                    }
                }
                let _ = self.set_tag_state(p, TAG_STATE_OBSOLETE);
            }
        }
    }

    /// Metadata-only rename across any directories (zero data page copies).
    pub fn rename(&mut self, src: &str, dst: &str) -> Result<(), FsError> {
        fn trim_slashes(s: &str) -> &[u8] {
            let mut b = s.as_bytes();
            while let [b'/', rest @ ..] = b {
                b = rest;
            }
            while let [rest @ .., b'/'] = b {
                b = rest;
            }
            b
        }
        if src == dst {
            return Ok(());
        }
        self.lookup_inode(src)?;
        let src_inode = self.cur_inode;
        if (src_inode.perm & (ATTR_SYSTEM | ATTR_READ_ONLY)) != 0
            || src.starts_with("/sys/calib.")
            || dst.starts_with("/sys/calib.")
        {
            return Err(FsError::AccessDenied);
        }
        let src_t = trim_slashes(src);
        let dst_t = trim_slashes(dst);
        if src_inode.is_dir()
            && !src_t.is_empty()
            && dst_t.starts_with(src_t)
            && (dst_t.len() == src_t.len() || dst_t[src_t.len()] == b'/')
        {
            return Err(FsError::InvalidPath);
        }
        let dst_existed = self.resolve_path(dst, true)?;
        let dst_parent = self.cur_inode.parent_ino;
        let dst_name = self.cur_inode.name;
        let dst_name_len = self.cur_inode.name_len;
        if dst_existed {
            if (self.cur_inode.perm & (ATTR_SYSTEM | ATTR_READ_ONLY)) != 0 {
                return Err(FsError::AccessDenied);
            }
            if self.cur_inode.is_dir() || src_inode.is_dir() {
                return Err(FsError::InvalidPath);
            }
            self.remove(dst)?;
            // `remove()` may trigger GC and relocate `src`'s data/L1 pages; reload the fresh inode.
            self.lookup_inode(src)?;
        } else {
            self.cur_inode = src_inode;
        }

        self.cur_inode.parent_ino = dst_parent;
        self.cur_inode.name = dst_name;
        self.cur_inode.name_len = dst_name_len;
        self.commit_cur_inode(&[])?;
        self.hot_cache_clear();
        self.cur_inode.ino = 0;
        Ok(())
    }

    pub fn remove(&mut self, path: &str) -> Result<(), FsError> {
        self.lookup_inode(path)?;
        if (self.cur_inode.perm & (ATTR_READ_ONLY | ATTR_SYSTEM)) != 0 {
            return Err(FsError::AccessDenied);
        }
        let ino = self.cur_inode.ino;
        let is_dir = self.cur_inode.is_dir();
        let depth = if is_dir || self.cur_inode.is_inline() {
            0
        } else {
            self.cur_inode.depth
        };
        let ptrs = self.cur_inode.inline_data;
        if is_dir && self.find_child_inode(ino, b"")? {
            return Err(FsError::AccessDenied);
        }
        self.cur_inode = Inode::EMPTY;
        self.commit_inode_at(ino, None, &[])?;
        self.hot_cache_evict_ino(ino);
        self.mark_tree_obsolete(depth, &ptrs);
        if !is_dir {
            self.active_files = self.active_files.saturating_sub(1);
        }
        Ok(())
    }

    pub fn set_permission(&mut self, path: &str, perm: u8) -> Result<(), FsError> {
        self.lookup_inode(path)?;
        if (self.cur_inode.perm & ATTR_ENCRYPTED) != 0
            && (perm & ATTR_ENCRYPTED) == 0
            && !self.is_session_unlocked()
        {
            return Err(FsError::EncryptedNoKey);
        }
        if self.cur_inode.perm == perm {
            return Ok(());
        }
        self.cur_inode.perm = perm;
        self.commit_cur_inode(&[])
    }

    /// Lists children of `dir_path` in inode order, starting at inode `first_ino` (`0` = all),
    /// yielding `(name, size, perm, is_dir, ino)` until `cb` returns `false`.
    ///
    /// Resume a paged walk with `last_ino + 1` (one metadata pass in total), and read children
    /// through [`KernFS::read_ino_at`] without re-resolving their paths. Non-generic on purpose:
    /// one code path for every caller (cold directory walk, `&mut dyn FnMut`).
    pub fn list_dir(
        &mut self,
        dir_path: &str,
        first_ino: u16,
        cb: &mut dyn FnMut(&str, usize, u8, bool, u16) -> bool,
    ) -> Result<usize, FsError> {
        let dir_ino = if dir_path == "/" {
            if !self.mounted {
                return Err(FsError::NotFound);
            }
            ROOT_INO
        } else {
            match self.lookup_inode(dir_path) {
                Ok(()) if self.cur_inode.is_dir() => self.cur_inode.ino,
                Ok(()) => return Ok(0),
                Err(FsError::NotFound) if self.mounted => return Ok(0),
                Err(e) => return Err(e),
            }
        };
        let count = self.scan_meta(crate::fs::MetaQuery::ListDir(dir_ino, first_ino), Some(cb))?;
        Ok(count as usize)
    }

    fn load_latest_superblock(&mut self) -> bool {
        self.invalidate_cache();
        let mut found = false;
        let mut best_seq = 0u32;
        for s in 0..SUPER_BLOCKS {
            if self
                .dev
                .read(s * D::BLOCK_SIZE, &mut self.page_buf[..32])
                .is_ok()
                && let Some(sb) = SuperblockV2::from_bytes(&self.page_buf[..32])
                && sb.total_blocks as usize == D::TOTAL_BLOCKS
                && (!found || sb.seq >= best_seq)
            {
                best_seq = sb.seq;
                self.format_epoch = sb.format_epoch;
                self.super_seq = sb.seq;
                self.global_gen = sb.global_gen;
                self.block_seq = sb.block_seq;
                found = true;
            }
        }
        found
    }

    /// Format flash into a fresh KernFS v2 volume, preserving block erase counts where possible.
    pub fn format(&mut self, progress_cb: Option<&mut dyn FnMut(u8)>) -> Result<(), FsError> {
        if self.low_power {
            return Err(FsError::LowPower);
        }
        let had_sb = self.load_latest_superblock();
        self.format_epoch = self.format_epoch.wrapping_add(had_sb as u32).max(1);
        self.super_seq = if had_sb {
            self.super_seq.wrapping_add(1).max(1)
        } else {
            1
        };
        self.global_gen = 1;
        self.block_seq = 1;
        self.reset_tables();

        for b in FIRST_DATA_BLOCK..D::TOTAL_BLOCKS {
            if crate::device::guard_write(
                D::PROTECTED,
                (b * D::BLOCK_SIZE) as u32,
                D::BLOCK_SIZE as u32,
            )
            .is_err()
            {
                self.block_table[b] = BLOCK_TBL_BAD;
                continue;
            }
            let ec = self.read_block_ec(b);
            let _ = self.erase_and_init_block(b, ec);
        }

        self.cur_alloc_block = 0;
        self.cur_alloc_page = 1;

        for s in 0..SUPER_BLOCKS {
            self.dev.erase_sector(s * D::BLOCK_SIZE)?;
        }
        let mut sb = SuperblockV2 {
            fourcc: FOURCC_SUPER_V2,
            version: 2,
            flags: 0,
            total_blocks: D::TOTAL_BLOCKS as u16,
            format_epoch: self.format_epoch,
            seq: self.super_seq,
            global_gen: self.global_gen,
            next_ino: 2,
            block_seq: self.block_seq,
            root_meta_hint: 0,
            reserved: 0,
            crc32: 0,
        };
        sb.finalize();
        let slot = (self.super_seq as usize) & 1;
        self.dev.program(slot * D::BLOCK_SIZE, sb.to_bytes())?;
        self.mounted = true;
        if let Some(cb) = progress_cb {
            cb(100);
        }
        Ok(())
    }

    pub fn mount(&mut self) -> Result<(), FsError> {
        if !self.load_latest_superblock() {
            return Err(FsError::NotFound);
        }
        self.reset_tables();

        let mut highest_gen = self.global_gen;
        let mut highest_bseq = self.block_seq;
        let mut active_block_candidate = 0usize;
        let mut active_next_page = 1u8;
        let mut best_active_seq = 0u16;

        for b in FIRST_DATA_BLOCK..D::TOTAL_BLOCKS {
            if crate::device::guard_write(
                D::PROTECTED,
                (b * D::BLOCK_SIZE) as u32,
                D::BLOCK_SIZE as u32,
            )
            .is_err()
            {
                self.block_table[b] = BLOCK_TBL_BAD;
                continue;
            }
            self.cur_page = 0;
            if self
                .dev
                .read(b * D::BLOCK_SIZE, &mut self.page_buf[..16])
                .is_err()
            {
                self.block_table[b] = BLOCK_TBL_BAD;
                continue;
            }
            let hdr = BlockHeader::from_bytes(&self.page_buf[..16]);
            if hdr.fourcc != FOURCC_BLOCK_V2 || hdr.format_epoch != self.format_epoch {
                self.block_table[b] = DATA_PAGES_PER_BLOCK as u8;
                continue;
            }
            if hdr.kind == BLOCK_KIND_BAD {
                self.block_table[b] = BLOCK_TBL_BAD;
                continue;
            }
            if hdr.kind == BLOCK_KIND_ERASED {
                self.block_table[b] = BLOCK_TBL_ERASED;
                continue;
            }

            highest_bseq = highest_bseq.max(hdr.block_seq);
            let mut last_used = 0u8;
            let mut obs = 0u8;
            for s in 1..PAGES_PER_BLOCK {
                let phys = make_phys_page(b, s);
                if self.read_tag(phys).is_err() {
                    continue;
                }
                let state = self.cur_tag.state;
                if state == TAG_STATE_FREE {
                    continue;
                }
                last_used = s as u8;
                if state == TAG_STATE_COMMITTED {
                    let tag_gen = self.cur_tag.generation;
                    highest_gen = highest_gen.max(tag_gen);
                    if self.cur_tag.kind == TAG_KIND_META {
                        let g = self.cur_tag.page_idx as usize;
                        let prev = if g < MAX_META_GROUPS {
                            self.meta_pages[g]
                        } else {
                            u16::MAX
                        };
                        if g < MAX_META_GROUPS
                            && (prev == 0
                                || self.read_tag(prev).is_err()
                                || self.cur_tag.generation <= tag_gen)
                            && self.load_page(phys).is_ok()
                        {
                            if prev != 0 {
                                let _ = self.set_tag_state(prev, TAG_STATE_OBSOLETE);
                                if split_phys_page(prev).0 == b {
                                    obs += 1;
                                }
                            }
                            self.meta_pages[g] = phys;
                        } else {
                            obs += 1;
                        }
                    }
                } else {
                    obs += 1;
                }
            }
            let tail_free = (DATA_PAGES_PER_BLOCK as u8) - last_used;
            self.block_table[b] = (tail_free << 4) | obs;
            if tail_free > 0 && hdr.block_seq >= best_active_seq {
                best_active_seq = hdr.block_seq;
                active_block_candidate = b;
                active_next_page = last_used + 1;
            }
        }

        self.global_gen = highest_gen.max(1);
        self.block_seq = highest_bseq.max(1);
        self.cur_alloc_block = active_block_candidate as u16;
        self.cur_alloc_page = active_next_page;
        self.active_files = self.scan_meta(MetaQuery::CountFiles, None)?;
        self.mounted = true;
        Ok(())
    }
}
