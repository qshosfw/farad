//! Zero-copy single-register wire payload cursor for RigWire v2.

use abi::Status;

pub struct WireCursor<'a> {
    pub inp: &'a [u8],
    pub out: &'a mut [u8],
    pub pos: usize,
    pub max_out: usize,
}

impl<'a> WireCursor<'a> {
    #[inline(always)]
    pub fn new(inp: &'a [u8], out: &'a mut [u8], max_out: usize) -> Self {
        let cap = out.len().min(max_out);
        Self {
            inp,
            out,
            pos: 0,
            max_out: cap,
        }
    }

    #[inline(never)]
    fn take_raw(&mut self, n: usize) -> *const u8 {
        if self.inp.len() < n {
            return core::ptr::null();
        }
        let p = self.inp.as_ptr();
        self.inp = unsafe { core::slice::from_raw_parts(p.add(n), self.inp.len() - n) };
        p
    }

    #[inline(always)]
    pub fn take(&mut self, n: usize) -> Result<&'a [u8], Status> {
        let p = self.take_raw(n);
        if p.is_null() {
            Err(Status::BadLength)
        } else {
            Ok(unsafe { core::slice::from_raw_parts(p, n) })
        }
    }

    /// Returns `value as u64` in `r0:r1` (`r1 == 0`) on success, or `1 << 32` (`r1 == 1`) on
    /// `BadLength`, avoiding 8-byte stack `sret` boilerplate at every Cortex-M0+ call site.
    #[inline(never)]
    fn rd_le_raw(&mut self, n: usize) -> u64 {
        let p = self.take_raw(n);
        if p.is_null() {
            return 1u64 << 32;
        }
        let mut v = 0u32;
        let mut i = n;
        while i > 0 {
            i -= 1;
            v = (v << 8) | unsafe { *p.add(i) } as u32;
        }
        v as u64
    }

    #[inline(always)]
    pub fn rd_le(&mut self, n: usize) -> Result<u32, Status> {
        let r = self.rd_le_raw(n);
        if (r >> 32) != 0 {
            Err(Status::BadLength)
        } else {
            Ok(r as u32)
        }
    }

    #[cfg(target_pointer_width = "32")]
    #[inline(never)]
    fn rd_path_raw(&mut self) -> u64 {
        let Ok(len) = self.rd_u8() else {
            return 0;
        };
        let Ok(bytes) = self.take(len as usize) else {
            return 0;
        };
        let Some(s) = utils::format::ascii_str(bytes) else {
            return 0;
        };
        (s.as_ptr() as usize as u64) | ((s.len() as u64) << 32)
    }

    #[cfg(target_pointer_width = "32")]
    #[inline(always)]
    pub fn rd_path(&mut self) -> Result<&'a str, Status> {
        let r = self.rd_path_raw();
        let ptr = r as usize as *const u8;
        if ptr.is_null() {
            Err(Status::BadLength)
        } else {
            let bytes = unsafe { core::slice::from_raw_parts(ptr, (r >> 32) as usize) };
            Ok(unsafe { core::str::from_utf8_unchecked(bytes) })
        }
    }

    #[cfg(not(target_pointer_width = "32"))]
    #[inline(never)]
    pub fn rd_path(&mut self) -> Result<&'a str, Status> {
        let len = self.rd_u8()? as usize;
        utils::format::ascii_str(self.take(len)?).ok_or(Status::BadLength)
    }

    #[inline(always)]
    pub fn rd_u8(&mut self) -> Result<u8, Status> {
        Ok(self.rd_le(1)? as u8)
    }

    #[inline(always)]
    pub fn rd_u16(&mut self) -> Result<u16, Status> {
        Ok(self.rd_le(2)? as u16)
    }

    #[inline(always)]
    pub fn rd_u32(&mut self) -> Result<u32, Status> {
        self.rd_le(4)
    }

    #[inline(never)]
    pub fn put(&mut self, data: &[u8]) {
        let n = data.len().min(self.max_out.saturating_sub(self.pos));
        unsafe {
            core::ptr::copy_nonoverlapping(data.as_ptr(), self.out.as_mut_ptr().add(self.pos), n);
        }
        self.pos += n;
    }

    #[inline(always)]
    pub fn put_val<T>(&mut self, val: &T) {
        self.put(unsafe {
            core::slice::from_raw_parts((val as *const T).cast::<u8>(), core::mem::size_of::<T>())
        });
    }

    #[inline(always)]
    pub fn put_u16s(&mut self, vals: &[u16]) {
        self.put(unsafe {
            core::slice::from_raw_parts(vals.as_ptr() as *const u8, core::mem::size_of_val(vals))
        });
    }

    #[inline(always)]
    pub fn put_u32s(&mut self, vals: &[u32]) {
        self.put(unsafe {
            core::slice::from_raw_parts(vals.as_ptr() as *const u8, core::mem::size_of_val(vals))
        });
    }

    #[inline(always)]
    pub fn out_slice_mut(&mut self, max_len: usize) -> &mut [u8] {
        let n = max_len.min(self.max_out.saturating_sub(self.pos));
        unsafe { core::slice::from_raw_parts_mut(self.out.as_mut_ptr().add(self.pos), n) }
    }

    #[inline(never)]
    pub fn zeroes(&mut self, len: usize) {
        let n = len.min(self.max_out.saturating_sub(self.pos));
        unsafe {
            core::ptr::write_bytes(self.out.as_mut_ptr().add(self.pos), 0, n);
        }
        self.pos += n;
    }

    #[inline(never)]
    pub fn wr_le(&mut self, mut v: u32, n: usize) {
        let count = n.min(self.max_out.saturating_sub(self.pos));
        let p = unsafe { self.out.as_mut_ptr().add(self.pos) };
        let mut i = 0usize;
        while i < count {
            unsafe { *p.add(i) = v as u8 };
            v >>= 8;
            i += 1;
        }
        self.pos += count;
    }

    #[inline(always)]
    pub fn wr_u8(&mut self, v: u8) {
        self.wr_le(v as u32, 1);
    }

    #[inline(always)]
    pub fn wr_u16(&mut self, v: u16) {
        self.wr_le(v as u32, 2);
    }

    #[inline(always)]
    pub fn wr_u32(&mut self, v: u32) {
        self.wr_le(v, 4);
    }
}
