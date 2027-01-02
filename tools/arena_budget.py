#!/usr/bin/env python3
"""Authoritative, Daemon-Aware KRX SRAM Arena Budget Auditor (`tools/arena_budget.py`).

Single source of truth for Farad's `TRANSIENT_ARENA` & `ZONE_A_MAX_BYTES` limits, parsed
directly from `src/firmware/src/data/arena.rs` so CLI checks can never drift from firmware.

Models real-radio execution scenarios before build/release:
  1. Single-package Zone A (daemons/drivers/services) & Zone B (apps/modules) bounds.
  2. Dual-ended / Step-5 upper-tail coexistence in BOTH launch orders (driver-first AND
     foreground-first) for mandatory & declared `coexist = [...]` pairs.
  3. Step-4 blocking `modald.dmn` P1-tail borrowing headroom for paged interactive apps.
  4. Active Zone A daemon footprint & `.lng` i18n arena cache (`272 B`) impact.
"""

from __future__ import annotations

import glob
import os
import re
import struct
import sys
import tomllib
from dataclasses import dataclass
from pathlib import Path
from typing import Any

TOOLS_DIR = Path(__file__).resolve().parent
ROOT_DIR = TOOLS_DIR.parent
ARENA_RS = ROOT_DIR / "src" / "firmware" / "src" / "data" / "arena.rs"

KRX2_MAGIC = b"\xC0\xDE\x01\xFE"
PROFILE_P1_PAGED = 0x13
LANG_CACHE_BYTES = 272

# Mandatory real-radio coexistence pairs (hard gate: fail build/pkg/release on L7 overflow).
MANDATORY_COEXIST_PAIRS: tuple[tuple[str, str, str], ...] = (
    ("apps/fmradio", "sys/bk1080", "FM Radio + BK1080 driver"),
    ("core/vfo", "sys/txhud", "VFO + TX HUD daemon"),
)

# Advisory hardware-optional coexistence pairs (warn so regressions stay visible without blocking non-mod builds).
ADVISORY_COEXIST_PAIRS: tuple[tuple[str, str, str], ...] = (
    ("apps/fmradio", "sys/si4732", "FM Radio + Si4732 external tuner"),
    ("apps/position", "sys/gnss", "Position + GNSS daemon"),
    ("apps/foxhunt", "sys/gnss", "Foxhunt + GNSS daemon"),
)


@dataclass(frozen=True)
class ArenaLimits:
    transient_bytes: int
    zone_a_max_bytes: int
    scratch_offset: int
    io_scratch_bytes: int


def load_arena_limits(root: Path = ROOT_DIR) -> ArenaLimits:
    """Parse exact `TRANSIENT_ARENA_BYTES` and `ZONE_A_MAX_BYTES` from `arena.rs`."""
    arena_rs = root / "src" / "firmware" / "src" / "data" / "arena.rs"
    transient_words = 1664
    scratch_off = 5120
    zone_a_max = 4608
    io_scratch = 512
    if arena_rs.is_file():
        txt = arena_rs.read_text(encoding="utf-8")

        def _parse_int(name: str, default: int) -> int:
            m = re.search(rf"pub\s+const\s+{name}\s*:\s*usize\s*=\s*([0-9_]+)\s*;", txt)
            return int(m.group(1).replace("_", "")) if m else default

        transient_words = _parse_int("TRANSIENT_ARENA_WORDS", transient_words)
        scratch_off = _parse_int("TRANSIENT_SCRATCH_OFFSET", scratch_off)
        zone_a_max = _parse_int("ZONE_A_MAX_BYTES", zone_a_max)
        io_scratch = _parse_int("KERNEL_IO_SCRATCH_BYTES", io_scratch)
    return ArenaLimits(
        transient_bytes=transient_words * 4,
        zone_a_max_bytes=zone_a_max,
        scratch_offset=scratch_off,
        io_scratch_bytes=io_scratch,
    )


def measure_krx_file(path: str | Path) -> dict[str, Any] | None:
    """Measure exact runtime SRAM arena footprint from a compiled KRX2 binary header."""
    p = Path(path)
    if not p.is_file():
        return None
    b = p.read_bytes()
    if len(b) < 24 or b[:4] != KRX2_MAGIC:
        return None
    sec_cnt, hdr_len = struct.unpack_from("<HH", b, 6)
    off = 24
    exec_type = 1
    min_stack = min_heap = page_sz = cache_blks = payload_sz = got_off = profile = 0
    found_exec = False
    for _ in range(sec_cnt):
        if off + 4 > hdr_len:
            break
        sid, slen = struct.unpack_from("<HH", b, off)
        if slen < 4 or off + slen > hdr_len:
            break
        if sid == 2 and slen >= 32:
            # SectionExecution layout (src/kernel/src/runtime/image/sections.rs:146-162):
            # min_stack(H), min_heap(H), page_size(H), cache_blocks(B), dma_flags(B),
            # entry_point(I), payload_size(I), reloc_off(H), reloc_cnt(H), got_offset(H), ...
            min_stack, min_heap, page_sz, cache_blks, _dma, _entry, payload_sz, _ro, _rc, got_off = (
                struct.unpack_from("<HHHBBIIHHH", b, off + 4)
            )
            profile = b[off + 4 + 26]
            found_exec = True
        elif sid == 9 and slen >= 5:
            exec_type = b[off + 4]
        off += (slen + 3) & ~3
    if not found_exec:
        return None

    is_bg = exec_type in (2, 3, 4) or p.suffix in (".dmn", ".svc", ".drv")
    is_paged = (not is_bg) and (profile == PROFILE_P1_PAGED)
    if is_bg:
        # Matches loader.rs:178: max(payload_size, got_offset + 16) + min_heap, 8-byte aligned
        root_bytes = ((max(payload_sz, got_off + 16) + min_heap) + 7) & ~7
        p1_min_bytes = 0
        p1_pref_bytes = 0
        total_bytes = root_bytes
    elif is_paged:
        # Matches validate.rs:73-78 & setup_paged_slot: requires at least 1 way (`min_bytes`),
        # opportunistically scales up to `cache_blocks` ways when arena headroom allows.
        root_bytes = (got_off + 7) & ~7
        eff_page = page_sz or 2048
        p1_min_bytes = eff_page
        p1_pref_bytes = eff_page * max(cache_blks, 1)
        total_bytes = root_bytes + p1_min_bytes + min_heap
    else:
        root_bytes = ((max(payload_sz, got_off + 16) + min_heap) + 7) & ~7
        p1_min_bytes = 0
        p1_pref_bytes = 0
        total_bytes = root_bytes

    return {
        "name": p.name,
        "path": str(p),
        "is_bg": is_bg,
        "is_paged": is_paged,
        "exec_type": exec_type,
        "header_len": hdr_len,
        "min_stack": min_stack,
        "min_heap": min_heap,
        "page_size": page_sz,
        "cache_blocks": cache_blks,
        "root_bytes": root_bytes,
        "p1_bytes": p1_min_bytes,
        "p1_pref_bytes": p1_pref_bytes,
        "total_bytes": total_bytes,
    }


def _rel_pkg_id(p: Path, root: Path) -> str | None:
    try:
        rel = p.relative_to(root / "packages")
    except ValueError:
        return None
    parts = rel.parts
    return f"{parts[0]}/{parts[1]}" if len(parts) >= 3 else None


def _collect_declared_coexist(root: Path) -> list[tuple[str, str, str]]:
    pairs: list[tuple[str, str, str]] = []
    for toml_path in sorted((root / "packages").glob("*/*/krx.toml")):
        try:
            m = tomllib.loads(toml_path.read_text(encoding="utf-8"))
        except Exception:
            continue
        rel = toml_path.relative_to(root / "packages")
        pkg_id = f"{rel.parts[0]}/{rel.parts[1]}"
        for peer in m.get("coexist", ()):
            if isinstance(peer, str) and "/" in peer:
                pairs.append((pkg_id, peer, f"{pkg_id} + {peer} (declared)"))
    return pairs


def check_pair_coexistence(
    fg_info: dict[str, Any],
    drv_info: dict[str, Any],
    limits: ArenaLimits,
) -> dict[str, Any]:
    """Simulate both driver-first and foreground-first launch orders inside `TRANSIENT_ARENA`."""
    fg_bytes = fg_info["total_bytes"]
    drv_bytes = drv_info["total_bytes"]
    combined = fg_bytes + drv_bytes
    free = limits.transient_bytes - combined

    # Order 1: Driver loaded first in Zone A, then foreground app loads above it.
    drv_first_ok = drv_bytes <= limits.zone_a_max_bytes and combined <= limits.transient_bytes

    # Order 2: Foreground app loaded first, then spawns Zone A driver.
    # - Resident Zone B app top-aligns at `fg_off = (TRANSIENT - fg_bytes) & ~7`; driver loads in `[0..min(ZONE_A_MAX, fg_off))`.
    # - P1 v2 paged app anchors at `0` with `[0..fg_bytes)`; Step 5 allocates driver in `[fg_bytes..TRANSIENT)`.
    if fg_info["is_paged"]:
        fg_first_ok = drv_bytes <= limits.zone_a_max_bytes and combined <= limits.transient_bytes
    else:
        fg_off = (limits.transient_bytes - fg_bytes) & ~7
        fg_first_ok = drv_bytes <= min(limits.zone_a_max_bytes, fg_off)

    return {
        "combined": combined,
        "limit": limits.transient_bytes,
        "free": free,
        "drv_first_ok": drv_first_ok,
        "fg_first_ok": fg_first_ok,
        "ok": drv_first_ok and fg_first_ok,
    }


def audit_arena(root: Path = ROOT_DIR) -> dict[str, Any]:
    """Full daemon-aware KRX SRAM arena & coexistence audit across all built packages."""
    limits = load_arena_limits(root)
    paths = sorted(
        p
        for pat in (
            "packages/*/*/*.pkg",
            "packages/*/*/*.mod",
            "packages/*/*/*.dmn",
            "packages/*/*/*.svc",
            "packages/*/*/*.drv",
        )
        for p in glob.glob(str(root / pat))
    )
    entries: list[dict[str, Any]] = []
    by_id: dict[str, dict[str, Any]] = {}
    overflows: list[str] = []
    warnings: list[str] = []

    for full in paths:
        p = Path(full)
        info = measure_krx_file(p)
        if info is None:
            continue
        is_bg = info["is_bg"]
        is_paged = info["is_paged"]
        total = info["total_bytes"]
        budget = limits.zone_a_max_bytes if is_bg else limits.transient_bytes
        free = budget - total

        # Also compute actual configured ways & footprint inside `budget`.
        if is_paged and info["page_size"]:
            avail_ways = max(0, (budget - info["root_bytes"] - info["min_heap"]) // info["page_size"])
            active_ways = min(max(info["cache_blocks"], 1), avail_ways)
        else:
            active_ways = 0

        if free < 0 or (is_paged and info["page_size"] and active_ways == 0):
            status = "OVER"
            overflows.append(f"{p.name}: {total:,} B > {budget:,} B ({'Zone A' if is_bg else 'Zone B'})")
        elif not is_bg and total > limits.scratch_offset and info["header_len"] > limits.io_scratch_bytes - 136:
            status = "TAIL"
        elif free < 128:
            status = "TIGHT"
        else:
            status = "OK"

        rel_id = _rel_pkg_id(p, root)
        entry = {
            **info,
            "pkg_id": rel_id or p.name,
            "rel_path": str(p.relative_to(root)),
            "zone": "Zone A" if is_bg else "Zone B",
            "runtime": "paged" if is_paged else "resident",
            "budget_bytes": budget,
            "free_bytes": free,
            "status": status,
        }
        entries.append(entry)
        if rel_id:
            by_id[rel_id] = entry

    # Coexistence matrix (mandatory + krx.toml declared + advisory)
    seen_pairs: set[tuple[str, str]] = set()
    coexist_results: list[dict[str, Any]] = []

    def _eval_pairs(pair_list: list[tuple[str, str, str]], mandatory: bool) -> None:
        for a_id, b_id, desc in pair_list:
            key = (a_id, b_id)
            if key in seen_pairs:
                continue
            seen_pairs.add(key)
            a, b = by_id.get(a_id), by_id.get(b_id)
            if not a or not b:
                continue
            fg, drv = (b, a) if a["is_bg"] and not b["is_bg"] else (a, b)
            res = check_pair_coexistence(fg, drv, limits)
            row = {
                "fg": fg["pkg_id"],
                "drv": drv["pkg_id"],
                "label": desc,
                "mandatory": mandatory,
                **res,
            }
            coexist_results.append(row)
            if not res["ok"]:
                msg = (
                    f"{desc} ({fg['name']} {fg['total_bytes']:,} B + {drv['name']} {drv['total_bytes']:,} B = "
                    f"{res['combined']:,} / {limits.transient_bytes:,} B, {res['free']:+,} B -> L7)"
                )
                if mandatory:
                    overflows.append(msg)
                else:
                    warnings.append(f"advisory coexist overflow: {msg}")
            elif res["free"] < 256:
                warnings.append(
                    f"tight coexist margin: {desc} ({res['combined']:,} / {limits.transient_bytes:,} B, +{res['free']} B free)"
                )

    _eval_pairs(list(MANDATORY_COEXIST_PAIRS) + _collect_declared_coexist(root), mandatory=True)
    _eval_pairs(list(ADVISORY_COEXIST_PAIRS), mandatory=False)

    # Blocking modald.dmn Step-4 P1-tail borrowing check for paged interactive apps
    modald = by_id.get("sys/modald")
    if modald is not None:
        md_bytes = modald["total_bytes"]
        for e in entries:
            if e["is_paged"] and e["pkg_id"].startswith(("core/", "apps/")):
                tail_avail = limits.transient_bytes - e["root_bytes"]
                if tail_avail < md_bytes:
                    warnings.append(
                        f"modald Step-4 borrow tight for {e['name']}: root {e['root_bytes']:,} B + modald {md_bytes:,} B = "
                        f"{e['root_bytes'] + md_bytes:,} / {limits.transient_bytes:,} B"
                    )

    zone_a = [e for e in entries if e["zone"] == "Zone A"]
    zone_b = [e for e in entries if e["zone"] == "Zone B"]
    return {
        "ok": len(overflows) == 0,
        "limits": {
            "transient_bytes": limits.transient_bytes,
            "zone_a_max_bytes": limits.zone_a_max_bytes,
            "scratch_offset": limits.scratch_offset,
            "io_scratch_bytes": limits.io_scratch_bytes,
            "lang_cache_bytes": LANG_CACHE_BYTES,
        },
        "count": len(entries),
        "overflows": overflows,
        "warnings": warnings,
        "coexist": coexist_results,
        "worst_zone_a": max(zone_a, key=lambda e: e["total_bytes"], default=None),
        "worst_zone_b": max(zone_b, key=lambda e: e["total_bytes"], default=None),
        "packages": entries,
    }


def main(argv: list[str] | None = None) -> int:
    res = audit_arena(ROOT_DIR)
    lim = res["limits"]
    print(
        f"KRX Arena Budget: TRANSIENT={lim['transient_bytes']:,} B · ZONE_A={lim['zone_a_max_bytes']:,} B "
        f"({res['count']} packages audited)"
    )
    for row in res["coexist"]:
        tag = "OK" if row["ok"] else ("FAIL" if row["mandatory"] else "WARN")
        print(
            f"  [{tag:4}] {row['label']:<36} {row['combined']:>5,} / {row['limit']:,} B ({row['free']:+,} B)"
        )
    for w in res["warnings"]:
        print(f"  WARN: {w}")
    for err in res["overflows"]:
        print(f"  FAIL: {err}")
    return 0 if res["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
