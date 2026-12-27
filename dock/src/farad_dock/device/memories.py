"""Pluggable Radio Memories Codecs, Multi-Firmware Importers/Exporters & Regional Presets.

Pure Python (zero GTK dependencies) supporting:
  • Farad Native `/user/channels.ch` (64 B `ChannelRecord`, CRC-32 header + CRC-16 records)
  • CHIRP / RepeaterBook `.csv`
  • Quansheng Stock / F4HWN / Egzumer / DeltaFW 24C64 EEPROM `.bin` / `.img`
  • Farad Codeplug `.json`
  • Third-party plugin formats registered via `MemoryFormatRegistry` / `PluginContext.register_memory_format`
"""

from __future__ import annotations

import dataclasses
import json
import struct
import threading
import zlib
from typing import Any, Callable

import rigwire

from .chirp import (
    FLAG_BUSY_LOCKOUT,
    FLAG_REVERSE,
    FLAG_SCAN_SKIP,
    FLAG_TX_INHIBIT,
    FLAG_WIDE_FILTER,
    MOD_AM,
    MOD_FM,
    MOD_USB,
    ChannelEntry,
    crc16_ccitt,
    decode_channels_table,
    decode_subaudible,
    encode_channels_table,
    encode_ctcss,
    encode_dcs,
    export_chirp_csv,
    import_chirp_csv,
)

ALL_MODES: tuple[str, ...] = tuple(rigwire.MOD_NAMES[k] for k in sorted(rigwire.MOD_NAMES))
MODE_TO_ID: dict[str, int] = dict(rigwire.MOD_BY_NAME)
ID_TO_MODE: dict[int, str] = dict(rigwire.MOD_NAMES)

# Standard 50 CTCSS tones used by Quansheng Stock / F4HWN / Egzumer / DeltaFW EEPROMs
_QS_CTCSS_TONES: tuple[float, ...] = (
    67.0, 69.3, 71.9, 74.4, 77.0, 79.7, 82.5, 85.4, 88.5, 91.5,
    94.8, 97.4, 100.0, 103.5, 107.2, 110.9, 114.8, 118.8, 123.0, 127.3,
    131.8, 136.5, 141.3, 146.2, 151.4, 156.7, 159.8, 162.2, 165.5, 167.9,
    171.3, 173.8, 177.3, 179.9, 183.5, 186.2, 189.9, 192.8, 196.6, 199.5,
    203.5, 206.5, 210.7, 218.1, 225.7, 229.1, 233.6, 241.8, 250.3, 254.1,
)

# Standard 104 DCS codes used by Quansheng EEPROMs
_QS_DCS_CODES: tuple[int, ...] = (
    23, 25, 26, 31, 32, 36, 43, 47, 51, 53, 54, 65, 71, 72, 73, 74,
    114, 115, 116, 122, 125, 131, 132, 134, 143, 145, 152, 155, 156, 162, 165, 172,
    174, 205, 212, 223, 225, 226, 243, 244, 245, 246, 251, 252, 255, 261, 263, 265,
    266, 271, 274, 306, 311, 315, 325, 331, 332, 343, 346, 351, 356, 364, 365, 371,
    411, 412, 413, 423, 431, 432, 445, 446, 452, 454, 455, 462, 464, 465, 466, 503,
    506, 516, 523, 526, 532, 546, 565, 606, 612, 624, 627, 631, 632, 654, 662, 664,
    703, 712, 723, 731, 732, 734, 743, 754,
)

_QS_STEPS_HZ: tuple[int, ...] = (
    2_500, 5_000, 6_250, 10_000, 12_500, 25_000, 8_330,
    10, 50, 100, 500, 1_000, 5_000, 15_000, 20_000, 50_000, 100_000, 500_000, 1_000_000,
)

_QS_CH_START = 0x0000
_QS_ATTR_START = 0x0D60
_QS_NAME_START = 0x0F50
_QS_CH_COUNT = 200
_QS_MIN_EEPROM_SIZE = _QS_NAME_START + _QS_CH_COUNT * 16  # 0x1BD0 (7120 B)


# ---------------------------------------------------------------------------
# Tone String Helpers (used by Spreadsheet UI & JSON codec)
# ---------------------------------------------------------------------------

def format_tone_string(raw_word: int) -> str:
    """Format a 16-bit ChannelRecord subaudible word as '', '88.5', 'D023N', or 'D023I'."""
    kind, val, inv = decode_subaudible(raw_word)
    if kind == "ctcss":
        return f"{val:.1f}"
    if kind == "dcs":
        return f"D{int(val):03d}{'I' if inv else 'N'}"
    return ""


def parse_tone_string(text: str) -> int:
    """Parse '', 'None', '88.5', '88.5 Hz', 'D023N', 'D023I', or '023I' into a 16-bit subaudible word."""
    s = text.strip().upper().replace("HZ", "").strip()
    if not s or s in ("NONE", "OFF", "-", "0", "0.0"):
        return 0
    if s.startswith("D") or s.endswith(("N", "I")):
        inv = s.endswith("I")
        digits = s.lstrip("D").rstrip("NI").strip()
        try:
            code = int(digits, 10)
            if code > 0:
                return encode_dcs(code, inverted=inv)
        except ValueError:
            return 0
    try:
        hz = float(s)
        if 50.0 <= hz <= 300.0:
            return encode_ctcss(hz)
    except ValueError:
        pass
    return 0


# ---------------------------------------------------------------------------
# Quansheng Stock / F4HWN / Egzumer / DeltaFW EEPROM Importer & Exporter
# ---------------------------------------------------------------------------

def _qs_decode_subaudible(ttype: int, code: int) -> int:
    if ttype == 1 and 0 <= code < len(_QS_CTCSS_TONES):
        return encode_ctcss(_QS_CTCSS_TONES[code])
    if ttype == 2 and 0 <= code < len(_QS_DCS_CODES):
        return encode_dcs(_QS_DCS_CODES[code], inverted=False)
    if ttype == 3 and 0 <= code < len(_QS_DCS_CODES):
        return encode_dcs(_QS_DCS_CODES[code], inverted=True)
    return 0


def _qs_encode_subaudible(raw_word: int) -> tuple[int, int]:
    kind, val, inv = decode_subaudible(raw_word)
    if kind == "ctcss":
        idx = min(range(len(_QS_CTCSS_TONES)), key=lambda i: abs(_QS_CTCSS_TONES[i] - float(val)))
        return (1, idx)
    if kind == "dcs":
        code = int(val)
        idx = min(range(len(_QS_DCS_CODES)), key=lambda i: abs(_QS_DCS_CODES[i] - code))
        return (3 if inv else 2, idx)
    return (0, 0)


def import_quansheng_eeprom(data: bytes) -> list[ChannelEntry]:
    """Import channels from a Quansheng Stock / F4HWN / Egzumer / DeltaFW 24C64 EEPROM dump."""
    if len(data) < _QS_MIN_EEPROM_SIZE:
        raise ValueError(
            f"File is too small for a Quansheng EEPROM dump ({len(data)} B < {_QS_MIN_EEPROM_SIZE} B)"
        )
    channels: list[ChannelEntry] = []
    for i in range(_QS_CH_COUNT):
        ch_off = _QS_CH_START + i * 16
        raw_freq, raw_offset, rx_code, tx_code, tone_flags, mode_flags, extra_flags, _dtmf, step_idx, _scram = (
            struct.unpack_from("<IIBBBBBBBB", data, ch_off)
        )
        if raw_freq in (0, 0xFFFFFFFF):
            continue
        rx_hz = raw_freq * 10
        if not (18_000_000 <= rx_hz <= 1_300_000_000):
            continue
        off_hz = raw_offset * 10
        offset_dir = mode_flags & 0x0F
        mod_raw = (mode_flags >> 4) & 0x0F
        if offset_dir == 1:
            tx_hz = rx_hz + off_hz
        elif offset_dir == 2:
            tx_hz = max(18_000_000, rx_hz - off_hz)
        else:
            tx_hz = rx_hz

        mod = {0: MOD_FM, 1: MOD_AM, 2: MOD_USB}.get(mod_raw, MOD_FM)
        narrow = bool((extra_flags >> 1) & 0x01)
        bw_hz = 12_500 if narrow else 25_000

        pwr_idx = (extra_flags >> 2) & 0x07
        power_mw = 5000 if pwr_idx >= 7 else (2000 if pwr_idx >= 5 else 1000)

        flags = 0
        if not narrow:
            flags |= FLAG_WIDE_FILTER
        if extra_flags & 0x01:
            flags |= FLAG_REVERSE
        if extra_flags & 0x10:
            flags |= FLAG_BUSY_LOCKOUT
        if extra_flags & 0x40:
            flags |= FLAG_TX_INHIBIT

        rx_sub = _qs_decode_subaudible(tone_flags & 0x0F, rx_code)
        tx_sub = _qs_decode_subaudible((tone_flags >> 4) & 0x0F, tx_code)
        step_hz = _QS_STEPS_HZ[step_idx] if step_idx < len(_QS_STEPS_HZ) else 12_500

        name_raw = data[_QS_NAME_START + i * 16 : _QS_NAME_START + (i + 1) * 16]
        name = name_raw.split(b"\x00", 1)[0].replace(b"\xff", b"").decode("ascii", errors="ignore").strip()

        channels.append(
            ChannelEntry(
                location=i,
                name=name or f"CH-{i + 1:03d}",
                rx_hz=rx_hz,
                tx_hz=tx_hz,
                step_hz=step_hz,
                bandwidth_hz=bw_hz,
                modulation=mod,
                squelch_level=4,
                rx_subaudible=rx_sub,
                tx_subaudible=tx_sub,
                flags=flags,
                power_mw=power_mw,
            )
        )
    return channels


def export_quansheng_eeprom(channels: list[ChannelEntry]) -> bytes:
    """Export up to 200 channels into a standard Quansheng 8 KiB (24C64) EEPROM image."""
    buf = bytearray(b"\xff" * 8192)
    for idx, ch in enumerate(channels[:_QS_CH_COUNT]):
        raw_freq = max(0, ch.rx_hz // 10)
        if ch.tx_hz > ch.rx_hz:
            off_dir = 1
            raw_off = (ch.tx_hz - ch.rx_hz) // 10
        elif ch.tx_hz < ch.rx_hz and ch.tx_hz > 0:
            off_dir = 2
            raw_off = (ch.rx_hz - ch.tx_hz) // 10
        else:
            off_dir = 0
            raw_off = 0

        rx_typ, rx_code = _qs_encode_subaudible(ch.rx_subaudible)
        tx_typ, tx_code = _qs_encode_subaudible(ch.tx_subaudible)
        tone_flags = (rx_typ & 0x0F) | ((tx_typ & 0x0F) << 4)

        qs_mod = {MOD_FM: 0, MOD_AM: 1, MOD_USB: 2}.get(ch.modulation, 0)
        mode_flags = (off_dir & 0x0F) | ((qs_mod & 0x0F) << 4)

        narrow = ch.bandwidth_hz <= 15_000
        pwr_idx = 7 if ch.power_mw >= 4000 else (6 if ch.power_mw >= 2000 else 5)
        extra_flags = (
            (0x01 if (ch.flags & FLAG_REVERSE) else 0)
            | (0x02 if narrow else 0)
            | ((pwr_idx & 0x07) << 2)
            | (0x10 if (ch.flags & FLAG_BUSY_LOCKOUT) else 0)
            | (0x40 if (ch.flags & FLAG_TX_INHIBIT) else 0)
        )
        step_idx = min(range(len(_QS_STEPS_HZ)), key=lambda s: abs(_QS_STEPS_HZ[s] - ch.step_hz))

        struct.pack_into(
            "<IIBBBBBBBB",
            buf,
            _QS_CH_START + idx * 16,
            raw_freq,
            raw_off,
            rx_code,
            tx_code,
            tone_flags,
            mode_flags,
            extra_flags,
            0,
            step_idx,
            0,
        )
        buf[_QS_ATTR_START + idx] = 0x00
        nm = ch.name.encode("ascii", errors="ignore")[:16].ljust(16, b"\x00")
        buf[_QS_NAME_START + idx * 16 : _QS_NAME_START + (idx + 1) * 16] = nm
    return bytes(buf)


# ---------------------------------------------------------------------------
# Farad Codeplug JSON Importer & Exporter (All 11 Modes + Full Fidelity)
# ---------------------------------------------------------------------------

def export_codeplug_json(channels: list[ChannelEntry]) -> bytes:
    items = []
    for idx, ch in enumerate(channels):
        items.append({
            "index": idx + 1,
            "name": ch.name,
            "rx_hz": ch.rx_hz,
            "tx_hz": ch.tx_hz,
            "mode": ID_TO_MODE.get(ch.modulation, "FM"),
            "bandwidth_hz": ch.bandwidth_hz,
            "step_hz": ch.step_hz,
            "power_mw": ch.power_mw,
            "squelch": ch.squelch_level,
            "rx_tone": format_tone_string(ch.rx_subaudible),
            "tx_tone": format_tone_string(ch.tx_subaudible),
            "zone_mask": ch.zone_mask,
            "skip": bool(ch.flags & FLAG_SCAN_SKIP),
            "busy_lock": bool(ch.flags & FLAG_BUSY_LOCKOUT),
            "tx_lock": bool(ch.flags & FLAG_TX_INHIBIT),
        })
    doc = {"schema": "farad-memories/1", "channels": items}
    return (json.dumps(doc, indent=2) + "\n").encode("utf-8")


def import_codeplug_json(data: bytes) -> list[ChannelEntry]:
    doc = json.loads(data.decode("utf-8"))
    raw_list = doc.get("channels", doc) if isinstance(doc, dict) else doc
    if not isinstance(raw_list, list):
        raise ValueError("Invalid JSON codeplug: expected a list of channels")
    out: list[ChannelEntry] = []
    for idx, row in enumerate(raw_list):
        if not isinstance(row, dict):
            continue
        rx_hz = int(row.get("rx_hz") or round(float(row.get("rx_mhz", 0)) * 1_000_000))
        if rx_hz <= 0:
            continue
        tx_hz = int(row.get("tx_hz") or rx_hz)
        mode_s = str(row.get("mode", "FM")).upper()
        bw_hz = int(row.get("bandwidth_hz") or (12_500 if mode_s == "NFM" else 25_000))
        mod = MODE_TO_ID.get("FM" if mode_s == "NFM" else mode_s, MOD_FM)
        flags = FLAG_WIDE_FILTER if bw_hz >= 20_000 else 0
        if row.get("skip"):
            flags |= FLAG_SCAN_SKIP
        if row.get("busy_lock"):
            flags |= FLAG_BUSY_LOCKOUT
        if row.get("tx_lock"):
            flags |= FLAG_TX_INHIBIT
        out.append(
            ChannelEntry(
                location=idx,
                name=str(row.get("name", f"CH-{idx + 1:03d}"))[:16],
                rx_hz=rx_hz,
                tx_hz=tx_hz,
                step_hz=int(row.get("step_hz") or 12_500),
                bandwidth_hz=bw_hz,
                modulation=mod,
                squelch_level=int(row.get("squelch") if row.get("squelch") is not None else 4),
                rx_subaudible=parse_tone_string(str(row.get("rx_tone", ""))),
                tx_subaudible=parse_tone_string(str(row.get("tx_tone", ""))),
                zone_mask=int(row.get("zone_mask") or 1),
                flags=flags,
                power_mw=int(row.get("power_mw") or 5000),
            )
        )
    return out


# ---------------------------------------------------------------------------
# Pluggable Memory Format Registry (Built-ins + Third-Party Plugins)
# ---------------------------------------------------------------------------

@dataclasses.dataclass(frozen=True)
class MemoryFormatSpec:
    id: str
    name: str
    extensions: tuple[str, ...]
    description: str = ""
    importer: Callable[[bytes], list[ChannelEntry]] | None = None
    exporter: Callable[[list[ChannelEntry]], bytes] | None = None
    owner: str = "core"


class MemoryFormatRegistry:
    """Thread-safe registry for codeplug / memory bank import & export formats."""

    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._formats: dict[str, MemoryFormatSpec] = {}
        self._listeners: list[Callable[[], None]] = []

    def register(self, spec: MemoryFormatSpec) -> None:
        with self._lock:
            self._formats[spec.id] = spec
            cbs = list(self._listeners)
        for cb in cbs:
            cb()

    def unregister_by_owner(self, owner: str) -> None:
        with self._lock:
            removed = [k for k, v in self._formats.items() if v.owner == owner]
            for k in removed:
                del self._formats[k]
            cbs = list(self._listeners) if removed else []
        for cb in cbs:
            cb()

    def get(self, fmt_id: str) -> MemoryFormatSpec | None:
        with self._lock:
            return self._formats.get(fmt_id)

    def all(self) -> list[MemoryFormatSpec]:
        with self._lock:
            return list(self._formats.values())

    def importers(self) -> list[MemoryFormatSpec]:
        return [f for f in self.all() if f.importer is not None]

    def exporters(self) -> list[MemoryFormatSpec]:
        return [f for f in self.all() if f.exporter is not None]

    def on_change(self, cb: Callable[[], None]) -> None:
        with self._lock:
            self._listeners.append(cb)


def register_builtin_memory_formats(registry: MemoryFormatRegistry) -> None:
    """Populate the registry with Farad, CHIRP, Quansheng EEPROM, and JSON codecs."""
    registry.register(
        MemoryFormatSpec(
            id="farad-ch",
            name="Farad Channels (.ch)",
            extensions=(".ch",),
            description="Farad radio channels file",
            importer=decode_channels_table,
            exporter=encode_channels_table,
        )
    )
    registry.register(
        MemoryFormatSpec(
            id="chirp-csv",
            name="CHIRP / RepeaterBook CSV (.csv)",
            extensions=(".csv",),
            description="Standard CHIRP CSV channel list",
            importer=lambda raw: import_chirp_csv(raw.decode("utf-8", errors="replace")).channels,
            exporter=lambda chs: export_chirp_csv(encode_channels_table(chs)).encode("utf-8"),
        )
    )
    registry.register(
        MemoryFormatSpec(
            id="quansheng-eeprom",
            name="Quansheng / F4HWN / Egzumer / DeltaFW EEPROM (.bin, .img)",
            extensions=(".bin", ".img", ".raw"),
            description="Standard 24C64 Quansheng UV-K5/K1 firmware EEPROM image",
            importer=import_quansheng_eeprom,
            exporter=export_quansheng_eeprom,
        )
    )
    registry.register(
        MemoryFormatSpec(
            id="farad-json",
            name="Farad Codeplug JSON (.json)",
            extensions=(".json",),
            description="Human-readable JSON channel list preserving all 11 modulation modes",
            importer=import_codeplug_json,
            exporter=export_codeplug_json,
        )
    )


# ---------------------------------------------------------------------------
# Built-in Regional & Service Channel Presets (Antenna-inspired)
# ---------------------------------------------------------------------------

def _ch(
    name: str,
    rx_mhz: float,
    *,
    tx_mhz: float | None = None,
    mode: str = "FM",
    bw_hz: int = 12_500,
    step_hz: int = 12_500,
    power_mw: int = 5000,
    tx_tone: str = "",
    rx_only: bool = False,
) -> ChannelEntry:
    rx_hz = int(round(rx_mhz * 1_000_000))
    tx_hz = rx_hz if tx_mhz is None else int(round(tx_mhz * 1_000_000))
    flags = (FLAG_WIDE_FILTER if bw_hz >= 20_000 else 0) | (FLAG_TX_INHIBIT if rx_only else 0)
    return ChannelEntry(
        location=0,
        name=name[:16],
        rx_hz=rx_hz,
        tx_hz=tx_hz,
        step_hz=step_hz,
        bandwidth_hz=bw_hz,
        modulation=MODE_TO_ID.get(mode.upper(), MOD_FM),
        squelch_level=4,
        tx_subaudible=parse_tone_string(tx_tone),
        flags=flags,
        power_mw=power_mw,
    )


def build_preset_channels(preset_id: str) -> list[ChannelEntry]:
    """Return a fresh list of `ChannelEntry` objects for a named regional/service preset."""
    if preset_id == "pmr446":
        return [
            _ch(f"PMR {i + 1}", 446.00625 + i * 0.0125, mode="FM", bw_hz=12_500, step_hz=12_500, power_mw=500)
            for i in range(16)
        ]
    if preset_id == "frs_gmrs":
        freqs = [
            (462.5625, "FRS 1", 500), (462.5875, "FRS 2", 500), (462.6125, "FRS 3", 500),
            (462.6375, "FRS 4", 500), (462.6625, "FRS 5", 500), (462.6875, "FRS 6", 500),
            (462.7125, "FRS 7", 500), (467.5625, "FRS 8", 500), (467.5875, "FRS 9", 500),
            (467.6125, "FRS 10", 500), (467.6375, "FRS 11", 500), (467.6625, "FRS 12", 500),
            (467.6875, "FRS 13", 500), (467.7125, "FRS 14", 500), (462.5500, "GMRS 15", 5000),
            (462.5750, "GMRS 16", 5000), (462.6000, "GMRS 17", 5000), (462.6250, "GMRS 18", 5000),
            (462.6500, "GMRS 19", 5000), (462.6750, "GMRS 20", 5000), (462.7000, "GMRS 21", 5000),
            (462.7250, "GMRS 22", 5000),
        ]
        return [_ch(nm, f, mode="FM", bw_hz=(25_000 if pwr >= 5000 else 12_500), power_mw=pwr) for f, nm, pwr in freqs]
    if preset_id == "marine":
        return [
            _ch("Marine Ch 01", 156.050, tx_mhz=160.650, bw_hz=25_000, step_hz=25_000),
            _ch("Marine Ch 06", 156.300, bw_hz=25_000, step_hz=25_000),
            _ch("Marine Ch 09", 156.450, bw_hz=25_000, step_hz=25_000),
            _ch("Marine Ch 13", 156.650, bw_hz=25_000, step_hz=25_000, power_mw=1000),
            _ch("Marine Ch 16", 156.800, bw_hz=25_000, step_hz=25_000),
            _ch("Marine Ch 68", 156.425, bw_hz=25_000, step_hz=25_000),
            _ch("Marine Ch 69", 156.475, bw_hz=25_000, step_hz=25_000),
            _ch("Marine Ch 72", 156.625, bw_hz=25_000, step_hz=25_000),
        ]
    if preset_id == "noaa":
        return [
            _ch(f"NOAA {i + 1}", f, bw_hz=25_000, step_hz=25_000, rx_only=True)
            for i, f in enumerate((162.550, 162.400, 162.475, 162.425, 162.450, 162.500, 162.525))
        ]
    if preset_id == "amateur":
        return [
            _ch("2m Call (US)", 146.520, bw_hz=25_000, step_hz=5_000),
            _ch("2m Call (EU)", 145.500, bw_hz=12_500, step_hz=12_500),
            _ch("70cm Call (EU)", 433.500, bw_hz=12_500, step_hz=12_500),
            _ch("70cm Call (US)", 446.000, bw_hz=25_000, step_hz=25_000),
            _ch("ISS Voice", 145.800, bw_hz=25_000, step_hz=5_000, rx_only=True),
            _ch("APRS (EU)", 144.800, mode="PKT", bw_hz=12_500, step_hz=12_500),
            _ch("APRS (US)", 144.390, mode="PKT", bw_hz=25_000, step_hz=5_000),
        ]
    if preset_id == "airband_cb":
        return [
            _ch("Airband Guard", 121.500, mode="AM", bw_hz=12_500, step_hz=25_000, rx_only=True),
            _ch("Airband ATIS", 127.850, mode="AM", bw_hz=12_500, step_hz=25_000, rx_only=True),
            _ch("CB Ch 09 Emg", 27.065, mode="AM", bw_hz=12_500, step_hz=5_000, rx_only=True),
            _ch("CB Ch 19 Hwy", 27.185, mode="AM", bw_hz=12_500, step_hz=5_000, rx_only=True),
        ]
    return []


MEMORY_PRESETS: tuple[tuple[str, str, str], ...] = (
    ("pmr446", "PMR446 (EU)", "16 license-free UHF channels"),
    ("frs_gmrs", "FRS / GMRS (US)", "22 channels"),
    ("amateur", "Amateur 2m / 70cm", "Calling, ISS Voice & APRS"),
    ("marine", "Marine VHF", "8 international maritime channels"),
    ("noaa", "NOAA Weather", "7 weather broadcast channels (RX)"),
    ("airband_cb", "Airband & CB", "AM Guard, ATIS & CB Ch 9/19"),
)


# ---------------------------------------------------------------------------
# Band Plans (`/user/bandplans.bnd`), Zones (`/user/zones.zn`), FM (`/user/fm_radio.fm`)
# Matching `src/abi/src/tables.rs` & `src/kernel/src/store.rs` byte-for-byte.
# ---------------------------------------------------------------------------

_HDR_KERNEL = struct.Struct("<4sBBHHHI")
_BNDP_STRUCT = struct.Struct("<IIIhHHHBBBB8s")  # 32 B
_ZONE_STRUCT = struct.Struct("<HHHHHHBB16sH")   # 32 B
_FMBC_STRUCT = struct.Struct("<IHBb8s")         # 16 B

BP_FLAG_OCCUPIED = 1 << 0
BP_FLAG_TX_ALLOWED = 1 << 1
BP_FLAG_AUTO_MOD = 1 << 2
BP_FLAG_AUTO_STEP = 1 << 3
BP_FLAG_AUTO_OFFSET = 1 << 4
BP_FLAG_UHF_PATH = 1 << 5
BP_FLAG_AMATEUR = 1 << 6
BP_FLAG_LICENSE_FREE = 1 << 7
BP_FLAG_AIRBAND = 1 << 8
BP_FLAG_MARINE = 1 << 9


def _pack_kernel_table(ident: bytes, stride_shift: int, records: list[bytes]) -> bytes:
    cnt = min(len(records), 0xFFFF)
    prefix = struct.pack("<4sBBHHH", ident, 1, stride_shift, 0, cnt, cnt)
    crc = zlib.crc32(prefix) & 0xFFFFFFFF
    return prefix + struct.pack("<I", crc) + b"".join(records[:cnt])


@dataclasses.dataclass
class BandPlanEntry:
    name: str
    start_hz: int
    end_hz: int
    last_hz: int = 0
    repeater_offset_khz: int = 0
    max_power_mw: int = 5000
    step_hz: int = 12_500
    flags: int = BP_FLAG_OCCUPIED | BP_FLAG_TX_ALLOWED | BP_FLAG_AUTO_MOD | BP_FLAG_AUTO_STEP
    modulation: int = MOD_FM
    bandwidth: int = 1
    calib_band_index: int = 0
    max_pa_bias: int = 0xA0

    @property
    def tx_allowed(self) -> bool:
        return bool((self.flags & BP_FLAG_TX_ALLOWED) and self.max_power_mw > 0)

    def to_bytes(self) -> bytes:
        fl = self.flags | BP_FLAG_OCCUPIED
        if self.start_hz >= 280_000_000:
            fl |= BP_FLAG_UHF_PATH
        else:
            fl &= ~BP_FLAG_UHF_PATH
        nm = self.name.encode("ascii", errors="ignore")[:8].ljust(8, b"\x00")
        return _BNDP_STRUCT.pack(
            self.start_hz & 0xFFFFFFFF,
            self.end_hz & 0xFFFFFFFF,
            (self.last_hz or self.start_hz) & 0xFFFFFFFF,
            max(-32768, min(32767, int(self.repeater_offset_khz))),
            max(0, min(65535, int(self.max_power_mw))),
            max(1, min(65535, int(self.step_hz // 10))),
            fl & 0xFFFF,
            self.modulation & 0xFF,
            self.bandwidth & 0xFF,
            self.calib_band_index & 0xFF,
            self.max_pa_bias & 0xFF,
            nm,
        )

    @classmethod
    def from_bytes(cls, data: bytes) -> "BandPlanEntry":
        lo, hi, last, off_k, max_mw, step_x10, fl, mod, bw, ci, pa, nm_b = _BNDP_STRUCT.unpack_from(data, 0)
        name = nm_b.split(b"\x00", 1)[0].decode("ascii", errors="ignore").strip()
        return cls(
            name=name,
            start_hz=lo,
            end_hz=hi,
            last_hz=last,
            repeater_offset_khz=off_k,
            max_power_mw=max_mw,
            step_hz=max(100, step_x10 * 10),
            flags=fl,
            modulation=mod,
            bandwidth=bw,
            calib_band_index=ci,
            max_pa_bias=pa,
        )


def encode_bandplans_table(plans: list[BandPlanEntry]) -> bytes:
    return _pack_kernel_table(b"BNDP", 5, [p.to_bytes() for p in plans])


def decode_bandplans_table(raw: bytes) -> list[BandPlanEntry]:
    if len(raw) < 16 or raw[:4] not in (b"BNDP", b"PDNB"):
        raise ValueError("Invalid bandplans.bnd header")
    out: list[BandPlanEntry] = []
    payload = raw[16:]
    for i in range(len(payload) // 32):
        chunk = payload[i * 32 : (i + 1) * 32]
        if not any(chunk):
            continue
        p = BandPlanEntry.from_bytes(chunk)
        if p.start_hz or p.end_hz or p.name:
            out.append(p)
    return out


def _bp(
    name: str,
    start_mhz: float,
    end_mhz: float,
    *,
    tx: bool = True,
    power_mw: int = 5000,
    mode: str = "FM",
    step_hz: int = 12_500,
    offset_khz: int = 0,
    extra_flags: int = 0,
) -> BandPlanEntry:
    fl = BP_FLAG_OCCUPIED | BP_FLAG_AUTO_MOD | BP_FLAG_AUTO_STEP | extra_flags
    if tx:
        fl |= BP_FLAG_TX_ALLOWED
    if offset_khz:
        fl |= BP_FLAG_AUTO_OFFSET
    return BandPlanEntry(
        name=name[:8],
        start_hz=int(round(start_mhz * 1_000_000)),
        end_hz=int(round(end_mhz * 1_000_000)),
        repeater_offset_khz=offset_khz,
        max_power_mw=power_mw if tx else 0,
        step_hz=step_hz,
        flags=fl,
        modulation=MODE_TO_ID.get(mode.upper(), MOD_FM),
    )


def build_bandplan_preset(preset_id: str) -> list[BandPlanEntry]:
    if preset_id == "itu_r1":
        return [
            _bp("Airband", 108.0, 137.0, tx=False, mode="AM", step_hz=8_330, extra_flags=BP_FLAG_AIRBAND),
            _bp("2m Ham", 144.0, 146.0, tx=True, power_mw=5000, mode="FM", step_hz=12_500, offset_khz=-600, extra_flags=BP_FLAG_AMATEUR),
            _bp("Marine", 156.0, 162.025, tx=False, mode="FM", step_hz=25_000, extra_flags=BP_FLAG_MARINE),
            _bp("70cm Ham", 430.0, 440.0, tx=True, power_mw=5000, mode="FM", step_hz=12_500, offset_khz=-7600, extra_flags=BP_FLAG_AMATEUR),
            _bp("PMR446", 446.0, 446.2, tx=True, power_mw=500, mode="FM", step_hz=12_500, extra_flags=BP_FLAG_LICENSE_FREE),
        ]
    if preset_id == "itu_r2":
        return [
            _bp("Airband", 108.0, 137.0, tx=False, mode="AM", step_hz=25_000, extra_flags=BP_FLAG_AIRBAND),
            _bp("2m Ham", 144.0, 148.0, tx=True, power_mw=5000, mode="FM", step_hz=5_000, offset_khz=-600, extra_flags=BP_FLAG_AMATEUR),
            _bp("Marine", 156.0, 162.025, tx=False, mode="FM", step_hz=25_000, extra_flags=BP_FLAG_MARINE),
            _bp("NOAA WX", 162.4, 162.55, tx=False, mode="FM", step_hz=25_000),
            _bp("70cm Ham", 420.0, 450.0, tx=True, power_mw=5000, mode="FM", step_hz=25_000, offset_khz=5000, extra_flags=BP_FLAG_AMATEUR),
            _bp("GMRS/FRS", 462.55, 467.725, tx=True, power_mw=2000, mode="FM", step_hz=12_500, extra_flags=BP_FLAG_LICENSE_FREE),
        ]
    if preset_id == "itu_r3":
        return [
            _bp("Airband", 108.0, 137.0, tx=False, mode="AM", step_hz=25_000, extra_flags=BP_FLAG_AIRBAND),
            _bp("2m Ham", 144.0, 148.0, tx=True, power_mw=5000, mode="FM", step_hz=10_000, offset_khz=-600, extra_flags=BP_FLAG_AMATEUR),
            _bp("70cm Ham", 430.0, 440.0, tx=True, power_mw=5000, mode="FM", step_hz=12_500, offset_khz=-5000, extra_flags=BP_FLAG_AMATEUR),
            _bp("UHF CB", 476.425, 477.4125, tx=True, power_mw=5000, mode="FM", step_hz=12_500, extra_flags=BP_FLAG_LICENSE_FREE),
        ]
    return []


BANDPLAN_PRESETS: tuple[tuple[str, str, str], ...] = (
    ("itu_r1", "ITU Region 1 (Europe / UK)", "Airband, 2m, Marine, 70cm & PMR446"),
    ("itu_r2", "ITU Region 2 (Americas / US)", "Airband, 2m, NOAA, 70cm & GMRS/FRS"),
    ("itu_r3", "ITU Region 3 (Asia-Pacific)", "Airband, 2m, 70cm & UHF CB"),
)


@dataclasses.dataclass
class ZoneEntry:
    zone_id: int
    name: str
    flags: int = 0x0003  # OCCUPIED | SCAN_INCLUDED
    home_uid: int = 0
    dwell_100ms: int = 20

    def to_bytes(self) -> bytes:
        nm = self.name.encode("ascii", errors="ignore")[:16].ljust(16, b"\x00")
        body = _ZONE_STRUCT.pack(
            self.zone_id & 0xFFFF,
            (self.flags | 1) & 0xFFFF,
            self.home_uid & 0xFFFF,
            0xFFFF,
            0xFFFF,
            0xFFFF,
            0,
            max(1, min(255, int(self.dwell_100ms))),
            nm,
            0,
        )
        return body[:30] + struct.pack("<H", crc16_ccitt(body[:30]))

    @classmethod
    def from_bytes(cls, data: bytes) -> "ZoneEntry":
        zid, zfl, home, _p1, _p2, _lh, _res, dwell, nm_b, _crc = _ZONE_STRUCT.unpack_from(data, 0)
        return cls(
            zone_id=zid,
            name=nm_b.split(b"\x00", 1)[0].decode("ascii", errors="ignore").strip(),
            flags=zfl,
            home_uid=home,
            dwell_100ms=dwell,
        )


def encode_zones_table(zones: list[ZoneEntry]) -> bytes:
    return _pack_kernel_table(b"ZONE", 5, [z.to_bytes() for z in zones])


def decode_zones_table(raw: bytes) -> list[ZoneEntry]:
    if len(raw) < 16 or raw[:4] not in (b"ZONE", b"ENOZ"):
        raise ValueError("Invalid zones.zn header")
    out: list[ZoneEntry] = []
    payload = raw[16:]
    for i in range(len(payload) // 32):
        chunk = payload[i * 32 : (i + 1) * 32]
        if not any(chunk):
            continue
        z = ZoneEntry.from_bytes(chunk)
        if (z.flags & 1) or z.name:
            out.append(z)
    return out


@dataclasses.dataclass
class FmPresetEntry:
    name: str
    freq_khz: int
    rds_pi: int = 0
    flags: int = 1  # OCCUPIED
    last_rssi_dbm: int = -128

    def to_bytes(self) -> bytes:
        nm = self.name.encode("ascii", errors="ignore")[:8].ljust(8, b"\x00")
        return _FMBC_STRUCT.pack(
            self.freq_khz & 0xFFFFFFFF,
            self.rds_pi & 0xFFFF,
            (self.flags | 1) & 0xFF,
            max(-128, min(127, int(self.last_rssi_dbm))),
            nm,
        )

    @classmethod
    def from_bytes(cls, data: bytes) -> "FmPresetEntry":
        khz, rds, fl, rssi, nm_b = _FMBC_STRUCT.unpack_from(data, 0)
        return cls(
            name=nm_b.split(b"\x00", 1)[0].decode("ascii", errors="ignore").strip(),
            freq_khz=khz,
            rds_pi=rds,
            flags=fl,
            last_rssi_dbm=rssi,
        )


def encode_fm_table(stations: list[FmPresetEntry]) -> bytes:
    return _pack_kernel_table(b"FMBC", 4, [s.to_bytes() for s in stations])


def decode_fm_table(raw: bytes) -> list[FmPresetEntry]:
    if len(raw) < 16 or raw[:4] not in (b"FMBC", b"CBMF"):
        raise ValueError("Invalid fm_radio.fm header")
    out: list[FmPresetEntry] = []
    payload = raw[16:]
    for i in range(len(payload) // 16):
        chunk = payload[i * 16 : (i + 1) * 16]
        if not any(chunk):
            continue
        s = FmPresetEntry.from_bytes(chunk)
        if s.freq_khz or (s.flags & 1):
            out.append(s)
    return out
