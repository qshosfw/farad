//! RigWire v2 `CH_CORE` (`0x00`): session handshake, auth, time sync, caps & table discovery.

use crate::hardware::SystemHardware;
use abi::Status;
use kernel::wire::*;

/// Wire-ready `CORE::CAPS` reply: `[gen: u32, next_cursor: u16, count: u8, SemanticCap[7]]`.
#[repr(C, packed)]
struct CapsReplyWire {
    generation: u32,
    next_cursor: u16,
    count: u8,
    caps: [SemanticCap; 7],
}

const CAPS_REPLY_WIRE: CapsReplyWire = CapsReplyWire {
    generation: 1,
    next_cursor: 0xFFFF,
    count: 7,
    caps: [
        SemanticCap::new(*b"TUNE", *b"BK48", 0, 1, 0x0001, 0x0000_000F),
        SemanticCap::new(*b"TXPA", *b"BK48", 0, 1, 0x0001, 0x0000_0007),
        SemanticCap::new(*b"AUDI", *b"PA00", 0, 1, 0x0004, 0x0000_0003),
        SemanticCap::new(*b"DISP", *b"ST75", 0, 1, 0x0005, 0x0000_0003),
        SemanticCap::new(*b"INPT", *b"KMAT", 0, 1, 0x0006, 0x0000_0001),
        SemanticCap::new(*b"POWR", *b"ADC0", 0, 1, 0x0007, 0x0000_0003),
        SemanticCap::new(*b"STOR", *b"KF21", 0, 1, 0x0009, 0x0000_0003),
    ],
};

/// Wire-ready `CORE::TABLES` reply: `[count: u8, TableDesc[6]]` (`1 + 6*16 = 97 B`).
#[repr(C, packed)]
struct TablesReplyWire {
    count: u8,
    tables: [TableDesc; 6],
}

const TABLES_REPLY_WIRE: TablesReplyWire = TablesReplyWire {
    count: 6,
    tables: [
        TableDesc::new(
            *b"CHAN",
            64,
            512,
            0x0100,
            TableDesc::FLAG_WRITABLE | TableDesc::FLAG_HASHABLE,
            0,
        ),
        TableDesc::new(
            *b"CONT",
            32,
            256,
            0x0100,
            TableDesc::FLAG_WRITABLE | TableDesc::FLAG_HASHABLE,
            2,
        ),
        TableDesc::new(
            *b"BNDP",
            32,
            64,
            0x0100,
            TableDesc::FLAG_WRITABLE | TableDesc::FLAG_HASHABLE,
            1,
        ),
        TableDesc::new(
            *b"ZONE",
            32,
            64,
            0x0100,
            TableDesc::FLAG_WRITABLE | TableDesc::FLAG_HASHABLE,
            0,
        ),
        TableDesc::new(
            *b"HITS",
            32,
            128,
            0x0100,
            TableDesc::FLAG_WRITABLE | TableDesc::FLAG_HASHABLE,
            1,
        ),
        TableDesc::new(
            *b"FMBC",
            16,
            64,
            0x0100,
            TableDesc::FLAG_WRITABLE | TableDesc::FLAG_HASHABLE,
            1,
        ),
    ],
};

#[inline(never)]
pub(super) fn handle_core_service(
    op: u8,
    c: &mut WireCursor<'_>,
    hw: &mut SystemHardware<'_>,
    now: u32,
    reboot_mode: &mut u8,
) -> Result<(), Status> {
    match op {
        OP_CORE_HELLO => {
            let _ = c.take(2)?;
            let epoch = c.rd_u32()?;
            let req_mtu = c.rd_u16()?;
            if epoch == 0 {
                return Err(Status::InvalidArg);
            }
            let mtu = req_mtu.clamp(32, MAX_PAYLOAD_LEN as u16);
            hw.wire.session.begin_session(epoch, mtu);
            let hw_prof: u8 = if cfg!(feature = "target_k10pro") {
                0x10
            } else {
                0x01
            };
            let mtu_b = mtu.to_le_bytes();
            // Bit 8 (0x0100) advertises lossless hardware NAK flow control (USB CDC only).
            // Raw UART0 (`USART1`, 256 B DMA ring) clears bit 8 so hosts cap writes to 1 frame <= 256 B.
            let tp: u16 = if hw.wire.port.active_interface == 1 {
                0x0101
            } else {
                0x0001
            };
            let tp_b = tp.to_le_bytes();
            let reply = [
                0, mtu_b[0], mtu_b[1], 1, 0, 0, 0, tp_b[0], tp_b[1], hw_prof, 0, 0, 0, 2, 0, 0, 0,
            ];
            c.put(&reply);
        }
        OP_CORE_AUTH => {
            let inp = c.inp;
            let auth_out = unsafe { &mut *(c.out.as_mut_ptr() as *mut [u8; 20]) };
            c.pos = hw.wire.session.handle_auth_step(
                inp,
                crate::services::trng::next_u32(),
                auth_out,
            )?;
        }
        OP_CORE_PING | OP_CORE_TIME_SYNC | OP_CORE_GET_TIME => {
            if op != OP_CORE_GET_TIME {
                let tok = c.rd_u32()?;
                c.wr_u32(tok);
                if op == OP_CORE_TIME_SYNC {
                    if let Ok(unix_secs) = c.rd_u32() {
                        if unix_secs >= kernel::service::rtc::MIN_VALID_UNIX {
                            let _ = crate::services::rtc::sync_clock(
                                unix_secs,
                                now,
                                kernel::service::rtc::TimeSource::RigWire,
                            );
                        }
                    }
                }
            }
            if op != OP_CORE_PING {
                let us = py32_hal::delay::micros();
                c.wr_u32(us);
                if op == OP_CORE_TIME_SYNC {
                    c.wr_u32(us);
                }
            }
            c.wr_u32(now);
        }
        OP_CORE_RUNLEVEL => {
            if !hw.wire.session.is_active() {
                return Err(Status::BadSession);
            }
            *reboot_mode = c.inp.first().copied().unwrap_or(0);
        }
        OP_CORE_CAPS => c.put_val(&CAPS_REPLY_WIRE),
        OP_CORE_TABLES => c.put_val(&TABLES_REPLY_WIRE),
        _ => return Err(Status::Unsupported),
    }
    Ok(())
}
