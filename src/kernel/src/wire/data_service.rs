//! Portable RigWire v2 Data & Storage Channel (`CH_DATA = 0x03`) Service.
//!
//! Operates directly over `kernfs::KernFS` (`Fd` handles) and a minimal host hook
//! for write-authentication, staging buffer access, and calibration commit.

use super::cursor::WireCursor;
use super::ops_data::*;
use abi::Status;

pub const CALIB_PATH: &str = "/sys/calib.dat";

/// Non-calibration system media paths writable over RigWire (e.g. Dock provisioning of
/// `/sys/icons.icn`, `/sys/icons/symbols.icn`, or `/sys/fonts/*.fnt`). Calibration and
/// hardware manifest files (`/sys/calib.*`, `/sys/hw.cfg`) remain strictly protected.
#[inline]
fn is_sys_media_path(path: &str) -> bool {
    path == "/sys/icons.icn"
        || path == "/sys/batteries.bat"
        || path.starts_with("/sys/icons/")
        || path.starts_with("/sys/fonts/")
}

pub trait WireDataHost {
    fn is_authenticated(&self) -> bool;
    fn require_write_auth(&self) -> Result<(), Status>;
    /// Returns `true` when `staging_buf()` is currently leased by another DMA subsystem
    /// (e.g. `audio_dma` using `KERNEL_IO_SCRATCH`), preventing silent buffer corruption.
    fn is_staging_busy(&self) -> bool {
        false
    }
    fn staging_buf(&mut self) -> &mut [u8; 512];
    fn commit_calib<D: kernfs::BlockDevice>(
        &mut self,
        fs: &mut kernfs::KernFS<'_, D>,
    ) -> Result<u32, Status>;
    /// Called right before a write transfer truncates/creates `path` on flash.
    fn on_write_open(&mut self, _path: &str, _total_size: u32, _existed: bool) {}
    /// Called as write transfer chunks arrive (`done` bytes of `total` written).
    fn on_write_progress(&mut self, _path: &str, _done: u32, _total: u32) {}
    fn on_path_mutated(&mut self, path: &str);
}

#[inline(never)]
fn map_fs_err(e: kernfs::FsError) -> Status {
    const LUT: [Status; 9] = [
        Status::NotFound,         // 0: NotFound
        Status::IoError,          // 1: IoError
        Status::CorruptData,      // 2: CorruptedData
        Status::IoError,          // 3: unused
        Status::NoSpace,          // 4: CapacityFull
        Status::PermissionDenied, // 5: AccessDenied
        Status::PermissionDenied, // 6: EncryptedNoKey
        Status::InvalidArg,       // 7: InvalidPath
        Status::LowPower,         // 8: LowPower
    ];
    let i = e as usize;
    if i < LUT.len() {
        unsafe { *LUT.get_unchecked(i) }
    } else {
        Status::IoError
    }
}

#[inline(never)]
fn validate_regular_file<D: kernfs::BlockDevice>(
    fs: &mut kernfs::KernFS<'_, D>,
    path: &str,
    is_write: bool,
    allow_missing_or_calib: bool,
) -> Result<u32, Status> {
    let b = path.as_bytes();
    if b.len() > 31 || !utils::path::is_clean_path(b) {
        return Err(Status::InvalidArg);
    }
    let root = utils::path::root_bit(b);
    if root == 0
        || (is_write
            && root == utils::path::ROOT_SYS
            && !is_sys_media_path(path)
            && (!allow_missing_or_calib || path != CALIB_PATH))
    {
        return Err(Status::SafetyBlocked);
    }
    match fs.stat_info(path) {
        Ok((_, true)) => Err(Status::InvalidArg),
        Ok((sz, false)) => Ok(sz as u32),
        Err(_) if allow_missing_or_calib => Ok(0),
        Err(e) => Err(map_fs_err(e)),
    }
}

#[inline(never)]
fn stream_file_crc32<D: kernfs::BlockDevice>(
    fs: &mut kernfs::KernFS<'_, D>,
    path: &str,
    size: usize,
    buf: &mut [u8; 512],
) -> u32 {
    let Ok(fd) = fs.open(path, false) else {
        return 0;
    };
    let mut crc = 0xFFFF_FFFFu32;
    let mut off = 0usize;
    while off < size {
        let to_read = (size - off).min(buf.len());
        match fs.read_fd(fd, off, unsafe { buf.get_unchecked_mut(..to_read) }) {
            Ok(n) if n > 0 && n <= to_read => {
                crc = crypto::crc::CrcEngine::crc32_update(crc, unsafe { buf.get_unchecked(..n) });
                off += n;
            }
            _ => break,
        }
    }
    !crc
}

const STAGE_PATH: &str = "/apps/.wire.tmp";

#[inline(always)]
fn active_write_path(t: &ActiveTransfer) -> &str {
    if t.is_staged {
        STAGE_PATH
    } else {
        t.path_str()
    }
}

#[inline(never)]
fn flush_stream_pages<D: kernfs::BlockDevice, H: WireDataHost>(
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    host: &mut H,
) -> Result<(), Status> {
    let cnt = (t.stream_cnt as usize).min(8);
    if cnt == 0 {
        return Ok(());
    }
    t.stream_cnt = 0;
    let mut pages = [0u16; 8];
    let st = host.staging_buf();
    for (slot, pair) in pages.iter_mut().take(cnt).zip(st.chunks_exact(2)) {
        *slot = u16::from_le_bytes([pair[0], pair[1]]);
    }
    let start_lpage = t.stream_start_lpage as usize;
    let end_bytes = ((start_lpage + cnt) << 8) as u32;
    fs.commit_stream_pages(
        active_write_path(t),
        start_lpage,
        unsafe { pages.get_unchecked(..cnt) },
        end_bytes,
    )
    .map_err(map_fs_err)
}

#[inline(never)]
fn flush_write_stage<D: kernfs::BlockDevice, H: WireDataHost>(
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    host: &mut H,
) -> Result<(), Status> {
    if t.stream_cnt > 0 {
        flush_stream_pages(fs, t, host)?;
    }
    let len = (t.stage_len as usize).min(512);
    if len == 0 || t.is_calib {
        return Ok(());
    }
    let off = t.stage_off as usize;
    t.stage_len = 0;
    let staging = host.staging_buf();
    fs.write_at(active_write_path(t), off, unsafe {
        staging.get_unchecked(..len)
    })
    .map_err(map_fs_err)
}

#[inline(never)]
fn stat_or_root<D: kernfs::BlockDevice>(
    fs: &mut kernfs::KernFS<'_, D>,
    path: &str,
) -> Result<(usize, bool), kernfs::FsError> {
    let p = trim_trailing_slash(path);
    if p == "/" {
        Ok((0, true))
    } else {
        fs.stat_info(p)
    }
}

#[inline(never)]
fn require_active_transfer(t: &mut ActiveTransfer, tid: u16, now: u32) -> Result<(), Status> {
    if !t.active || t.transfer_id != tid {
        return Err(Status::BadSession);
    }
    t.last_activity_ms = now;
    Ok(())
}

#[inline(always)]
fn clear_transfer_state(t: &mut ActiveTransfer) {
    t.active = false;
    t.stage_len = 0;
    t.stream_cnt = 0;
}

#[inline(never)]
fn require_no_write_transfer(t: &mut ActiveTransfer, now: u32) -> Result<(), Status> {
    if t.active && now.wrapping_sub(t.last_activity_ms) >= 5_000 {
        clear_transfer_state(t);
    }
    if t.active && t.mode == TRANSFER_MODE_WRITE {
        return Err(Status::Busy);
    }
    Ok(())
}

#[inline(always)]
fn put_packed<T>(c: &mut WireCursor<'_>, v: &T) {
    c.put(unsafe {
        core::slice::from_raw_parts((v as *const T).cast::<u8>(), core::mem::size_of::<T>())
    });
}

#[inline(never)]
fn require_staging_idle<H: WireDataHost>(
    t: &mut ActiveTransfer,
    now: u32,
    host: &H,
) -> Result<(), Status> {
    if host.is_staging_busy() {
        return Err(Status::Busy);
    }
    require_no_write_transfer(t, now)
}

#[inline(never)]
fn op_transfer_open<D: kernfs::BlockDevice, H: WireDataHost>(
    c: &mut WireCursor<'_>,
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    next_tid: &mut u16,
    now: u32,
    host: &mut H,
) -> Result<(), Status> {
    let mode = c.rd_u8()?;
    let total_size = c.rd_u32()?;
    let req_chunk = c.rd_u16()?;
    let path = c.rd_path()?;
    if mode > TRANSFER_MODE_WRITE {
        return Err(Status::InvalidArg);
    }
    let is_write = mode == TRANSFER_MODE_WRITE;
    if is_write {
        if host.is_staging_busy() {
            return Err(Status::Busy);
        }
        host.require_write_auth()?;
    }
    let existing = validate_regular_file(fs, path, is_write, is_write)?;
    let is_calib = is_write && path == CALIB_PATH;
    let mut is_staged = false;
    let open_ino = if is_write {
        let req_sz = total_size as usize;
        if req_sz > MAX_WIRE_FILE_SIZE {
            return Err(Status::BadLength);
        }
        if is_calib {
            if !host.is_authenticated() {
                return Err(Status::PermissionDenied);
            }
            if req_sz != 512 {
                return Err(Status::SafetyBlocked);
            }
        }
        if !fs.has_space_for(req_sz.saturating_sub(existing as usize)) {
            return Err(Status::NoSpace);
        }
        if !is_calib {
            // Atomic staging for updates to existing `/apps/*` packages when flash has headroom:
            // never truncate or corrupt the live app if the RigWire link drops mid-transfer!
            let _ = fs.remove(STAGE_PATH);
            is_staged =
                path.starts_with("/apps/") && existing > 0 && fs.has_space_for(req_sz + 32_768);
            if !is_staged {
                host.on_write_open(path, total_size, existing > 0);
            }
            fs.write_file(if is_staged { STAGE_PATH } else { path }, &[])
                .map_err(map_fs_err)?;
            fs.cur_ino()
        } else {
            0
        }
    } else {
        fs.open(path, false).map_err(map_fs_err)?.ino
    };

    let tid = next_tid.wrapping_add(1).max(1);
    *next_tid = tid;
    let max_c = c.max_out.saturating_sub(8).min(256) as u16;
    let chunk_size = req_chunk.max(16).min(max_c);
    unsafe { core::ptr::write_bytes(t as *mut ActiveTransfer, 0, 1) };
    t.active = true;
    t.mode = mode;
    t.transfer_id = tid;
    t.chunk_size = chunk_size;
    t.ino = open_ino;
    t.total_size = total_size;
    t.last_activity_ms = now;
    t.is_calib = is_calib;
    t.is_staged = is_staged;
    t.path.set(path);

    #[repr(C)]
    struct OpenReply {
        tid: u16,
        chunk_size: u16,
        existing: u32,
    }
    put_packed(
        c,
        &OpenReply {
            tid,
            chunk_size,
            existing,
        },
    );
    Ok(())
}

#[inline(never)]
fn op_transfer_chunk<D: kernfs::BlockDevice, H: WireDataHost>(
    c: &mut WireCursor<'_>,
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    now: u32,
    host: &mut H,
) -> Result<(), Status> {
    let tid = c.rd_u16()?;
    let off = c.rd_u32()? as usize;
    let length = c.rd_u16()?;
    require_active_transfer(t, tid, now)?;
    if t.mode == TRANSFER_MODE_WRITE {
        let data = c.inp;
        let end = off.checked_add(data.len()).ok_or(Status::InvalidArg)?;
        let limit = if t.is_calib { 512 } else { MAX_WIRE_FILE_SIZE };
        if end > limit {
            return Err(Status::BadLength);
        }
        if !t.is_calib && t.ino >= 2 && (off & 0xFF) == 0 && data.len() == 256 && t.stage_len == 0 {
            let lpage = (off >> 8) as u16;
            if t.stream_cnt > 0 {
                let start = t.stream_start_lpage;
                let expected = start.wrapping_add(t.stream_cnt as u16);
                let same_l1 = (lpage >> 7) == (start >> 7);
                let crosses_direct = (start as usize) < kernfs::format::MAX_L1_ROOTS
                    && (lpage as usize) >= kernfs::format::MAX_L1_ROOTS;
                if lpage != expected || !same_l1 || crosses_direct || t.stream_cnt >= 8 {
                    flush_stream_pages(fs, t, host)?;
                }
            }
            let first = t.stream_cnt == 0;
            if first {
                t.stream_start_lpage = lpage;
            }
            let new_p = fs
                .write_stream_page(t.ino, lpage, first, data)
                .map_err(map_fs_err)?;
            let idx = t.stream_cnt as usize;
            let b = new_p.to_le_bytes();
            let st = host.staging_buf();
            st[idx * 2] = b[0];
            st[idx * 2 + 1] = b[1];
            t.stream_cnt = (idx + 1) as u8;
            let flush_direct_boundary = (t.stream_start_lpage as usize)
                < kernfs::format::MAX_L1_ROOTS
                && (t.stream_start_lpage as usize) + (t.stream_cnt as usize)
                    == kernfs::format::MAX_L1_ROOTS;
            if t.stream_cnt >= 8 || flush_direct_boundary {
                flush_stream_pages(fs, t, host)?;
            }
        } else {
            if t.stream_cnt > 0 {
                flush_stream_pages(fs, t, host)?;
            }
            let mut ptr = data.as_ptr();
            let mut left = data.len();
            let mut cur_off = off;
            while left > 0 {
                let st_len = if t.is_calib {
                    cur_off
                } else {
                    let expected_off = (t.stage_off as usize) + (t.stage_len as usize);
                    if t.stage_len > 0 && cur_off != expected_off {
                        flush_write_stage(fs, t, host)?;
                    }
                    if t.stage_len == 0 {
                        t.stage_off = cur_off as u32;
                    }
                    t.stage_len as usize
                };
                let take = left.min(512 - st_len);
                unsafe {
                    core::ptr::copy_nonoverlapping(
                        ptr,
                        host.staging_buf().as_mut_ptr().add(st_len),
                        take,
                    );
                    ptr = ptr.add(take);
                }
                if !t.is_calib {
                    t.stage_len = (st_len + take) as u16;
                    if t.stage_len as usize == 512 {
                        flush_write_stage(fs, t, host)?;
                    }
                }
                left -= take;
                cur_off += take;
            }
        }
        t.current_len = t.current_len.max(end as u32);
        if !t.is_calib && t.total_size > 0 {
            host.on_write_progress(t.path_str(), t.current_len, t.total_size);
        }
        #[repr(C)]
        struct WriteChunkReply {
            tid: u16,
            len: u16,
            end: u32,
        }
        put_packed(
            c,
            &WriteChunkReply {
                tid,
                len: data.len() as u16,
                end: end as u32,
            },
        );
    } else {
        let len = (length as usize).min(c.max_out.saturating_sub(8).min(256));
        let dst = unsafe { core::slice::from_raw_parts_mut(c.out.as_mut_ptr().add(8), len) };
        let n = fs.read_ino_at(t.ino, off, dst).unwrap_or(0);
        c.wr_u16(tid);
        c.wr_u32(off as u32);
        c.wr_u16(n as u16);
        c.pos = 8 + n;
    }
    Ok(())
}

#[inline(never)]
fn op_transfer_close<D: kernfs::BlockDevice, H: WireDataHost>(
    c: &mut WireCursor<'_>,
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    now: u32,
    host: &mut H,
) -> Result<(), Status> {
    let tid = c.rd_u16()?;
    let expected_crc = c.rd_u32()?;
    require_active_transfer(t, tid, now)?;
    t.active = false;
    let mut actual_crc = 0u32;
    if t.mode == TRANSFER_MODE_WRITE {
        let total_len = t.current_len as usize;
        if t.is_calib {
            if total_len != 512 {
                return Err(Status::SafetyBlocked);
            }
            actual_crc = host.commit_calib(fs)?;
            if expected_crc != 0 && expected_crc != actual_crc {
                return Err(Status::CorruptData);
            }
        } else {
            flush_write_stage(fs, t, host)?;
            let check_path = active_write_path(t);
            actual_crc = stream_file_crc32(fs, check_path, total_len, host.staging_buf());
            if expected_crc != 0 && expected_crc != actual_crc {
                let _ = fs.remove(check_path);
                return Err(Status::CorruptData);
            }
            if t.is_staged {
                let final_path = t.path_str();
                host.on_write_open(final_path, total_len as u32, true);
                if let Err(e) = fs.rename(STAGE_PATH, final_path) {
                    let _ = fs.remove(STAGE_PATH);
                    return Err(map_fs_err(e));
                }
            }
        }
        host.on_path_mutated(t.path_str());
    }
    c.wr_u16(tid);
    c.wr_u32(actual_crc);
    Ok(())
}

#[inline(never)]
fn op_transfer_list<D: kernfs::BlockDevice>(
    c: &mut WireCursor<'_>,
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    now: u32,
) -> Result<(), Status> {
    let start = c.rd_u16()?;
    let path = trim_trailing_slash(c.rd_path()?);
    require_no_write_transfer(t, now)?;
    match stat_or_root(fs, path) {
        Ok((_, true)) => {}
        Ok((_, false)) => return Err(Status::InvalidArg),
        Err(e) => return Err(map_fs_err(e)),
    }
    let mut idx = 0u16;
    let mut next_cursor = 0xFFFFu16;
    let mut written = 0u8;
    let max_pos = c.max_out;
    c.pos = 3;
    fs.list_dir(path, 0, &mut |name, size, _perm, is_dir, _ino| {
        if idx >= start {
            let b = name.as_bytes();
            let nlen = b.len().min(24);
            if c.pos + 6 + nlen > max_pos {
                next_cursor = idx;
                return false;
            }
            c.wr_u8(is_dir as u8);
            c.wr_u32(size as u32);
            c.wr_u8(nlen as u8);
            c.put(&b[..nlen]);
            written += 1;
        }
        idx += 1;
        true
    })
    .map_err(map_fs_err)?;
    let end_pos = c.pos;
    c.pos = 0;
    c.wr_u16(next_cursor);
    c.wr_u8(written);
    c.pos = end_pos;
    Ok(())
}

#[inline(never)]
fn remove_and_notify<D: kernfs::BlockDevice, H: WireDataHost>(
    fs: &mut kernfs::KernFS<'_, D>,
    host: &mut H,
    path: &str,
) -> Result<(), Status> {
    fs.remove(path).map_err(map_fs_err)?;
    host.on_path_mutated(path);
    Ok(())
}

/// Dispatch a `CH_DATA` (0x03) opcode directly against `KernFS`.
#[inline(never)]
pub fn dispatch_data_op<D: kernfs::BlockDevice, H: WireDataHost>(
    opcode: u8,
    c: &mut WireCursor<'_>,
    fs: &mut kernfs::KernFS<'_, D>,
    t: &mut ActiveTransfer,
    next_tid: &mut u16,
    now: u32,
    host: &mut H,
) -> Option<Status> {
    if opcode == 0 || opcode > OP_TRANSFER_SECTOR_HASH {
        return None;
    }
    let res: Result<(), Status> = (|| match opcode {
        OP_TRANSFER_OPEN => op_transfer_open(c, fs, t, next_tid, now, host),
        OP_TRANSFER_CHUNK => op_transfer_chunk(c, fs, t, now, host),
        OP_TRANSFER_CLOSE => op_transfer_close(c, fs, t, now, host),
        OP_TRANSFER_ABORT => {
            let tid = c.rd_u16()?;
            let _ = c.rd_u8()?;
            if t.active && t.transfer_id == tid {
                clear_transfer_state(t);
                let path = t.path_str();
                if t.mode == TRANSFER_MODE_WRITE && !t.is_calib {
                    if t.is_staged {
                        let _ = fs.remove(STAGE_PATH);
                    } else {
                        let _ = remove_and_notify(fs, host, path);
                    }
                }
            }
            c.wr_u16(tid);
            Ok(())
        }
        OP_TRANSFER_STAT => {
            let path = c.rd_path()?;
            let (sz, is_dir) = match stat_or_root(fs, path) {
                Ok(info) => info,
                Err(kernfs::FsError::NotFound) => {
                    c.zeroes(10);
                    return Ok(());
                }
                Err(e) => return Err(map_fs_err(e)),
            };
            let sz = if is_dir { 0 } else { sz };
            let crc = if sz > 0 {
                require_staging_idle(t, now, host)?;
                stream_file_crc32(fs, path, sz, host.staging_buf())
            } else {
                0
            };
            c.wr_u16(1 | (u16::from(is_dir) << 8));
            c.wr_u32(sz as u32);
            c.wr_u32(crc);
            Ok(())
        }
        OP_TRANSFER_LIST => op_transfer_list(c, fs, t, now),
        OP_TRANSFER_REMOVE => {
            host.require_write_auth()?;
            let path = c.rd_path()?;
            validate_regular_file(fs, path, true, false)?;
            remove_and_notify(fs, host, path)
        }
        OP_TRANSFER_SECTOR_HASH => {
            let start_page = c.rd_u16()? as usize;
            let path = c.rd_path()?;
            require_staging_idle(t, now, host)?;
            let sz = validate_regular_file(fs, path, false, false)? as usize;
            let fd = fs.open(path, false).map_err(map_fs_err)?;
            let total_pages = (sz + 255) >> 8;
            let max_hashes = (c.max_out.saturating_sub(3) >> 2).min(64);
            let count = total_pages.saturating_sub(start_page).min(max_hashes);
            c.wr_u16(total_pages as u16);
            c.wr_u8(count as u8);
            let buf = &mut host.staging_buf()[..256];
            for page in start_page..start_page + count {
                let n = fs.read_fd(fd, page << 8, buf).unwrap_or(0).min(256);
                c.wr_u32(crypto::crc::CrcEngine::crc32(unsafe {
                    buf.get_unchecked(..n)
                }));
            }
            Ok(())
        }
        _ => Err(Status::Unsupported),
    })();
    Some(res.err().unwrap_or(Status::Ok))
}

#[cfg(test)]
mod tests;
