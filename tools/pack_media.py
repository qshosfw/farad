#!/usr/bin/env python3
"""Farad Media & Localization Pack Compiler & Inspector (`.icn`, `.fnt`, `.lng`).

Zero external dependencies (Python stdlib only). Produces fixed-stride power-of-two
binary packs ready to deploy onto KernFS (`/user/icons/*.icn`, `/user/fonts/*.fnt`, `/user/lang/*.lng`).

Usage:
    python3 tools/pack_media.py pack-icons assets/icons/symbols.txt assets/media/symbols.icn
    python3 tools/pack_media.py pack-bdf assets/fonts/Tiny5.bdf assets/media/tiny5.fnt
    python3 tools/pack_media.py pack-lang assets/lang/ja.toml assets/media/lang/ja.lng
    python3 tools/pack_media.py inspect assets/media/lang/ja.lng
"""
from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
import json
import os
import re
import struct
import sys
import time
import tomllib
import unicodedata
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
REPO_ROOT = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402

FILE_ID_ICON_PACK = b"ICN1"
FILE_ID_FONT_PACK = b"FNT1"
FILE_ID_LANG_PACK = b"LNG1"


def fnv1a_32(data: bytes) -> int:
    h = 0x811C9DC5
    for b in data:
        h ^= b
        h = (h * 0x01000193) & 0xFFFFFFFF
    return h


def fnv1a_32_short(data: bytes) -> int:
    return ((fnv1a_32(data) ^ 0x1F) * 0x01000193) & 0xFFFFFFFF


def crc16_ccitt(data: bytes) -> int:
    crc = 0xFFFF
    for b in data:
        crc ^= b << 8
        for _ in range(8):
            if crc & 0x8000:
                crc = ((crc << 1) ^ 0x1021) & 0xFFFF
            else:
                crc = (crc << 1) & 0xFFFF
    return crc


def pack_bits_msb(rows: list[str], width: int) -> bytes:
    """Continuous MSB-first bit-packing (`ceil(width * height / 8)` bytes, zero row-end padding)."""
    out = bytearray()
    cur = 0
    nbits = 0
    for r in rows:
        if len(r) != width:
            raise ValueError(f"row '{r}' has width {len(r)}, expected {width}")
        for ch in r:
            cur = (cur << 1) | (1 if ch == "#" else 0)
            nbits += 1
            if nbits == 8:
                out.append(cur)
                cur = 0
                nbits = 0
    if nbits > 0:
        out.append(cur << (8 - nbits))
    return bytes(out)


def bdf_rows_to_bit_packed(hex_rows: list[str], w: int, h: int) -> bytes:
    """Convert BDF hex rows (`rb` bytes/row) into continuous MSB-first `ceil(w * h / 8)` bytes."""
    if w <= 0 or h <= 0:
        return b""
    rb = (w + 7) // 8
    out = bytearray()
    cur = 0
    nbits = 0
    for hex_row in hex_rows[:h]:
        raw_b = bytes.fromhex(hex_row.ljust(rb * 2, "0")[: rb * 2])
        for gx in range(w):
            bit = (raw_b[gx >> 3] >> (7 - (gx & 7))) & 1
            cur = (cur << 1) | bit
            nbits += 1
            if nbits == 8:
                out.append(cur)
                cur = 0
                nbits = 0
    if nbits > 0:
        out.append(cur << (8 - nbits))
    return bytes(out)


BPE_TOKENS: list[int] = (
    list(range(0x01, 0x0A))
    + list(range(0x0B, 0x20))
    + [0x7F, 0xC0, 0xC1]
    + list(range(0xF5, 0xFE))
)
assert len(BPE_TOKENS) == 42


def train_bpe_42(strings: list[bytes]) -> tuple[bytes, list[bytes]] | None:
    """Train a 42-token (`96 B` padded) stack-bounded BPE table on UTF-8 strings."""
    token_set = set(BPE_TOKENS)
    if any(b in token_set for s in strings for b in s):
        return None
    seqs = [list(s) for s in strings]
    sym_depth: dict[int, int] = {}
    pairs_out = bytearray(96)
    used = 0

    for tidx, tok in enumerate(BPE_TOKENS):
        counts: dict[tuple[int, int], int] = {}
        for seq in seqs:
            prev_pair = None
            i = 0
            n = len(seq)
            while i + 1 < n:
                pair = (seq[i], seq[i + 1])
                d = max(sym_depth.get(pair[0], 1), sym_depth.get(pair[1], 1)) + 1
                if d <= 12:
                    if pair == prev_pair:
                        prev_pair = None
                        i += 1
                        continue
                    counts[pair] = counts.get(pair, 0) + 1
                    prev_pair = pair
                else:
                    prev_pair = None
                i += 1
        if not counts:
            break
        best_pair, best_cnt = max(counts.items(), key=lambda kv: kv[1])
        if best_cnt < 3:
            break
        a, b = best_pair
        pairs_out[tidx * 2] = a
        pairs_out[tidx * 2 + 1] = b
        sym_depth[tok] = max(sym_depth.get(a, 1), sym_depth.get(b, 1)) + 1
        used += 1
        for s_idx, seq in enumerate(seqs):
            out_s: list[int] = []
            i = 0
            n = len(seq)
            while i < n:
                if i + 1 < n and seq[i] == a and seq[i + 1] == b:
                    out_s.append(tok)
                    i += 2
                else:
                    out_s.append(seq[i])
                    i += 1
            seqs[s_idx] = out_s

    if used == 0:
        return None
    raw_bytes = sum(len(s) for s in strings)
    comp_bytes = 96 + sum(len(s) for s in seqs)
    if comp_bytes + 32 >= raw_bytes:
        return None
    return bytes(pairs_out), [bytes(s) for s in seqs]
    row_bytes = (width + 7) // 8
    out = bytearray()
    for r in rows:
        if len(r) != width:
            raise ValueError(f"row '{r}' has width {len(r)}, expected {width}")
        for byte_i in range(row_bytes):
            val = 0
            for bit in range(8):
                col = byte_i * 8 + bit
                if col < width and r[col] == "#":
                    val |= 0x80 >> bit
            out.append(val)
    return bytes(out)


def pack_rows_msb(rows: list[str], width: int) -> bytes:
    row_bytes = (width + 7) // 8
    out = bytearray()
    for r in rows:
        if len(r) != width:
            raise ValueError(f"row '{r}' has width {len(r)}, expected {width}")
        for byte_i in range(row_bytes):
            val = 0
            for bit in range(8):
                col = byte_i * 8 + bit
                if col < width and r[col] == "#":
                    val |= 0x80 >> bit
            out.append(val)
    return bytes(out)


def parse_icon_catalog(path: Path):
    """Parse readable ASCII icon catalog into metadata + [(id, name, category, rows)]."""
    meta = {"cell_w": 8, "cell_h": 8, "stride": 8, "base_id": 0, "var_width": False}
    icons: list[tuple[int, str, str, list[str]]] = []
    cur_cat = "General"
    cur_id = None
    cur_name = None
    cur_rows: list[str] = []

    def flush():
        nonlocal cur_id, cur_name, cur_rows
        if cur_name is not None:
            if len(cur_rows) != meta["cell_h"]:
                raise ValueError(
                    f"Icon {cur_name} (#{cur_id}) has {len(cur_rows)} rows, expected {meta['cell_h']}"
                )
            icons.append((cur_id, cur_name, cur_cat, cur_rows))
        cur_id, cur_name, cur_rows = None, None, []

    for lineno, raw in enumerate(path.read_text().splitlines(), 1):
        line = raw.strip()
        if not line or line.startswith("//"):
            continue
        if line.startswith("# "):
            flush()
            cur_cat = line[2:].strip()
            continue
        if line.startswith("@"):
            flush()
            k, _, v = line[1:].partition("=")
            k, v = k.strip(), v.strip()
            if k == "var_width":
                meta[k] = v.lower() in ("1", "true", "yes")
            else:
                meta[k] = int(v, 0)
            continue
        if line.startswith("[") and line.endswith("]"):
            flush()
            inner = line[1:-1].strip()
            parts = inner.split(None, 1)
            if len(parts) == 2 and parts[0].isdigit():
                cur_id = int(parts[0])
                cur_name = parts[1].strip()
            else:
                cur_id = meta["base_id"] + len(icons)
                cur_name = inner
            continue
        if all(ch in "#." for ch in line):
            cur_rows.append(line)
            continue
        raise ValueError(f"{path}:{lineno}: unexpected line: {raw!r}")

    flush()
    return meta, icons


def compile_icon_pack(src: Path, dst: Path, style: str = "classic") -> None:
    meta, icons = parse_icon_catalog(src)
    cell_w, cell_h, stride = meta["cell_w"], meta["cell_h"], meta["stride"]
    base_id = meta["base_id"]
    var_width = meta["var_width"]
    if stride not in (8, 16, 32):
        raise ValueError(f"Record stride must be 8, 16, or 32; got {stride}")

    payload = bytearray()
    for idx, (gid, name, _cat, rows) in enumerate(icons):
        expected_id = base_id + idx
        if gid != expected_id:
            raise ValueError(f"Icon {name} has id {gid}, expected contiguous {expected_id}")
        w = len(rows[0])
        if w > cell_w:
            raise ValueError(f"Icon {name} width {w} exceeds cell_w {cell_w}")
        if style != "classic" and cell_w == 8 and cell_h == 8 and w == 8:
            rows = _transform_8x8_glyph(rows, style)
        rec = bytearray(stride)
        packed = pack_rows_msb(rows, w)
        if var_width:
            rec[0] = w
            rec[1 : 1 + len(packed)] = packed
        else:
            rec[0 : len(packed)] = packed
        payload.extend(rec)

    flags = 1 if var_width else 0
    crc = crc16_ccitt(bytes(payload))
    header = struct.pack(
        "<4sHHBBBBHH",
        FILE_ID_ICON_PACK,
        0x0100,
        len(icons),
        cell_w,
        cell_h,
        stride,
        flags,
        base_id,
        crc,
    )
    assert len(header) == 16
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_bytes(header + payload)
    print(f"Packed {len(icons)} icons ({cell_w}x{cell_h}, stride {stride} B) -> {dst} ({len(header)+len(payload)} bytes)")


SYS_ICON_STYLES: tuple[str, ...] = ("classic", "bold", "minimal", "retro")


def _transform_8x8_glyph(rows: list[str], style: str) -> list[str]:
    """Derive clean 8x8 monochrome icon style variants from canonical `system.rs` art."""
    if style == "classic":
        return rows
    grid = [[c == "#" for c in r] for r in rows]

    def at(y: int, x: int) -> bool:
        return 0 <= y < 8 and 0 <= x < 8 and grid[y][x]

    if style == "bold":
        # Reinforce thin strokes horizontally by 1 px only where the cell to the right is empty
        # and does not bridge into a separate vertical feature (keeps 1 px inner gaps crisp).
        out = [row[:] for row in grid]
        for y in range(8):
            for x in range(7):
                if grid[y][x] and not grid[y][x + 1] and not at(y, x + 2):
                    out[y][x + 1] = True
        return ["".join("#" if v else "." for v in r) for r in out]

    if style == "minimal":
        # Crisp hollow/outline pass: keep pixels on the 4-connected perimeter of filled regions
        # while preserving all thin 1-px strokes untouched.
        out = [[False] * 8 for _ in range(8)]
        for y in range(8):
            for x in range(8):
                if not grid[y][x]:
                    continue
                interior = at(y - 1, x) and at(y + 1, x) and at(y, x - 1) and at(y, x + 1)
                if not interior:
                    out[y][x] = True
        return ["".join("#" if v else "." for v in r) for r in out]

    if style == "retro":
        # Retro pixel-dithered interior: checkerboard-stipple dense 3x3 interiors while keeping
        # all outer silhouettes and 1-px strokes razor sharp.
        out = [row[:] for row in grid]
        for y in range(1, 7):
            for x in range(1, 7):
                if grid[y][x] and at(y - 1, x) and at(y + 1, x) and at(y, x - 1) and at(y, x + 1):
                    if ((x + y) & 1) == 1:
                        out[y][x] = False
        return ["".join("#" if v else "." for v in r) for r in out]

    raise ValueError(f"Unknown system icon style '{style}' (choose: {', '.join(SYS_ICON_STYLES)})")


def export_sys_icons(src: Path, dst: Path, base_id: int = 22, style: str = "classic") -> None:
    """Compile `src/gfx/src/assets/icons/system.rs` (`SYSTEM_ICONS_8`) into an `ICN1` pack."""
    text = src.read_text(encoding="utf-8")
    pattern = re.compile(r'\(\s*icon::([A-Z0-9_]+)\s*,\s*"([^"]+)"\s*,?\s*\)', re.MULTILINE)
    matches = pattern.findall(text)
    if not matches:
        raise ValueError(f"No icon entries found in {src}")
    payload = bytearray()
    for name, art in matches:
        rows = [line.strip() for line in art.strip().splitlines() if line.strip()]
        if len(rows) != 8 or any(len(r) != 8 for r in rows):
            raise ValueError(f"System icon {name} must be 8x8, got {len(rows)} rows")
        styled = _transform_8x8_glyph(rows, style)
        payload.extend(pack_rows_msb(styled, 8))
    crc = crc16_ccitt(bytes(payload))
    header = struct.pack(
        "<4sHHBBBBHH",
        FILE_ID_ICON_PACK,
        0x0100,
        len(matches),
        8,
        8,
        8,
        0,
        base_id,
        crc,
    )
    assert len(header) == 16
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_bytes(header + payload)
    print(f"Exported {len(matches)} system icons ({style}, base_id={base_id}) -> {dst} ({len(header)+len(payload)} bytes)")


def pack_xy_offset(xo: int, yo: int) -> int:
    return ((xo & 0x0F) << 4) | (yo & 0x0F)


# Crisp 5px-tall Tiny5-inspired glyph kit covering ASCII + accented Latin-1 + GSM-7 + BBS UI symbols.
TINY5_GLYPHS: dict[int, list[str]] = {
    0x20: [],  # space
    0x21: ["#", "#", "#", ".", "#"],
    0x22: ["#.#", "#.#", "...", "...", "..."],
    0x23: [".#.#", "####", ".#.#", "####", ".#.#"],
    0x24: [".##.", "#...", ".##.", "...#", ".##."],
    0x25: ["#..#", "..#.", ".#..", "#..#", "...."],
    0x26: [".#..", "#.#.", ".##.", "#.#.", ".#.#"],
    0x27: ["#", "#", ".", ".", "."],
    0x28: [".#", "#.", "#.", "#.", ".#"],
    0x29: ["#.", ".#", ".#", ".#", "#."],
    0x2A: [".#.", "###", ".#.", "#.#", "..."],
    0x2B: ["...", ".#.", "###", ".#.", "..."],
    0x2C: ["..", "..", "..", ".#", "#."],
    0x2D: ["...", "...", "###", "...", "..."],
    0x2E: [".", ".", ".", ".", "#"],
    0x2F: ["..#", "..#", ".#.", "#..", "#.."],
    0x30: [".##.", "#..#", "#..#", "#..#", ".##."],
    0x31: [".#.", "##.", ".#.", ".#.", "###"],
    0x32: ["###.", "...#", ".##.", "#...", "####"],
    0x33: ["###.", "...#", ".##.", "...#", "###."],
    0x34: ["#..#", "#..#", "####", "...#", "...#"],
    0x35: ["####", "#...", "###.", "...#", "###."],
    0x36: [".###", "#...", "###.", "#..#", ".##."],
    0x37: ["####", "...#", "..#.", ".#..", ".#.."],
    0x38: [".##.", "#..#", ".##.", "#..#", ".##."],
    0x39: [".##.", "#..#", ".###", "...#", "###."],
    0x3A: [".", "#", ".", "#", "."],
    0x3B: ["..", ".#", "..", ".#", "#."],
    0x3C: ["..#", ".#.", "#..", ".#.", "..#"],
    0x3D: ["...", "###", "...", "###", "..."],
    0x3E: ["#..", ".#.", "..#", ".#.", "#.."],
    0x3F: ["###.", "...#", ".##.", "....", ".#.."],
    0x40: [".##.", "#.##", "#.##", "#...", ".###"],
    0x41: [".##.", "#..#", "####", "#..#", "#..#"],
    0x42: ["###.", "#..#", "###.", "#..#", "###."],
    0x43: [".###", "#...", "#...", "#...", ".###"],
    0x44: ["###.", "#..#", "#..#", "#..#", "###."],
    0x45: ["####", "#...", "###.", "#...", "####"],
    0x46: ["####", "#...", "###.", "#...", "#..."],
    0x47: [".###", "#...", "#.##", "#..#", ".###"],
    0x48: ["#..#", "#..#", "####", "#..#", "#..#"],
    0x49: ["###", ".#.", ".#.", ".#.", "###"],
    0x4A: ["..##", "...#", "...#", "#..#", ".##."],
    0x4B: ["#..#", "#.#.", "##..", "#.#.", "#..#"],
    0x4C: ["#...", "#...", "#...", "#...", "####"],
    0x4D: ["#...#", "##.##", "#.#.#", "#...#", "#...#"],
    0x4E: ["#..#", "##.#", "#.##", "#..#", "#..#"],
    0x4F: [".##.", "#..#", "#..#", "#..#", ".##."],
    0x50: ["###.", "#..#", "###.", "#...", "#..."],
    0x51: [".##.", "#..#", "#..#", "#.##", ".###"],
    0x52: ["###.", "#..#", "###.", "#.#.", "#..#"],
    0x53: [".###", "#...", ".##.", "...#", "###."],
    0x54: ["###", ".#.", ".#.", ".#.", ".#."],
    0x55: ["#..#", "#..#", "#..#", "#..#", ".##."],
    0x56: ["#.#", "#.#", "#.#", "#.#", ".#."],
    0x57: ["#...#", "#...#", "#.#.#", "##.##", "#...#"],
    0x58: ["#..#", "#..#", ".##.", "#..#", "#..#"],
    0x59: ["#.#", "#.#", ".#.", ".#.", ".#."],
    0x5A: ["####", "..#.", ".#..", "#...", "####"],
    0x5B: ["##", "#.", "#.", "#.", "##"],
    0x5C: ["#..", "#..", ".#.", "..#", "..#"],
    0x5D: ["##", ".#", ".#", ".#", "##"],
    0x5E: [".#.", "#.#", "...", "...", "..."],
    0x5F: ["....", "....", "....", "....", "####"],
    0x60: ["#.", ".#", "..", "..", ".."],
    0x61: ["....", ".###", "#..#", "#..#", ".###"],
    0x62: ["#...", "###.", "#..#", "#..#", "###."],
    0x63: ["....", ".###", "#...", "#...", ".###"],
    0x64: ["...#", ".###", "#..#", "#..#", ".###"],
    0x65: ["....", ".##.", "####", "#...", ".###"],
    0x66: [".##", "#..", "###", "#..", "#.."],
    0x67: [".###", "#..#", ".###", "...#", "###."],
    0x68: ["#...", "###.", "#..#", "#..#", "#..#"],
    0x69: ["#", ".", "#", "#", "#"],
    0x6A: [".#", "..", ".#", ".#", "#."],
    0x6B: ["#..", "#.#", "##.", "#.#", "#.#"],
    0x6C: ["#", "#", "#", "#", "#"],
    0x6D: [".....", "##.#.", "#.#.#", "#.#.#", "#...#"],
    0x6E: ["....", "###.", "#..#", "#..#", "#..#"],
    0x6F: ["....", ".##.", "#..#", "#..#", ".##."],
    0x70: ["###.", "#..#", "###.", "#...", "#..."],
    0x71: [".###", "#..#", ".###", "...#", "...#"],
    0x72: ["...", ".##", "#..", "#..", "#.."],
    0x73: ["....", ".###", "##..", "..##", "###."],
    0x74: [".#.", "###", ".#.", ".#.", "..#"],
    0x75: ["....", "#..#", "#..#", "#..#", ".###"],
    0x76: ["...", "#.#", "#.#", "#.#", ".#."],
    0x77: [".....", "#...#", "#.#.#", "##.##", ".#.#."],
    0x78: ["...", "#.#", ".#.", "#.#", "..."],
    0x79: ["#.#", "#.#", ".##", "..#", "##."],
    0x7A: ["...", "###", "..#", "#..", "###"],
    0x7B: [".##", ".#.", "#..", ".#.", ".##"],
    0x7C: ["#", "#", "#", "#", "#"],
    0x7D: ["##.", ".#.", "..#", ".#.", "##."],
    0x7E: ["....", ".#.#", "#.#.", "....", "...."],
    # GSM-7 & European Latin-1 essentials
    0x00A1: ["#", ".", "#", "#", "#"],           # ¡
    0x00A3: [".##.", "#...", "###.", "#...", "####"],  # £
    0x00A5: ["#.#", ".#.", "###", ".#.", "###"],  # ¥
    0x00A7: [".##", "#..", ".#.", "..#", "##."],  # §
    0x00B0: ["##", "##", "..", "..", ".."],       # °
    0x00BF: [".#..", "....", ".##.", "#...", ".###"],  # ¿
    0x00C4: ["#.#", "...", ".#.", "###", "#.#"],  # Ä
    0x00C9: [".#..", "####", "#...", "###.", "####"],  # É
    0x00D1: [".##.", "....", "#..#", "##.#", "#.##"],  # Ñ
    0x00D6: ["#.#", "...", "###", "#.#", "###"],  # Ö
    0x00DC: ["#.#", "...", "#.#", "#.#", "###"],  # Ü
    0x00DF: [".##.", "#..#", "###.", "#..#", "#.#."],  # ß
    0x00E0: ["#...", ".###", "#..#", "#..#", ".###"],  # à
    0x00E1: ["..#.", ".###", "#..#", "#..#", ".###"],  # á
    0x00E4: ["#.#.", ".###", "#..#", "#..#", ".###"],  # ä
    0x00E7: [".###", "#...", ".###", "..#.", ".#.."],  # ç
    0x00E8: ["#...", ".##.", "####", "#...", ".###"],  # è
    0x00E9: ["..#.", ".##.", "####", "#...", ".###"],  # é
    0x00F1: [".##.", "....", "###.", "#..#", "#..#"],  # ñ
    0x00F6: ["#.#.", "....", ".##.", "#..#", ".##."],  # ö
    0x00FC: ["#.#.", "....", "#..#", "#..#", ".###"],  # ü
    # Greek GSM-7 uppercase
    0x0394: ["..#..", ".#.#.", ".#.#.", "#...#", "#####"],  # Δ
    0x0398: [".###.", "#...#", "#####", "#...#", ".###."],  # Θ
    0x03A9: [".###.", "#...#", "#...#", ".#.#.", "##.##"],  # Ω
    0x20AC: [".###", "#...", "###.", "#...", ".###"],       # €
    # BBS & Remote UI Symbols (arrows, checks, box-drawing, bullets)
    0x2190: ["..#.", ".#..", "####", ".#..", "..#."],  # ←
    0x2191: ["..#..", ".###.", "#.#.#", "..#..", "..#.."],  # ↑
    0x2192: [".#..", "..#.", "####", "..#.", ".#.."],  # →
    0x2193: ["..#..", "..#..", "#.#.#", ".###.", "..#.."],  # ↓
    0x2500: ["....", "....", "####", "....", "...."],  # ─
    0x2502: [".#..", ".#..", ".#..", ".#..", ".#.."],  # │
    0x250C: ["....", "....", ".###", ".#..", ".#.."],  # ┌
    0x2510: ["....", "....", "##..", ".#..", ".#.."],  # ┐
    0x2514: [".#..", ".#..", ".###", "....", "...."],  # └
    0x2518: [".#..", ".#..", "##..", "....", "...."],  # ┘
    0x251C: [".#..", ".#..", ".###", ".#..", ".#.."],  # ├
    0x2524: [".#..", ".#..", "##..", ".#..", ".#.."],  # ┤
    0x252C: ["....", "....", "####", ".#..", ".#.."],  # ┬
    0x2534: [".#..", ".#..", "####", "....", "...."],  # ┴
    0x253C: [".#..", ".#..", "####", ".#..", ".#.."],  # ┼
    0x25A0: ["####", "####", "####", "####", "...."],  # ■
    0x25A1: ["####", "#..#", "#..#", "####", "...."],  # □
    0x25B2: ["..#..", ".###.", "#####", ".....", "....."],  # ▲
    0x25B6: ["#..", "##.", "###", "##.", "#.."],       # ▶
    0x25BC: [".....", ".....", "#####", ".###.", "..#.."],  # ▼
    0x25C0: ["..#", ".##", "###", ".##", "..#"],       # ◀
    0x25C6: ["..#..", ".###.", "#####", ".###.", "..#.."],  # ◆
    0x25CF: [".##.", "####", "####", ".##.", "...."],  # ●
    0x2605: ["..#..", "#####", ".###.", "#.#.#", "....."],  # ★
    0x2665: [".#.#.", "#####", "#####", ".###.", "..#.."],  # ♥
    0x2713: ["....#", "...#.", "#.#..", ".#...", "....."],  # ✓
    0x2715: ["#...#", ".#.#.", "..#..", ".#.#.", "#...#"],  # ✕
}


def pack_font_entry(cp: int, bmp_off: int, w: int, h: int, adv: int, xo: int, yo: int) -> bytes:
    """Pack an 8-byte FNT1 v1.1 glyph entry (23-bit offset up to 8 MB, 1..=16 dimensions)."""
    if bmp_off >= (1 << 23):
        raise ValueError(f"Bitmap pool overflowed 23-bit (8 MB) limit at U+{cp:04X}")
    if w == 0 or h == 0:
        hi = 0x80
        dim_wh = 0
        lo = 0
    else:
        if not (1 <= w <= 16 and 1 <= h <= 16):
            raise ValueError(f"Glyph U+{cp:04X} size {w}x{h} outside 1..=16")
        lo = bmp_off & 0xFFFF
        hi = (bmp_off >> 16) & 0x7F
        dim_wh = ((w - 1) << 4) | (h - 1)
    return struct.pack("<HHBBBB", cp, lo, hi, dim_wh, adv, pack_xy_offset(xo, yo))


def build_tiny5_font(dst: Path) -> None:
    entries = bytearray()
    bitmaps = bytearray()
    seen: dict[bytes, int] = {}
    cps = sorted(TINY5_GLYPHS.keys())
    for cp in cps:
        rows = TINY5_GLYPHS[cp]
        if not rows:
            entries.extend(pack_font_entry(cp, 0, 0, 0, 3, 0, 0))
        else:
            w, h = len(rows[0]), len(rows)
            bmp = pack_bits_msb(rows, w)
            if bmp in seen:
                bmp_off = seen[bmp]
            else:
                bmp_off = len(bitmaps)
                seen[bmp] = bmp_off
                bitmaps.extend(bmp)
            entries.extend(pack_font_entry(cp, bmp_off, w, h, w + 1, 0, 0))

    crc = crc16_ccitt(bytes(entries) + bytes(bitmaps))
    header = struct.pack(
        "<4sHHBBBBHH",
        FILE_ID_FONT_PACK,
        0x0102,
        len(cps),
        6,  # line_height
        5,  # baseline
        3,  # Unicode BMP
        3,  # has_tofu_fallback | FONT_PACK_FLAG_BIT_PACKED
        crc,
        0,
    )
    assert len(header) == 16
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_bytes(header + entries + bitmaps)
    print(
        f"Packed {len(cps)} glyphs ({len(seen)} unique bitmaps) -> {dst} ({len(header)+len(entries)+len(bitmaps)} bytes)"
    )


RANGE_PRESETS: dict[str, list[tuple[int, int]]] = {
    "all": [(0x0000, 0xFFFF)],
    "cyrillic": [(0x0400, 0x052F)],
    "kana": [(0x3000, 0x30FF), (0xFF00, 0xFFEF)],
    "ja": [(0x3000, 0x30FF), (0x4E00, 0x9FFF), (0xFF00, 0xFFEF)],
    "zh": [(0x3000, 0x303F), (0x4E00, 0x9FFF), (0xFF00, 0xFFEF)],
    "cjk": [(0x2E80, 0x33FF), (0x4E00, 0x9FFF), (0xAC00, 0xD7AF), (0xF900, 0xFAFF), (0xFF00, 0xFFEF)],
}


def parse_ranges(spec: str) -> list[tuple[int, int]]:
    if spec in RANGE_PRESETS:
        return RANGE_PRESETS[spec]
    out = []
    for part in spec.split(","):
        part = part.strip()
        if not part:
            continue
        if "-" in part:
            lo, hi = part.split("-", 1)
            out.append((int(lo, 0), int(hi, 0)))
        else:
            v = int(part, 0)
            out.append((v, v))
    return out


def compile_bdf_font(src: Path, dst: Path, range_spec: str = "all") -> None:
    """Compile a BDF 2.1 bitmap font (Tiny5, Fusion Pixel 8/10/12px, Ark Pixel, Misaki, Unifont)
    into an FNT1 v1.1 binary pack supporting up to 65,535 BMP glyphs and 8 MB of bitmaps.
    """
    ranges = parse_ranges(range_spec)
    ascent = 7
    descent = 2
    glyphs: dict[int, tuple[int, int, int, int, int, bytes]] = {}
    cur: dict | None = None
    in_bmp = False

    def allowed(cp: int) -> bool:
        return any(lo <= cp <= hi for lo, hi in ranges)

    for raw in src.read_text(encoding="utf-8", errors="replace").splitlines():
        line = raw.strip()
        if line.startswith("FONT_ASCENT "):
            ascent = int(line.split()[1])
        elif line.startswith("FONT_DESCENT "):
            descent = int(line.split()[1])
        elif line.startswith("STARTCHAR"):
            cur = {"cp": -1, "adv": 0, "w": 0, "h": 0, "xo": 0, "yo": 0, "rows": []}
            in_bmp = False
        elif cur is not None:
            if line.startswith("ENCODING "):
                cur["cp"] = int(line.split()[1])
            elif line.startswith("DWIDTH "):
                cur["adv"] = int(line.split()[1])
            elif line.startswith("BBX "):
                w, h, xo, yo = map(int, line.split()[1:5])
                cur["w"], cur["h"], cur["xo"], cur["yo"] = w, h, xo, yo
            elif line == "BITMAP":
                in_bmp = True
            elif line == "ENDCHAR":
                cp = cur["cp"]
                if 0 <= cp <= 0xFFFF and allowed(cp) and cur["w"] <= 16 and cur["h"] <= 16:
                    bmp = bdf_rows_to_bit_packed(cur["rows"], cur["w"], cur["h"])
                    xo = max(-8, min(7, cur["xo"]))
                    yo = max(-8, min(7, cur["yo"]))
                    adv = max(0, min(255, cur["adv"]))
                    glyphs[cp] = (cur["w"], cur["h"], adv, xo, yo, bmp)
                cur = None
                in_bmp = False
            elif in_bmp and line:
                cur["rows"].append(line)

    # Fill in essential BBS box-drawing glyphs (`─│┌┐└┘├┤┬┴┼`) when packing full fonts
    if range_spec == "all":
        for cp in range(0x2500, 0x2540):
            if cp in TINY5_GLYPHS and cp not in glyphs:
                rows = TINY5_GLYPHS[cp]
                w, h = len(rows[0]), len(rows)
                glyphs[cp] = (w, h, w, 0, 0, pack_bits_msb(rows, w))

    cps = sorted(glyphs.keys())
    entries = bytearray()
    bitmaps = bytearray()
    seen: dict[bytes, int] = {}
    for cp in cps:
        w, h, adv, xo, yo, bmp = glyphs[cp]
        if w > 0 and h > 0 and bmp and any(b != 0 for b in bmp):
            if bmp in seen:
                bmp_off = seen[bmp]
            else:
                bmp_off = len(bitmaps)
                seen[bmp] = bmp_off
                bitmaps.extend(bmp)
        else:
            w, h, bmp_off = 0, 0, 0
        entries.extend(pack_font_entry(cp, bmp_off, w, h, adv, xo, yo))

    line_height = max(1, min(255, ascent + descent))
    baseline = max(1, min(255, ascent))
    crc = crc16_ccitt(bytes(entries) + bytes(bitmaps))
    header = struct.pack(
        "<4sHHBBBBHH",
        FILE_ID_FONT_PACK,
        0x0102,
        len(cps),
        line_height,
        baseline,
        3,  # Unicode BMP
        3,  # has_tofu_fallback | FONT_PACK_FLAG_BIT_PACKED
        crc,
        0,
    )
    assert len(header) == 16
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_bytes(header + entries + bitmaps)
    print(
        f"Packed {len(cps)} BDF glyphs ({len(seen)} unique bitmaps, line_h={line_height}, baseline={baseline}, range={range_spec}) -> "
        f"{dst} ({len(header)+len(entries)+len(bitmaps)} bytes)"
    )


def load_font_advances(fnt_path: Path) -> dict[int, int]:
    """Read `(codepoint -> x_advance)` map from an FNT1 pack for translation pixel-width linting."""
    data = fnt_path.read_bytes()
    if len(data) < 16 or data[:4] != FILE_ID_FONT_PACK:
        raise ValueError(f"Not an FNT1 pack: {fnt_path}")
    _, _ver, count, *_ = struct.unpack("<4sHHBBBBHH", data[:16])
    adv: dict[int, int] = {}
    for i in range(count):
        off = 16 + (i << 3)
        cp, _lo, _hi, _dim, x_adv, _xy = struct.unpack("<HHBBBB", data[off : off + 8])
        adv[cp] = x_adv
    return adv


def measure_text_px(text: str, font_advs: list[dict[int, int]], cjk_fallback_px: int = 9) -> int:
    total = 0
    for ch in text:
        cp = ord(ch)
        w = None
        for table in font_advs:
            if cp in table:
                w = table[cp]
                break
        if w is None:
            w = cjk_fallback_px if cp >= 0x2E80 else 6
        total += w
    return total


def compile_lang_pack(
    src: Path,
    dst: Path,
    lang_code: str | None = None,
    font_hint: int | None = None,
    lint_fonts: list[Path] | None = None,
    max_px: int = 96,
    no_bpe: bool = False,
) -> None:
    """Compile a TOML (`[meta]` + `[strings]`, supporting plain strings or `{ full, short }`)
    localization catalog into a binary LNG1 pack with 8-byte sorted FNV-1a index entries.

    Guarantees NFC normalization and zero 32-bit FNV-1a key hash collisions at build time.
    """
    raw_full: dict[str, str] = {}
    raw_short: dict[str, str] = {}

    if src.suffix.lower() == ".toml":
        doc = tomllib.loads(src.read_text(encoding="utf-8"))
        meta = doc.get("meta", {})
        if lang_code is None:
            lang_code = str(meta.get("code", src.stem))
        if font_hint is None:
            font_hint = int(meta.get("font_hint", 1))
        if "name" in meta:
            raw_full["__LANG_NAME__"] = unicodedata.normalize("NFC", str(meta["name"]).strip())
        if "ascii" in meta:
            raw_full["__LANG_ASCII__"] = unicodedata.normalize("NFC", str(meta["ascii"]).strip())
        km = doc.get("keymap", {})
        if isinstance(km, dict) and km:
            if "label" in km:
                raw_full["__KM_LABEL__"] = unicodedata.normalize("NFC", str(km["label"]).strip())
            for digit in range(10):
                dk = str(digit)
                if dk in km:
                    seq = unicodedata.normalize("NFC", str(km[dk]))
                    if seq:
                        raw_full[f"__KM_{digit}__"] = seq
        for k, v in doc.get("strings", {}).items():
            kn = unicodedata.normalize("NFC", str(k).strip())
            if not kn:
                continue
            if isinstance(v, dict):
                full_s = unicodedata.normalize("NFC", str(v.get("full", "")).strip())
                short_s = unicodedata.normalize("NFC", str(v.get("short", "")).strip())
                if full_s:
                    raw_full[kn] = full_s
                if short_s and short_s != full_s:
                    raw_short[kn] = short_s
            else:
                val = unicodedata.normalize("NFC", str(v).strip())
                if val:
                    raw_full[kn] = val
    else:
        if lang_code is None:
            lang_code = src.stem
        if font_hint is None:
            font_hint = 1
        for lineno, raw in enumerate(src.read_text(encoding="utf-8").splitlines(), 1):
            line = raw.strip()
            if not line or line.startswith("#"):
                continue
            if "=" not in line:
                raise ValueError(f"{src}:{lineno}: expected 'English Key = Translation'")
            k, v = line.split("=", 1)
            k = unicodedata.normalize("NFC", k.strip())
            v = unicodedata.normalize("NFC", v.strip())
            if k and v:
                raw_full[k] = v

    code_bytes = lang_code.encode("ascii")[:4].ljust(4, b"\x00")
    hashed: dict[int, tuple[str, bytes]] = {}

    def add_entry(label: str, h: int, val: str) -> None:
        if h in hashed:
            raise ValueError(f"FNV-1a 32-bit hash collision: {hashed[h][0]!r} vs {label!r} (0x{h:08X})")
        vb = val.encode("utf-8")
        if len(vb) > 255:
            raise ValueError(f"Translation for {label!r} exceeds 255 UTF-8 bytes ({len(vb)} B)")
        hashed[h] = (label, vb)

    for k, v in raw_full.items():
        add_entry(k, fnv1a_32(k.encode("utf-8")), v)
    for k, v in raw_short.items():
        add_entry(f"{k} [short]", fnv1a_32_short(k.encode("utf-8")), v)

    sorted_hashes = sorted(hashed.keys())
    raw_vbs = [hashed[h][1] for h in sorted_hashes]
    bpe_res = None if no_bpe else train_bpe_42(raw_vbs)
    if bpe_res is not None:
        bpe_dict, encoded_vbs = bpe_res
        bpe_flag = 4
        ver = 0x0101
    else:
        bpe_dict = b""
        encoded_vbs = raw_vbs
        bpe_flag = 0
        ver = 0x0100

    entries = bytearray()
    pool = bytearray()
    for h, vb in zip(sorted_hashes, encoded_vbs):
        off = len(pool)
        if off >= (1 << 24):
            raise ValueError("LNG1 string pool exceeded 24-bit (16 MB) limit")
        pool.extend(vb)
        entries.extend(struct.pack("<IHBB", h, off & 0xFFFF, (off >> 16) & 0xFF, len(vb)))

    flags = (1 if "__LANG_NAME__" in raw_full else 0) | (2 if raw_short else 0) | bpe_flag
    body = bytes(bpe_dict) + bytes(entries) + bytes(pool)
    crc = crc16_ccitt(body)
    header = struct.pack(
        "<4sHH4sBBH",
        FILE_ID_LANG_PACK,
        ver,
        len(hashed),
        code_bytes,
        font_hint & 0xFF,
        flags,
        crc,
    )
    assert len(header) == 16
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_bytes(header + body)

    wide_labels = []
    if lint_fonts:
        advs = [load_font_advances(p) for p in lint_fonts if p.exists()]
        for k, v in raw_full.items():
            if k.startswith("__"):
                continue
            px = measure_text_px(v, advs)
            if px > max_px:
                wide_labels.append((k, v, px))

    print(
        f"Packed {len(raw_full)} strings + {len(raw_short)} short variants "
        f"(code={lang_code!r}, font_hint={font_hint}, bpe={bool(bpe_flag)}, 0 collisions) -> "
        f"{dst} ({len(header)+len(body)} bytes)"
    )
    if wide_labels:
        print(f"  [lint] {len(wide_labels)} label(s) > {max_px}px (will auto-marquee when focused):")
        for k, v, px in wide_labels[:5]:
            print(f"    - {k!r} -> {v!r} ({px}px)")


def inspect_pack_info(path: Path) -> dict[str, object]:
    data = path.read_bytes()
    if len(data) < 16:
        raise ValueError("File smaller than 16-byte table header")
    ident = data[:4]
    if ident == FILE_ID_ICON_PACK:
        _, ver, count, cw, ch, stride, flags, base_id, crc = struct.unpack("<4sHHBBBBHH", data[:16])
        calc = crc16_ccitt(data[16:])
        return {
            "path": str(path),
            "kind": "ICN1",
            "version": f"{ver >> 8}.{ver & 0xFF}",
            "count": count,
            "size": len(data),
            "crc_ok": crc == calc,
            "crc": f"0x{crc:04X}",
            "detail": f"{cw}x{ch} · stride {stride} B · base {base_id}",
            "cell_w": cw,
            "cell_h": ch,
            "stride": stride,
            "base_id": base_id,
        }
    if ident == FILE_ID_FONT_PACK:
        _, ver, count, lh, base, enc, flags, crc, _res = struct.unpack("<4sHHBBBBHH", data[:16])
        calc = crc16_ccitt(data[16:])
        bmp_off = 16 + (count << 3)
        return {
            "path": str(path),
            "kind": "FNT1",
            "version": f"{ver >> 8}.{ver & 0xFF}",
            "count": count,
            "size": len(data),
            "crc_ok": crc == calc,
            "crc": f"0x{crc:04X}",
            "detail": f"line_h={lh} · base={base} · enc={enc} · bmp@{bmp_off}",
        }
    if ident == FILE_ID_LANG_PACK:
        _, ver, count, code_b, fhint, flags, crc = struct.unpack("<4sHH4sBBH", data[:16])
        calc = crc16_ccitt(data[16:])
        code = code_b.rstrip(b"\x00").decode("ascii", errors="replace")
        bpe = bool(flags & 4)
        return {
            "path": str(path),
            "kind": "LNG1",
            "version": f"{ver >> 8}.{ver & 0xFF}",
            "count": count,
            "size": len(data),
            "crc_ok": crc == calc,
            "crc": f"0x{crc:04X}",
            "detail": f"code={code!r} · font_hint=0x{fhint:02X} · {'BPE' if bpe else 'flat'}",
        }
    raise ValueError(f"Unknown FourCC: {ident!r}")


def render_icn_preview(path: Path, *, limit: int = 12) -> str:
    """Render 1-bit icons from an `.icn` pack directly in the terminal using Unicode half-blocks."""
    data = path.read_bytes()
    if len(data) < 16 or data[:4] != FILE_ID_ICON_PACK:
        return ""
    _, _ver, count, cw, ch, stride, _flags, base_id, _crc = struct.unpack("<4sHHBBBBHH", data[:16])
    n = min(count, limit)
    if n == 0 or cw == 0 or ch == 0 or stride == 0:
        return ""
    # Render up to 6 icons per row
    cols = min(6, n)
    lines: list[str] = []
    for row_start in range(0, n, cols):
        batch = list(range(row_start, min(n, row_start + cols)))
        hdr = "  ".join(f"#{base_id + i:<{max(cw - 1, 3)}}" for i in batch)
        lines.append("  " + cli_ui.gray(hdr))
        for y in range(0, ch, 2):
            row_chunks: list[str] = []
            for idx in batch:
                off = 16 + idx * stride
                glyph = data[off : off + stride]
                chars: list[str] = []
                for x in range(cw):
                    bit_t = y * cw + x
                    top = (glyph[bit_t >> 3] >> (7 - (bit_t & 7))) & 1 if (bit_t >> 3) < len(glyph) else 0
                    if y + 1 < ch:
                        bit_b = (y + 1) * cw + x
                        bot = (glyph[bit_b >> 3] >> (7 - (bit_b & 7))) & 1 if (bit_b >> 3) < len(glyph) else 0
                    else:
                        bot = 0
                    chars.append("█" if (top and bot) else ("▀" if top else ("▄" if bot else " ")))
                row_chunks.append("".join(chars))
            lines.append("  " + "  ".join(row_chunks))
    if count > n:
        lines.append("  " + cli_ui.gray(f"… {count - n} more icons (pass --limit N to show more)"))
    return "\n".join(lines)


def inspect_pack(path: Path, *, as_json: bool = False, preview: bool = False, limit: int = 12) -> None:
    info = inspect_pack_info(path)
    if as_json:
        print(json.dumps(info, indent=2))
        return
    crc_badge = cli_ui.green("OK") if info["crc_ok"] else cli_ui.red("MISMATCH")
    cli_ui.header(f"Media Pack: {path.name}", f"{info['kind']} v{info['version']} · {info['size']:,} B")
    cli_ui.kv("Entries", str(info["count"]))
    cli_ui.kv("Details", str(info["detail"]))
    cli_ui.kv("CRC-16", f"{info['crc']} ({crc_badge})")
    if preview and info["kind"] == "ICN1":
        cli_ui.section("Icon Preview")
        print(render_icn_preview(path, limit=limit))


def _sha256_files(paths: list[Path]) -> str:
    h = hashlib.sha256()
    for p in sorted(paths):
        if p.is_file():
            h.update(str(p).encode("utf-8"))
            h.update(b"\x00")
            h.update(p.read_bytes())
            h.update(b"\x00")
    return h.hexdigest()


def _load_media_cache() -> dict[str, str]:
    cp = REPO_ROOT / "target" / "media" / ".cache.json"
    if not cp.is_file():
        return {}
    try:
        return json.loads(cp.read_text(encoding="utf-8"))
    except Exception:
        return {}


def _save_media_cache(cache: dict[str, str]) -> None:
    cp = REPO_ROOT / "target" / "media" / ".cache.json"
    cp.parent.mkdir(parents=True, exist_ok=True)
    cp.write_text(json.dumps(cache, indent=2, sort_keys=True) + "\n", encoding="utf-8")


def _cmd_list(media_dir: Path, as_json: bool) -> int:
    files = sorted(
        p for p in media_dir.rglob("*") if p.is_file() and p.suffix in (".icn", ".fnt", ".lng")
    ) if media_dir.is_dir() else []
    rows = []
    bad = 0
    for f in files:
        try:
            info = inspect_pack_info(f)
            info["rel"] = f.relative_to(REPO_ROOT).as_posix() if f.is_relative_to(REPO_ROOT) else str(f)
            if not info["crc_ok"]:
                bad += 1
            rows.append(info)
        except Exception as exc:
            bad += 1
            rows.append({"rel": str(f), "kind": "ERR", "count": 0, "size": f.stat().st_size, "crc_ok": False, "detail": str(exc)})
    if as_json:
        print(json.dumps(rows, indent=2))
        return cli_ui.EXIT_ERR if bad else cli_ui.EXIT_OK
    cli_ui.header(f"Farad Media & Localization Packs ({len(rows)})", str(media_dir))
    if not rows:
        cli_ui.info("No compiled media packs found. Run `./farad media all`.")
        return cli_ui.EXIT_OK
    cli_ui.table(
        ("Pack", "Kind", "Entries", "Size", "CRC", "Details"),
        (
            (
                r["rel"],
                cli_ui.cyan(str(r["kind"])),
                r["count"],
                f"{int(r['size']):,} B",
                cli_ui.green("OK") if r["crc_ok"] else cli_ui.red("BAD"),
                r["detail"],
            )
            for r in rows
        ),
        right_align=(2, 3),
    )
    total_b = sum(int(r["size"]) for r in rows)
    cli_ui.ok(f"{len(rows)} pack(s) verified ({total_b:,} B total)." if not bad else f"{bad} pack(s) failed CRC check!")
    return cli_ui.EXIT_ERR if bad else cli_ui.EXIT_OK


def _cmd_build_all(args: argparse.Namespace) -> int:
    t_all = time.monotonic()
    cache = {} if args.force else _load_media_cache()
    new_cache = dict(cache)
    self_path = Path(__file__).resolve()

    jobs: list[tuple[str, Path, list[Path], object]] = []

    # 1. Icon catalogs -> assets/media/*.icn
    icons_dir = REPO_ROOT / "assets" / "icons"
    if icons_dir.is_dir():
        for src in sorted(icons_dir.glob("*.txt")):
            dst = REPO_ROOT / "assets" / "media" / f"{src.stem}.icn"
            jobs.append((dst.relative_to(REPO_ROOT).as_posix(), dst, [src, self_path], lambda s=src, d=dst: compile_icon_pack(s, d)))

    # 2. System icon themes from Rust source (`classic`, `bold`, `minimal`, `retro`)
    sys_rs = REPO_ROOT / "src" / "gfx" / "src" / "assets" / "icons" / "system.rs"
    if sys_rs.is_file():
        for style in SYS_ICON_STYLES:
            fname = "sys_icons.icn" if style == "classic" else f"sys_icons_{style}.icn"
            dst = REPO_ROOT / "assets" / "media" / fname
            jobs.append((
                dst.relative_to(REPO_ROOT).as_posix(),
                dst,
                [sys_rs, self_path],
                lambda s=sys_rs, d=dst, st=style: export_sys_icons(s, d, 22, st),
            ))

    # 3. Base Tiny5 font
    tiny5_bdf = REPO_ROOT / "assets" / "fonts" / "Tiny5.bdf"
    tiny5_dst = REPO_ROOT / "assets" / "media" / "tiny5.fnt"
    if tiny5_bdf.is_file():
        jobs.append((tiny5_dst.relative_to(REPO_ROOT).as_posix(), tiny5_dst, [tiny5_bdf, self_path], lambda s=tiny5_bdf, d=tiny5_dst: compile_bdf_font(s, d, "all")))

    # 4. All TOML language catalogs -> assets/media/lang/*.lng
    lang_dir = REPO_ROOT / "assets" / "lang"
    lang_out = REPO_ROOT / "assets" / "media" / "lang"
    if lang_dir.is_dir():
        for src in sorted(lang_dir.glob("*.toml")):
            dst = lang_out / f"{src.stem}.lng"
            jobs.append((
                dst.relative_to(REPO_ROOT).as_posix(),
                dst,
                [src, self_path],
                lambda s=src, d=dst: compile_lang_pack(s, d, None, None, [], 96),
            ))

    results: list[dict[str, object]] = []
    import builtins, threading
    _orig_print = builtins.print
    _suppress_tls = threading.local()

    def _filtered_print(*p_args, **p_kwargs):
        if getattr(_suppress_tls, "quiet", False):
            return
        _orig_print(*p_args, **p_kwargs)

    def _run_one(label: str, dst: Path, inputs: list[Path], fn) -> dict[str, object]:
        t0 = time.monotonic()
        fp = _sha256_files(inputs)
        if not args.force and dst.is_file() and cache.get(label) == fp:
            return {"pack": label, "status": "cached", "size": dst.stat().st_size, "fp": fp, "duration_s": time.monotonic() - t0}
        _suppress_tls.quiet = True
        try:
            fn()
        finally:
            _suppress_tls.quiet = False
        return {"pack": label, "status": "built", "size": dst.stat().st_size, "fp": fp, "duration_s": time.monotonic() - t0}

    max_w = max(1, min(args.jobs, len(jobs))) if jobs else 1
    builtins.print = _filtered_print  # type: ignore[assignment]
    try:
        with cli_ui.LiveStep("MEDIA", f"Building {len(jobs)} media & lang packs ({max_w} jobs)", quiet=args.as_json) as live:
            with concurrent.futures.ThreadPoolExecutor(max_workers=max_w) as pool:
                futs = {pool.submit(_run_one, lbl, dst, inp, fn): lbl for lbl, dst, inp, fn in jobs}
                done = 0
                for fut in concurrent.futures.as_completed(futs):
                    res = fut.result()
                    results.append(res)
                    new_cache[str(res["pack"])] = str(res["fp"])
                    done += 1
                    live.update(f"{done}/{len(jobs)} · {res['pack']} ({res['status']})")
            built_n = sum(1 for r in results if r["status"] == "built")
            cached_n = len(results) - built_n
            live.finish(True, f"{len(results)} media packs ready ({built_n} built, {cached_n} cached)")
    finally:
        builtins.print = _orig_print

    _save_media_cache(new_cache)
    results.sort(key=lambda r: str(r["pack"]))
    total_s = time.monotonic() - t_all
    if args.as_json:
        print(json.dumps({"duration_s": round(total_s, 3), "packs": [{k: v for k, v in r.items() if k != "fp"} for r in results]}, indent=2))
    else:
        cli_ui.table(
            ("Media Pack", "Status", "Size", "Time"),
            (
                (
                    r["pack"],
                    cli_ui.green("built") if r["status"] == "built" else cli_ui.gray("cached"),
                    f"{int(r['size']):,} B",
                    f"{float(r['duration_s']):.2f}s",
                )
                for r in results
            ),
            right_align=(2, 3),
        )
    return cli_ui.EXIT_OK


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        prog="farad media",
        description="Farad .icn / .fnt / .lng parallel media & localization pack compiler",
    )
    sub = ap.add_subparsers(dest="cmd", required=True)

    for alias in ("all", "build"):
        p_all = sub.add_parser(alias, help="Compile all workspace icons, fonts & language packs in parallel with caching")
        p_all.add_argument("-f", "--force", action="store_true", help="Force rebuild even when cached inputs are unchanged")
        p_all.add_argument("-j", "--jobs", type=int, default=min(os.cpu_count() or 4, 8), help="Parallel worker count")
        p_all.add_argument("--json", dest="as_json", action="store_true", help="Emit JSON build summary")

    p_ls = sub.add_parser("list", help="List and verify CRC-16 of all compiled media packs under assets/media/")
    p_ls.add_argument("dir", type=Path, nargs="?", default=REPO_ROOT / "assets" / "media")
    p_ls.add_argument("--json", dest="as_json", action="store_true", help="Emit JSON output")

    p_ic = sub.add_parser("pack-icons", help="Compile ASCII icon catalog into .icn pack")
    p_ic.add_argument("src", type=Path)
    p_ic.add_argument("dst", type=Path)
    p_ic.add_argument("--style", choices=[*SYS_ICON_STYLES, "all"], default="classic")
    p_sys = sub.add_parser("export-sys-icons", help="Export src/gfx/src/assets/icons/system.rs to /sys/icons.icn")
    p_sys.add_argument("src", type=Path, nargs="?", default=Path("src/gfx/src/assets/icons/system.rs"))
    p_sys.add_argument("dst", type=Path, nargs="?", default=Path("assets/media/sys_icons.icn"))
    p_sys.add_argument("--base-id", type=int, default=22)
    p_sys.add_argument("--style", choices=[*SYS_ICON_STYLES, "all"], default="classic")
    p_fn = sub.add_parser("build-tiny5", help="Build compact Tiny5-extended .fnt pack")
    p_fn.add_argument("dst", type=Path)
    p_bdf = sub.add_parser("pack-bdf", help="Compile BDF 2.1 font (Tiny5, Fusion Pixel CJK, Ark Pixel, Misaki) into .fnt")
    p_bdf.add_argument("src", type=Path)
    p_bdf.add_argument("dst", type=Path)
    p_bdf.add_argument(
        "--range",
        default="all",
        help="Preset (all, cyrillic, kana, ja, zh, cjk) or hex ranges (e.g. 0x3000-0x30FF,0x4E00-0x9FFF)",
    )
    p_lng = sub.add_parser("pack-lang", help="Compile TOML localization catalog into binary .lng pack")
    p_lng.add_argument("src", type=Path)
    p_lng.add_argument("dst", type=Path)
    p_lng.add_argument("--code", default=None, help="Override 2-4 char language code (defaults to [meta].code)")
    p_lng.add_argument("--font-hint", type=int, default=None, help="Override companion font bitmask (1=tiny5, 2=cjk_ja, 4=cjk_zh)")
    p_lng.add_argument("--font", type=Path, action="append", default=[], help="Optional .fnt pack(s) for pixel-width linting")
    p_lng.add_argument("--max-px", type=int, default=96, help="Lint threshold in pixels for menu row labels")
    p_lng.add_argument("--no-bpe", action="store_true", help="Emit flat uncompressed LNG1 (for /sys/lang.active)")
    p_chk = sub.add_parser("check-lang", help="Build and validate all TOML catalogs in a directory against a .fnt pack")
    p_chk.add_argument("lang_dir", type=Path)
    p_chk.add_argument("out_dir", type=Path)
    p_chk.add_argument("--font", type=Path, required=True, help="Base .fnt pack (e.g. assets/media/tiny5.fnt) for glyph & width checks")
    p_chk.add_argument("--max-px", type=int, default=96)
    p_bat = sub.add_parser("pack-batteries", help="Compile assets/hardware/batteries.toml into 32-byte BAT1 binary catalog")
    p_bat.add_argument("src", type=Path, nargs="?", default=REPO_ROOT / "assets" / "hardware" / "batteries.toml")
    p_bat.add_argument("dst", type=Path, nargs="?", default=REPO_ROOT / "assets" / "media" / "batteries.bat")
    p_in = sub.add_parser("inspect", help="Inspect, verify CRC-16, and optionally preview .icn, .fnt, or .lng pack")
    p_in.add_argument("file", type=Path)
    p_in.add_argument("--preview", action="store_true", help="Render 1-bit icons in terminal (for .icn packs)")
    p_in.add_argument("--limit", type=int, default=12, help="Max icons to render with --preview (default: 12)")
    p_in.add_argument("--json", dest="as_json", action="store_true", help="Emit JSON metadata")

    args = ap.parse_args(argv)
    if args.cmd in ("all", "build"):
        return _cmd_build_all(args)
    if args.cmd == "list":
        return _cmd_list(args.dir, args.as_json)
    if args.cmd == "pack-icons":
        if args.style == "all":
            out_dir = args.dst if args.dst.is_dir() else args.dst.parent
            stem = args.src.stem if args.dst.is_dir() else args.dst.stem
            for style in SYS_ICON_STYLES:
                fname = f"{stem}.icn" if style == "classic" else f"{stem}_{style}.icn"
                compile_icon_pack(args.src, out_dir / fname, style)
        else:
            compile_icon_pack(args.src, args.dst, args.style)
    elif args.cmd == "export-sys-icons":
        if args.style == "all":
            out_dir = args.dst.parent if args.dst.suffix == ".icn" else args.dst
            for style in SYS_ICON_STYLES:
                fname = "sys_icons.icn" if style == "classic" else f"sys_icons_{style}.icn"
                export_sys_icons(args.src, out_dir / fname, args.base_id, style)
        else:
            export_sys_icons(args.src, args.dst, args.base_id, args.style)
    elif args.cmd == "build-tiny5":
        build_tiny5_font(args.dst)
    elif args.cmd == "pack-bdf":
        compile_bdf_font(args.src, args.dst, args.range)
    elif args.cmd == "pack-lang":
        compile_lang_pack(args.src, args.dst, args.code, args.font_hint, args.font, args.max_px, no_bpe=args.no_bpe)
    elif args.cmd == "check-lang":
        advs = load_font_advances(args.font)
        tomls = sorted(args.lang_dir.glob("*.toml"))
        missing_total = 0
        for src in tomls:
            dst = args.out_dir / f"{src.stem}.lng"
            compile_lang_pack(src, dst, None, None, [args.font], args.max_px)
            doc = tomllib.loads(src.read_text(encoding="utf-8"))
            hint = int(doc.get("meta", {}).get("font_hint", 1))
            if hint == 1:
                missing = set()
                for v in list(doc.get("strings", {}).values()) + list(doc.get("keymap", {}).values()):
                    texts = [v.get("full", ""), v.get("short", "")] if isinstance(v, dict) else [str(v)]
                    for t in texts:
                        for ch in unicodedata.normalize("NFC", t):
                            if ord(ch) >= 0x20 and ord(ch) not in advs:
                                missing.add(ch)
                if missing:
                    missing_total += len(missing)
                    cli_ui.err(f"[MISSING GLYPHS] {src.name}: {''.join(sorted(missing))}")
        if missing_total:
            return cli_ui.EXIT_ERR
        cli_ui.ok(f"Verified {len(tomls)} language packs cleanly (0 collisions, 0 missing glyphs in {args.font.name}).")
    elif args.cmd == "pack-batteries":
        doc = tomllib.loads(args.src.read_text(encoding="utf-8"))
        packs = doc.get("pack", [])
        chem_map = {"li-ion": 0, "li-po": 1, "lifepo4": 2, "external": 3}
        payload = bytearray()
        for pk in packs:
            pid = int(pk["id"]) & 0xFF
            chem = chem_map.get(str(pk.get("chemistry", "li-ion")).lower(), 0)
            cells = int(pk.get("cells", 2)) & 0xFF
            flags = 1 if pk.get("usb_c") else 0
            cap = int(pk.get("capacity_mah", 0)) & 0xFFFF
            nom = int(pk.get("nominal_mv", 7400)) & 0xFFFF
            vmax10 = (int(pk.get("charge_max_mv", 8400)) // 10) & 0xFFFF
            ir = int(pk.get("ir_mohm", 180)) & 0xFFFF
            model_b = str(pk["model"]).encode("ascii")[:12].ljust(12, b"\x00")
            curve = [max(0, min(255, (int(mv) // 10) - 600)) for mv in pk.get("curve_mv", [8200, 7800, 7450, 7150, 6700, 6000])[:6]]
            curve += [0] * (6 - len(curve))
            rec_body = struct.pack("<BBBBHHHH12s6B", pid, chem, cells, flags, cap, nom, vmax10, ir, model_b, *curve)
            assert len(rec_body) == 30
            rec = rec_body + struct.pack("<H", crc16_ccitt(rec_body))
            assert len(rec) == 32
            payload.extend(rec)
        hdr = struct.pack("<4sHHBBBBHH", b"BAT1", 0x0100, len(packs), 32, 0, 0, 0, 0, crc16_ccitt(bytes(payload)))
        assert len(hdr) == 16
        args.dst.parent.mkdir(parents=True, exist_ok=True)
        args.dst.write_bytes(hdr + payload)
        print(f"Packed {len(packs)} battery models (32 B BAT1 records) -> {args.dst} ({len(hdr)+len(payload)} bytes)")
    elif args.cmd == "inspect":
        inspect_pack(args.file, as_json=args.as_json, preview=args.preview, limit=args.limit)
    return cli_ui.EXIT_OK


if __name__ == "__main__":
    cli_ui.run_main(main)
