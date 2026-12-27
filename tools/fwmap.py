#!/usr/bin/env python3
"""Farad Firmware Call-Graph & Structural Analyzer (`./farad map` / `./farad graph`).

Zero-dependency, sysroot-LLVM-powered deep structural inspector for Cortex-M0+ / ARMv6-M
and ARMv7-M ELF firmware binaries (~0.25s full call-graph extraction):

  • overview   — Complete Flash/SRAM architectural map, crate/module bars, IRQs & hotspots
  • tree       — Unicode call-graph tree from any symbol (self/inclusive bytes, stack, cycles)
  • callers    — Reverse call-graph / impact analysis ("why is this linked? what IRQ reaches it?")
  • paths      — Shortest call paths between any two symbols with per-hop & cumulative stack
  • irqs       — Active IRQ vectors, stack depth, reachable Flash, and main↔IRQ shared callees
  • modules    — Ground-truth compiled cross-module dependency & coupling matrix
  • export     — Export call graph or module coupling graph as Graphviz DOT or Mermaid
  • snapshot   — Save structural JSON snapshot (modules, symbols, sections, IRQs)
  • diff       — Compare current ELF against a saved structural snapshot with ±B deltas
"""

from __future__ import annotations

import argparse
import collections
import glob
import json
import os
import re
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
import toolchain  # noqa: E402

HDR_RE = re.compile(r"^([0-9a-fA-F]+) <(.+)>:$")
SUB_SP_RE = re.compile(r"^sub(?:\.w)?\s+sp,\s*(?:sp,\s*)?#(0x[0-9a-fA-F]+|\d+)")
ADD_SP_NEG_RE = re.compile(r"^add(?:\.w)?\s+sp,\s*#-(0x[0-9a-fA-F]+|\d+)")
TARGET_RE = re.compile(r"^(?:0x)?([0-9a-fA-F]+)\s+<")
HASH_SUFFIX_RE = re.compile(r"::h[0-9a-f]{16}$")

CM0_EXC_FRAME = 36

KNOWN_IRQS = (
    "SysTick", "HardFault", "NMI", "SVCall", "PendSV",
    "WWDG", "PVD", "RTC", "FLASH", "RCC",
    "EXTI0_1", "EXTI2_3", "EXTI4_15", "DMA1_Channel1",
    "DMA1_Channel2_3", "DMA1_Channel4_5_6_7", "ADC_COMP",
    "TIM1_BRK_UP_TRG_COM", "TIM1_CC", "TIM2", "TIM3",
    "TIM6", "TIM7", "TIM14", "TIM15", "TIM16", "TIM17",
    "I2C1", "I2C2", "SPI1", "SPI2", "USART1", "USART2",
    "USART3_4", "USB",
)


def find_latest_elf() -> str | None:
    fresh = "target/thumbv6m-none-eabi/release/firmware"
    if os.path.exists(fresh):
        return fresh
    cands = sorted(glob.glob("target/dist/*.elf"), key=os.path.getmtime, reverse=True)
    return cands[0] if cands else None


def _require_tool(llvm_name: str, gnu_fallback: str) -> str:
    tool = toolchain.find_llvm_tool(llvm_name, (gnu_fallback,))
    if not tool:
        raise RuntimeError(
            f"Neither {llvm_name} nor {gnu_fallback} found (run: rustup component add llvm-tools-preview)"
        )
    return tool


def clean_symbol(name: str) -> str:
    """Strip Rust disambiguator hash suffix and collapse verbose generic params for readability."""
    s = HASH_SUFFIX_RE.sub("", name.strip())
    return s


def short_symbol(name: str, max_len: int = 58) -> str:
    """Return a concise human-readable symbol name preserving crate::module::fn."""
    s = clean_symbol(name)
    # Collapse deeply nested generic args `<...>` while keeping outer path
    out: list[str] = []
    depth = 0
    for ch in s:
        if ch == "<":
            depth += 1
            if depth == 1:
                out.append("<…>")
        elif ch == ">":
            depth = max(0, depth - 1)
        elif depth == 0:
            out.append(ch)
    compact = "".join(out).replace("<…>::", "::").lstrip(":")
    if len(compact) > max_len:
        return "…" + compact[-(max_len - 1):]
    return compact


def module_key(name: str, depth: int = 2) -> str:
    """Extract `crate::module` (at `depth` segments) from a demangled Rust or C symbol."""
    s = clean_symbol(name)
    # Handle `<crate::mod::Type as Trait>::method` or `<crate::mod::Type>::method`
    if s.startswith("<"):
        inner = s[1:].split(" as ", 1)[0].split(">", 1)[0]
        s = inner
    # Strip generic brackets from segments
    parts = [re.sub(r"<.*>", "", p).strip() for p in s.split("::") if p.strip()]
    if not parts:
        return "(misc)"
    if parts[0].startswith("__aeabi") or parts[0].startswith("__compiler"):
        return "compiler_builtins"
    if len(parts) == 1:
        return "(root)"
    return "::".join(parts[: min(depth, len(parts) - 1)])


def _count_reg_list(args: str) -> int:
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


@dataclass
class FuncNode:
    addr: int
    name: str
    size: int = 0
    frame: int = 0
    calls: set[int] = field(default_factory=set)
    callers: set[int] = field(default_factory=set)
    indirect_calls: int = 0
    instr_count: int = 0


@dataclass
class FirmwareGraph:
    elf: str
    sections: dict[str, int]
    funcs: dict[int, FuncNode]
    by_name: dict[str, int]
    rodata_syms: dict[str, int]

    def resolve(self, query: str) -> list[FuncNode]:
        """Resolve an exact symbol name, hex address, or case-insensitive substring."""
        q = query.strip()
        if q.startswith("0x") or q.startswith("0X"):
            try:
                addr = int(q, 16) & ~1
                if addr in self.funcs:
                    return [self.funcs[addr]]
            except ValueError:
                pass
        if q in self.by_name:
            return [self.funcs[self.by_name[q]]]
        low = q.lower()
        exact = [f for f in self.funcs.values() if clean_symbol(f.name).lower() == low]
        if exact:
            return exact
        # Suffix match (`::fn_name`)
        suffix = [f for f in self.funcs.values() if clean_symbol(f.name).lower().endswith(f"::{low}")]
        if suffix:
            return sorted(suffix, key=lambda f: -f.size)
        # Substring match
        sub = [f for f in self.funcs.values() if low in f.name.lower()]
        return sorted(sub, key=lambda f: -f.size)

    def reachable(self, root_addr: int) -> set[int]:
        seen: set[int] = set()
        stack = [root_addr]
        while stack:
            cur = stack.pop()
            if cur in seen or cur not in self.funcs:
                continue
            seen.add(cur)
            stack.extend(self.funcs[cur].calls)
        return seen

    def inclusive_size(self, root_addr: int) -> int:
        return sum(self.funcs[a].size for a in self.reachable(root_addr))

    def deepest_stack(self, root_addr: int) -> tuple[int, list[int]]:
        memo: dict[int, tuple[int, list[int]]] = {}
        visiting: set[int] = set()

        def dfs(a: int) -> tuple[int, list[int]]:
            if a in memo:
                return memo[a]
            if a in visiting or a not in self.funcs:
                return 0, []
            visiting.add(a)
            best: tuple[int, list[int]] = (0, [])
            for t in self.funcs[a].calls:
                cand = dfs(t)
                if cand[0] > best[0]:
                    best = cand
            visiting.discard(a)
            res = (self.funcs[a].frame + best[0], [a] + best[1])
            memo[a] = res
            return res

        return dfs(root_addr)

    def shortest_paths(self, src: int, dst: int, limit: int = 5) -> list[list[int]]:
        """BFS shortest call paths from `src` to `dst`."""
        if src == dst:
            return [[src]]
        q: collections.deque[list[int]] = collections.deque([[src]])
        best_len: int | None = None
        found: list[list[int]] = []
        visited_depth: dict[int, int] = {src: 0}
        while q:
            path = q.popleft()
            if best_len is not None and len(path) > best_len:
                break
            cur = path[-1]
            for nxt in sorted(self.funcs[cur].calls):
                if nxt in path:
                    continue
                if nxt == dst:
                    best_len = len(path) + 1
                    found.append([*path, nxt])
                    if len(found) >= limit:
                        return found
                    continue
                if best_len is None:
                    prev_d = visited_depth.get(nxt)
                    if prev_d is None or prev_d >= len(path):
                        visited_depth[nxt] = len(path)
                        q.append([*path, nxt])
        return found


def load_firmware_graph(elf: str) -> FirmwareGraph:
    """Parse ELF sections, demangled symbol sizes, stack frames, and call graph in ~0.25s."""
    nm = _require_tool("llvm-nm", "arm-none-eabi-nm")
    objdump = _require_tool("llvm-objdump", "arm-none-eabi-objdump")
    sections = toolchain.measure_elf_sections(Path(elf))

    # 1. Symbol sizes & addresses via demangled nm
    nm_out = subprocess.check_output([nm, "-S", "-C", elf], text=True, env=cli_ui.cargo_env())
    sym_sizes: dict[int, int] = {}
    rodata_syms: dict[str, int] = {}
    for line in nm_out.splitlines():
        parts = line.split(None, 3)
        if len(parts) == 4:
            try:
                addr = int(parts[0], 16) & ~1
                sz = int(parts[1], 16)
                kind = parts[2]
                name = clean_symbol(parts[3])
            except ValueError:
                continue
            if kind in ("T", "t", "W", "w"):
                sym_sizes[addr] = max(sym_sizes.get(addr, 0), sz)
            elif kind in ("R", "r"):
                rodata_syms[name] = rodata_syms.get(name, 0) + sz

    # 2. Full demangled disassembly -> exact call graph & stack frames
    od_out = subprocess.check_output(
        [objdump, "-d", "-C", "--no-show-raw-insn", elf],
        text=True,
        env=cli_ui.cargo_env(),
    )
    funcs: dict[int, FuncNode] = {}
    by_name: dict[str, int] = {}
    cur: FuncNode | None = None
    for line in od_out.splitlines():
        m = HDR_RE.match(line)
        if m:
            addr = int(m.group(1), 16) & ~1
            name = clean_symbol(m.group(2))
            cur = FuncNode(addr=addr, name=name, size=sym_sizes.get(addr, 0))
            funcs[addr] = cur
            by_name.setdefault(name, addr)
            continue
        if cur is None:
            continue
        parts = line.split("\t")
        if len(parts) < 2:
            continue
        ins = parts[1].strip()
        args = parts[2].strip() if len(parts) > 2 else ""
        if ins.startswith("."):
            continue
        cur.instr_count += 1
        if ins.startswith("push"):
            cur.frame += 4 * _count_reg_list(args)
        elif ins in ("sub", "sub.w"):
            sm = SUB_SP_RE.match(f"{ins} {args}")
            if sm:
                cur.frame += int(sm.group(1), 0)
        elif ins in ("add", "add.w"):
            am = ADD_SP_NEG_RE.match(f"{ins} {args}")
            if am:
                cur.frame += int(am.group(1), 0)
        elif ins in ("bl", "b.w", "b", "b.n"):
            bm = TARGET_RE.match(args)
            if bm:
                cur.calls.add(int(bm.group(1), 16) & ~1)
        elif ins in ("blx", "bx") and args not in ("lr",):
            cur.indirect_calls += 1

    # Estimate size from instruction count when symbol lacked explicit ELF size
    for f in funcs.values():
        if f.size == 0 and f.instr_count > 0:
            f.size = f.instr_count * 2
        f.calls = {t for t in f.calls if t in funcs and t != f.addr}
    for f in funcs.values():
        for t in f.calls:
            funcs[t].callers.add(f.addr)

    return FirmwareGraph(elf=elf, sections=sections, funcs=funcs, by_name=by_name, rodata_syms=rodata_syms)


def _pick_single(g: FirmwareGraph, query: str) -> FuncNode:
    matches = g.resolve(query)
    if not matches:
        cli_ui.err(f"Symbol '{query}' not found in {g.elf}.")
        sys.exit(cli_ui.EXIT_ERR)
    if len(matches) > 1:
        # Prefer exact short match or largest match, noting ambiguity
        cli_ui.info(f"Matched {len(matches)} symbols for '{query}'; selecting largest: {cli_ui.cyan(short_symbol(matches[0].name, 64))}")
    return matches[0]


# ── SUBCOMMAND HANDLERS ───────────────────────────────────────────────────────
def cmd_overview(g: FirmwareGraph, args: argparse.Namespace) -> int:
    depth = args.depth
    top_n = args.top
    mod_text: collections.Counter[str] = collections.Counter()
    mod_count: collections.Counter[str] = collections.Counter()
    mod_indirect: collections.Counter[str] = collections.Counter()
    for f in g.funcs.values():
        mk = module_key(f.name, depth)
        mod_text[mk] += f.size
        mod_count[mk] += 1
        mod_indirect[mk] += f.indirect_calls

    total_text = sum(mod_text.values())
    total_flash = sum(g.sections.get(s, 0) for s in (".vector_table", ".text", ".rodata", ".data"))
    total_ram = sum(g.sections.get(s, 0) for s in (".data", ".bss", ".uninit"))
    total_edges = sum(len(f.calls) for f in g.funcs.values())
    total_blx = sum(f.indirect_calls for f in g.funcs.values())

    top_mods = mod_text.most_common(top_n)
    top_fns = sorted(g.funcs.values(), key=lambda f: -f.size)[:10]

    if args.as_json:
        print(json.dumps({
            "elf": g.elf,
            "flash_bytes": total_flash,
            "ram_bytes": total_ram,
            "functions": len(g.funcs),
            "call_edges": total_edges,
            "indirect_calls": total_blx,
            "modules": [
                {"module": m, "bytes": b, "pct": round(b * 100.0 / max(total_text, 1), 2), "functions": mod_count[m], "blx": mod_indirect[m]}
                for m, b in top_mods
            ],
            "top_functions": [
                {"name": f.name, "addr": f"0x{f.addr:08x}", "size": f.size, "frame": f.frame, "callees": len(f.calls), "callers": len(f.callers)}
                for f in top_fns
            ],
        }, indent=2))
        return cli_ui.EXIT_OK

    cli_ui.header("Farad Firmware Structural Overview", g.elf)
    cli_ui.kv("Footprint", f"Flash {cli_ui.bold(f'{total_flash:,} B')}  ·  SRAM {cli_ui.bold(f'{total_ram:,} B')}")
    cli_ui.kv("Call Graph", f"{len(g.funcs):,} functions  ·  {total_edges:,} direct calls  ·  {total_blx} indirect (blx)")

    cli_ui.section(f"Top {len(top_mods)} Modules by .text Footprint (depth={depth})")
    uni = cli_ui.supports_unicode()
    max_b = top_mods[0][1] if top_mods else 1
    rows = []
    for m, b in top_mods:
        pct = (b / max(total_text, 1)) * 100.0
        w = max(1, int(round(18 * (b / max_b))))
        bar = (("█" if uni else "#") * w).ljust(18, "░" if uni else ".")
        rows.append((m, f"{b:,} B", f"{pct:5.1f}%", cli_ui.cyan(bar), mod_count[m], mod_indirect[m] or "—"))
    cli_ui.table(("Module", "Text", "Share", "Distribution", "Fns", "blx"), rows, right_align=(1, 2, 4, 5))

    cli_ui.section("Largest Compiled Functions")
    cli_ui.table(
        ("Size", "Stack", "In", "Out", "Function"),
        ((f"{f.size:,} B", f"{f.frame} B", len(f.callers), len(f.calls), short_symbol(f.name, 56)) for f in top_fns),
        right_align=(0, 1, 2, 3),
    )
    return cli_ui.EXIT_OK


def cmd_tree(g: FirmwareGraph, args: argparse.Namespace) -> int:
    root = _pick_single(g, args.symbol)
    max_depth = args.depth
    min_bytes = args.min_bytes
    sort_key = args.sort

    def _build_node(addr: int, depth: int, path: set[int]) -> dict[str, Any]:
        f = g.funcs[addr]
        node: dict[str, Any] = {
            "name": f.name,
            "short": short_symbol(f.name, 50),
            "size": f.size,
            "frame": f.frame,
            "indirect": f.indirect_calls,
            "children": [],
        }
        if depth >= max_depth:
            node["truncated"] = len(f.calls)
            return node
        callees = [g.funcs[c] for c in f.calls if g.funcs[c].size >= min_bytes]
        if sort_key == "stack":
            callees.sort(key=lambda x: (-x.frame, -x.size))
        elif sort_key == "name":
            callees.sort(key=lambda x: x.name)
        else:
            callees.sort(key=lambda x: (-x.size, -x.frame))
        for c in callees[: args.width]:
            if c.addr in path:
                node["children"].append({"name": c.name, "short": short_symbol(c.name, 50), "cycle": True})
            else:
                node["children"].append(_build_node(c.addr, depth + 1, path | {c.addr}))
        return node

    tree_obj = _build_node(root.addr, 0, {root.addr})
    inc_sz = g.inclusive_size(root.addr)
    deep_stk, _ = g.deepest_stack(root.addr)

    if args.as_json:
        print(json.dumps({"root": root.name, "inclusive_bytes": inc_sz, "max_stack_bytes": deep_stk, "tree": tree_obj}, indent=2))
        return cli_ui.EXIT_OK

    cli_ui.header(
        f"Call-Graph Tree: {short_symbol(root.name, 56)}",
        f"Self {root.size:,} B · Inclusive {inc_sz:,} B · Worst-case stack {deep_stk:,} B · depth <= {max_depth}",
    )

    def _render(node: dict[str, Any], prefix: str = "", is_last: bool = True, is_root: bool = False) -> None:
        conn = "" if is_root else ("└── " if is_last else "├── ")
        if node.get("cycle"):
            print(f"  {prefix}{conn}{cli_ui.yellow(node['short'])} {cli_ui.gray('(recursive)')}")
            return
        sz_s = cli_ui.cyan(f"{node['size']:,} B")
        stk_s = cli_ui.magenta(f"stk {node['frame']} B") if node["frame"] else cli_ui.gray("stk 0 B")
        ind_n = node.get("indirect")
        trunc_n = node.get("truncated")
        blx_s = f" {cli_ui.yellow(f'[blx×{ind_n}]')}" if ind_n else ""
        trunc_s = f" {cli_ui.gray(f'(+{trunc_n} callees)')}" if trunc_n else ""
        print(f"  {prefix}{conn}{cli_ui.bold(node['short']) if is_root else node['short']}  [{sz_s}, {stk_s}]{blx_s}{trunc_s}")
        children = node.get("children", [])
        child_prefix = "" if is_root else (prefix + ("    " if is_last else "│   "))
        for idx, ch in enumerate(children):
            _render(ch, child_prefix, idx == len(children) - 1, False)

    _render(tree_obj, is_root=True)
    return cli_ui.EXIT_OK


def cmd_callers(g: FirmwareGraph, args: argparse.Namespace) -> int:
    target = _pick_single(g, args.symbol)
    max_depth = args.depth

    def _build_rev(addr: int, depth: int, path: set[int]) -> dict[str, Any]:
        f = g.funcs[addr]
        node: dict[str, Any] = {"name": f.name, "short": short_symbol(f.name, 52), "size": f.size, "frame": f.frame, "callers": []}
        if depth >= max_depth:
            return node
        for c_addr in sorted(f.callers, key=lambda a: -g.funcs[a].size)[: args.width]:
            if c_addr in path:
                node["callers"].append({"short": short_symbol(g.funcs[c_addr].name, 52), "cycle": True})
            else:
                node["callers"].append(_build_rev(c_addr, depth + 1, path | {c_addr}))
        return node

    rev = _build_rev(target.addr, 0, {target.addr})
    # Identify which roots (main / IRQs) can reach this symbol
    roots_reaching: list[str] = []
    for root_name in ("main", "Reset", *KNOWN_IRQS):
        if root_name in g.by_name:
            if target.addr in g.reachable(g.by_name[root_name]):
                roots_reaching.append(root_name)

    if args.as_json:
        print(json.dumps({"target": target.name, "direct_callers": len(target.callers), "reached_from": roots_reaching, "reverse_tree": rev}, indent=2))
        return cli_ui.EXIT_OK

    cli_ui.header(
        f"Reverse Call-Graph (Callers): {short_symbol(target.name, 52)}",
        f"Direct callers: {len(target.callers)} · Reached from: {', '.join(roots_reaching) or 'indirect/root'}",
    )

    def _render(node: dict[str, Any], prefix: str = "", is_last: bool = True, is_root: bool = False) -> None:
        conn = "" if is_root else ("└── " if is_last else "├── ")
        if node.get("cycle"):
            print(f"  {prefix}{conn}{cli_ui.yellow(node['short'])} {cli_ui.gray('(cycle)')}")
            return
        sz_txt = f"{node['size']:,} B"
        stk_txt = f"stk {node['frame']} B"
        tag = f"  [{cli_ui.cyan(sz_txt)}, {cli_ui.gray(stk_txt)}]"
        print(f"  {prefix}{conn}{cli_ui.bold(node['short']) if is_root else node['short']}{tag}")
        kids = node.get("callers", [])
        child_prefix = "" if is_root else (prefix + ("    " if is_last else "│   "))
        for idx, ch in enumerate(kids):
            _render(ch, child_prefix, idx == len(kids) - 1, False)

    _render(rev, is_root=True)
    return cli_ui.EXIT_OK


def cmd_paths(g: FirmwareGraph, args: argparse.Namespace) -> int:
    src = _pick_single(g, args.src)
    dst = _pick_single(g, args.dst)
    paths = g.shortest_paths(src.addr, dst.addr, limit=args.limit)

    if args.as_json:
        print(json.dumps({
            "src": src.name,
            "dst": dst.name,
            "paths": [
                {
                    "hops": len(p) - 1,
                    "stack_bytes": sum(g.funcs[a].frame for a in p),
                    "chain": [{"name": g.funcs[a].name, "frame": g.funcs[a].frame, "size": g.funcs[a].size} for a in p],
                }
                for p in paths
            ],
        }, indent=2))
        return cli_ui.EXIT_OK

    cli_ui.header(f"Call Paths: {short_symbol(src.name, 28)} → {short_symbol(dst.name, 28)}")
    if not paths:
        cli_ui.warn("No direct static call path found (target may only be reached via indirect `blx` or IRQ).")
        return cli_ui.EXIT_OK

    for idx, p in enumerate(paths, 1):
        tot_stk = sum(g.funcs[a].frame for a in p)
        cli_ui.section(f"Path #{idx} ({len(p) - 1} hops · {tot_stk:,} B cumulative stack)")
        cum = 0
        for hop, a in enumerate(p):
            f = g.funcs[a]
            cum += f.frame
            arrow = "  " if hop == 0 else "  ↳ "
            print(f"  {arrow}{short_symbol(f.name, 54):<54}  {cli_ui.cyan(f'{f.frame:>4} B')}  {cli_ui.gray(f'(cum {cum:>4} B)')}")
    return cli_ui.EXIT_OK


def cmd_irqs(g: FirmwareGraph, args: argparse.Namespace) -> int:
    main_addr = g.by_name.get("main") or g.by_name.get("Reset")
    main_reach = g.reachable(main_addr) if main_addr is not None else set()

    irq_rows: list[dict[str, Any]] = []
    for name in KNOWN_IRQS:
        addr = g.by_name.get(name)
        if addr is None:
            continue
        f = g.funcs[addr]
        if "DefaultHandler" in f.name:
            continue
        reach = g.reachable(addr)
        stk, _ = g.deepest_stack(addr)
        shared = sorted(
            (g.funcs[a] for a in (reach & main_reach) if not g.funcs[a].name.startswith("__aeabi_")),
            key=lambda x: -x.size,
        )
        irq_rows.append({
            "irq": name,
            "body_stack": stk,
            "total_stack": stk + CM0_EXC_FRAME,
            "reachable_fns": len(reach),
            "reachable_bytes": sum(g.funcs[a].size for a in reach),
            "shared_with_main": [s.name for s in shared[:6]],
            "shared_count": len(shared),
        })

    irq_rows.sort(key=lambda r: -r["total_stack"])

    if args.as_json:
        print(json.dumps({"elf": g.elf, "irqs": irq_rows}, indent=2))
        return cli_ui.EXIT_OK

    cli_ui.header("IRQ Vector & Re-entrancy Analysis", g.elf)
    cli_ui.table(
        ("IRQ", "Stack (+36 B)", "Fns", "Reachable", "Shared w/ main"),
        (
            (
                cli_ui.cyan(r["irq"]),
                f"{r['total_stack']:,} B",
                r["reachable_fns"],
                f"{r['reachable_bytes']:,} B",
                f"{r['shared_count']} fn(s)" if r["shared_count"] else cli_ui.green("0 (isolated)"),
            )
            for r in irq_rows
        ),
        right_align=(1, 2, 3),
    )
    shared_any = [r for r in irq_rows if r["shared_count"] > 0]
    if shared_any:
        cli_ui.section("Main ↔ IRQ Shared Callees (Critical-Section Surface)")
        for r in shared_any:
            sample = ", ".join(short_symbol(s, 36) for s in r["shared_with_main"][:3])
            print(f"  {cli_ui.cyan(r['irq']):<14} {sample}")
    return cli_ui.EXIT_OK


def cmd_modules(g: FirmwareGraph, args: argparse.Namespace) -> int:
    depth = args.depth
    edges: collections.Counter[tuple[str, str]] = collections.Counter()
    fan_out: collections.defaultdict[str, set[str]] = collections.defaultdict(set)
    fan_in: collections.defaultdict[str, set[str]] = collections.defaultdict(set)
    mod_size: collections.Counter[str] = collections.Counter()

    for f in g.funcs.values():
        src_m = module_key(f.name, depth)
        mod_size[src_m] += f.size
        for c in f.calls:
            dst_m = module_key(g.funcs[c].name, depth)
            if src_m != dst_m:
                edges[(src_m, dst_m)] += 1
                fan_out[src_m].add(dst_m)
                fan_in[dst_m].add(src_m)

    top_edges = edges.most_common(args.top)
    if args.as_json:
        print(json.dumps({
            "depth": depth,
            "edges": [{"from": a, "to": b, "calls": n} for (a, b), n in top_edges],
            "modules": [
                {"module": m, "bytes": sz, "fan_in": len(fan_in[m]), "fan_out": len(fan_out[m])}
                for m, sz in mod_size.most_common(args.top)
            ],
        }, indent=2))
        return cli_ui.EXIT_OK

    cli_ui.header(f"Compiled Cross-Module Coupling Matrix (depth={depth})", g.elf)
    cli_ui.table(
        ("Caller Module", "→", "Callee Module", "Call Edges"),
        ((a, "→", b, n) for (a, b), n in top_edges),
        right_align=(3,),
    )
    cli_ui.section("Module Fan-In / Fan-Out")
    cli_ui.table(
        ("Module", "Text", "Fan-In", "Fan-Out"),
        ((m, f"{sz:,} B", len(fan_in[m]), len(fan_out[m])) for m, sz in mod_size.most_common(12)),
        right_align=(1, 2, 3),
    )
    return cli_ui.EXIT_OK


def cmd_export(g: FirmwareGraph, args: argparse.Namespace) -> int:
    fmt = args.format
    lines: list[str] = []

    if args.symbol:
        root = _pick_single(g, args.symbol)
        nodes: set[int] = set()
        edge_list: list[tuple[int, int]] = []
        q: collections.deque[tuple[int, int]] = collections.deque([(root.addr, 0)])
        seen: set[int] = {root.addr}
        while q:
            a, d = q.popleft()
            nodes.add(a)
            if d >= args.depth:
                continue
            for c in sorted(g.funcs[a].calls, key=lambda x: -g.funcs[x].size)[: args.width]:
                nodes.add(c)
                edge_list.append((a, c))
                if c not in seen:
                    seen.add(c)
                    q.append((c, d + 1))

        if fmt == "mermaid":
            lines.append("flowchart TD")
            for a in sorted(nodes):
                f = g.funcs[a]
                lbl = f"{short_symbol(f.name, 36)} ({f.size} B | stk {f.frame} B)".replace('"', "'")
                lines.append(f'    n_{a:x}["{lbl}"]')
            for a, b in edge_list:
                lines.append(f"    n_{a:x} --> n_{b:x}")
        else:
            lines.append("digraph farad_callgraph {")
            lines.append('  rankdir=LR; node [shape=box, fontname="monospace", fontsize=10];')
            for a in sorted(nodes):
                f = g.funcs[a]
                lbl = f"{short_symbol(f.name, 36)}\\n{f.size} B | stk {f.frame} B".replace('"', "'")
                lines.append(f'  n_{a:x} [label="{lbl}"];')
            for a, b in edge_list:
                lines.append(f"  n_{a:x} -> n_{b:x};")
            lines.append("}")
    else:
        # Export module coupling graph
        edges: collections.Counter[tuple[str, str]] = collections.Counter()
        for f in g.funcs.values():
            sm = module_key(f.name, args.depth)
            for c in f.calls:
                dm = module_key(g.funcs[c].name, args.depth)
                if sm != dm:
                    edges[(sm, dm)] += 1
        top_e = edges.most_common(args.top)
        mods = sorted({m for pair, _ in top_e for m in pair})
        ids = {m: f"m{i}" for i, m in enumerate(mods)}
        if fmt == "mermaid":
            lines.append("flowchart LR")
            for m, mid in ids.items():
                lines.append(f'    {mid}["{m}"]')
            for (a, b), n in top_e:
                lines.append(f"    {ids[a]} -->|{n}| {ids[b]}")
        else:
            lines.append("digraph farad_modules {")
            lines.append('  rankdir=LR; node [shape=box, style=rounded, fontname="sans-serif"];')
            for m, mid in ids.items():
                lines.append(f'  {mid} [label="{m}"];')
            for (a, b), n in top_e:
                lines.append(f'  {ids[a]} -> {ids[b]} [label="{n}"];')
            lines.append("}")

    text = "\n".join(lines) + "\n"
    if args.out:
        Path(args.out).write_text(text, encoding="utf-8")
        cli_ui.ok(f"Wrote {fmt.upper()} graph to {args.out}")
    else:
        print(text, end="")
    return cli_ui.EXIT_OK


def _build_snapshot(g: FirmwareGraph, depth: int = 2) -> dict[str, Any]:
    mods: collections.Counter[str] = collections.Counter()
    syms: dict[str, int] = {}
    for f in g.funcs.values():
        mods[module_key(f.name, depth)] += f.size
        syms[f.name] = syms.get(f.name, 0) + f.size
    return {
        "schema": "farad-fwmap-snapshot/v1",
        "elf": g.elf,
        "sections": g.sections,
        "flash_bytes": sum(g.sections.get(s, 0) for s in (".vector_table", ".text", ".rodata", ".data")),
        "ram_bytes": sum(g.sections.get(s, 0) for s in (".data", ".bss", ".uninit")),
        "modules": dict(mods),
        "symbols": syms,
    }


def cmd_snapshot(g: FirmwareGraph, args: argparse.Namespace) -> int:
    snap = _build_snapshot(g, depth=args.depth)
    out = Path(args.out)
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(snap, indent=2) + "\n", encoding="utf-8")
    cli_ui.ok(f"Saved structural snapshot to {out} ({snap['flash_bytes']:,} B Flash, {len(snap['symbols']):,} symbols)")
    return cli_ui.EXIT_OK


def cmd_diff(g: FirmwareGraph, args: argparse.Namespace) -> int:
    base = json.loads(Path(args.baseline).read_text(encoding="utf-8"))
    cur = _build_snapshot(g, depth=args.depth)
    d_flash = cur["flash_bytes"] - int(base.get("flash_bytes", 0))
    d_ram = cur["ram_bytes"] - int(base.get("ram_bytes", 0))

    mod_deltas = []
    for m in set(cur["modules"]) | set(base.get("modules", {})):
        dv = cur["modules"].get(m, 0) - base.get("modules", {}).get(m, 0)
        if dv != 0:
            mod_deltas.append((dv, m, cur["modules"].get(m, 0)))
    mod_deltas.sort(key=lambda x: -abs(x[0]))

    sym_deltas = []
    for s in set(cur["symbols"]) | set(base.get("symbols", {})):
        dv = cur["symbols"].get(s, 0) - base.get("symbols", {}).get(s, 0)
        if dv != 0:
            sym_deltas.append((dv, s, cur["symbols"].get(s, 0)))
    sym_deltas.sort(key=lambda x: -abs(x[0]))

    if args.as_json:
        print(json.dumps({
            "flash_delta": d_flash,
            "ram_delta": d_ram,
            "module_deltas": [{"module": m, "delta": d, "now": n} for d, m, n in mod_deltas[: args.top]],
            "symbol_deltas": [{"symbol": s, "delta": d, "now": n} for d, s, n in sym_deltas[: args.top]],
        }, indent=2))
        return cli_ui.EXIT_OK

    cli_ui.header("Firmware Structural Diff", f"vs {args.baseline}")
    cli_ui.kv("Flash", f"{cur['flash_bytes']:,} B{cli_ui.delta_bytes(d_flash)}")
    cli_ui.kv("SRAM", f"{cur['ram_bytes']:,} B{cli_ui.delta_bytes(d_ram)}")
    if not mod_deltas and not sym_deltas:
        cli_ui.ok("Identical Flash/SRAM footprint (0 B delta).")
        return cli_ui.EXIT_OK
    if mod_deltas:
        cli_ui.section("Module Deltas")
        cli_ui.table(
            ("Delta", "Now", "Module"),
            ((cli_ui.green(f"{d:+,} B") if d < 0 else cli_ui.red(f"{d:+,} B"), f"{n:,} B", m) for d, m, n in mod_deltas[: args.top]),
            right_align=(0, 1),
        )
    if sym_deltas:
        cli_ui.section("Top Symbol Deltas")
        cli_ui.table(
            ("Delta", "Now", "Symbol"),
            ((cli_ui.green(f"{d:+,} B") if d < 0 else cli_ui.red(f"{d:+,} B"), f"{n:,} B", short_symbol(s, 54)) for d, s, n in sym_deltas[: args.top]),
            right_align=(0, 1),
        )
    return cli_ui.EXIT_OK


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        prog="farad map",
        description="Deep firmware call-graph, IRQ re-entrancy, module coupling & structural analyzer",
    )
    ap.add_argument("--elf", default=None, help="Path to firmware ELF (default: latest release ELF)")
    ap.add_argument("--json", dest="as_json", action="store_true", help="Emit machine-readable JSON")
    sub = ap.add_subparsers(dest="cmd")

    ov = sub.add_parser("overview", help="Complete Flash/SRAM architectural map, module bars & hotspots")
    ov.add_argument("--depth", type=int, default=2, help="Module path grouping depth (default: 2)")
    ov.add_argument("--top", type=int, default=15, help="Number of top modules to display")

    tr = sub.add_parser("tree", help="Unicode call-graph tree from a symbol (size, stack, cycles)")
    tr.add_argument("symbol", nargs="?", default="main", help="Root symbol name, substring, or 0xADDR (default: main)")
    tr.add_argument("--depth", type=int, default=4, help="Max call depth (default: 4)")
    tr.add_argument("--width", type=int, default=12, help="Max callees per node (default: 12)")
    tr.add_argument("--min-bytes", type=int, default=0, help="Hide callees smaller than N bytes")
    tr.add_argument("--sort", choices=["size", "stack", "name"], default="size", help="Sibling sort order")

    ca = sub.add_parser("callers", help="Reverse call-graph / impact analysis for a symbol")
    ca.add_argument("symbol", help="Target symbol name, substring, or 0xADDR")
    ca.add_argument("--depth", type=int, default=4, help="Max reverse depth (default: 4)")
    ca.add_argument("--width", type=int, default=12, help="Max callers per node")

    pa = sub.add_parser("paths", help="Shortest static call paths between two symbols")
    pa.add_argument("src", help="Source symbol (e.g. main, USB)")
    pa.add_argument("dst", help="Destination symbol (e.g. load_krx_into_slot)")
    pa.add_argument("--limit", type=int, default=5, help="Max paths to print (default: 5)")

    sub.add_parser("irqs", help="IRQ vector table, stack depth, reachability & main↔IRQ shared callees")

    mo = sub.add_parser("modules", help="Compiled cross-module dependency & coupling matrix")
    mo.add_argument("--depth", type=int, default=2, help="Module grouping depth (default: 2)")
    mo.add_argument("--top", type=int, default=20, help="Top cross-module edges to display")

    ex = sub.add_parser("export", help="Export call graph or module graph as Graphviz DOT or Mermaid")
    ex.add_argument("symbol", nargs="?", default=None, help="Root symbol (omit to export module coupling graph)")
    ex.add_argument("--format", choices=["dot", "mermaid"], default="mermaid", help="Export format (default: mermaid)")
    ex.add_argument("--depth", type=int, default=3, help="Call depth or module grouping depth (default: 3)")
    ex.add_argument("--width", type=int, default=10, help="Max callees per node")
    ex.add_argument("--top", type=int, default=25, help="Top module edges when exporting module graph")
    ex.add_argument("-o", "--out", default=None, help="Output file path (default: stdout)")

    sn = sub.add_parser("snapshot", help="Save structural snapshot JSON for later diffing")
    sn.add_argument("out", nargs="?", default="target/fwmap-baseline.json", help="Output JSON path")
    sn.add_argument("--depth", type=int, default=2)

    df = sub.add_parser("diff", help="Diff current ELF against a saved structural snapshot")
    df.add_argument("baseline", nargs="?", default="target/fwmap-baseline.json", help="Baseline snapshot JSON")
    df.add_argument("--depth", type=int, default=2)
    df.add_argument("--top", type=int, default=15)

    args = ap.parse_args(argv)
    elf = args.elf or find_latest_elf()
    if not elf or not os.path.isfile(elf):
        cli_ui.err("No firmware ELF found (run `./farad build` first).")
        return cli_ui.EXIT_ERR

    g = load_firmware_graph(elf)
    cmd = args.cmd or "overview"
    if cmd == "overview":
        if not hasattr(args, "depth"):
            args.depth, args.top = 2, 15
        return cmd_overview(g, args)
    if cmd == "tree":
        return cmd_tree(g, args)
    if cmd == "callers":
        return cmd_callers(g, args)
    if cmd == "paths":
        return cmd_paths(g, args)
    if cmd == "irqs":
        return cmd_irqs(g, args)
    if cmd == "modules":
        return cmd_modules(g, args)
    if cmd == "export":
        return cmd_export(g, args)
    if cmd == "snapshot":
        return cmd_snapshot(g, args)
    if cmd == "diff":
        return cmd_diff(g, args)
    return cli_ui.EXIT_OK


if __name__ == "__main__":
    cli_ui.run_main(main)
