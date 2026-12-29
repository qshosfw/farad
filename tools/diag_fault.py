#!/usr/bin/env python3
"""Farad Zero-Guesswork Fault, Arena & Live-Radio Diagnostic Tool (`./farad diag`).

Eliminates manual `nm`/hex/pixel guesswork when diagnosing a Cortex-M0+ HardFault,
a KRX `APP FAULT: Home +0x1A00` dialog, or an emulator `fault_frame`:

  - Accepts raw fault strings (`"APP FAULT: Home +0x1A00"`) or multiple addresses (`PC LR`)
  - Resolves ROM addresses (`0x0800xxxx`) to demangled Rust symbol + offset + source line
  - Maps SRAM / `+0xXXXX` arena offsets directly into `TRANSIENT_ARENA` regions:
      Zone A / Zone B, scratch_tail (`0x1400..0x1A00`), or `KERNEL_IO_SCRATCH` (`+0x1A00`)
  - `--arena`: Static KRX Arena Headroom Auditor across all built `.pkg` & `.dmn` packages
  - `--map`:   Exact SRAM layout of `TRANSIENT_ARENA` & `KERNEL_IO_SCRATCH` from release ELF
  - `--live`:  Read-only RigWire health, storage wear & daemon audit of a connected radio

Usage:
    ./farad diag +0x1A00                         # Decode KRX fault offset
    ./farad diag "APP FAULT: Home +0x1A00"       # Parse full radio fault dialog directly
    ./farad diag 0x08005001 0x20003420           # Symbolize multiple ROM/SRAM addresses
    ./farad diag --arena                         # Audit all .pkg/.dmn arena headroom
    ./farad diag --map                           # Print SRAM arena & scratch regions
    ./farad diag --live [/dev/ttyACM0]           # Audit connected radio over RigWire
"""

from __future__ import annotations

import argparse
import bisect
import glob
import json
import re
import struct
import subprocess
import sys
from pathlib import Path
from typing import Any

TOOLS_DIR = Path(__file__).resolve().parent
ROOT_DIR = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
import toolchain  # noqa: E402

DEFAULT_ELF = ROOT_DIR / "target" / "thumbv6m-none-eabi" / "release" / "firmware"
TRANSIENT_ARENA_BYTES = 6656  # 0x1A00
TRANSIENT_SCRATCH_OFFSET = 5120  # 0x1400
KERNEL_IO_SCRATCH_BYTES = 512  # 0x0200
ZONE_A_ARENA_BYTES = 4096  # 0x1000

_TOKEN_RE = re.compile(r"\+0x[0-9a-fA-F]+|0x[0-9a-fA-F]+")
_SYM_CACHE: dict[Path, tuple[list[int], list[tuple[int, str, str]]]] = {}


def _load_symbols(elf: Path) -> tuple[list[int], list[tuple[int, str, str]]]:
    """Load and cache sorted `(addr, kind, name)` symbols from ELF via `llvm-nm`."""
    if elf in _SYM_CACHE:
        return _SYM_CACHE[elf]
    nm = toolchain.find_llvm_tool("llvm-nm", ("arm-none-eabi-nm", "nm"))
    if not nm or not elf.is_file():
        return [], []
    try:
        out = subprocess.check_output([nm, "-n", "-C", str(elf)], text=True, errors="replace")
    except Exception:
        try:
            out = subprocess.check_output([nm, "-n", str(elf)], text=True, errors="replace")
        except Exception:
            return [], []
    addrs: list[int] = []
    syms: list[tuple[int, str, str]] = []
    for line in out.splitlines():
        parts = line.split(None, 2)
        if len(parts) < 3:
            continue
        try:
            a = int(parts[0], 16)
        except ValueError:
            continue
        addrs.append(a)
        syms.append((a, parts[1], parts[2]))
    _SYM_CACHE[elf] = (addrs, syms)
    return addrs, syms


def _addr2line(elf: Path, addr: int) -> str | None:
    tool = toolchain.find_llvm_tool("llvm-addr2line", ("arm-none-eabi-addr2line", "addr2line"))
    if not tool or not elf.is_file():
        return None
    try:
        out = subprocess.check_output(
            [tool, "-e", str(elf), "-f", "-C", "-s", f"{addr:#x}"],
            text=True,
            errors="replace",
            timeout=2.0,
        ).strip().splitlines()
        if len(out) >= 2 and out[1] not in ("??:0", "??:?"):
            return f"{out[0]} ({out[1]})"
    except Exception:
        pass
    return None


def _find_arena_base(syms: list[tuple[int, str, str]]) -> int | None:
    for a, _k, name in syms:
        if "TRANSIENT_ARENA" in name:
            return a
    return None


def extract_tokens(raw_args: list[str]) -> list[str]:
    """Extract `+0x...` / `0x...` tokens from raw fault dialog strings or CLI arguments."""
    tokens: list[str] = []
    for arg in raw_args:
        found = _TOKEN_RE.findall(arg)
        if found:
            tokens.extend(found)
        else:
            s = arg.strip()
            if s:
                tokens.append(s)
    return tokens


def classify_arena_offset(off: int) -> str:
    """Classify a byte offset relative to `TRANSIENT_ARENA` base."""
    if off < 0:
        return f"below TRANSIENT_ARENA ({off} B) — static BSS/stack corruption"
    if off < TRANSIENT_SCRATCH_OFFSET:
        return f"TRANSIENT_ARENA +0x{off:04X} ({off} B) — Zone A daemons or Zone B app root/P1"
    if off < TRANSIENT_ARENA_BYTES:
        return (
            f"TRANSIENT_ARENA +0x{off:04X} ({off} B) — TOP SCRATCH TAIL (0x1400..0x1A00)! "
            "Check for P1 cache overlap with scratch tail or oversized root"
        )
    if off < TRANSIENT_ARENA_BYTES + KERNEL_IO_SCRATCH_BYTES:
        return (
            f"TRANSIENT_ARENA +0x{off:04X} ({off} B) — PAST END OF ARENA into `KERNEL_IO_SCRATCH`! "
            "Likely P1 block overwritten by scratch tail or execution skid past arena top"
        )
    return f"TRANSIENT_ARENA +0x{off:04X} ({off} B) — past arena into firmware SRAM/stack"


def resolve_address(raw: str, elf: Path = DEFAULT_ELF) -> dict[str, Any]:
    addrs, syms = _load_symbols(elf)
    arena_base = _find_arena_base(syms)
    s = raw.strip()
    is_rel = s.startswith("+")
    val = int(s.lstrip("+"), 0)

    if is_rel:
        abs_addr = (arena_base + val) if arena_base is not None else None
        return {
            "input": raw,
            "kind": "arena_offset",
            "offset": val,
            "abs_addr": abs_addr,
            "arena_base": arena_base,
            "diagnosis": classify_arena_offset(val),
        }

    sym_str = None
    if addrs:
        idx = bisect.bisect_right(addrs, val) - 1
        if idx >= 0:
            sa, sk, sname = syms[idx]
            delta = val - sa
            if delta < 0x4000:
                sym_str = f"{sname} + 0x{delta:x} [{sk}]"
    src = _addr2line(elf, val & ~1) if 0x0800_0000 <= val < 0x0804_0000 else None
    arena_diag = None
    note = None
    if 0x0800_0000 <= val < 0x0800_2800 and not sym_str:
        note = "bootloader region (< 0x08002800, outside firmware ELF)"
    if arena_base is not None and 0x2000_0000 <= val < 0x2000_4000:
        rel = val - arena_base
        if -0x400 <= rel <= 0x2400:
            arena_diag = classify_arena_offset(rel)
    return {
        "input": raw,
        "kind": "rom" if 0x0800_0000 <= val < 0x0804_0000 else "sram" if 0x2000_0000 <= val < 0x2000_4000 else "other",
        "abs_addr": val,
        "symbol": sym_str,
        "source": src,
        "arena_diagnosis": arena_diag,
        "note": note,
    }


def arena_memory_map(elf: Path = DEFAULT_ELF) -> dict[str, Any]:
    """Return key SRAM arena & scratch regions from the compiled ELF."""
    _addrs, syms = _load_symbols(elf)
    arena_base = _find_arena_base(syms)
    io_scratch = next((a for a, _k, n in syms if "KERNEL_IO_SCRATCH" in n), None)
    regions: list[dict[str, Any]] = []
    if arena_base is not None:
        regions.extend([
            {"name": "Zone A + Zone B (root/P1)", "start": arena_base, "end": arena_base + TRANSIENT_SCRATCH_OFFSET, "size": TRANSIENT_SCRATCH_OFFSET},
            {"name": "Arena scratch tail", "start": arena_base + TRANSIENT_SCRATCH_OFFSET, "end": arena_base + TRANSIENT_ARENA_BYTES, "size": TRANSIENT_ARENA_BYTES - TRANSIENT_SCRATCH_OFFSET},
        ])
    if io_scratch is not None:
        regions.append({"name": "KERNEL_IO_SCRATCH", "start": io_scratch, "end": io_scratch + KERNEL_IO_SCRATCH_BYTES, "size": KERNEL_IO_SCRATCH_BYTES})
    return {"elf": str(elf), "arena_base": arena_base, "kernel_io_scratch": io_scratch, "regions": regions}


def audit_arena_packages(root: Path = ROOT_DIR) -> dict[str, Any]:
    """Static KRX Arena Headroom Auditor across all built `.pkg`/`.dmn`/`.svc`/`.drv` packages."""
    paths = sorted(
        p
        for pat in (
            "packages/*/*/*.pkg",
            "packages/*/*/*.dmn",
            "packages/*/*/*.svc",
            "packages/*/*/*.drv",
        )
        for p in glob.glob(str(root / pat))
    )
    entries: list[dict[str, Any]] = []
    overflows: list[str] = []

    for full in paths:
        p = Path(full)
        b = p.read_bytes()
        if len(b) < 24 or b[:4] != b"\xC0\xDE\x01\xFE":
            continue
        hdr_len = struct.unpack_from("<H", b, 8)[0]
        off = 24
        exec_type = 1
        min_heap = page_sz = cache_blks = payload_sz = got_off = profile = 0
        while off + 4 <= hdr_len:
            sid, slen = struct.unpack_from("<HH", b, off)
            if slen < 4 or off + slen > hdr_len:
                break
            if sid == 2 and slen >= 32:
                _ms, min_heap, page_sz, cache_blks, _dma, _entry, payload_sz, _ro, _rc, got_off = (
                    struct.unpack_from("<HHHBBIIHHH", b, off + 4)
                )
                profile = b[off + 4 + 26]
            elif sid == 9 and slen >= 8:
                exec_type = b[off + 4]
            off += (slen + 3) & ~3

        is_bg = exec_type in (2, 3, 4) or p.suffix in (".dmn", ".svc", ".drv")
        is_paged = profile == 0x13
        root_bytes = (max(payload_sz, got_off) + min_heap + 7) & ~7
        budget = ZONE_A_ARENA_BYTES if is_bg else TRANSIENT_ARENA_BYTES
        req_slots = max(1, cache_blks) if is_paged and page_sz else 0
        avail_for_p1 = max(0, budget - root_bytes)
        active_slots = min(req_slots, avail_for_p1 // page_sz) if is_paged and page_sz else 0
        p1_bytes = (page_sz * max(1, active_slots)) if is_paged and page_sz else 0
        total = root_bytes + p1_bytes
        free = budget - total
        if free < 0 or (is_paged and page_sz and active_slots == 0):
            status = "OVER"
            overflows.append(f"{p.name}: {total} B > {budget} B")
        elif not is_bg and total > TRANSIENT_SCRATCH_OFFSET:
            status = "TAIL"
        elif free < 128:
            status = "TIGHT"
        else:
            status = "OK"

        entries.append({
            "name": p.name,
            "path": str(p.relative_to(root)),
            "zone": "Zone A" if is_bg else "Zone B",
            "runtime": "paged" if is_paged else "resident",
            "root_bytes": root_bytes,
            "p1_bytes": p1_bytes,
            "total_bytes": total,
            "budget_bytes": budget,
            "free_bytes": free,
            "status": status,
        })

    zone_a = [e for e in entries if e["zone"] == "Zone A"]
    zone_b = [e for e in entries if e["zone"] == "Zone B"]
    max_a = max(zone_a, key=lambda e: e["total_bytes"], default=None)
    max_b = max(zone_b, key=lambda e: e["total_bytes"], default=None)
    return {
        "ok": len(overflows) == 0,
        "count": len(entries),
        "overflows": overflows,
        "worst_zone_a": max_a,
        "worst_zone_b": max_b,
        "packages": entries,
    }


def format_fault_frame(frame: list[int] | None, elf: Path = DEFAULT_ELF) -> str:
    """Turn an emulator `fault_frame` `[r0, r1, r2, r3, r12, lr, pc, xpsr]` into root-cause lines."""
    if not frame or len(frame) < 8:
        return "No hardware fault frame captured."
    r0, r1, r2, r3, r12, lr, pc, xpsr = [int(x) for x in frame[:8]]
    pc_info = resolve_address(f"{pc:#x}", elf)
    lr_info = resolve_address(f"{lr:#x}", elf)
    lines = [
        f"  HardFault Frame: PC={pc:#010x}  LR={lr:#010x}  xPSR={xpsr:#010x}",
        f"                   R0={r0:#010x}  R1={r1:#010x}  R2={r2:#010x}  R3={r3:#010x}  R12={r12:#010x}",
        f"  PC -> {pc_info.get('source') or pc_info.get('symbol') or 'unknown'}",
    ]
    if pc_info.get("arena_diagnosis"):
        lines.append(f"        {pc_info['arena_diagnosis']}")
    lines.append(f"  LR -> {lr_info.get('source') or lr_info.get('symbol') or 'unknown'}")
    if lr_info.get("arena_diagnosis"):
        lines.append(f"        {lr_info['arena_diagnosis']}")
    return "\n".join(lines)


def audit_live_radio(port: str | None = None) -> dict[str, Any]:
    """Read-only diagnostic snapshot of a connected physical radio over RigWire."""
    import rigwire

    if not port:
        cands = sorted(glob.glob("/dev/ttyACM*") + glob.glob("/dev/ttyUSB*"))
        if not cands:
            raise RuntimeError("No USB serial radio found (/dev/ttyACM* or /dev/ttyUSB*)")
        port = cands[0]

    cli = rigwire.RigWireClient(port, timeout=3.0)
    try:
        hello = cli.hello()
        telem = cli.get_system_telemetry()
        raw_st = cli.handle_get(rigwire.DOMAIN_STORAGE, 0, 0)
        files, used_s, free_s, del_s, wear, tot_s = struct.unpack("<HHHHIH", raw_st[:14])
        apps = cli.ls("/apps")
        pkgs = [e for e in apps if e["name"].endswith(".pkg")]
        dmns = [e for e in apps if e["name"].endswith((".dmn", ".svc", ".drv"))]
        return {
            "port": port,
            "hello": hello,
            "telemetry": telem,
            "storage": {
                "active_files": files,
                "used_sectors": used_s,
                "free_sectors": free_s,
                "deleted_sectors": del_s,
                "wear_cycles": wear,
                "total_sectors": tot_s,
            },
            "apps_count": len(pkgs),
            "daemons": [(e["name"], e["size"]) for e in dmns],
            "top_pkgs": sorted([(e["name"], e["size"]) for e in pkgs], key=lambda x: -x[1])[:8],
        }
    finally:
        cli.close()


def _render_arena(rep: dict[str, Any], *, summary_only: bool = False) -> int:
    if summary_only:
        wa = rep.get("worst_zone_a")
        wb = rep.get("worst_zone_b")
        a_str = f"ZoneA={wa['name']} {wa['total_bytes']}/{wa['budget_bytes']}B" if wa else "ZoneA=none"
        b_str = f"ZoneB={wb['name']} {wb['total_bytes']}/{wb['budget_bytes']}B" if wb else "ZoneB=none"
        tag = "ARENA OK" if rep["ok"] else "ARENA OVERFLOW"
        print(f"{tag}: {rep['count']} pkgs · {a_str} · {b_str}")
        return 0 if rep["ok"] else cli_ui.EXIT_ERR

    cli_ui.header("Farad KRX Arena Headroom Auditor", f"{rep['count']} built packages · TRANSIENT_ARENA {TRANSIENT_ARENA_BYTES:,} B")
    wa = rep.get("worst_zone_a")
    wb = rep.get("worst_zone_b")
    if wa:
        print(cli_ui.memory_bar("ZONE A", wa["total_bytes"], wa["budget_bytes"]))
        print(cli_ui.gray(f"  Peak daemon: {wa['name']} ({wa['free_bytes']:+d} B free)"))
    if wb:
        print(cli_ui.memory_bar("ZONE B", wb["total_bytes"], wb["budget_bytes"]))
        print(cli_ui.gray(f"  Peak app:    {wb['name']} ({wb['root_bytes']} B root + {wb['p1_bytes']} B P1 · {wb['free_bytes']:+d} B free)"))
    print()

    def _status_badge(st: str) -> str:
        if st == "OVER":
            return cli_ui.red("OVER")
        if st == "TIGHT":
            return cli_ui.yellow("TIGHT")
        if st == "TAIL":
            return cli_ui.cyan("TAIL")
        return cli_ui.green("OK")

    cli_ui.table(
        ("Package", "Zone", "Mode", "Root/Slot", "P1 Page", "Total", "Free", "Status"),
        (
            (
                e["name"],
                e["zone"],
                e["runtime"],
                f"{e['root_bytes']:,} B",
                f"{e['p1_bytes']:,} B" if e["p1_bytes"] else "—",
                f"{e['total_bytes']:,} B",
                f"{e['free_bytes']:+,} B",
                _status_badge(e["status"]),
            )
            for e in sorted(rep["packages"], key=lambda x: (x["zone"], -x["total_bytes"]))
        ),
        right_align=(3, 4, 5, 6),
    )
    print()
    if rep["ok"]:
        cli_ui.ok(f"All {rep['count']} packages fit within arena bounds (TAIL = spans 0x1400..0x1A00 scratch tail).")
        return 0
    cli_ui.err(f"Arena overflow in {len(rep['overflows'])} package(s): {', '.join(rep['overflows'])}")
    return cli_ui.EXIT_ERR


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Farad zero-guesswork fault, arena & live-radio diagnostics")
    ap.add_argument("targets", nargs="*", help="Addresses (0x0800xxxx), arena offsets (+0x1A00), or raw fault text")
    ap.add_argument("--elf", type=Path, default=DEFAULT_ELF, help="Firmware ELF for symbolization")
    ap.add_argument("--arena", action="store_true", help="Audit all built .pkg/.dmn packages against TRANSIENT_ARENA")
    ap.add_argument("--summary", action="store_true", help="Compact one-line summary (for --arena)")
    ap.add_argument("--map", action="store_true", help="Print TRANSIENT_ARENA & KERNEL_IO_SCRATCH SRAM map")
    ap.add_argument("--live", nargs="?", const="", default=None, help="Audit connected radio (optional port)")
    ap.add_argument("--json", action="store_true", help="Emit JSON output")
    args = ap.parse_args(argv)

    if args.arena:
        rep = audit_arena_packages()
        if args.json:
            print(json.dumps(rep, indent=2))
            return 0 if rep["ok"] else cli_ui.EXIT_ERR
        return _render_arena(rep, summary_only=args.summary)

    if args.map:
        m = arena_memory_map(args.elf)
        if args.json:
            print(json.dumps(m, indent=2))
            return 0
        cli_ui.header("Farad SRAM Arena Map", str(args.elf.name))
        if not m["regions"]:
            cli_ui.err(f"Could not find TRANSIENT_ARENA in {args.elf} (run `./farad build`).")
            return cli_ui.EXIT_ERR
        cli_ui.table(
            ("Region", "Start", "End", "Size"),
            ((r["name"], f"{r['start']:#010x}", f"{r['end']:#010x}", f"{r['size']:,} B") for r in m["regions"]),
            right_align=(3,),
        )
        print()
        return 0

    if args.live is not None:
        try:
            rep = audit_live_radio(args.live or None)
        except Exception as exc:
            if args.json:
                print(json.dumps({"error": str(exc)}, indent=2))
            else:
                cli_ui.err(str(exc))
            return cli_ui.EXIT_ERR
        if args.json:
            print(json.dumps(rep, indent=2))
            return 0
        cli_ui.header("Farad Live Radio Diagnostic Audit", rep["port"])
        t = rep["telemetry"]
        s = rep["storage"]
        cli_ui.kv("SysClk / Uptime", f"{t.get('sysclk_hz', 0) // 1_000_000} MHz · {t.get('uptime_ms', 0) / 1000.0:.1f}s")
        cli_ui.kv("Battery", f"{t.get('battery_mv', 0)} mV ({t.get('battery_pct', 0)}%)")
        cli_ui.kv("Active App", str(t.get("active_app", "?")))
        cli_ui.kv("KernFS", f"{s['used_sectors']} used · {s['free_sectors']} free · {s['deleted_sectors']} dirty / {s['total_sectors']} sectors (wear {s['wear_cycles']})")
        cli_ui.kv("Packages", f"{rep['apps_count']} apps · {len(rep['daemons'])} daemons/drivers")
        if rep["daemons"]:
            cli_ui.kv("Daemons", ", ".join(f"{n} ({sz} B)" for n, sz in rep["daemons"]))
        return 0

    tokens = extract_tokens(args.targets)
    if not tokens:
        ap.print_help()
        return cli_ui.EXIT_USAGE

    results: list[dict[str, Any]] = []
    for tok in tokens:
        try:
            results.append(resolve_address(tok, args.elf))
        except ValueError as exc:
            if args.json:
                print(json.dumps({"error": f"Invalid address/offset '{tok}': {exc}"}, indent=2))
            else:
                cli_ui.err(f"Invalid address/offset '{tok}': {exc}")
            return cli_ui.EXIT_ERR

    if args.json:
        print(json.dumps(results[0] if len(results) == 1 else results, indent=2))
        return 0

    cli_ui.header("Farad Fault & Arena Symbolizer", " · ".join(tokens))
    for i, res in enumerate(results):
        if len(results) > 1:
            cli_ui.section(f"[{i + 1}/{len(results)}] {res['input']}")
        if res.get("abs_addr") is not None:
            cli_ui.kv("Address", f"{res['abs_addr']:#010x} ({res['kind']})")
        if res.get("symbol"):
            cli_ui.kv("Symbol", res["symbol"])
        if res.get("source"):
            cli_ui.kv("Source", res["source"])
        if res.get("diagnosis"):
            cli_ui.kv("Arena Map", res["diagnosis"])
        if res.get("arena_diagnosis"):
            cli_ui.kv("Arena Map", res["arena_diagnosis"])
        if res.get("note"):
            cli_ui.kv("Note", res["note"])
    print()
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
