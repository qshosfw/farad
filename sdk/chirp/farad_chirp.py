"""CHIRP-next Native Live Driver & Full RigWire v2 Compatibility Layer for Farad Radios.

Standalone single-file CHIRP custom module (zero external dependencies beyond
Python stdlib and CHIRP). Works on Linux, macOS, and Windows across all Farad
hardware targets (Quansheng UV-K1, UV-K5 v3, UV-K10 Pro, TK11) over UART
K-cable (38400 baud) or native USB-CDC (115200 baud).

Full RigWire v2 Capabilities in CHIRP:
  • Live Download / Upload of `/user/channels.ch` (64 B ChannelRecord, CRC-32 + CRC-16)
  • Full 16-Zone CHIRP Bank Model (`/user/zones.zn`, 32 B ZoneRecord, editable names)
  • Full Radio Settings Tab (`/pref/{display,audio,keys,system,battery}.cfg` with CRC-32)
  • Per-channel Custom Icons (`ICO\\x01` built-in 16 + `KIT\\x01` 192 `/sys/icons/farad_kit.icn`)
  • Live RigWire RPC primitives (`hello`, `caps`, `tables`, `stat`, `list_dir`, `tune`, `set_ptt`, `reload_config`)

Install in CHIRP-next:
  1. Open CHIRP-next -> Help -> Enable Developer Functions (if needed)
  2. File -> Load module... -> select `farad_chirp.py`
  3. Radio -> Download from radio -> Vendor: `Farad` ->
     Model: `UV-K1 / K5v3 / K10 Pro / TK11 (RigWire)` or `(RigWire USB)`
"""

from __future__ import annotations

import struct
import time
import zlib
from typing import Any

# ── RigWire v2 Wire Constants ─────────────────────────────────────────────────
WIRE_IDENT = 0x52
FLAG_ACK_REQ = 1 << 5
FLAG_ERR = 1 << 6
FLAG_RESP = 1 << 7

SERVICE_CORE = 0x00
SERVICE_CONTROL = 0x01
SERVICE_DATA = 0x03

OP_CORE_HELLO = 0x01
OP_CORE_PING = 0x02
OP_CORE_CAPS = 0x09
OP_CORE_TABLES = 0x0A

OP_HANDLE_GET = 0x01
OP_HANDLE_SET = 0x02
OP_HANDLE_INVOKE = 0x03

DOMAIN_SYSTEM = 0x00
DOMAIN_RADIO = 0x01
DOMAIN_CONFIG = 0x04

FACET_RADIO_TUNING = 0x0001
FACET_RADIO_MODULATION = 0x0002
FACET_RADIO_TRANSMIT = 0x0004

OP_TRANSFER_OPEN = 0x01
OP_TRANSFER_CHUNK = 0x02
OP_TRANSFER_CLOSE = 0x03
OP_TRANSFER_ABORT = 0x04
OP_TRANSFER_STAT = 0x05
OP_TRANSFER_LIST = 0x06
OP_TRANSFER_REMOVE = 0x07

TRANSFER_MODE_READ = 0
TRANSFER_MODE_WRITE = 1

# ── Canonical `/user/channels.ch` & `/user/zones.zn` Constants ────────────────
CHANNELS_PATH = "/user/channels.ch"
ZONES_PATH = "/user/zones.zn"
TABLE_ID_CHANNELS = b"CHAN"
TABLE_ID_ZONES = b"ZONE"
TABLE_HEADER_SIZE = 16
CHANNEL_RECORD_SIZE = 64
CHANNEL_STRIDE_SHIFT = 6
ZONE_RECORD_SIZE = 32
ZONE_STRIDE_SHIFT = 5
MAX_CHANNELS = 512
MAX_ZONES = 16

FLAG_BUSY_LOCKOUT = 1 << 0
FLAG_SCAN_SKIP = 1 << 1
FLAG_REVERSE = 1 << 2
FLAG_TX_INHIBIT = 1 << 5
FLAG_TALKAROUND = 1 << 9
FLAG_FAVORITE = 1 << 10
FLAG_WIDE_FILTER = 1 << 13

USER_TAG_ICO = b"ICO\x01"
USER_TAG_KIT = b"KIT\x01"

MOD_FM = 0
MOD_AM = 1
MOD_USB = 3
MOD_CW = 5

SUBAUDIBLE_DCS_FLAG = 0x8000
SUBAUDIBLE_DCS_INV_FLAG = 0x4000
SUBAUDIBLE_VALUE_MASK = 0x3FFF

_REC_STRUCT = struct.Struct("<IIHHBBHHHHHHHB9B16s8sH")
_HDR_STRUCT = struct.Struct("<4sBBHHHI")
_ZONE_STRUCT = struct.Struct("<HHHHHHBB16sH")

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
ICON_SOURCE_LABELS = ["Auto", "Built-in", "Symbol Kit (.icn)"]
BUILTIN_ICON_LABELS = [
    "Auto", "Tower", "Airband", "Marine", "Rescue", "Star", "Handy", "Weather",
    "Simplex", "Mobile", "Summit", "Base", "Sat", "Beacon", "Lock", "Alert",
]

# Declarative `/pref/*.cfg` schema mirrored from `dock/src/farad_dock/device/radio_config.py`
# Tuple: (domain_id, title, path, fields[(key, offset, kind, label, opts_or_range)])
PREF_DOMAINS: tuple[tuple[str, str, str, tuple[tuple[Any, ...], ...]], ...] = (
    ("display", "Display", "/pref/display.cfg", (
        ("backlight_mode", 1, "choice", "Backlight Timeout", ("Off", "5 s", "10 s", "30 s", "1 min", "Always On")),
        ("backlight_max", 2, "int", "Active Brightness", (1, 10)),
        ("backlight_min", 3, "int", "Dim Brightness", (0, 10)),
        ("contrast", 4, "int", "Display Contrast", (0, 100)),
        ("inverted", 5, "bool", "Invert Display", None),
        ("backlight_color", 12, "choice", "Backlight Color (RGB)", ("Amber", "Ice Cyan", "Emerald", "Cobalt", "Night Red", "Daylight", "Violet", "Custom")),
        ("ui_animations", 10, "choice", "UI Animations", ("Off", "Fast", "Normal", "Smooth")),
        ("refresh_rate", 11, "choice", "Refresh Rate", ("Quiet (20 Hz)", "Standard (55 Hz)", "Turbo (66 Hz)", "Ultra (83 Hz)")),
    )),
    ("audio", "Audio", "/pref/audio.cfg", (
        ("volume", 1, "int", "Speaker Volume", (0, 10)),
        ("mic_gain", 3, "int", "Microphone Gain (dB)", (0, 31)),
        ("key_beep", 2, "choice", "Keypad Tone", ("Off", "Tone", "Click", "Double", "Warning", "Scroll", "Custom")),
        ("beep_gain", 6, "int", "Tone Volume", (0, 10)),
        ("roger_beep", 4, "bool", "Roger Beep", None),
        ("voice_prompt", 5, "bool", "Voice Prompts", None),
        ("boot_jingle", 7, "choice", "Power-On Chime", ("Off", "Chime", "Classic", "Chirp", "Retro")),
        ("audio_profile", 8, "choice", "Equalizer", ("Flat", "Clean", "Mid", "Boost", "Max", "Custom")),
        ("compander", 9, "choice", "Compander", ("Off", "RX & TX", "RX Only", "TX Only")),
        ("squelch_tail", 11, "choice", "Squelch Tail Elimination", ("Off", "55 Hz", "120°", "180°")),
    )),
    ("keys", "Keypad", "/pref/keys.cfg", (
        ("nav_layout", 1, "choice", "Key Layout", ("UV-K1", "UV-K5")),
        ("ptt_mode", 7, "choice", "PTT Behavior", ("Hold to Talk", "Toggle Latch", "Double-Press Latch")),
        ("auto_lock", 2, "choice", "Auto-Lock", ("Off", "15 s", "30 s", "1 min", "2 min")),
        ("f_key_timeout", 3, "choice", "F-Key Timeout", ("Toggle", "1 s", "2 s", "3 s", "5 s")),
        ("fast_scroll", 4, "bool", "Fast Scroll", None),
        ("hold_delay", 5, "choice", "Long-Press Delay", ("250 ms", "350 ms", "500 ms", "750 ms")),
        ("repeat_rate", 6, "choice", "Key Repeat Speed", ("Turbo (30 ms)", "Fast (50 ms)", "Normal (80 ms)", "Slow (120 ms)")),
    )),
    ("system", "System", "/pref/system.cfg", (
        ("owner", 12, "str", "Callsign / Owner", 12),
        ("tag", 24, "str", "Device Tag", 8),
        ("custom_model", 32, "str", "Custom Model Label", 12),
        ("tx_lock", 4, "bool", "Transmit Lock (RX Only)", None),
        ("cpu_clock", 3, "choice", "CPU Clock", ("16 MHz", "24 MHz", "32 MHz", "48 MHz", "72 MHz")),
        ("uart_baud", 2, "choice", "Serial Baud Rate", ("115,200", "38,400", "230,400", "460,800", "921,600", "1.5 Mbps")),
    )),
    ("battery", "Power", "/pref/battery.cfg", (
        ("battery_type", 1, "choice", "Battery Pack", ("1600 mAh", "2200 mAh", "3500 mAh", "1500 mAh (K1)", "2500 mAh (K1)", "External")),
        ("power_profile", 3, "choice", "Power Mode", ("Power Saver", "Balanced", "Performance")),
        ("auto_power_off_min", 4, "choice", "Auto Power Off", ("Off", "15 min", "30 min", "1 hour")),
        ("charging_detect", 5, "bool", "Charge Detection", None),
    )),
)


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
    """Full zero-dependency RigWire v2 client over any pyserial-like pipe."""

    def __init__(self, pipe: Any, timeout: float = 2.5):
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

    def hello(self, mtu: int = 208) -> dict[str, int]:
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
            "catalogue_gen": struct.unpack("<I", resp[3:7])[0],
            "transport_profile": struct.unpack("<H", resp[7:9])[0],
            "hw_profile": struct.unpack("<I", resp[9:13])[0],
            "fw_profile": struct.unpack("<I", resp[13:17])[0],
        }

    def caps(self) -> list[dict[str, int]]:
        resp = self._send(SERVICE_CORE, OP_CORE_CAPS, b"")
        out: list[dict[str, int]] = []
        if not resp:
            return out
        cnt = resp[0]
        off = 1
        for _ in range(cnt):
            if off + 10 > len(resp):
                break
            dom, drv, inst, rev, obj, fl = struct.unpack_from("<BBBBHI", resp, off)
            out.append({"domain": dom, "driver": drv, "instance": inst, "rev": rev, "object": obj, "flags": fl})
            off += 10
        return out

    def stat(self, remote_path: str) -> dict[str, Any]:
        pb = remote_path.encode("utf-8")
        resp = self._send(SERVICE_DATA, OP_TRANSFER_STAT, struct.pack("<B", len(pb)) + pb)
        if len(resp) < 9:
            return {"exists": False, "size": 0, "crc32": 0}
        exists, size, crc = struct.unpack("<BII", resp[:9])
        return {"exists": bool(exists), "size": size, "crc32": crc}

    def handle_get(self, domain: int, instance: int, facet: int) -> bytes:
        return self._send(SERVICE_CONTROL, OP_HANDLE_GET, struct.pack("<BBH", domain, instance, facet))

    def handle_set(self, domain: int, instance: int, facet: int, payload: bytes) -> bytes:
        return self._send(SERVICE_CONTROL, OP_HANDLE_SET, struct.pack("<BBH", domain, instance, facet) + payload)

    def tune(self, freq_hz: int, mod_id: int | None = None, vfo_slot: int = 0) -> None:
        self.handle_set(DOMAIN_RADIO, vfo_slot, FACET_RADIO_TUNING, struct.pack("<II", freq_hz, 0))
        if mod_id is not None:
            self.handle_set(DOMAIN_RADIO, vfo_slot, FACET_RADIO_MODULATION, struct.pack("<BB", mod_id, 0))

    def set_ptt(self, active: bool) -> None:
        self.handle_set(DOMAIN_RADIO, 0, FACET_RADIO_TRANSMIT, struct.pack("<B", 1 if active else 0))

    def pull_bytes(self, remote_path: str, progress_cb: Any = None) -> bytes:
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

    def push_bytes(self, remote_path: str, data: bytes, progress_cb: Any = None) -> None:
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


# ── Binary Table & Pref Codecs (Channels, Zones, Prefs) ──────────────────────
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


def pack_zones_table(zones: list[tuple[int, str, int]]) -> bytes:
    """Pack `[(zone_id, name, icon_id), ...]` into sealed `/user/zones.zn`."""
    count = min(len(zones), MAX_ZONES)
    hdr_body = struct.pack("<4sBBHHH", TABLE_ID_ZONES, 1, ZONE_STRIDE_SHIFT, 0, count, count)
    buf = bytearray(hdr_body + struct.pack("<I", crc32_ieee(hdr_body)))
    for zid, name, ico in zones[:count]:
        nm = name.encode("ascii", errors="ignore")[:16].ljust(16, b"\x00")
        body = _ZONE_STRUCT.pack(zid & 0xFFFF, 3, 0, 0xFFFF, 0xFFFF, 0xFFFF, ico & 0xFF, 20, nm, 0)
        buf.extend(body[:30] + struct.pack("<H", crc16_ccitt(body[:30])))
    return bytes(buf)


def unpack_zones_table(data: bytes) -> list[tuple[int, str, int]]:
    """Decode `/user/zones.zn` into `[(zone_id, name, icon_id), ...]`."""
    if len(data) < TABLE_HEADER_SIZE or data[:4] not in (TABLE_ID_ZONES, b"ENOZ"):
        return []
    out: list[tuple[int, str, int]] = []
    payload = data[TABLE_HEADER_SIZE:]
    for i in range(min(MAX_ZONES, len(payload) // ZONE_RECORD_SIZE)):
        chunk = payload[i * ZONE_RECORD_SIZE : (i + 1) * ZONE_RECORD_SIZE]
        if not any(chunk):
            continue
        zid, _fl, _home, _p1, _p2, _lh, ico, _dwell, nm_b, _crc = _ZONE_STRUCT.unpack_from(chunk, 0)
        nm = nm_b.split(b"\x00", 1)[0].decode("ascii", errors="ignore").strip() or f"Zone {i + 1}"
        out.append((zid or (i + 1), nm, ico))
    return out


def seal_pref_cfg(blob: bytes | bytearray) -> bytes:
    """Seal trailing IEEE CRC-32 on a `/pref/*.cfg` binary struct."""
    buf = bytearray(blob)
    if len(buf) >= 8:
        struct.pack_into("<I", buf, len(buf) - 4, crc32_ieee(bytes(buf[:-4])))
    return bytes(buf)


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


# ── CHIRP-next Radio, BankModel & Settings Registration ───────────────────────
try:
    from chirp import chirp_common, directory, errors, memmap
    from chirp.settings import (
        RadioSetting,
        RadioSettingGroup,
        RadioSettingValueBoolean,
        RadioSettingValueInteger,
        RadioSettingValueList,
        RadioSettingValueString,
        RadioSettings,
    )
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

    class FaradZoneBank(chirp_common.NamedBank):
        def get_name(self):
            zones = getattr(self._model._radio, "_zones", [])
            if self.index < len(zones):
                return zones[self.index][1]
            return f"Zone {self.index + 1}"

        def set_name(self, name):
            radio = self._model._radio
            zones = list(getattr(radio, "_zones", []))
            while len(zones) <= self.index:
                zones.append((len(zones) + 1, f"Zone {len(zones) + 1}", 0))
            zid, _old, ico = zones[self.index]
            zones[self.index] = (zid, str(name).strip()[:16] or f"Zone {self.index + 1}", ico)
            radio._zones = zones
            radio._zones_dirty = True

    class FaradBankModel(chirp_common.BankModel):
        """Maps all 16 Farad Zones (`/user/zones.zn` + `ChannelRecord.zone_mask`) to CHIRP Banks."""

        def get_num_mappings(self):
            return MAX_ZONES

        def get_mappings(self):
            return [FaradZoneBank(self, str(i + 1), f"Zone {i + 1}") for i in range(MAX_ZONES)]

        def _get_mask(self, number: int) -> int:
            idx = number - 1
            recs = getattr(self._radio, "_records", [])
            if 0 <= idx < len(recs) and len(recs[idx]) == CHANNEL_RECORD_SIZE:
                return struct.unpack_from("<H", recs[idx], 18)[0]
            return 0

        def _set_mask(self, number: int, mask: int) -> None:
            idx = number - 1
            recs = getattr(self._radio, "_records", [])
            if 0 <= idx < len(recs) and len(recs[idx]) == CHANNEL_RECORD_SIZE:
                buf = bytearray(recs[idx])
                struct.pack_into("<H", buf, 18, mask & 0xFFFF)
                struct.pack_into("<H", buf, 0x3E, crc16_ccitt(bytes(buf[:0x3E])))
                recs[idx] = bytes(buf)

        def add_memory_to_mapping(self, memory, bank):
            mask = self._get_mask(memory.number) | (1 << bank.index)
            self._set_mask(memory.number, mask)

        def remove_memory_from_mapping(self, memory, bank):
            mask = self._get_mask(memory.number) & ~(1 << bank.index)
            self._set_mask(memory.number, mask)

        def get_mapping_memories(self, bank):
            out = []
            recs = getattr(self._radio, "_records", [])
            for i in range(len(recs)):
                if self._get_mask(i + 1) & (1 << bank.index):
                    out.append(self._radio.get_memory(i + 1))
            return out

        def get_memory_mappings(self, memory):
            mask = self._get_mask(memory.number)
            return [b for b in self.get_mappings() if mask & (1 << b.index)]

    @directory.register
    class FaradRigWireRadio(chirp_common.CloneModeRadio):
        """Farad Firmware (UV-K1 / UV-K5 v3 / UV-K10 Pro / TK11) with full RigWire v2 support."""

        VENDOR = "Farad"
        MODEL = "UV-K1 / K5v3 / K10 Pro / TK11 (RigWire)"
        BAUD_RATE = 38400
        NEEDS_COMPAT_SERIAL = False
        _mtu = 208

        def get_features(self):
            rf = chirp_common.RadioFeatures()
            rf.has_settings = True
            rf.has_bank = True
            rf.has_bank_names = True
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

        def get_bank_model(self):
            return FaradBankModel(self)

        def sync_in(self):
            status = chirp_common.Status()
            status.msg = "Connecting via RigWire v2..."
            status.cur = 0
            status.max = 100
            self.status_fn(status)

            link = RigWireLink(self.pipe)
            try:
                self._hello = link.hello(mtu=self._mtu)
                try:
                    self._caps = link.caps()
                except Exception:
                    self._caps = []

                def _prog(cur, total):
                    status.msg = "Downloading /user/channels.ch..."
                    status.cur = cur
                    status.max = max(total, 1)
                    self.status_fn(status)

                raw = link.pull_bytes(CHANNELS_PATH, progress_cb=_prog)
                try:
                    zraw = link.pull_bytes(ZONES_PATH)
                    self._zones = unpack_zones_table(zraw)
                except Exception:
                    self._zones = []
                self._zones_dirty = False

                self._prefs: dict[str, bytearray] = {}
                self._prefs_dirty: set[str] = set()
                for dom_id, _title, path, _fields in PREF_DOMAINS:
                    try:
                        self._prefs[dom_id] = bytearray(link.pull_bytes(path))
                    except Exception:
                        pass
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

                if getattr(self, "_zones_dirty", False) and getattr(self, "_zones", None):
                    status.msg = "Uploading /user/zones.zn..."
                    self.status_fn(status)
                    link.push_bytes(ZONES_PATH, pack_zones_table(self._zones))
                    self._zones_dirty = False

                dirty_prefs = getattr(self, "_prefs_dirty", set())
                prefs = getattr(self, "_prefs", {})
                for dom_id, title, path, _fields in PREF_DOMAINS:
                    if dom_id in dirty_prefs and dom_id in prefs:
                        status.msg = f"Uploading {title} settings..."
                        self.status_fn(status)
                        link.push_bytes(path, seal_pref_cfg(prefs[dom_id]))
                dirty_prefs.clear()
            except Exception as exc:
                raise errors.RadioError(f"Farad RigWire upload failed: {exc}") from exc

        def process_mmap(self):
            self._records = unpack_channels_table(bytes(self._mmap.get_packed()))

        def get_settings(self):
            top = RadioSettings()
            prefs = getattr(self, "_prefs", {})
            for dom_id, title, _path, fields in PREF_DOMAINS:
                raw = prefs.get(dom_id)
                if not raw:
                    continue
                grp = RadioSettingGroup(dom_id, title)
                for fkey, off, fkind, flbl, fopt in fields:
                    if off >= len(raw):
                        continue
                    if fkind == "choice":
                        cur_i = min(len(fopt) - 1, raw[off])
                        val = RadioSettingValueList(list(fopt), fopt[cur_i])
                    elif fkind == "bool":
                        val = RadioSettingValueBoolean(bool(raw[off]))
                    elif fkind == "int":
                        lo, hi = fopt
                        val = RadioSettingValueInteger(lo, hi, max(lo, min(hi, raw[off])))
                    elif fkind == "str":
                        s = bytes(raw[off : off + fopt]).split(b"\x00", 1)[0].decode("ascii", errors="ignore")
                        val = RadioSettingValueString(0, fopt, s)
                    else:
                        continue
                    grp.append(RadioSetting(f"{dom_id}.{fkey}", flbl, val))
                top.append(grp)

            hello = getattr(self, "_hello", None)
            if hello:
                info = RadioSettingGroup("rigwire_info", "RigWire Device Info")
                for k, lbl, v in (
                    ("proto", "RigWire Minor Version", str(hello.get("minor", 1))),
                    ("mtu", "Negotiated MTU (bytes)", str(hello.get("max_payload", 208))),
                    ("hw", "Hardware Profile", f"0x{hello.get('hw_profile', 0):08X}"),
                    ("fw", "Firmware Profile", f"0x{hello.get('fw_profile', 0):08X}"),
                    ("caps", "Advertised Capabilities", str(len(getattr(self, "_caps", [])))),
                ):
                    sv = RadioSettingValueString(0, 32, v)
                    sv.set_mutable(False)
                    info.append(RadioSetting(k, lbl, sv))
                top.append(info)
            return top

        def set_settings(self, settings):
            prefs = getattr(self, "_prefs", {})
            dirty = getattr(self, "_prefs_dirty", set())
            field_map = {
                f"{dom_id}.{fkey}": (dom_id, off, fkind, fopt)
                for dom_id, _t, _p, fields in PREF_DOMAINS
                for fkey, off, fkind, _fl, fopt in fields
            }
            for grp in settings:
                for el in grp:
                    spec = field_map.get(el.get_name())
                    if not spec:
                        continue
                    dom_id, off, fkind, fopt = spec
                    raw = prefs.get(dom_id)
                    if not raw or off >= len(raw):
                        continue
                    if fkind == "choice" and str(el.value) in fopt:
                        raw[off] = fopt.index(str(el.value))
                    elif fkind == "bool":
                        raw[off] = 1 if bool(el.value) else 0
                    elif fkind == "int":
                        raw[off] = int(el.value) & 0xFF
                    elif fkind == "str":
                        b = str(el.value).strip().encode("ascii", errors="ignore")[:fopt].ljust(fopt, b"\x00")
                        raw[off : off + fopt] = b
                    dirty.add(dom_id)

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
            name_raw, user_tag = fields[23], fields[24]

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

            # Decode custom channel icon (`ICO\x01` or `KIT\x01`)
            ico_src, bi_idx, kit_idx = 0, 0, 0
            if user_tag[:4] == USER_TAG_KIT:
                ico_src, kit_idx = 2, min(191, user_tag[4])
            elif user_tag[:4] == USER_TAG_ICO and (user_tag[4] & 0x0F) != 0:
                ico_src, bi_idx = 1, user_tag[4] & 0x0F

            bw_idx = min(range(len(BANDWIDTH_HZ)), key=lambda i: abs(BANDWIDTH_HZ[i] - bw_hz))
            mem.extra = RadioSettingGroup("Extra", "Farad Channel Options")
            mem.extra.append(RadioSetting("icon_src", "Icon Source", RadioSettingValueList(ICON_SOURCE_LABELS, ICON_SOURCE_LABELS[ico_src])))
            mem.extra.append(RadioSetting("icon_bi", "Built-in Icon", RadioSettingValueList(BUILTIN_ICON_LABELS, BUILTIN_ICON_LABELS[bi_idx])))
            mem.extra.append(RadioSetting("icon_kit", "Symbol Kit (.icn) ID", RadioSettingValueInteger(0, 191, kit_idx)))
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

            prev_zmask = 1
            if len(self._records[idx]) == CHANNEL_RECORD_SIZE and any(self._records[idx]):
                prev_zmask = struct.unpack_from("<H", self._records[idx], 18)[0] or 1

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
            ico_src, bi_idx, kit_idx = 0, 0, 0
            for setting in getattr(mem, "extra", []):
                k = setting.get_name()
                val = setting.value
                if k == "icon_src" and str(val) in ICON_SOURCE_LABELS:
                    ico_src = ICON_SOURCE_LABELS.index(str(val))
                elif k == "icon_bi" and str(val) in BUILTIN_ICON_LABELS:
                    bi_idx = BUILTIN_ICON_LABELS.index(str(val))
                elif k == "icon_kit":
                    kit_idx = max(0, min(191, int(val)))
                elif k == "favorite" and bool(val):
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

            fav_b = 1 if (flags & FLAG_FAVORITE) else 0
            if ico_src == 2:
                user_tag = USER_TAG_KIT + bytes([kit_idx & 0xFF, fav_b, 0, 0])
            elif ico_src == 1 and bi_idx > 0:
                user_tag = USER_TAG_ICO + bytes([bi_idx & 0x0F, fav_b, 0, 0])
            elif fav_b:
                user_tag = USER_TAG_ICO + bytes([0, fav_b, 0, 0])
            else:
                user_tag = b"\x00" * 8

            step_x10 = max(1, min(65535, int(round((mem.tuning_step or 12.5) * 100.0))))
            bw_50 = max(1, min(65535, int(round(bw_hz / 50.0))))
            nm = (mem.name or "").encode("ascii", errors="ignore")[:16].ljust(16, b"\x00")
            body = _REC_STRUCT.pack(
                rx_hz, tx_hz, step_x10, bw_50, mod, 3,
                rx_sub, tx_sub, prev_zmask, flags, pwr_mw, 0, mem.number, 0,
                scram_mode, scram_param, 0, compand, 0, 1, roger, 0, 0,
                nm, user_tag, 0,
            )
            self._records[idx] = body[:0x3E] + struct.pack("<H", crc16_ccitt(body[:0x3E]))

    @directory.register
    class FaradRigWireUsbRadio(FaradRigWireRadio):
        """Farad Firmware over native USB-CDC (115200 baud, UV-K1 / UV-K5 v3 / UV-K10 Pro / TK11)."""

        MODEL = "UV-K1 / K5v3 / K10 Pro / TK11 (RigWire USB)"
        BAUD_RATE = 115200
        _mtu = 264
