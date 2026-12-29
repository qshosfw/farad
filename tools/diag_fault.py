#!/usr/bin/env python3
"""Farad Zero-Guesswork Fault, Arena & Live-Radio Diagnostic Tool (`./farad diag`).

Eliminates manual `nm`/hex/pixel guesswork when diagnosing a Cortex-M0+ HardFault,
a KRX `F1 <App> +0xXXXX` dialog, or an emulator `fault_frame`:

  - Resolves ROM addresses (`0x0800xxxx`) to demangled Rust symbol + offset + source line
  - Maps SRAM / `+0xXXXX` arena offsets directly into `TRANSIENT_ARENA` regions:
      Zone A (0x0000..zone_a), Zone B root, P1 cache, scratch_tail (0x1400..0x1A00),
      or `KERNEL_IO_SCRATCH` (`+0x1A00..+0x1C00`) — immediately flagging arena overruns!
  - Decodes `farad-emu` `fault_frame` (`[r0, r1, r2, r3, r12, lr, pc, xpsr]`) into a
    single-screen root-cause summary.
  - `--live [PORT]` inspects a connected radio over RigWire: telemetry, storage wear,
    installed Zone A daemons vs `home.pkg`/`vfo.pkg` arena headroom, and ASCII screen.

Usage:
    ./farad diag +0x1A00                   # Decode KRX fault offset from radio dialog
    ./farad diag 0x0800A412                # Symbolize ROM PC / LR against release ELF
    ./farad diag 0x20003420                # Map SRAM address to static symbol / arena zone
    ./farad diag --live [/dev/ttyACM0]     # Full live-radio health & arena headroom audit
"""

from __future__ import annotations

import argparse
import bisect
import json
import subprocess
import sys
from pathlib import Path
from typing import Any

TOOLS_DIR = Path(__file__).resolve().parent
ROOT_DIR = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
import rigwire  # noqa: E402
import toolchain  # noqa: E402

DEFAULT_ELF = ROOT_DIR / "target" / "thumbv6m-none-eabi" / "release" / "firmware"
TRANSIENT_ARENA_BYTES = 6656  # 0x1A00
TRANSIENT_SCRATCH_OFFSET = 5120  # 0x1400
KERNEL_IO_SCRATCH_BYTES = 512  # 0x0200


def _load_symbols(elf: Path) -> tuple[list[int], list[tuple[int, str, str]]]:
    """Load sorted `(addr, kind, name)` symbols from ELF via `llvm-nm` or `arm-none-eabi-nm`."""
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
        if len(out) >= 2 and out[1] != "??:0" and out[1] != "??:?":
            return f"{out[0]} ({out[1]})"
    except Exception:
        pass
    return None


def _find_arena_base(syms: list[tuple[int, str, str]]) -> int | None:
    for a, _k, name in syms:
        if "TRANSIENT_ARENA" in name:
            return a
    return None


def classify_arena_offset(off: int) -> str:
    """Classify a byte offset relative to `TRANSIENT_ARENA` base."""
    if off < 0:
        return f"below TRANSIENT_ARENA ({off} B) — static BSS/stack corruption"
    if off < TRANSIENT_SCRATCH_OFFSET:
        return f"TRANSIENT_ARENA +0x{off:04X} ({off} B) — Zone A daemons or Zone B app root/P1"
    if off < TRANSIENT_ARENA_BYTES:
        return (
            f"TRANSIENT_ARENA +0x{off:04X} ({off} B) — TOP SCRATCH TAIL (0x1400..0x1A00)! "
            "Check for P1 cache overlap with `read_krx_summary_in_scratch` or oversized root"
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

    # Absolute address: check ROM vs SRAM vs Arena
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
    import glob
    import struct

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


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Farad zero-guesswork fault, arena & live-radio diagnostics")
    ap.add_argument("target", nargs="?", help="Address (0x0800xxxx / 0x2000xxxx) or arena offset (+0x1A00)")
    ap.add_argument("--elf", type=Path, default=DEFAULT_ELF, help="Firmware ELF for symbolization")
    ap.add_argument("--map", action="store_true", help="Print TRANSIENT_ARENA & KERNEL_IO_SCRATCH SRAM map")
    ap.add_argument("--live", nargs="?", const="", default=None, help="Audit connected radio (optional port)")
    ap.add_argument("--json", action="store_true", help="Emit JSON output")
    args = ap.parse_args(argv)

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
        print("")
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

    if not args.target:
        ap.print_help()
        return 2

    try:
        res = resolve_address(args.target, args.elf)
    except ValueError as exc:
        if args.json:
            print(json.dumps({"error": f"Invalid address/offset '{args.target}': {exc}"}, indent=2))
        else:
            cli_ui.err(f"Invalid address/offset '{args.target}': {exc}")
        return cli_ui.EXIT_ERR
    if args.json:
        print(json.dumps(res, indent=2))
        return 0

    cli_ui.header("Farad Fault & Arena Symbolizer", args.target)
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
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
