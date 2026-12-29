#!/usr/bin/env python3
"""Cortex-M0+ (ARMv6-M) static worst-case stack & nested-IRQ analyzer for Farad ELF images.

Uses rustup's bundled `llvm-tools-preview` (`llvm-nm`, `llvm-objdump`, `llvm-size`) with
automatic fallback to `arm-none-eabi-*` binutils.

Computes:
  1. Exact static SRAM budget (`_stack_start - sram_end`, i.e., real stack room in 16 KiB SRAM).
  2. Worst-case call-graph stack frame depth from `Reset`/`main` and every active IRQ vector.
  3. Worst-case nested-IRQ total (`deepest_main + deepest_irq + 36 B hardware exception frame`).
"""

from __future__ import annotations

import argparse
import glob
import json
import os
import re
import subprocess
import sys
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
import toolchain  # noqa: E402

HDR_RE = re.compile(r"^([0-9a-fA-F]+) <(.+)>:$")
SUB_SP_RE = re.compile(r"^sub(?:\.w)?\s+sp,\s*(?:sp,\s*)?#(0x[0-9a-fA-F]+|\d+)")
ADD_SP_NEG_RE = re.compile(r"^add(?:\.w)?\s+sp,\s*#-(0x[0-9a-fA-F]+|\d+)")
BL_RE = re.compile(r"^(?:0x)?([0-9a-fA-F]+)\s+<")

# Cortex-M0+ hardware exception frame (r0-r3, r12, lr, pc, xPSR) = 32 bytes (+ 4 B alignment worst case)
CM0_EXC_FRAME = 36


def _require_tool(llvm_name: str, gnu_fallback: str) -> str:
    tool = toolchain.find_llvm_tool(llvm_name, (gnu_fallback,))
    if not tool:
        raise RuntimeError(
            f"Neither {llvm_name} nor {gnu_fallback} found (run: rustup component add llvm-tools-preview)"
        )
    return tool


def find_latest_elf() -> str | None:
    fresh = "target/thumbv6m-none-eabi/release/firmware"
    if os.path.exists(fresh):
        return fresh
    cands = sorted(glob.glob("target/dist/*.elf"), key=os.path.getmtime, reverse=True)
    return cands[0] if cands else None


def count_reg_list(args: str) -> int:
    m = re.search(r"\{(.*)\}", args)
    if not m:
        return 0
    total = 0
    for tok in m.group(1).split(","):
        tok = tok.strip()
        if "-" in tok:
            a, b = tok.split("-")
            total += int(b[1:]) - int(a[1:]) + 1
        elif tok:
            total += 1
    return total


def parse_symbols(elf: str) -> dict[str, int]:
    nm = _require_tool("llvm-nm", "arm-none-eabi-nm")
    out = subprocess.check_output([nm, "-n", elf], text=True, env=cli_ui.cargo_env())
    syms: dict[str, int] = {}
    for line in out.splitlines():
        parts = line.split()
        if len(parts) >= 3:
            try:
                syms[parts[2]] = int(parts[0], 16)
            except ValueError:
                pass
    return syms


def parse_sram_room(elf: str, syms: dict[str, int]) -> tuple[int, int, int]:
    """Derive stack room from ELF sections mapped in SRAM (0x2000_0000..0x2000_4000)."""
    size_tool = _require_tool("llvm-size", "arm-none-eabi-size")
    out = subprocess.check_output([size_tool, "-A", elf], text=True, env=cli_ui.cargo_env())
    sram_top = 0x2000_0000
    for line in out.splitlines():
        parts = line.split()
        if len(parts) >= 3 and parts[0].startswith("."):
            try:
                size = int(parts[1])
                addr = int(parts[2])
            except ValueError:
                continue
            if 0x2000_0000 <= addr < 0x2000_4000 and size > 0:
                sram_top = max(sram_top, addr + size)
    stack_top = syms.get("_stack_start", 0x2000_4000)
    return stack_top, sram_top, max(0, stack_top - sram_top)


def parse_functions(elf: str) -> dict[int, dict]:
    objdump = _require_tool("llvm-objdump", "arm-none-eabi-objdump")
    out = subprocess.check_output(
        [objdump, "-d", "--demangle", "--no-show-raw-insn", elf], text=True, env=cli_ui.cargo_env()
    )
    funcs: dict[int, dict] = {}
    cur = None
    for line in out.splitlines():
        m = HDR_RE.match(line)
        if m:
            addr = int(m.group(1), 16)
            cur = {"addr": addr, "name": m.group(2), "frame": 0, "calls": set(), "indirect": False}
            funcs[addr] = cur
            continue
        if cur is None:
            continue
        parts = line.split("\t")
        if len(parts) < 2:
            continue
        ins = parts[1].strip()
        args = parts[2].strip() if len(parts) > 2 else ""
        if ins.startswith("push"):
            cur["frame"] += 4 * count_reg_list(args)
        elif ins in ("sub", "sub.w"):
            sm = SUB_SP_RE.match(f"{ins} {args}")
            if sm:
                cur["frame"] += int(sm.group(1), 0)
        elif ins in ("add", "add.w"):
            am = ADD_SP_NEG_RE.match(f"{ins} {args}")
            if am:
                cur["frame"] += int(am.group(1), 0)
        elif ins in ("bl", "b.w", "b", "b.n"):
            bm = BL_RE.match(args)
            if bm:
                cur["calls"].add(int(bm.group(1), 16))
        elif ins in ("blx", "bx") and args not in ("lr",):
            cur["indirect"] = True

    for f in funcs.values():
        f["calls"] = {t for t in f["calls"] if t in funcs and t != f["addr"]}
    return funcs


def deepest_path(funcs: dict[int, dict], root: int) -> tuple[int, list[int]]:
    memo: dict[int, tuple[int, list[int]]] = {}
    visiting: set[int] = set()

    def dfs(a: int) -> tuple[int, list[int]]:
        if a in memo:
            return memo[a]
        if a in visiting:
            return 0, []
        visiting.add(a)
        best: tuple[int, list[int]] = (0, [])
        for t in funcs[a]["calls"]:
            d = dfs(t)
            if d[0] > best[0]:
                best = d
        visiting.discard(a)
        res = (funcs[a]["frame"] + best[0], [a] + best[1])
        memo[a] = res
        return res

    return dfs(root)


def analyze_elf(elf: str) -> dict:
    """Return structured worst-case stack & nested-IRQ metrics for an ELF image."""
    syms = parse_symbols(elf)
    stack_top, sram_end, stack_room = parse_sram_room(elf, syms)
    funcs = parse_functions(elf)

    entry = None
    for cand in ("main", "Reset"):
        if cand in syms and (syms[cand] & ~1) in funcs:
            entry = syms[cand] & ~1
            break
    if entry is None:
        for a, f in funcs.items():
            if "main" in f["name"] and "firmware" in f["name"]:
                entry = a
                break

    irq_names = [
        "SysTick", "HardFault", "DMA1_Channel1", "DMA1_Channel2_3", "DMA1_Channel4_5_6_7",
        "USART1", "USART2", "USART3_4", "USB", "TIM6", "TIM7", "EXTI4_15", "PVD",
    ]
    irqs = []
    irq_max = 0
    deepest_irq = "none"
    for n in irq_names:
        if n in syms:
            a = syms[n] & ~1
            if a in funcs and "DefaultHandler" not in funcs[a]["name"]:
                d, _ = deepest_path(funcs, a)
                total_irq = d + CM0_EXC_FRAME
                irqs.append((n, d, total_irq))
                if total_irq > irq_max:
                    irq_max = total_irq
                    deepest_irq = n

    main_depth, chain = deepest_path(funcs, entry) if entry is not None else (0, [])
    top_main = sorted(((funcs[a]["frame"], funcs[a]["name"]) for a in chain), reverse=True)[:8]
    top_all = sorted(((f["frame"], f["name"]) for f in funcs.values() if f["frame"] > 0), reverse=True)[:16]
    worst = main_depth + irq_max
    free = stack_room - worst
    pct = round((worst / stack_room) * 100.0, 2) if stack_room > 0 else 100.0
    return {
        "elf": elf,
        "sram_end": sram_end,
        "sram_used": sram_end - 0x2000_0000,
        "stack_top": stack_top,
        "stack_room": stack_room,
        "main_depth": main_depth,
        "chain": [(funcs[a]["frame"], funcs[a]["name"], funcs[a]["indirect"]) for a in chain],
        "top_main": top_main,
        "top_all": top_all,
        "irqs": irqs,
        "irq_max": irq_max,
        "deepest_irq": deepest_irq,
        "worst": worst,
        "free": free,
        "pct": pct,
        "_funcs": funcs,
    }


def _clean_json_report(st: dict) -> dict:
    return {k: v for k, v in st.items() if not k.startswith("_")}


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        prog="farad stack",
        description="Cortex-M0+ static worst-case call-graph & nested-IRQ stack analyzer",
    )
    ap.add_argument("elf", nargs="?", help="Path to firmware ELF (default: latest release ELF)")
    ap.add_argument("-v", "--verbose", action="store_true", help="Show complete deepest call chain")
    ap.add_argument("--top", type=int, default=0, metavar="N", help="Show top N heaviest stack frames across the entire ELF")
    ap.add_argument("--func", metavar="SUBSTR", help="Show deepest call chain starting from function(s) matching SUBSTR")
    ap.add_argument("--summary", action="store_true", help="Print a compact single-line summary")
    ap.add_argument("--max-pct", type=float, default=None, help="Fail if worst-case stack exceeds this percentage of stack room")
    ap.add_argument("--json", dest="as_json", action="store_true", help="Emit JSON report")
    args = ap.parse_args(argv)

    elf = args.elf or find_latest_elf()
    if not elf or not os.path.exists(elf):
        cli_ui.err("No firmware ELF found (run `./farad build` first).")
        return cli_ui.EXIT_ERR

    st = analyze_elf(elf)
    funcs = st.pop("_funcs", {})
    over_pct = (args.max_pct is not None) and (st["pct"] > args.max_pct)
    failed = (st["free"] < 0) or over_pct

    if args.func:
        needle = args.func.lower()
        matches = [a for a, f in funcs.items() if needle in f["name"].lower()]
        if not matches:
            cli_ui.err(f"No function matching '{args.func}' found in {elf}")
            return cli_ui.EXIT_ERR
        best_depth, best_chain = max((deepest_path(funcs, a) for a in matches), key=lambda x: x[0])
        if args.as_json:
            print(json.dumps({
                "query": args.func,
                "matched": len(matches),
                "depth": best_depth,
                "chain": [(funcs[a]["frame"], funcs[a]["name"], funcs[a]["indirect"]) for a in best_chain],
            }, indent=2))
            return cli_ui.EXIT_OK
        cli_ui.header(f"Stack Chain for '{args.func}'", f"{best_depth:,} B across {len(best_chain)} frame(s) ({len(matches)} match(es))")
        cli_ui.table(
            ("Frame", "Symbol", "Notes"),
            ((f"{funcs[a]['frame']:,} B", funcs[a]["name"], "indirect" if funcs[a]["indirect"] else "") for a in best_chain),
            right_align=(0,),
        )
        return cli_ui.EXIT_OK

    if args.as_json:
        print(json.dumps(_clean_json_report(st), indent=2))
        return cli_ui.EXIT_ERR if failed else cli_ui.EXIT_OK

    if args.summary:
        status = "OVERFLOW" if st["free"] < 0 else ("TIGHT" if st["free"] < 128 else "OK")
        print(
            f"STACK {status}: worst={st['worst']}B / room={st['stack_room']}B ({st['pct']:.1f}%, "
            f"free={st['free']:+d}B) · main={st['main_depth']}B + irq={st['irq_max']}B({st['deepest_irq']})"
        )
        return cli_ui.EXIT_ERR if failed else cli_ui.EXIT_OK

    cli_ui.header("Farad Cortex-M0+ Static Stack Analysis", elf)
    print(cli_ui.memory_bar("STACK", st["worst"], st["stack_room"]))
    cli_ui.kv("SRAM Statics", f"0x{st['sram_end']:08X} ({st['sram_used']:,} B used · {st['stack_room']:,} B stack room)")
    cli_ui.kv("Main Chain", f"{st['main_depth']:,} B across {len(st['chain'])} call frames")
    cli_ui.kv("Deepest IRQ", f"{st['deepest_irq']} ({st['irq_max']:,} B incl. {CM0_EXC_FRAME} B hw frame)")

    if args.top > 0:
        top_n = sorted(((f["frame"], f["name"]) for f in funcs.values() if f["frame"] > 0), reverse=True)[: args.top]
        cli_ui.section(f"Top {len(top_n)} Heaviest Stack Frames (Entire ELF)")
        cli_ui.table(
            ("Frame", "Symbol"),
            ((f"{sz:,} B", nm) for sz, nm in top_n),
            right_align=(0,),
        )
    elif args.verbose:
        cli_ui.section("Deepest Call Chain")
        cli_ui.table(
            ("Frame", "Symbol", "Notes"),
            ((f"{sz:,} B", nm, "indirect" if ind else "") for sz, nm, ind in st["chain"]),
            right_align=(0,),
        )
    else:
        cli_ui.section("Largest Frames on Main Chain")
        cli_ui.table(
            ("Frame", "Symbol"),
            ((f"{sz:,} B", nm) for sz, nm in st["top_main"]),
            right_align=(0,),
        )

    if st["irqs"]:
        cli_ui.section("Active IRQ Handlers")
        cli_ui.table(
            ("IRQ", "Body", "Total (+36 B exc)"),
            ((n, f"{d:,} B", f"{tot:,} B") for n, d, tot in st["irqs"]),
            right_align=(1, 2),
        )

    print("")
    if st["free"] < 0:
        cli_ui.err(f"Stack OVERFLOW by {-st['free']:,} B (worst {st['worst']:,} B > room {st['stack_room']:,} B)!")
        return cli_ui.EXIT_ERR
    if over_pct:
        cli_ui.err(f"Stack utilization {st['pct']:.1f}% exceeds --max-pct {args.max_pct:.1f}%!")
        return cli_ui.EXIT_ERR
    if st["free"] < 128:
        cli_ui.warn(f"Tight stack margin: {st['free']:+d} B free ({st['pct']:.1f}% used)")
    else:
        cli_ui.ok(f"Stack margin healthy: {st['free']:+d} B free ({st['pct']:.1f}% of {st['stack_room']:,} B)")
    return cli_ui.EXIT_OK


if __name__ == "__main__":
    cli_ui.run_main(main)
