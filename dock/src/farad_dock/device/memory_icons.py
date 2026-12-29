"""Unified Memory Icon & Farad `.icn` (`ICN1`) Symbol Engine for Farad Dock.

Pure-Python (zero GTK hard dependency) single source of truth for icons across
Channels, Zones, Groups/Contacts, Band Plans, Scanner Hits, and FM Presets.

Binary parity with on-radio firmware (`packages/core/channels/src/shared.rs`):
  • `ChannelRecord.user_tag` (8 B):
      - `b"ICO\\x01" + [builtin_id (0..15), fav_flags, 0, 0]`
      - `b"KIT\\x01" + [farad_kit_id (0..191), fav_flags, 0, 0]`
  • `ZoneRecord` byte `0x0C` (`icon_id: u8`):
      - `0` = default folder icon
      - `1..=16` = built-in channel/zone symbol (`icon_id - 1`)
      - `17..=208` = `/sys/icons/farad_kit.icn` symbol (`icon_id - 17`)
  • `ICN1` binary icon pack (`.icn`, 16 B header + `count * stride` bytes)
"""

from __future__ import annotations

import dataclasses
import struct
import zlib
from functools import lru_cache
from pathlib import Path
from typing import Any

from .. import REPO_ROOT
from .chirp import (
    FLAG_FAVORITE,
    FLAG_TX_INHIBIT,
    ChannelEntry,
)

ICN_MAGIC = b"ICN1"
USER_TAG_ICO = b"ICO\x01"
USER_TAG_KIT = b"KIT\x01"
FAV_FLAG_STAR = 1 << 0

# Exact bit-for-bit mirror of `CUSTOM_ICONS` in `packages/core/channels/src/shared.rs` (16 × 8×8 1-bpp)
BUILTIN_CHANNEL_ICONS: tuple[bytes, ...] = (
    bytes([0x08, 0x08, 0x2A, 0x1C, 0x7F, 0x1C, 0x2A, 0x08]),  # 0: Auto
    bytes([0x18, 0x3C, 0x18, 0x24, 0x42, 0x7E, 0x24, 0x42]),  # 1: Tower / Repeater
    bytes([0x10, 0x10, 0x38, 0x7C, 0xFE, 0x10, 0x38, 0x00]),  # 2: Airband
    bytes([0x18, 0x24, 0x18, 0x7E, 0x18, 0x5A, 0x3C, 0x18]),  # 3: Marine
    bytes([0x18, 0x18, 0x7E, 0xFF, 0xFF, 0x7E, 0x18, 0x18]),  # 4: Rescue / Emergency
    bytes([0x10, 0x10, 0x38, 0xFE, 0x7C, 0x38, 0x6C, 0x44]),  # 5: Star / Favorite
    bytes([0x04, 0x04, 0x3C, 0x24, 0x3C, 0x3C, 0x24, 0x3C]),  # 6: Handy / PMR / LPD / FRS
    bytes([0x00, 0x1C, 0x3E, 0x7F, 0xFF, 0x7E, 0x00, 0x2A]),  # 7: Weather
    bytes([0x00, 0x42, 0x99, 0x24, 0x24, 0x99, 0x42, 0x00]),  # 8: Simplex
    bytes([0x00, 0x3C, 0x42, 0xFF, 0xFF, 0x5A, 0x24, 0x00]),  # 9: Mobile
    bytes([0x08, 0x14, 0x22, 0x2A, 0x49, 0x55, 0x80, 0xFF]),  # 10: Summit / SOTA
    bytes([0x10, 0x38, 0x7C, 0xFE, 0x44, 0x54, 0x54, 0x7C]),  # 11: Base Station
    bytes([0xC3, 0xE7, 0x3C, 0x18, 0x18, 0x3C, 0xE7, 0xC3]),  # 12: Satellite
    bytes([0x0C, 0x18, 0x30, 0x7E, 0x0C, 0x18, 0x30, 0x20]),  # 13: Beacon / Packet
    bytes([0x3C, 0x42, 0x42, 0xFF, 0xE7, 0xE7, 0xFF, 0xFF]),  # 14: RX-Only / Lock
    bytes([0x18, 0x3C, 0x3C, 0x3C, 0x7E, 0xFF, 0x00, 0x18]),  # 15: Alert
)

BUILTIN_CHANNEL_ICON_NAMES: tuple[str, ...] = (
    "Auto", "Tower", "Airband", "Marine", "Rescue", "Star", "Handy", "Weather",
    "Simplex", "Mobile", "Summit", "Base", "Sat", "Beacon", "Lock", "Alert",
)

# GNOME HIG symbolic icons for each memory bank (index matches RADIO_TABLES)
BANK_SYMBOLIC_ICONS: tuple[tuple[str, str], ...] = (
    ("Channels", "network-wireless-symbolic"),
    ("Zones", "folder-symbolic"),
    ("Groups", "system-users-symbolic"),
    ("Bands", "radio-symbolic"),
    ("Hits", "find-location-symbolic"),
    ("FM", "audio-speakers-symbolic"),
)

# Semantic GNOME symbolic icons for ContactRecord.kind (0..5)
CONTACT_KIND_ICONS: tuple[str, ...] = (
    "avatar-default-symbolic",     # 0: Endpoint
    "system-users-symbolic",       # 1: Group
    "mail-unread-symbolic",        # 2: Topic
    "network-transmit-symbolic",   # 3: Relay
    "preferences-system-symbolic", # 4: Service
    "audio-volume-high-symbolic",  # 5: AllCall
)


@dataclasses.dataclass(frozen=True)
class MemoryIconRef:
    """Unified icon reference across channels, zones, groups, and banks."""

    kind: str = "auto"  # "auto" | "builtin" | "kit" | "icn"
    index: int = 0
    pack_path: str = ""

    def label(self) -> str:
        if self.kind == "auto":
            return "Auto"
        if self.kind == "builtin":
            return BUILTIN_CHANNEL_ICON_NAMES[self.index % len(BUILTIN_CHANNEL_ICON_NAMES)]
        if self.kind == "kit":
            return f"Kit #{self.index + 1}"
        if self.kind == "icn":
            stem = Path(self.pack_path).stem if self.pack_path else "Custom"
            return f"{stem} #{self.index + 1}"
        return "Auto"


# ── Farad `ICN1` Binary Pack Codec ───────────────────────────────────────────

def parse_icn_pack_bytes(raw: bytes) -> tuple[int, int, list[bytes]]:
    """Decode a Farad `ICN1` binary icon pack into `(width, height, [glyph_bytes, ...])`."""
    if len(raw) < 16 or raw[:4] != ICN_MAGIC:
        raise ValueError(f"Invalid ICN1 header ({raw[:4]!r})")
    count, w, h, stride = struct.unpack_from("<HBBH", raw, 6)
    if w == 0 or h == 0 or stride == 0:
        raise ValueError(f"Invalid ICN1 geometry {w}x{h} stride={stride}")
    glyphs: list[bytes] = []
    pos = 16
    for _ in range(count):
        if pos + stride > len(raw):
            break
        glyphs.append(raw[pos : pos + stride])
        pos += stride
    return w, h, glyphs


def encode_icn_pack_bytes(width: int, height: int, glyphs: list[bytes]) -> bytes:
    """Encode a list of 1-bpp glyph bitmaps into a valid Farad `ICN1` pack."""
    stride = ((width + 7) // 8) * height
    payload = bytearray()
    for g in glyphs:
        payload.extend(g[:stride].ljust(stride, b"\x00"))
    crc = zlib.crc32(payload) & 0xFFFFFFFF
    hdr = struct.pack("<4sHHBBHI", ICN_MAGIC, 1, len(glyphs), width, height, stride, crc)
    return hdr + bytes(payload)


@lru_cache(maxsize=8)
def load_icn_pack_cached(path_str: str) -> tuple[int, int, tuple[bytes, ...]]:
    """Load and cache an `.icn` pack from disk."""
    w, h, glyphs = parse_icn_pack_bytes(Path(path_str).read_bytes())
    return w, h, tuple(glyphs)


def default_farad_kit_path() -> Path:
    return REPO_ROOT / "assets" / "media" / "farad_kit.icn"


def load_farad_kit_icons() -> tuple[int, int, tuple[bytes, ...]]:
    """Load the 192-symbol Farad `farad_kit.icn` icon pack (graceful fallback if missing)."""
    p = default_farad_kit_path()
    if p.is_file():
        try:
            return load_icn_pack_cached(str(p))
        except Exception:
            pass
    return 8, 8, BUILTIN_CHANNEL_ICONS


# ── Channel & Zone Binary Icon Encoding (Radio Parity) ───────────────────────

def resolve_auto_channel_icon(ch: ChannelEntry) -> int:
    """Exact mirror of `resolve_auto_icon` in `packages/core/channels/src/shared.rs`."""
    f = ch.rx_hz
    if ch.flags & FLAG_TX_INHIBIT:
        return 14
    if ch.tx_hz != 0 and ch.tx_hz != f:
        return 1
    if ch.modulation in (1, 2) and 108_000_000 <= f < 138_000_000:
        return 2
    if 162_400_000 <= f <= 162_550_000:
        return 7
    if 156_000_000 <= f < 163_000_000:
        return 3
    if ch.modulation in (7, 8):
        return 13
    if ch.modulation == 5:
        return 12
    if (446_000_000 <= f < 447_000_000) or (433_075_000 <= f <= 434_775_000) or (462_000_000 <= f < 469_000_000):
        return 6
    return 8


def decode_channel_icon(user_tag: bytes) -> MemoryIconRef:
    """Decode an 8-byte `ChannelEntry.user_tag` into a `MemoryIconRef`."""
    if len(user_tag) >= 6:
        if user_tag[:4] == USER_TAG_KIT:
            return MemoryIconRef(kind="kit", index=int(user_tag[4]))
        if user_tag[:4] == USER_TAG_ICO:
            idx = int(user_tag[4]) & 0x0F
            if idx == 0:
                return MemoryIconRef(kind="auto", index=0)
            return MemoryIconRef(kind="builtin", index=idx)
    return MemoryIconRef(kind="auto", index=0)


def encode_channel_icon(ref: MemoryIconRef, *, favorite: bool = False) -> bytes:
    """Encode a `MemoryIconRef` into an 8-byte `ChannelEntry.user_tag` matching radio firmware."""
    fav = FAV_FLAG_STAR if favorite else 0
    if ref.kind == "kit":
        return USER_TAG_KIT + bytes([ref.index & 0xFF, fav, 0, 0])
    if ref.kind == "builtin":
        return USER_TAG_ICO + bytes([ref.index & 0x0F, fav, 0, 0])
    if ref.kind == "icn":
        # Store as KIT index on-radio (user pushes custom pack to /sys/icons/farad_kit.icn)
        return USER_TAG_KIT + bytes([ref.index & 0xFF, fav, 0, 0])
    if favorite:
        return USER_TAG_ICO + bytes([0, fav, 0, 0])
    return b"\x00" * 8


def decode_zone_icon(icon_id: int) -> MemoryIconRef:
    """Decode `ZoneEntry.icon_id` (`0..=208`) into a `MemoryIconRef`."""
    if icon_id <= 0:
        return MemoryIconRef(kind="auto", index=0)
    if 1 <= icon_id <= len(BUILTIN_CHANNEL_ICONS):
        return MemoryIconRef(kind="builtin", index=icon_id - 1)
    return MemoryIconRef(kind="kit", index=icon_id - 1 - len(BUILTIN_CHANNEL_ICONS))


def encode_zone_icon(ref: MemoryIconRef) -> int:
    """Encode a `MemoryIconRef` into `ZoneEntry.icon_id` (`u8`)."""
    if ref.kind == "builtin":
        return 1 + (ref.index % len(BUILTIN_CHANNEL_ICONS))
    if ref.kind in ("kit", "icn"):
        return min(255, 1 + len(BUILTIN_CHANNEL_ICONS) + max(0, ref.index))
    return 0


def resolve_bitmap_for_ref(
    ref: MemoryIconRef,
    ch: ChannelEntry | None = None,
) -> tuple[int, int, bytes]:
    """Resolve a `MemoryIconRef` into `(width, height, 1bpp_bytes)` for crisp GTK4 rendering."""
    if ref.kind == "icn" and ref.pack_path:
        try:
            w, h, glyphs = load_icn_pack_cached(ref.pack_path)
            if glyphs:
                return w, h, glyphs[ref.index % len(glyphs)]
        except Exception:
            pass
    if ref.kind == "kit":
        w, h, glyphs = load_farad_kit_icons()
        if glyphs:
            return w, h, glyphs[ref.index % len(glyphs)]
    if ref.kind == "builtin":
        return 8, 8, BUILTIN_CHANNEL_ICONS[ref.index % len(BUILTIN_CHANNEL_ICONS)]
    # Auto: resolve from ChannelEntry semantics (or Star if favorite)
    if ch is not None:
        if ch.flags & FLAG_FAVORITE:
            return 8, 8, BUILTIN_CHANNEL_ICONS[5]
        return 8, 8, BUILTIN_CHANNEL_ICONS[resolve_auto_channel_icon(ch)]
    return 8, 8, BUILTIN_CHANNEL_ICONS[0]


def make_mono_icon_widget(
    bitmap: tuple[int, int, bytes],
    *,
    size: int = 18,
    accent: bool = False,
) -> Any:
    """Render any 1-bpp `.icn` or built-in channel/zone glyph crisply in native GTK4 theme ink."""
    import gi

    gi.require_version("Gtk", "4.0")
    from gi.repository import Gtk

    from ..ui.widgets.app_icon import _pixel_is_set

    bw, bh, bits = bitmap
    area = Gtk.DrawingArea(valign=Gtk.Align.CENTER, halign=Gtk.Align.CENTER)
    area.set_content_width(size)
    area.set_content_height(size)
    area.set_size_request(size, size)

    def _draw(widget: Any, cr: Any, w: int, h: int) -> None:
        import cairo

        cr.set_antialias(cairo.ANTIALIAS_NONE)
        cell = max(1, min(w // max(1, bw), h // max(1, bh)))
        x0 = (w - bw * cell) // 2
        y0 = (h - bh * cell) // 2
        rgba = widget.get_color()
        alpha = rgba.alpha * (1.0 if accent else 0.88)
        cr.set_source_rgba(rgba.red, rgba.green, rgba.blue, alpha)
        for yy in range(bh):
            for xx in range(bw):
                if _pixel_is_set(bits, bw, xx, yy):
                    cr.rectangle(x0 + xx * cell, y0 + yy * cell, cell, cell)
        cr.fill()

    area.set_draw_func(_draw)
    return area
