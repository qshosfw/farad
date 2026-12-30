extern crate std;
use super::*;
use std::vec::Vec;

struct MemFlash {
    data: [u8; 16 * 4096],
}

impl MemFlash {
    fn new() -> Self {
        Self {
            data: [0xFF; 16 * 4096],
        }
    }
}

impl kernfs::BlockDevice for MemFlash {
    const TOTAL_BLOCKS: usize = 16;
    type BlockTable = [u8; 16];

    fn read(&mut self, offset: usize, buf: &mut [u8]) -> Result<(), kernfs::FsError> {
        if offset + buf.len() > self.data.len() {
            return Err(kernfs::FsError::IoError);
        }
        buf.copy_from_slice(&self.data[offset..offset + buf.len()]);
        Ok(())
    }

    fn program(&mut self, offset: usize, data: &[u8]) -> Result<(), kernfs::FsError> {
        if offset + data.len() > self.data.len() {
            return Err(kernfs::FsError::IoError);
        }
        for (i, &b) in data.iter().enumerate() {
            self.data[offset + i] &= b;
        }
        Ok(())
    }

    fn erase_sector(&mut self, sector_addr: usize) -> Result<(), kernfs::FsError> {
        let start = sector_addr & !(Self::BLOCK_SIZE - 1);
        if start + Self::BLOCK_SIZE > self.data.len() {
            return Err(kernfs::FsError::IoError);
        }
        self.data[start..start + Self::BLOCK_SIZE].fill(0xFF);
        Ok(())
    }
}

struct TestHost {
    staging: [u8; 512],
    auth: bool,
    staging_busy: bool,
    mutated_count: u32,
}

impl TestHost {
    fn new() -> Self {
        Self {
            staging: [0u8; 512],
            auth: true,
            staging_busy: false,
            mutated_count: 0,
        }
    }
}

impl WireDataHost for TestHost {
    fn is_authenticated(&self) -> bool {
        self.auth
    }
    fn require_write_auth(&self) -> Result<(), Status> {
        if self.auth {
            Ok(())
        } else {
            Err(Status::PermissionDenied)
        }
    }
    fn is_staging_busy(&self) -> bool {
        self.staging_busy
    }
    fn staging_buf(&mut self) -> &mut [u8; 512] {
        &mut self.staging
    }
    fn commit_calib<D: kernfs::BlockDevice>(
        &mut self,
        _fs: &mut kernfs::KernFS<'_, D>,
    ) -> Result<u32, Status> {
        Ok(crypto::crc::CrcEngine::crc32(&self.staging))
    }
    fn on_path_mutated(&mut self, _path: &str) {
        self.mutated_count += 1;
    }
}

fn call(
    op: u8,
    req: &[u8],
    fs: &mut kernfs::KernFS<'_, MemFlash>,
    t: &mut ActiveTransfer,
    next_tid: &mut u16,
    now: u32,
    host: &mut TestHost,
) -> (Status, Vec<u8>) {
    let mut out = [0u8; 264];
    let mut c = WireCursor::new(req, &mut out, 264);
    let st = dispatch_data_op(op, &mut c, fs, t, next_tid, now, host).unwrap();
    let len = c.pos;
    (st, out[..len].to_vec())
}

fn req_open(mode: u8, total: u32, chunk: u16, path: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.push(mode);
    v.extend_from_slice(&total.to_le_bytes());
    v.extend_from_slice(&chunk.to_le_bytes());
    v.push(path.len() as u8);
    v.extend_from_slice(path.as_bytes());
    v
}

fn req_path(path: &str) -> Vec<u8> {
    let mut v = Vec::new();
    v.push(path.len() as u8);
    v.extend_from_slice(path.as_bytes());
    v
}

fn push_and_pull_roundtrip(
    fs: &mut kernfs::KernFS<'_, MemFlash>,
    t: &mut ActiveTransfer,
    next_tid: &mut u16,
    host: &mut TestHost,
    path: &str,
    payload: &[u8],
    chunk_sz: usize,
) {
    let (st, resp) = call(
        OP_TRANSFER_OPEN,
        &req_open(
            TRANSFER_MODE_WRITE,
            payload.len() as u32,
            chunk_sz as u16,
            path,
        ),
        fs,
        t,
        next_tid,
        100,
        host,
    );
    assert_eq!(st, Status::Ok);
    let tid = u16::from_le_bytes([resp[0], resp[1]]);
    let neg_chunk = u16::from_le_bytes([resp[2], resp[3]]) as usize;
    assert!(neg_chunk >= 16 && neg_chunk <= 256);

    let mut off = 0usize;
    while off < payload.len() {
        let take = (payload.len() - off).min(neg_chunk);
        let mut req = Vec::with_capacity(8 + take);
        req.extend_from_slice(&tid.to_le_bytes());
        req.extend_from_slice(&(off as u32).to_le_bytes());
        req.extend_from_slice(&(take as u16).to_le_bytes());
        req.extend_from_slice(&payload[off..off + take]);
        let (st, _) = call(OP_TRANSFER_CHUNK, &req, fs, t, next_tid, 100, host);
        assert_eq!(st, Status::Ok);
        off += take;
    }

    let expected_crc = crypto::crc::CrcEngine::crc32(payload);
    let mut close_req = Vec::new();
    close_req.extend_from_slice(&tid.to_le_bytes());
    close_req.extend_from_slice(&expected_crc.to_le_bytes());
    let (st, close_resp) = call(OP_TRANSFER_CLOSE, &close_req, fs, t, next_tid, 100, host);
    if st != Status::Ok {
        let stat_tmp = fs.stat_info("/apps/.wire.tmp");
        let stat_dst = fs.stat_info(path);
        let fs_st = fs.stats();
        panic!(
            "close failed for {path} sz={} expected={expected_crc:#x} st={st:?} is_staged={} stat_tmp={stat_tmp:?} stat_dst={stat_dst:?} fs={fs_st:?}",
            payload.len(),
            t.is_staged
        );
    }
    let actual_crc = u32::from_le_bytes(close_resp[2..6].try_into().unwrap());
    assert_eq!(actual_crc, expected_crc);

    let (st, stat_resp) = call(
        OP_TRANSFER_STAT,
        &req_path(path),
        fs,
        t,
        next_tid,
        100,
        host,
    );
    assert_eq!(st, Status::Ok);
    assert_eq!(stat_resp[0], 1);
    assert_eq!(stat_resp[1], 0);
    assert_eq!(
        u32::from_le_bytes(stat_resp[2..6].try_into().unwrap()) as usize,
        payload.len()
    );
    if !payload.is_empty() {
        assert_eq!(
            u32::from_le_bytes(stat_resp[6..10].try_into().unwrap()),
            expected_crc
        );
    }

    let (st, r_open) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_READ, 0, chunk_sz as u16, path),
        fs,
        t,
        next_tid,
        100,
        host,
    );
    assert_eq!(st, Status::Ok);
    let rtid = u16::from_le_bytes([r_open[0], r_open[1]]);
    let rchunk = u16::from_le_bytes([r_open[2], r_open[3]]) as usize;
    let rsz = u32::from_le_bytes(r_open[4..8].try_into().unwrap()) as usize;
    assert_eq!(rsz, payload.len());

    let mut got = Vec::with_capacity(rsz);
    while got.len() < rsz {
        let want = (rsz - got.len()).min(rchunk);
        let mut req = Vec::new();
        req.extend_from_slice(&rtid.to_le_bytes());
        req.extend_from_slice(&(got.len() as u32).to_le_bytes());
        req.extend_from_slice(&(want as u16).to_le_bytes());
        let (st, rchunk_resp) = call(OP_TRANSFER_CHUNK, &req, fs, t, next_tid, 100, host);
        assert_eq!(st, Status::Ok);
        let n = u16::from_le_bytes([rchunk_resp[6], rchunk_resp[7]]) as usize;
        assert!(n > 0);
        got.extend_from_slice(&rchunk_resp[8..8 + n]);
    }
    assert_eq!(got.as_slice(), payload);

    let mut rclose = Vec::new();
    rclose.extend_from_slice(&rtid.to_le_bytes());
    rclose.extend_from_slice(&0u32.to_le_bytes());
    let (st, _) = call(OP_TRANSFER_CLOSE, &rclose, fs, t, next_tid, 100, host);
    assert_eq!(st, Status::Ok);
}

#[test]
fn write_read_stat_hash_remove_across_geometries() {
    let mut dev = MemFlash::new();
    let mut fs = kernfs::KernFS::new(&mut dev);
    fs.format(None).unwrap();
    let mut t = ActiveTransfer::empty();
    let mut next_tid = 1u16;
    let mut host = TestHost::new();

    let sizes = [0usize, 17, 100, 512, 1337];
    for (i, &sz) in sizes.iter().enumerate() {
        let payload: Vec<u8> = (0..sz).map(|k| ((k * 37 + i * 13) & 0xFF) as u8).collect();
        push_and_pull_roundtrip(
            &mut fs,
            &mut t,
            &mut next_tid,
            &mut host,
            "/apps/t.bin",
            &payload,
            200,
        );
    }

    let expected_payload: Vec<u8> = (0..1337)
        .map(|k| ((k * 37 + 4 * 13) & 0xFF) as u8)
        .collect();
    let mut sh_req = Vec::new();
    sh_req.extend_from_slice(&0u16.to_le_bytes());
    sh_req.extend_from_slice(&req_path("/apps/t.bin"));
    let (st, sh_resp) = call(
        OP_TRANSFER_SECTOR_HASH,
        &sh_req,
        &mut fs,
        &mut t,
        &mut next_tid,
        200,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    let total_pages = u16::from_le_bytes([sh_resp[0], sh_resp[1]]) as usize;
    let count = sh_resp[2] as usize;
    assert_eq!(total_pages, 6);
    assert_eq!(count, 6);
    for p in 0..count {
        let got_crc = u32::from_le_bytes(sh_resp[3 + p * 4..7 + p * 4].try_into().unwrap());
        let slice = &expected_payload[p * 256..((p + 1) * 256).min(expected_payload.len())];
        assert_eq!(got_crc, crypto::crc::CrcEngine::crc32(slice));
    }

    let (st, _) = call(
        OP_TRANSFER_REMOVE,
        &req_path("/apps/t.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        200,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    let (st, _) = call(
        OP_TRANSFER_REMOVE,
        &req_path("/apps/t.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        200,
        &mut host,
    );
    assert_eq!(st, Status::NotFound);
}

#[test]
fn guards_staging_buf_and_maps_fs_errors_precisely() {
    let mut dev = MemFlash::new();
    let mut fs = kernfs::KernFS::new(&mut dev);
    fs.format(None).unwrap();
    let mut t = ActiveTransfer::empty();
    let mut next_tid = 1u16;
    let mut host = TestHost::new();

    push_and_pull_roundtrip(
        &mut fs,
        &mut t,
        &mut next_tid,
        &mut host,
        "/apps/a.bin",
        &[0x5Au8; 64],
        64,
    );

    let path32 = "/apps/abcdefghijklmnopqrstuvwxyz";
    assert_eq!(path32.len(), 32);
    let (st, _) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_WRITE, 10, 64, path32),
        &mut fs,
        &mut t,
        &mut next_tid,
        100,
        &mut host,
    );
    assert_eq!(st, Status::InvalidArg);

    fs.set_low_power(true);
    let (st, _) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_WRITE, 10, 64, "/apps/lp.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        100,
        &mut host,
    );
    assert_eq!(st, Status::LowPower);
    fs.set_low_power(false);

    let (st, open_resp) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_WRITE, 128, 64, "/apps/b.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        1_000,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    let tid = u16::from_le_bytes([open_resp[0], open_resp[1]]);
    let mut ch = Vec::new();
    ch.extend_from_slice(&tid.to_le_bytes());
    ch.extend_from_slice(&0u32.to_le_bytes());
    ch.extend_from_slice(&64u16.to_le_bytes());
    ch.extend_from_slice(&[0xA5u8; 64]);
    let (st, _) = call(
        OP_TRANSFER_CHUNK,
        &ch,
        &mut fs,
        &mut t,
        &mut next_tid,
        1_000,
        &mut host,
    );
    assert_eq!(st, Status::Ok);

    let (st, _) = call(
        OP_TRANSFER_STAT,
        &req_path("/apps/a.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        1_100,
        &mut host,
    );
    assert_eq!(st, Status::Busy);
    let mut ls_req = Vec::new();
    ls_req.extend_from_slice(&0u16.to_le_bytes());
    ls_req.extend_from_slice(&req_path("/apps"));
    let (st, _) = call(
        OP_TRANSFER_LIST,
        &ls_req,
        &mut fs,
        &mut t,
        &mut next_tid,
        1_100,
        &mut host,
    );
    assert_eq!(st, Status::Busy);

    let (st, _) = call(
        OP_TRANSFER_LIST,
        &ls_req,
        &mut fs,
        &mut t,
        &mut next_tid,
        6_500,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
}

#[test]
fn repeated_wire_package_installs_survive_multi_wrap_gc() {
    let mut dev = MemFlash::new();
    let mut fs = kernfs::KernFS::new(&mut dev);
    fs.format(None).unwrap();
    let mut t = ActiveTransfer::empty();
    let mut next_tid = 1u16;
    let mut host = TestHost::new();

    // MemFlash is 64 KiB (14 usable blocks = ~52 KiB). Repeatedly installing and overwriting
    // 3 multi-KiB indirect packages across 8 rounds writes >4x total flash capacity through
    // OP_TRANSFER_OPEN/CHUNK/CLOSE and must never spuriously return Status::NoSpace.
    let paths = ["/apps/vfo.pkg", "/apps/settings.pkg", "/apps/home.pkg"];
    for round in 0..8usize {
        for (idx, path) in paths.iter().enumerate() {
            let sz = 4096 + idx * 1024 + (round & 1) * 333;
            let payload: Vec<u8> = (0..sz)
                .map(|k| ((k * 31 + round * 17 + idx * 7) & 0xFF) as u8)
                .collect();
            push_and_pull_roundtrip(
                &mut fs,
                &mut t,
                &mut next_tid,
                &mut host,
                path,
                &payload,
                256,
            );
        }
    }
}

#[test]
fn sys_media_icons_and_fonts_are_writable_while_calib_stays_protected() {
    let mut dev = MemFlash::new();
    let mut fs = kernfs::KernFS::new(&mut dev);
    fs.format(None).unwrap();
    let mut t = ActiveTransfer::empty();
    let mut next_tid = 1u16;
    let mut host = TestHost::new();

    // System icon packs & font packs under /sys/icons* and /sys/fonts/ must be writable over RigWire.
    push_and_pull_roundtrip(
        &mut fs,
        &mut t,
        &mut next_tid,
        &mut host,
        "/sys/icons.icn",
        b"ICN1\x01\x00\x01\x00\x08\x08\x00\x00\x16\x00\x00\x00\xAA\x55\xAA\x55\xAA\x55\xAA\x55",
        64,
    );
    push_and_pull_roundtrip(
        &mut fs,
        &mut t,
        &mut next_tid,
        &mut host,
        "/sys/icons/symbols.icn",
        b"ICN1\x01\x00\x01\x00\x08\x08\x00\x00\x00\x00\x00\x00\x10\x10\x38\xFE\x7C\x38\x6C\x44",
        64,
    );

    // Non-media /sys/* files (e.g. calib.sig, hw.cfg) must remain strictly SafetyBlocked.
    let req = req_open(TRANSFER_MODE_WRITE, 16, 64, "/sys/calib.sig");
    let (st, _) = call(
        OP_TRANSFER_OPEN,
        &req,
        &mut fs,
        &mut t,
        &mut next_tid,
        10,
        &mut host,
    );
    assert_eq!(st, Status::SafetyBlocked);
}

#[test]
fn staged_app_update_preserves_live_pkg_on_abort_and_bad_crc_then_swaps_atomically() {
    let mut dev = MemFlash::new();
    let mut fs = kernfs::KernFS::new(&mut dev);
    fs.format(None).unwrap();
    let mut t = ActiveTransfer::empty();
    let mut next_tid = 1u16;
    let mut host = TestHost::new();

    let path = "/apps/settings.pkg";
    let orig: Vec<u8> = (0..1024).map(|k| ((k * 13 + 7) & 0xFF) as u8).collect();
    push_and_pull_roundtrip(&mut fs, &mut t, &mut next_tid, &mut host, path, &orig, 256);

    // 1) Start an update to `/apps/settings.pkg`, write half of it, then ABORT mid-stream.
    let partial: Vec<u8> = (0..1200).map(|k| ((k * 53 + 1) & 0xFF) as u8).collect();
    let (st, open_resp) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_WRITE, partial.len() as u32, 256, path),
        &mut fs,
        &mut t,
        &mut next_tid,
        200,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    assert!(
        t.is_staged,
        "expected atomic staging for existing /apps/* update"
    );
    let tid = u16::from_le_bytes([open_resp[0], open_resp[1]]);
    let mut creq = Vec::new();
    creq.extend_from_slice(&tid.to_le_bytes());
    creq.extend_from_slice(&0u32.to_le_bytes());
    creq.extend_from_slice(&256u16.to_le_bytes());
    creq.extend_from_slice(&partial[..256]);
    assert_eq!(
        call(
            OP_TRANSFER_CHUNK,
            &creq,
            &mut fs,
            &mut t,
            &mut next_tid,
            200,
            &mut host
        )
        .0,
        Status::Ok
    );
    let abort_req = [tid.to_le_bytes()[0], tid.to_le_bytes()[1], 0u8];
    assert_eq!(
        call(
            OP_TRANSFER_ABORT,
            &abort_req,
            &mut fs,
            &mut t,
            &mut next_tid,
            200,
            &mut host
        )
        .0,
        Status::Ok
    );

    // Original `/apps/settings.pkg` must be 100% intact and `/apps/.wire.tmp` must be gone.
    assert!(!fs.exists("/apps/.wire.tmp"));
    let mut readback = std::vec![0u8; orig.len()];
    assert_eq!(fs.read_file(path, &mut readback).unwrap(), orig.len());
    assert_eq!(readback, orig);

    // 2) Start another update, stream all bytes, then CLOSE with a corrupted CRC.
    let (st, open_resp) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_WRITE, partial.len() as u32, 256, path),
        &mut fs,
        &mut t,
        &mut next_tid,
        300,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    assert!(t.is_staged);
    let tid = u16::from_le_bytes([open_resp[0], open_resp[1]]);
    let mut off = 0usize;
    while off < partial.len() {
        let take = (partial.len() - off).min(256);
        let mut req = Vec::with_capacity(8 + take);
        req.extend_from_slice(&tid.to_le_bytes());
        req.extend_from_slice(&(off as u32).to_le_bytes());
        req.extend_from_slice(&(take as u16).to_le_bytes());
        req.extend_from_slice(&partial[off..off + take]);
        assert_eq!(
            call(
                OP_TRANSFER_CHUNK,
                &req,
                &mut fs,
                &mut t,
                &mut next_tid,
                300,
                &mut host
            )
            .0,
            Status::Ok
        );
        off += take;
    }
    let mut bad_close = Vec::new();
    bad_close.extend_from_slice(&tid.to_le_bytes());
    bad_close.extend_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
    assert_eq!(
        call(
            OP_TRANSFER_CLOSE,
            &bad_close,
            &mut fs,
            &mut t,
            &mut next_tid,
            300,
            &mut host
        )
        .0,
        Status::CorruptData
    );
    assert!(!fs.exists("/apps/.wire.tmp"));
    let mut readback2 = std::vec![0u8; orig.len()];
    assert_eq!(fs.read_file(path, &mut readback2).unwrap(), orig.len());
    assert_eq!(readback2, orig);

    // 3) Complete a valid staged update and verify atomic swap to the new payload.
    push_and_pull_roundtrip(
        &mut fs,
        &mut t,
        &mut next_tid,
        &mut host,
        path,
        &partial,
        256,
    );
    assert!(!fs.exists("/apps/.wire.tmp"));
}

#[test]
fn stress_staging_buf_contention_and_recovery_across_ops() {
    let mut dev = MemFlash::new();
    let mut fs = kernfs::KernFS::new(&mut dev);
    fs.format(None).unwrap();
    let mut t = ActiveTransfer::empty();
    let mut next_tid = 1u16;
    let mut host = TestHost::new();

    let seed: Vec<u8> = (0..1024).map(|i| ((i * 29 + 7) & 0xFF) as u8).collect();
    push_and_pull_roundtrip(
        &mut fs,
        &mut t,
        &mut next_tid,
        &mut host,
        "/apps/a.bin",
        &seed,
        256,
    );

    // Simulate active `audio_dma` owning `KERNEL_IO_SCRATCH` with a 512 B canary pattern.
    let canary = [0xC3u8; 512];
    host.staging = canary;
    host.staging_busy = true;

    // 1) Write OPEN, STAT (non-empty), and SECTOR_HASH must return Busy without touching canary.
    assert_eq!(
        call(
            OP_TRANSFER_OPEN,
            &req_open(TRANSFER_MODE_WRITE, 256, 256, "/apps/b.bin"),
            &mut fs,
            &mut t,
            &mut next_tid,
            100,
            &mut host,
        )
        .0,
        Status::Busy
    );
    assert_eq!(
        call(
            OP_TRANSFER_STAT,
            &req_path("/apps/a.bin"),
            &mut fs,
            &mut t,
            &mut next_tid,
            100,
            &mut host
        )
        .0,
        Status::Busy
    );
    let mut sh_req = Vec::new();
    sh_req.extend_from_slice(&0u16.to_le_bytes());
    sh_req.extend_from_slice(&req_path("/apps/a.bin"));
    assert_eq!(
        call(
            OP_TRANSFER_SECTOR_HASH,
            &sh_req,
            &mut fs,
            &mut t,
            &mut next_tid,
            100,
            &mut host
        )
        .0,
        Status::Busy
    );
    assert_eq!(
        host.staging, canary,
        "staging_buf was clobbered while audio_dma owned it"
    );

    // 2) Read-only streaming (`TRANSFER_MODE_READ`) does not touch staging_buf and must succeed.
    let (st, open_r) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_READ, 0, 256, "/apps/a.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        100,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    let rtid = u16::from_le_bytes([open_r[0], open_r[1]]);
    let mut rchunk = Vec::new();
    rchunk.extend_from_slice(&rtid.to_le_bytes());
    rchunk.extend_from_slice(&0u32.to_le_bytes());
    rchunk.extend_from_slice(&256u16.to_le_bytes());
    let (st, rresp) = call(
        OP_TRANSFER_CHUNK,
        &rchunk,
        &mut fs,
        &mut t,
        &mut next_tid,
        100,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    assert_eq!(&rresp[8..8 + 256], &seed[..256]);
    assert_eq!(host.staging, canary);

    // 3) Release audio_dma scratch -> full 4 KiB write/stat/hash/read immediately succeeds.
    host.staging_busy = false;
    let big: Vec<u8> = (0..4096).map(|i| ((i * 53 + 11) & 0xFF) as u8).collect();
    push_and_pull_roundtrip(
        &mut fs,
        &mut t,
        &mut next_tid,
        &mut host,
        "/apps/b.bin",
        &big,
        256,
    );

    // 4) Abandoned write transfer times out cleanly after 5 s so subsequent STAT/writes never wedge.
    let (st, _) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_WRITE, 512, 256, "/apps/stall.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        1_000,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    assert_eq!(
        call(
            OP_TRANSFER_STAT,
            &req_path("/apps/b.bin"),
            &mut fs,
            &mut t,
            &mut next_tid,
            2_000,
            &mut host
        )
        .0,
        Status::Busy
    );
    assert_eq!(
        call(
            OP_TRANSFER_STAT,
            &req_path("/apps/b.bin"),
            &mut fs,
            &mut t,
            &mut next_tid,
            6_500,
            &mut host
        )
        .0,
        Status::Ok
    );
}

#[test]
fn streaming_256b_fast_path_crosses_direct_l1_trailing_retry_and_abort() {
    let mut dev = MemFlash::new();
    let mut fs = kernfs::KernFS::new(&mut dev);
    fs.format(None).unwrap();
    let mut t = ActiveTransfer::empty();
    let mut next_tid = 1u16;
    let mut host = TestHost::new();

    // 1) 36,999 B crosses direct->indirect (3,072 B), L1 boundary (32,768 B), and has a 135 B tail.
    let payload: Vec<u8> = (0..36_999usize)
        .map(|i| ((i.wrapping_mul(41) ^ (i >> 5) ^ 0xA5) & 0xFF) as u8)
        .collect();
    push_and_pull_roundtrip(
        &mut fs,
        &mut t,
        &mut next_tid,
        &mut host,
        "/apps/big.pkg",
        &payload,
        256,
    );
    fs.remove("/apps/big.pkg").unwrap();

    // 2) Duplicate / retried chunk mid-2 KiB batch flushes cleanly and produces exact CRC-32.
    let retry_data: Vec<u8> = (0..5_000usize)
        .map(|i| ((i * 29 + 3) & 0xFF) as u8)
        .collect();
    let (st, open_r) = call(
        OP_TRANSFER_OPEN,
        &req_open(
            TRANSFER_MODE_WRITE,
            retry_data.len() as u32,
            256,
            "/user/retry.bin",
        ),
        &mut fs,
        &mut t,
        &mut next_tid,
        300,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    let tid = u16::from_le_bytes([open_r[0], open_r[1]]);
    let mut off = 0usize;
    while off < retry_data.len() {
        let take = (retry_data.len() - off).min(256);
        let mut req = Vec::with_capacity(8 + take);
        req.extend_from_slice(&tid.to_le_bytes());
        req.extend_from_slice(&(off as u32).to_le_bytes());
        req.extend_from_slice(&(take as u16).to_le_bytes());
        req.extend_from_slice(&retry_data[off..off + take]);
        assert_eq!(
            call(
                OP_TRANSFER_CHUNK,
                &req,
                &mut fs,
                &mut t,
                &mut next_tid,
                300,
                &mut host
            )
            .0,
            Status::Ok
        );
        // Re-send chunk at offset 768 (mid-batch) to verify idempotent flush + overwrite.
        if off == 768 {
            assert_eq!(
                call(
                    OP_TRANSFER_CHUNK,
                    &req,
                    &mut fs,
                    &mut t,
                    &mut next_tid,
                    300,
                    &mut host
                )
                .0,
                Status::Ok
            );
        }
        off += take;
    }
    let crc = crypto::crc::CrcEngine::crc32(&retry_data);
    let mut close_req = Vec::new();
    close_req.extend_from_slice(&tid.to_le_bytes());
    close_req.extend_from_slice(&crc.to_le_bytes());
    assert_eq!(
        call(
            OP_TRANSFER_CLOSE,
            &close_req,
            &mut fs,
            &mut t,
            &mut next_tid,
            300,
            &mut host
        )
        .0,
        Status::Ok
    );
    let mut got = std::vec![0u8; retry_data.len()];
    let fd = fs.open("/user/retry.bin", false).unwrap();
    assert_eq!(fs.read_fd(fd, 0, &mut got).unwrap(), retry_data.len());
    assert_eq!(got, retry_data);

    // 3) Abort mid-batch resets `stream_cnt = 0` so next upload has zero stale pages.
    let (st, open_a) = call(
        OP_TRANSFER_OPEN,
        &req_open(TRANSFER_MODE_WRITE, 2048, 256, "/user/aborted.bin"),
        &mut fs,
        &mut t,
        &mut next_tid,
        400,
        &mut host,
    );
    assert_eq!(st, Status::Ok);
    let atid = u16::from_le_bytes([open_a[0], open_a[1]]);
    let mut chunk0 = Vec::with_capacity(8 + 256);
    chunk0.extend_from_slice(&atid.to_le_bytes());
    chunk0.extend_from_slice(&0u32.to_le_bytes());
    chunk0.extend_from_slice(&256u16.to_le_bytes());
    chunk0.extend_from_slice(&[0xEEu8; 256]);
    assert_eq!(
        call(
            OP_TRANSFER_CHUNK,
            &chunk0,
            &mut fs,
            &mut t,
            &mut next_tid,
            400,
            &mut host
        )
        .0,
        Status::Ok
    );
    assert_eq!(t.stream_cnt, 1);
    let mut abort_req = Vec::new();
    abort_req.extend_from_slice(&atid.to_le_bytes());
    abort_req.push(1);
    assert_eq!(
        call(
            OP_TRANSFER_ABORT,
            &abort_req,
            &mut fs,
            &mut t,
            &mut next_tid,
            400,
            &mut host
        )
        .0,
        Status::Ok
    );
    assert_eq!(t.stream_cnt, 0);
}
