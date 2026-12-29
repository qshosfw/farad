"""CHIRP-next Native Live Driver for Farad Radios over RigWire v2.

Standalone single-file CHIRP custom module (zero external dependencies beyond
Python stdlib and CHIRP). Works on Linux, macOS, and Windows across all Farad
hardware targets (Quansheng UV-K1, UV-K5 v3, UV-K10 Pro, TK11) over UART
K-cable (38400 baud) or native USB-CDC (115200 baud).

Install in CHIRP-next:
  1. Open CHIRP-next -> Help -> Enable Developer Functions (if needed)
  2. File -> Load module... -> select `farad_chirp.py`
  3. Radio -> Download from radio -> Vendor: `Farad` ->
     Model: `UV-K1 / K5v3 / K10 Pro / TK11 (RigWire UART)` or `(RigWire USB)`
"""

from __future__ import annotations

import struct
import time
import zlib

# ── RigWire v2 Wire Constants ─────────────────────────────────────────────────
WIRE_IDENT = 0x52
FLAG_ACK_REQ = 1 << 5
FLAG_ERR = 1 << 6
FLAG_RESP = 1 << 7

SERVICE_CORE = 0x00
SERVICE_DATA = 0x03

OP_CORE_HELLO = 0x01
OP_TRANSFER_OPEN = 0x01
OP_TRANSFER_CHUNK = 0x02
OP_TRANSFER_CLOSE = 0x03
OP_TRANSFER_ABORT = 0x04

TRANSFER_MODE_READ = 0
TRANSFER_MODE_WRITE = 1

# ── Canonical `/user/channels.ch` 64-byte Record Constants ────────────────────
CHANNELS_PATH = "/user/channels.ch"
ZONES_PATH = "/user/zones.zn"
TABLE_ID_CHANNELS = b"CHAN"
TABLE_HEADER_SIZE = 16
CHANNEL_RECORD_SIZE = 64
CHANNEL_STRIDE_SHIFT = 6
MAX_CHANNELS = 512

FLAG_BUSY_LOCKOUT = 1 << 0
FLAG_SCAN_SKIP = 1 << 1
FLAG_REVERSE = 1 << 2
FLAG_TX_INHIBIT = 1 << 5
FLAG_TALKAROUND = 1 << 9
FLAG_FAVORITE = 1 << 10
FLAG_WIDE_FILTER = 1 << 13

MOD_FM = 0
MOD_AM = 1
MOD_USB = 3
MOD_CW = 5

SUBAUDIBLE_DCS_FLAG = 0x8000
SUBAUDIBLE_DCS_INV_FLAG = 0x4000
SUBAUDIBLE_VALUE_MASK = 0x3FFF

_REC_STRUCT = struct.Struct("<IIHHBBHHHHHHHB9B16s8sH")
_HDR_STRUCT = struct.Struct("<4sBBHHHI")

BANDWIDTH_LABELS = [
    "6.25 kHz", "7 kHz", "8.33 kHz", "9 kHz", "10 kHz", "12.5 kHz",
    "14 kHz", "17 kHz", "20 kHz", "23 kHz", "25 kHz", "26 kHz", "40 kHz Open",
]
BANDWIDTH_HZ = [
    6250, 7000, 8350, 9000, 10000, 12500,
    14000, 17000, 20000, 23000, 25000, 26000, 40000,
]
COMPANDER_LABELS = ["Off", "RX & TX", "RX Only", "TX Only"]
ROGER_LABELS = ["Global", "Off", "Classic", "Tiny", "Quindar", "MotoTRBO", "APX TPT", "Cobra"]
SCRAMBLER_LABELS = ["Off"] + [f"{2600 + i * 100} Hz" for i in range(10)]


# ── Wire Framing Primitives ───────────────────────────────────────────────────
def crc16_ccitt(data: bytes) -> int:
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            crc = ((crc << 1) ^ 0x1021) & 0xFFFF if (crc & 0x8000) else (crc << 1) & 0xFFFF
    return crc


def crc32_ieee(data: bytes) -> int:
    return zlib.crc32(data) & 0xFFFFFFFF


def cobs_encode(src: bytes) -> bytes:
    dst = bytearray(len(src) + (len(src) // 254) + 2)
    code_idx = 0
    write_idx = 1
    code = 1
    for b in src:
        if b == 0:
            dst[code_idx] = code
            code_idx = write_idx
            write_idx += 1
            code = 1
        else:
            dst[write_idx] = b
            write_idx += 1
            code += 1
            if code == 0xFF:
                dst[code_idx] = code
                code_idx = write_idx
                write_idx += 1
                code = 1
    dst[code_idx] = code
    return bytes(dst[:write_idx])


def cobs_decode(src: bytes) -> bytes:
    if not src:
        return b""
    dst = bytearray()
    i = 0
    n = len(src)
    while i < n:
        code = src[i]
        i += 1
        if code == 0:
            raise ValueError("Zero byte inside COBS frame")
        count = code - 1
        if i + count > n:
            raise ValueError("Truncated COBS frame")
        dst.extend(src[i : i + count])
        i += count
        if code < 0xFF and i < n:
            dst.append(0)
    return bytes(dst)


class RigWireLink:
    """Minimal zero-dependency RigWire v2 client over any pyserial-like pipe."""

    def __init__(self, pipe, timeout: float = 2.5):
        self.pipe = pipe
        self.timeout = timeout
        self.seq = 1
        self.max_payload = 208
        self.session_id = int(time.time()) & 0xFFFFFFFF
        self._rx = bytearray()

    def _send(self, service: int, opcode: int, payload: bytes = b"") -> bytes:
        seq = 0 if service == SERVICE_CORE else self.seq
        if service != SERVICE_CORE:
            self.seq = (self.seq + 1) & 0xFFFF or 1
        hdr = struct.pack("<BBBBHH", WIRE_IDENT, FLAG_ACK_REQ, service, opcode, seq, len(payload))
        raw = hdr + payload
        raw += struct.pack("<H", crc16_ccitt(raw))
        self.pipe.write(cobs_encode(raw) + b"\x00")
        if hasattr(self.pipe, "flush"):
            self.pipe.flush()
        return self._recv(service, opcode, None if service == SERVICE_CORE else seq)

    def _recv(self, exp_svc: int, exp_op: int, exp_seq: int | None) -> bytes:
        deadline = time.monotonic() + self.timeout
        while time.monotonic() < deadline:
            nul = self._rx.find(0)
            if nul == -1:
                waiting = getattr(self.pipe, "in_waiting", 0)
                chunk = self.pipe.read(max(1, waiting))
                if chunk:
                    self._rx.extend(chunk)
                continue
            frame = bytes(self._rx[:nul])
            del self._rx[: nul + 1]
            if not frame:
                continue
            try:
                raw = cobs_decode(frame)
            except ValueError:
                continue
            if len(raw) < 10:
                continue
            if struct.unpack("<H", raw[-2:])[0] != crc16_ccitt(raw[:-2]):
                continue
            ident, flags, svc, op, seq, plen = struct.unpack("<BBBBHH", raw[:8])
            if ident != WIRE_IDENT or not (flags & FLAG_RESP):
                continue
            if svc != exp_svc or op != exp_op:
                continue
            if exp_seq is not None and seq != exp_seq:
                continue
            body = raw[8 : 8 + plen]
            if flags & FLAG_ERR:
                code = body[0] if body else 0xFF
                raise RuntimeError(f"RigWire error status={code} on svc={svc:#x} op={op:#x}")
            return body
        raise TimeoutError(f"RigWire timeout waiting for svc={exp_svc:#x} op={exp_op:#x}")

    def hello(self, mtu: int = 208) -> dict:
        if hasattr(self.pipe, "reset_input_buffer"):
            self.pipe.reset_input_buffer()
        self._rx.clear()
        req = struct.pack("<BBIH", 1, 1, self.session_id, mtu)
        resp = self._send(SERVICE_CORE, OP_CORE_HELLO, req)
        if len(resp) < 17:
            raise RuntimeError(f"Short RigWire HELLO response ({len(resp)} B)")
        self.max_payload = struct.unpack("<H", resp[1:3])[0]
        self.seq = 1
        return {
            "minor": resp[0],
            "max_payload": self.max_payload,
            "hw_profile": struct.unpack("<I", resp[9:13])[0],
            "fw_profile": struct.unpack("<I", resp[13:17])[0],
        }

    def pull_bytes(self, remote_path: str, progress_cb=None) -> bytes:
        path_b = remote_path.encode("utf-8")
        chunk_sz = max(16, min(self.max_payload - 8, 256))
        req = struct.pack("<BIHB", TRANSFER_MODE_READ, 0, chunk_sz, len(path_b)) + path_b
        resp = self._send(SERVICE_DATA, OP_TRANSFER_OPEN, req)
        tid, neg_chunk, total = struct.unpack("<HHI", resp[:8])
        chunk_sz = max(16, min(neg_chunk, 256))
        out = bytearray()
        off = 0
        try:
            while off < total:
                want = min(chunk_sz, total - off)
                cresp = self._send(SERVICE_DATA, OP_TRANSFER_CHUNK, struct.pack("<HIH", tid, off, want))
                _tid, _off, rlen = struct.unpack("<HIH", cresp[:8])
                part = cresp[8 : 8 + rlen]
                if not part:
                    raise RuntimeError(f"Unexpected EOF at {off}/{total}")
                out.extend(part)
                off += len(part)
                if progress_cb:
                    progress_cb(off, total)
            self._send(SERVICE_DATA, OP_TRANSFER_CLOSE, struct.pack("<HI", tid, 0))
        except Exception:
            try:
                self._send(SERVICE_DATA, OP_TRANSFER_ABORT, struct.pack("<H", tid))
            except Exception:
                pass
            raise
        return bytes(out)

    def push_bytes(self, remote_path: str, data: bytes, progress_cb=None) -> None:
        path_b = remote_path.encode("utf-8")
        total = len(data)
        chunk_sz = max(16, min(self.max_payload - 8, 256))
        req = struct.pack("<BIHB", TRANSFER_MODE_WRITE, total, chunk_sz, len(path_b)) + path_b
        resp = self._send(SERVICE_DATA, OP_TRANSFER_OPEN, req)
        tid, neg_chunk, _ = struct.unpack("<HHI", resp[:8])
        chunk_sz = max(16, min(neg_chunk, 256))
        off = 0
        try:
            while off < total:
                part = data[off : off + chunk_sz]
                self._send(SERVICE_DATA, OP_TRANSFER_CHUNK, struct.pack("<HIH", tid, off, len(part)) + part)
                off += len(part)
                if progress_cb:
                    progress_cb(off, total)
            self._send(SERVICE_DATA, OP_TRANSFER_CLOSE, struct.pack("<HI", tid, crc32_ieee(data)))
        except Exception:
            try:
                self._send(SERVICE_DATA, OP_TRANSFER_ABORT, struct.pack("<H", tid))
            except Exception:
                pass
            raise


# ── Channel Table Codec ───────────────────────────────────────────────────────
def pack_channels_table(records: list[bytes]) -> bytes:
    count = min(len(records), 0xFFFF)
    hdr_body = struct.pack("<4sBBHHH", TABLE_ID_CHANNELS, 1, CHANNEL_STRIDE_SHIFT, 0, count, count)
    buf = bytearray(hdr_body + struct.pack("<I", crc32_ieee(hdr_body)))
    for rec in records[:count]:
        buf.extend(rec)
    return bytes(buf)


def unpack_channels_table(data: bytes) -> list[bytes]:
    if len(data) < TABLE_HEADER_SIZE:
        return []
    ident, _ver, shift, _flags, _cap, count, stored_crc = _HDR_STRUCT.unpack_from(data, 0)
    if ident != TABLE_ID_CHANNELS or shift != CHANNEL_STRIDE_SHIFT:
        raise ValueError(f"Invalid Farad channels.ch header: {ident!r}")
    if stored_crc != crc32_ieee(data[:12]):
        raise ValueError("Farad channels.ch TableHeader CRC-32 mismatch")
    max_recs = (len(data) - TABLE_HEADER_SIZE) // CHANNEL_RECORD_SIZE
    total = max_recs if max_recs > count else min(count, max_recs)
    return [
        data[TABLE_HEADER_SIZE + (i << CHANNEL_STRIDE_SHIFT) : TABLE_HEADER_SIZE + ((i + 1) << CHANNEL_STRIDE_SHIFT)]
        for i in range(total)
    ]


def encode_ctcss(hz: float) -> int:
    deci = int(round(hz * 10.0))
    return (deci & SUBAUDIBLE_VALUE_MASK) if deci > 0 else 0


def encode_dcs(code: int, inverted: bool = False) -> int:
    if code <= 0:
        return 0
    raw = int(f"{code:03d}", 8) & 0x03FF
    return SUBAUDIBLE_DCS_FLAG | (SUBAUDIBLE_DCS_INV_FLAG if inverted else 0) | raw


def decode_subaudible(word: int) -> tuple[str, float | int, str]:
    if word == 0:
        return ("", 0, "N")
    if word & SUBAUDIBLE_DCS_FLAG:
        code = int(f"{word & 0x03FF:03o}")
        return ("DTCS", code, "R" if (word & SUBAUDIBLE_DCS_INV_FLAG) else "N")
    return ("Tone", (word & SUBAUDIBLE_VALUE_MASK) / 10.0, "N")


# ── CHIRP-next Radio Registration ─────────────────────────────────────────────
try:
    from chirp import chirp_common, directory, errors, memmap
    from chirp.settings import RadioSetting, RadioSettingGroup, RadioSettingValueBoolean, RadioSettingValueList
    _HAS_CHIRP = True
except ImportError:
    _HAS_CHIRP = False


if _HAS_CHIRP:
    FARAD_POWER_LEVELS = [
        chirp_common.PowerLevel("Low", watts=0.5),
        chirp_common.PowerLevel("Mid", watts=2.0),
        chirp_common.PowerLevel("High", watts=5.0),
    ]

    FARAD_MODES = ["FM", "NFM", "AM", "NAM", "USB", "CW"]
    FARAD_STEPS = [0.01, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 6.25, 8.33, 9.0, 10.0, 12.5, 20.0, 25.0, 50.0]

    @directory.register
    class FaradRigWireRadio(chirp_common.CloneModeRadio):
        """Farad Firmware (UV-K1 / UV-K5 v3 / UV-K10 Pro / TK11) over RigWire v2 UART."""

        VENDOR = "Farad"
        MODEL = "UV-K1 / K5v3 / K10 Pro / TK11 (RigWire)"
        BAUD_RATE = 38400
        NEEDS_COMPAT_SERIAL = False
        _mtu = 208

        def get_features(self):
            rf = chirp_common.RadioFeatures()
            rf.has_settings = False
            rf.has_bank = False
            rf.has_ctone = True
            rf.has_rx_dtcs = True
            rf.has_cross = True
            rf.has_dtcs_polarity = True
            rf.has_tuning_step = True
            rf.can_odd_split = True
            rf.has_comment = False
            rf.valid_modes = list(FARAD_MODES)
            rf.valid_tmodes = ["", "Tone", "TSQL", "DTCS", "Cross"]
            rf.valid_duplexes = ["", "+", "-", "split", "off"]
            rf.valid_tuning_steps = list(FARAD_STEPS)
            rf.valid_bands = [(18_000_000, 1_300_000_000)]
            rf.valid_skips = ["", "S"]
            rf.valid_power_levels = list(FARAD_POWER_LEVELS)
            rf.valid_characters = chirp_common.CHARSET_ASCII
            rf.valid_name_length = 16
            rf.memory_bounds = (1, MAX_CHANNELS)
            return rf

        def sync_in(self):
            status = chirp_common.Status()
            status.msg = "Connecting via RigWire v2..."
            status.cur = 0
            status.max = 100
            self.status_fn(status)

            link = RigWireLink(self.pipe)
            try:
                link.hello(mtu=self._mtu)
                def _prog(cur, total):
                    status.msg = "Downloading /user/channels.ch..."
                    status.cur = cur
                    status.max = max(total, 1)
                    self.status_fn(status)
                raw = link.pull_bytes(CHANNELS_PATH, progress_cb=_prog)
            except Exception as exc:
                raise errors.RadioError(f"Farad RigWire download failed: {exc}") from exc

            self._mmap = memmap.MemoryMapBytes(raw)
            self._records = unpack_channels_table(raw)

        def sync_out(self):
            status = chirp_common.Status()
            status.msg = "Connecting via RigWire v2..."
            status.cur = 0
            status.max = 100
            self.status_fn(status)

            # Trim trailing empty records so flash usage stays compact
            recs = list(getattr(self, "_records", []))
            while recs and not any(recs[-1]):
                recs.pop()
            table = pack_channels_table(recs)
            self._mmap = memmap.MemoryMapBytes(table)

            link = RigWireLink(self.pipe)
            try:
                link.hello(mtu=self._mtu)
                def _prog(cur, total):
                    status.msg = "Uploading /user/channels.ch..."
                    status.cur = cur
                    status.max = max(total, 1)
                    self.status_fn(status)
                link.push_bytes(CHANNELS_PATH, table, progress_cb=_prog)
            except Exception as exc:
                raise errors.RadioError(f"Farad RigWire upload failed: {exc}") from exc

        def process_mmap(self):
            self._records = unpack_channels_table(bytes(self._mmap.get_packed()))

        def get_memory(self, number):
            mem = chirp_common.Memory()
            mem.number = number
            idx = number - 1
            recs = getattr(self, "_records", [])
            if idx < 0 or idx >= len(recs) or not any(recs[idx]):
                mem.empty = True
                return mem

            fields = _REC_STRUCT.unpack(recs[idx])
            rx_hz, tx_hz, step_x10, bw_50, mod, sql, rx_sub, tx_sub, zmask, flags, pwr = fields[:11]
            scram_mode, scram_param, _hop, compand, _mic, _ste, roger = fields[14:21]
            name_raw = fields[23]

            if rx_hz < 18_000_000:
                mem.empty = True
                return mem

            mem.name = name_raw.split(b"\x00", 1)[0].decode("ascii", errors="ignore").rstrip()
            mem.freq = rx_hz
            if flags & FLAG_TX_INHIBIT:
                mem.duplex = "off"
                mem.offset = 0
            elif tx_hz == rx_hz or tx_hz == 0:
                mem.duplex = ""
                mem.offset = 0
            else:
                diff = tx_hz - rx_hz
                if abs(diff) <= 15_000_000:
                    mem.duplex = "+" if diff > 0 else "-"
                    mem.offset = abs(diff)
                else:
                    mem.duplex = "split"
                    mem.offset = tx_hz

            tx_k, tx_v, tx_p = decode_subaudible(tx_sub)
            rx_k, rx_v, rx_p = decode_subaudible(rx_sub)
            chirp_common.split_tone_decode(mem, (tx_k, tx_v, tx_p), (rx_k, rx_v, rx_p))

            bw_hz = bw_50 * 50
            if mod == MOD_AM:
                mem.mode = "AM" if (flags & FLAG_WIDE_FILTER) or bw_hz >= 20000 else "NAM"
            elif mod == MOD_USB:
                mem.mode = "USB"
            elif mod == MOD_CW:
                mem.mode = "CW"
            else:
                mem.mode = "FM" if (flags & FLAG_WIDE_FILTER) or bw_hz >= 20000 else "NFM"

            step_khz = round((step_x10 * 10) / 1000.0, 2)
            mem.tuning_step = min(FARAD_STEPS, key=lambda s: abs(s - step_khz))
            mem.skip = "S" if (flags & FLAG_SCAN_SKIP) else ""
            if pwr <= 1000:
                mem.power = FARAD_POWER_LEVELS[0]
            elif pwr <= 3000:
                mem.power = FARAD_POWER_LEVELS[1]
            else:
                mem.power = FARAD_POWER_LEVELS[2]

            # Per-channel Farad extras
            bw_idx = min(range(len(BANDWIDTH_HZ)), key=lambda i: abs(BANDWIDTH_HZ[i] - bw_hz))
            mem.extra = RadioSettingGroup("Extra", "Farad Channel Options")
            mem.extra.append(RadioSetting("favorite", "Favorite", RadioSettingValueBoolean(bool(flags & FLAG_FAVORITE))))
            mem.extra.append(RadioSetting("bclo", "Busy Lockout", RadioSettingValueBoolean(bool(flags & FLAG_BUSY_LOCKOUT))))
            mem.extra.append(RadioSetting("reverse", "Reverse", RadioSettingValueBoolean(bool(flags & FLAG_REVERSE))))
            mem.extra.append(RadioSetting("talkaround", "Talkaround", RadioSettingValueBoolean(bool(flags & FLAG_TALKAROUND))))
            mem.extra.append(RadioSetting("bw", "IF Bandwidth", RadioSettingValueList(BANDWIDTH_LABELS, BANDWIDTH_LABELS[bw_idx])))
            mem.extra.append(RadioSetting("compand", "Compander", RadioSettingValueList(COMPANDER_LABELS, COMPANDER_LABELS[min(compand, 3)])))
            mem.extra.append(RadioSetting("roger", "Roger Beep", RadioSettingValueList(ROGER_LABELS, ROGER_LABELS[min(roger, len(ROGER_LABELS) - 1)])))
            sc_idx = scram_param if scram_mode else 0
            mem.extra.append(RadioSetting("scrambler", "Scrambler", RadioSettingValueList(SCRAMBLER_LABELS, SCRAMBLER_LABELS[min(sc_idx, len(SCRAMBLER_LABELS) - 1)])))
            return mem

        def set_memory(self, mem):
            idx = mem.number - 1
            if not hasattr(self, "_records"):
                self._records = []
            while len(self._records) <= idx:
                self._records.append(b"\x00" * CHANNEL_RECORD_SIZE)

            if mem.empty:
                self._records[idx] = b"\x00" * CHANNEL_RECORD_SIZE
                return

            rx_hz = int(mem.freq)
            flags = 0
            if mem.duplex == "+":
                tx_hz = rx_hz + int(mem.offset)
            elif mem.duplex == "-":
                tx_hz = max(0, rx_hz - int(mem.offset))
            elif mem.duplex == "split":
                tx_hz = int(mem.offset)
            elif mem.duplex == "off":
                tx_hz = rx_hz
                flags |= FLAG_TX_INHIBIT
            else:
                tx_hz = rx_hz

            (tx_m, tx_v, tx_p), (rx_m, rx_v, rx_p) = chirp_common.split_tone_encode(mem)
            tx_sub = encode_ctcss(tx_v) if tx_m == "Tone" else (encode_dcs(int(tx_v), tx_p == "R") if tx_m == "DTCS" else 0)
            rx_sub = encode_ctcss(rx_v) if rx_m == "Tone" else (encode_dcs(int(rx_v), rx_p == "R") if rx_m == "DTCS" else 0)

            mode = (mem.mode or "FM").upper()
            if mode == "AM":
                mod, bw_hz = MOD_AM, 25000
                flags |= FLAG_WIDE_FILTER
            elif mode == "NAM":
                mod, bw_hz = MOD_AM, 12500
            elif mode == "USB":
                mod, bw_hz = MOD_USB, 6250
            elif mode == "CW":
                mod, bw_hz = MOD_CW, 6250
            elif mode == "NFM":
                mod, bw_hz = MOD_FM, 12500
            else:
                mod, bw_hz = MOD_FM, 25000
                flags |= FLAG_WIDE_FILTER

            if mem.skip == "S":
                flags |= FLAG_SCAN_SKIP

            pwr_mw = 5000
            if mem.power is not None:
                watts = float(mem.power.watts)
                pwr_mw = 500 if watts <= 1.0 else (2000 if watts <= 3.0 else 5000)

            scram_mode = scram_param = compand = roger = 0
            for setting in getattr(mem, "extra", []):
                k = setting.get_name()
                val = setting.value
                if k == "favorite" and bool(val):
                    flags |= FLAG_FAVORITE
                elif k == "bclo" and bool(val):
                    flags |= FLAG_BUSY_LOCKOUT
                elif k == "reverse" and bool(val):
                    flags |= FLAG_REVERSE
                elif k == "talkaround" and bool(val):
                    flags |= FLAG_TALKAROUND
                elif k == "bw" and str(val) in BANDWIDTH_LABELS:
                    bw_hz = BANDWIDTH_HZ[BANDWIDTH_LABELS.index(str(val))]
                elif k == "compand" and str(val) in COMPANDER_LABELS:
                    compand = COMPANDER_LABELS.index(str(val))
                elif k == "roger" and str(val) in ROGER_LABELS:
                    roger = ROGER_LABELS.index(str(val))
                elif k == "scrambler" and str(val) in SCRAMBLER_LABELS:
                    si = SCRAMBLER_LABELS.index(str(val))
                    scram_mode = 1 if si > 0 else 0
                    scram_param = si

            step_x10 = max(1, min(65535, int(round((mem.tuning_step or 12.5) * 100.0))))
            bw_50 = max(1, min(65535, int(round(bw_hz / 50.0))))
            nm = (mem.name or "").encode("ascii", errors="ignore")[:16].ljust(16, b"\x00")
            body = _REC_STRUCT.pack(
                rx_hz, tx_hz, step_x10, bw_50, mod, 3,
                rx_sub, tx_sub, 1, flags, pwr_mw, 0, mem.number, 0,
                scram_mode, scram_param, 0, compand, 0, 1, roger, 0, 0,
                nm, b"\x00" * 8, 0,
            )
            self._records[idx] = body[:0x3E] + struct.pack("<H", crc16_ccitt(body[:0x3E]))

    @directory.register
    class FaradRigWireUsbRadio(FaradRigWireRadio):
        """Farad Firmware over native USB-CDC (115200 baud, UV-K1 / UV-K5 v3 / UV-K10 Pro / TK11)."""

        MODEL = "UV-K1 / K5v3 / K10 Pro / TK11 (RigWire USB)"
        BAUD_RATE = 115200
        _mtu = 264
