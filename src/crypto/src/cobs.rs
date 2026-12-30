//! High-Assurance, Zero-Allocation Consistent Overhead Byte Stuffing (COBS).
//!
//! Provides normative in-place and buffered COBS framing for serial protocols.
//! Guarantees that the frame delimiter byte `0x00` never appears in the encoded body.

pub const COBS_DELIMITER: u8 = 0x00;

pub struct Cobs;

impl Cobs {
    /// Calculate maximum worst-case encoded length for raw byte length `len` (`<= 65,535`).
    #[inline(always)]
    pub const fn max_encoded_len(len: usize) -> usize {
        len + (((len as u32).wrapping_mul(66_053)) >> 24) as usize + 1
    }

    /// Encode `src` into `dst`. Returns encoded byte length on success.
    pub fn encode(src: &[u8], dst: &mut [u8]) -> Result<usize, ()> {
        let max_len = Self::max_encoded_len(src.len());
        if dst.len() < max_len {
            return Err(());
        }

        let mut read_idx = 0;
        let mut write_idx = 1;
        let mut code_idx = 0;
        let mut code: u8 = 1;

        while read_idx < src.len() {
            let byte = src[read_idx];
            read_idx += 1;

            if byte == 0 {
                dst[code_idx] = code;
                code_idx = write_idx;
                write_idx += 1;
                code = 1;
            } else {
                dst[write_idx] = byte;
                write_idx += 1;
                code += 1;

                if code == 0xFF {
                    dst[code_idx] = code;
                    code_idx = write_idx;
                    write_idx += 1;
                    code = 1;
                }
            }
        }

        dst[code_idx] = code;
        Ok(write_idx)
    }

    /// Single-buffer in-place COBS encoder for frames placed at `buf[raw_off..raw_off + raw_len]`.
    ///
    /// Requires `raw_off >= 4` and `raw_len <= 508` so `write_idx <= k + 3 < raw_off + k` holds
    /// at every step `k` (`0..raw_len`), guaranteeing forward COBS encoding never overwrites
    /// unread source bytes while eliminating a separate raw staging buffer on the stack.
    pub fn encode_from_offset(buf: &mut [u8], raw_off: usize, raw_len: usize) -> Result<usize, ()> {
        let max_len = Self::max_encoded_len(raw_len);
        if raw_off < 4
            || raw_len > 508
            || raw_off.saturating_add(raw_len) > buf.len()
            || buf.len() < max_len
        {
            return Err(());
        }
        let end = raw_off + raw_len;
        let mut read_idx = raw_off;
        let mut write_idx = 1usize;
        let mut code_idx = 0usize;
        let mut code: u8 = 1;

        while read_idx < end {
            let byte = buf[read_idx];
            read_idx += 1;
            if byte == 0 {
                buf[code_idx] = code;
                code_idx = write_idx;
                write_idx += 1;
                code = 1;
            } else {
                buf[write_idx] = byte;
                write_idx += 1;
                code += 1;
                if code == 0xFF {
                    buf[code_idx] = code;
                    code_idx = write_idx;
                    write_idx += 1;
                    code = 1;
                }
            }
        }
        buf[code_idx] = code;
        Ok(write_idx)
    }

    /// In-place COBS encoder for frames with `raw_len <= 253`.
    ///
    /// Caller places the `raw_len` unencoded bytes at `buf[1..1 + raw_len]` inside a slice of
    /// length at least `raw_len + 1`. Because `raw_len <= 253`, COBS never emits an `0xFF`
    /// overhead byte, so every non-zero byte stays in place and each `0x00` is overwritten with
    /// the forward distance to the next `0x00` (or end of frame). Returns `raw_len + 1`.
    pub fn encode_inplace_short(buf: &mut [u8], raw_len: usize) -> Result<usize, ()> {
        if raw_len > 253 || buf.len() < raw_len + 1 {
            return Err(());
        }
        let mut next_zero = raw_len + 1;
        let mut i = raw_len;
        while i > 0 {
            if buf[i] == 0 {
                buf[i] = (next_zero - i) as u8;
                next_zero = i;
            }
            i -= 1;
        }
        buf[0] = next_zero as u8;
        Ok(raw_len + 1)
    }

    /// Decode `src` into `dst`. Returns decoded byte length on success.
    pub fn decode(src: &[u8], dst: &mut [u8]) -> Result<usize, ()> {
        if src.is_empty() {
            return Ok(0);
        }

        let mut read_idx = 0;
        let mut write_idx = 0;

        while read_idx < src.len() {
            let code = src[read_idx];
            read_idx += 1;

            if code == 0 {
                return Err(()); // Zero byte inside encoded segment is invalid
            }

            let len = (code - 1) as usize;
            if read_idx + len > src.len() || write_idx + len > dst.len() {
                return Err(());
            }

            for _ in 0..len {
                let byte = src[read_idx];
                if byte == 0 {
                    return Err(());
                }
                dst[write_idx] = byte;
                read_idx += 1;
                write_idx += 1;
            }

            if code < 0xFF && read_idx < src.len() {
                if write_idx >= dst.len() {
                    return Err(());
                }
                dst[write_idx] = 0;
                write_idx += 1;
            }
        }

        Ok(write_idx)
    }

    /// In-place COBS decoder. Decodes directly within `buf` in-place.
    /// Invariant: write_idx <= read_idx at all steps.
    pub fn decode_inplace(buf: &mut [u8], len: usize) -> Result<usize, ()> {
        let len = len.min(buf.len());
        if len == 0 {
            return Ok(0);
        }
        let buf = &mut buf[..len];

        let mut read_idx = 0;
        let mut write_idx = 0;

        while read_idx < len {
            let code = buf[read_idx];
            read_idx += 1;

            if code == 0 {
                return Err(()); // Malformed COBS containing 0x00
            }

            let block_len = (code - 1) as usize;
            if read_idx + block_len > len {
                return Err(());
            }

            for _ in 0..block_len {
                let byte = buf[read_idx];
                if byte == 0 {
                    return Err(());
                }
                buf[write_idx] = byte;
                read_idx += 1;
                write_idx += 1;
            }

            if code < 0xFF && read_idx < len {
                buf[write_idx] = 0;
                write_idx += 1;
            }
        }

        Ok(write_idx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cobs_empty() {
        let mut enc = [0u8; 8];
        let mut dec = [0u8; 8];
        assert_eq!(Cobs::encode(&[], &mut enc), Ok(1));
        assert_eq!(enc[0], 1); // code 1 for 0 bytes

        assert_eq!(Cobs::decode(&[], &mut dec), Ok(0));
        assert_eq!(Cobs::decode_inplace(&mut dec, 0), Ok(0));
    }

    #[test]
    fn test_cobs_standard_vectors() {
        let test_cases: &[(&[u8], &[u8])] = &[
            (&[0x00], &[0x01, 0x01]),
            (&[0x00, 0x00], &[0x01, 0x01, 0x01]),
            (&[0x11, 0x22, 0x00, 0x33], &[0x03, 0x11, 0x22, 0x02, 0x33]),
            (&[0x11, 0x22, 0x33, 0x44], &[0x05, 0x11, 0x22, 0x33, 0x44]),
        ];

        let mut enc_buf = [0u8; 16];
        let mut dec_buf = [0u8; 16];

        for &(raw, expected_enc) in test_cases {
            let enc_len = Cobs::encode(raw, &mut enc_buf).expect("encode");
            assert_eq!(&enc_buf[..enc_len], expected_enc);

            let dec_len = Cobs::decode(&enc_buf[..enc_len], &mut dec_buf).expect("decode");
            assert_eq!(&dec_buf[..dec_len], raw);

            let mut inplace_buf = [0u8; 16];
            inplace_buf[..enc_len].copy_from_slice(&enc_buf[..enc_len]);
            let in_len = Cobs::decode_inplace(&mut inplace_buf, enc_len).expect("inplace");
            assert_eq!(&inplace_buf[..in_len], raw);

            let mut enc_in_buf = [0u8; 16];
            enc_in_buf[1..1 + raw.len()].copy_from_slice(raw);
            let ein_len = Cobs::encode_inplace_short(&mut enc_in_buf, raw.len()).expect("enc_in");
            assert_eq!(&enc_in_buf[..ein_len], expected_enc);
        }
    }

    #[test]
    fn test_cobs_encode_inplace_short_matches_encode_all_edge_cases() {
        let mut raw = [0u8; 253];
        for (i, b) in raw.iter_mut().enumerate() {
            *b = if i % 17 == 0 {
                0
            } else {
                (i as u8).wrapping_mul(3) | 1
            };
        }
        for len in [0usize, 1, 2, 16, 146, 253] {
            let mut enc = [0u8; 256];
            let enc_len = Cobs::encode(&raw[..len], &mut enc).unwrap();
            let mut inplace = [0u8; 256];
            inplace[1..1 + len].copy_from_slice(&raw[..len]);
            let in_len = Cobs::encode_inplace_short(&mut inplace, len).unwrap();
            assert_eq!(in_len, enc_len);
            assert_eq!(&inplace[..in_len], &enc[..enc_len]);
        }
        let mut too_long = [1u8; 256];
        assert!(Cobs::encode_inplace_short(&mut too_long, 254).is_err());

        // Single-buffer `encode_from_offset` across 0..=290 bytes (including 0xFF block splits)
        let mut raw290 = [0u8; 290];
        for (i, b) in raw290.iter_mut().enumerate() {
            *b = ((i % 251) + 1) as u8;
        }
        for len in [0usize, 1, 16, 253, 254, 255, 290] {
            let mut ref_enc = [0u8; 296];
            let ref_len = Cobs::encode(&raw290[..len], &mut ref_enc).unwrap();
            let mut single = [0u8; 296];
            single[4..4 + len].copy_from_slice(&raw290[..len]);
            let s_len = Cobs::encode_from_offset(&mut single, 4, len).unwrap();
            assert_eq!(s_len, ref_len);
            assert_eq!(&single[..s_len], &ref_enc[..ref_len]);
        }
    }

    #[test]
    fn test_cobs_254_and_255_bytes() {
        let mut raw254 = [0u8; 254];
        for i in 0..254 {
            raw254[i] = ((i % 250) + 1) as u8;
        }

        let mut enc_buf = [0u8; 300];
        let mut dec_buf = [0u8; 300];

        let enc_len = Cobs::encode(&raw254, &mut enc_buf).expect("encode 254");
        assert_eq!(enc_buf[0], 0xFF);
        let dec_len = Cobs::decode(&enc_buf[..enc_len], &mut dec_buf).expect("decode 254");
        assert_eq!(&dec_buf[..dec_len], &raw254[..]);

        let mut inplace_buf = [0u8; 300];
        inplace_buf[..enc_len].copy_from_slice(&enc_buf[..enc_len]);
        let in_len = Cobs::decode_inplace(&mut inplace_buf, enc_len).expect("inplace 254");
        assert_eq!(&inplace_buf[..in_len], &raw254[..]);

        // 255 non-zero bytes (splits across 0xFF and second block)
        let mut raw255 = [0u8; 255];
        for i in 0..255 {
            raw255[i] = ((i % 250) + 1) as u8;
        }
        let enc_len2 = Cobs::encode(&raw255, &mut enc_buf).expect("encode 255");
        let dec_len2 = Cobs::decode(&enc_buf[..enc_len2], &mut dec_buf).expect("decode 255");
        assert_eq!(&dec_buf[..dec_len2], &raw255[..]);

        inplace_buf[..enc_len2].copy_from_slice(&enc_buf[..enc_len2]);
        let in_len2 = Cobs::decode_inplace(&mut inplace_buf, enc_len2).expect("inplace 255");
        assert_eq!(&inplace_buf[..in_len2], &raw255[..]);
    }

    #[test]
    fn test_cobs_malformed_rejection() {
        let mut dec_buf = [0u8; 16];
        // Stream containing zero byte
        assert_eq!(Cobs::decode(&[0x02, 0x00, 0x01], &mut dec_buf), Err(()));

        let mut inplace = [0x02, 0x00, 0x01];
        assert_eq!(Cobs::decode_inplace(&mut inplace, 3), Err(()));

        // Truncated stream: code 5 implies 4 data bytes, but only 2 available
        assert_eq!(Cobs::decode(&[0x05, 0x11, 0x22], &mut dec_buf), Err(()));
        let mut inplace2 = [0x05, 0x11, 0x22];
        assert_eq!(Cobs::decode_inplace(&mut inplace2, 3), Err(()));
    }

    #[test]
    fn monkey_test_cobs_encode_decode_inplace_and_garbage_fuzz() {
        let mut rng: u32 = 0xC0B5_F022;
        let mut next_u32 = || -> u32 {
            rng ^= rng << 13;
            rng ^= rng >> 17;
            rng ^= rng << 5;
            rng
        };

        let mut raw = [0u8; 255];
        let mut enc = [0u8; 260];
        let mut dec = [0u8; 260];
        let mut inp = [0u8; 260];

        // 1,500 lossless roundtrips (biasing 0x00 runs to stress delimiter boundaries)
        for _ in 0..1500usize {
            let len = (next_u32() as usize) % 256;
            for b in &mut raw[..len] {
                let v = next_u32();
                *b = if (v & 7) == 0 { 0 } else { (v >> 8) as u8 };
            }
            let elen = Cobs::encode(&raw[..len], &mut enc).unwrap();
            assert!(!enc[..elen].contains(&0), "COBS output contained 0x00 byte");
            let dlen = Cobs::decode(&enc[..elen], &mut dec).unwrap();
            assert_eq!(&dec[..dlen], &raw[..len]);
            inp[..elen].copy_from_slice(&enc[..elen]);
            let ilen = Cobs::decode_inplace(&mut inp, elen).unwrap();
            assert_eq!(&inp[..ilen], &raw[..len]);
        }

        // 1,000 adversarial garbage slices must never panic and decode/decode_inplace must agree
        for _ in 0..1000usize {
            let len = (next_u32() as usize) % 64;
            for b in &mut enc[..len] {
                *b = next_u32() as u8;
            }
            inp[..len].copy_from_slice(&enc[..len]);
            let r1 = Cobs::decode(&enc[..len], &mut dec);
            let r2 = Cobs::decode_inplace(&mut inp, len);
            assert_eq!(
                r1, r2,
                "decode vs decode_inplace diverged on malformed input"
            );
            if let Ok(n) = r1 {
                assert_eq!(&dec[..n], &inp[..n]);
            }
        }
    }
}
