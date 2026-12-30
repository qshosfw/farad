#!/usr/bin/env python3
"""Build KRX packages from their `packages/<group>/<name>/krx.toml` manifest.

Architecture:
  - Single flat parallel unit pool across ALL units (root + every demand page)
    of ALL requested packages — so even a 27-page package like `core/vfo`
    saturates every CPU core with zero nested-pool oversubscription.
  - Content-addressed per-unit incremental cache (`<stem>.unit.json`) keyed on
    the unit source, transitive local includes/`mod`/assets, SDK digest, and
    unit limits. Editing one page recompiles only that page; editing icons,
    actions, resources, or `string_table` repacks without recompiling any code.
  - Non-fail-fast rich diagnostics: collects ALL unit errors across the build
    (compile errors, undefined symbols, non-PIC relocs, GOT, missing entry,
    size overflows, stack frame/call/combined overflows) with exact byte deltas,
    call chains, and media/resource breakdowns for humans and agents (`--json`).
"""

import argparse
import concurrent.futures
import hashlib
import json
import os
import re
import shutil
import struct
import subprocess
import sys
import threading
import time
import tomllib
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
import pack_krx  # noqa: E402
import stackcheck  # noqa: E402

cli_ui.init_console()

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(os.path.abspath(__file__)), ".."))
ROOT = os.path.join(REPO_ROOT, "packages")
SDK = os.path.join(REPO_ROOT, "sdk")
BUILD_ROOT = os.path.join(REPO_ROOT, "target", "packages")
PKG_GROUPS = ("core", "sys", "usb", "apps", "examples")
CPU = ["-mthumb", "-mcpu=cortex-m0plus", "-nostdlib"]
CFLAGS = CPU + [
    "-Os", "-fPIC", "-fPIE", "-fvisibility=hidden", "-fno-builtin", "-fno-jump-tables",
    "-fno-tree-loop-distribute-patterns", "-ffunction-sections", "-fdata-sections",
    "-Wl,--gc-sections", "-Wl,--emit-relocs", "-Wl,--no-dynamic-linker", "-Wl,--build-id=none", "-Wl,-e,0",
    "-T", os.path.join(SDK, "krx.ld"), "-I", os.path.join(SDK, "c"),
]
DEFAULT_PAGE_SIZE = 1024
DEFAULT_STACK_MAX = 288
DEFAULT_CALL_STACK_MAX = 544
DEFAULT_BG_CALL_STACK_MAX = 320
DEFAULT_COMBINED_STACK_MAX = 768
TRANSIENT_ARENA_BYTES = 6144
ZONE_A_MAX_BYTES = 4096
# Foreground + resident driver pairs that MUST coexist simultaneously inside TRANSIENT_ARENA.
COEXIST_PAIRS: tuple[tuple[str, str], ...] = (
    ("apps/fmradio", "sys/bk1080"),
)

TYPES = {
    "app": pack_krx.EXEC_APP,
    "service": pack_krx.EXEC_SERVICE,
    "daemon": pack_krx.EXEC_DAEMON,
    "driver": pack_krx.EXEC_DRIVER,
    "module": pack_krx.EXEC_MODULE,
}
FLAGS = {
    "startup": pack_krx.FLAG_STARTUP,
    "persistent": pack_krx.FLAG_PERSISTENT,
    "restart_on_fail": pack_krx.FLAG_RESTART_ON_FAIL,
    "singleton": pack_krx.FLAG_SINGLETON,
}

# Local dependency scanning regexes (fast, conservative)
_RS_MOD_RE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?mod\s+([a-zA-Z_][a-zA-Z0-9_]*)\s*;", re.MULTILINE)
_RS_PATH_RE = re.compile(r'#\[\s*path\s*=\s*"([^"]+)"\s*\]')
_RS_INC_RE = re.compile(r'\binclude(?:_bytes|_str)?!\s*\(\s*"([^"]+)"')
_C_INC_RE = re.compile(r'^\s*#\s*include\s+"([^"]+)"', re.MULTILINE)
_ASM_INCBIN_RE = re.compile(r'\.inc(?:bin|lude)\s+"([^"]+)"')
_BAD_RELOC_TOKENS = ("R_ARM_ABS", "R_ARM_GOT", "R_ARM_TARGET", "R_ARM_SBREL", "R_ARM_RELATIVE")


class UnitBuildError(RuntimeError):
    """Structured single-unit failure collected across parallel workers."""

    def __init__(self, kind: str, pkg: str, unit: str, file: str, message: str, detail: str = ""):
        super().__init__(message)
        self.kind = kind
        self.pkg = pkg
        self.unit = unit
        self.file = file
        self.message = message
        self.detail = detail

    def to_dict(self) -> dict[str, str]:
        d = {
            "kind": self.kind,
            "pkg": self.pkg,
            "unit": self.unit,
            "file": self.file,
            "message": self.message,
        }
        if self.detail:
            d["detail"] = self.detail
        return d


@dataclass
class UnitSpec:
    pkg_rel: str
    pkg_dir: str
    src_dir: str
    out_dir: str
    source: str
    role: str  # "root" or "block"
    block_id: int | None
    limit: int | None
    stack_max: int
    call_stack_max: int
    blob_outputs: list[str] = field(default_factory=list)


@dataclass
class UnitResult:
    pkg_rel: str
    name: str
    source: str
    role: str
    block_id: int | None
    bin_path: str
    size: int
    limit: int | None
    max_frame: int
    max_frame_fn: str
    call_stack: int
    call_chain: str
    status: str  # "built" or "cached"
    duration_s: float

    @property
    def headroom(self) -> int | None:
        return None if self.limit is None else self.limit - self.size

    def to_dict(self) -> dict[str, Any]:
        return {
            "name": self.name,
            "source": self.source,
            "role": self.role,
            "block_id": self.block_id,
            "size": self.size,
            "limit": self.limit,
            "headroom": self.headroom,
            "frame": self.max_frame,
            "frame_fn": self.max_frame_fn,
            "call": self.call_stack,
            "chain": self.call_chain,
            "status": self.status,
            "duration_s": round(self.duration_s, 3),
        }


def run(*cmd: str) -> str:
    return subprocess.run(cmd, check=True, capture_output=True, text=True).stdout


def fail(msg: str):
    cli_ui.err(msg)
    raise SystemExit(cli_ui.EXIT_ERR)


def objcopy(elf: str) -> bytes:
    out = elf[:-4] + ".bin"
    run("arm-none-eabi-objcopy", "-O", "binary", elf, out)
    with open(out, "rb") as f:
        return f.read()


_FILE_HASH_CACHE: dict[tuple[str, int, int], str] = {}
_FILE_HASH_LOCK = threading.Lock()
_TOOL_DIGEST_CACHE: str | None = None
_RUST_SDK_CACHE: tuple[str, str, str, str] | None = None
_RUST_SDK_LOCK = threading.Lock()
_C_SDK_DIGEST_CACHE: str | None = None
_C_SDK_LOCK = threading.Lock()


def _hash_file_cached(path: str) -> str:
    """SHA-256 of a file cached by `(path, mtime_ns, size)` within the current process."""
    st = os.stat(path)
    key = (path, st.st_mtime_ns, st.st_size)
    with _FILE_HASH_LOCK:
        hit = _FILE_HASH_CACHE.get(key)
    if hit is not None:
        return hit
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        while chunk := fh.read(65536):
            h.update(chunk)
    dig = h.hexdigest()
    with _FILE_HASH_LOCK:
        _FILE_HASH_CACHE[key] = dig
    return dig


def _hash_paths(paths: list[str]) -> str:
    h = hashlib.sha256()
    for p in sorted(set(paths)):
        if os.path.isfile(p):
            h.update(p.encode("utf-8"))
            h.update(b"\x00")
            h.update(_hash_file_cached(p).encode("ascii"))
            h.update(b"\x00")
    return h.hexdigest()


def _tool_digest() -> str:
    global _TOOL_DIGEST_CACHE
    if _TOOL_DIGEST_CACHE is None:
        _TOOL_DIGEST_CACHE = _hash_paths([
            os.path.join(TOOLS_DIR, "pkg.py"),
            os.path.join(TOOLS_DIR, "pack_krx.py"),
            os.path.join(TOOLS_DIR, "stackcheck.py"),
            os.path.join(SDK, "krx.ld"),
        ])
    return _TOOL_DIGEST_CACHE


def _c_sdk_digest() -> str:
    global _C_SDK_DIGEST_CACHE
    with _C_SDK_LOCK:
        if _C_SDK_DIGEST_CACHE is None:
            c_dir = os.path.join(SDK, "c")
            headers = [
                os.path.join(c_dir, fn)
                for fn in os.listdir(c_dir)
                if fn.endswith((".h", ".inc"))
            ] if os.path.isdir(c_dir) else []
            headers.append(os.path.join(SDK, "krx.ld"))
            _C_SDK_DIGEST_CACHE = _hash_paths(headers)
        return _C_SDK_DIGEST_CACHE


def _collect_rs_files(directory: str) -> list[str]:
    out: list[str] = []
    if not os.path.isdir(directory):
        return out
    for root, _, files in os.walk(directory):
        for fn in files:
            if fn.endswith(".rs"):
                out.append(os.path.join(root, fn))
    return out


def ensure_rust_sdk_rlibs(*, force: bool = False) -> tuple[str, str, str, str]:
    """Compile cached `libabi.rlib` and `libkern_sdk.rlib` for thumbv6m-none-eabi PIC packages."""
    global _RUST_SDK_CACHE
    with _RUST_SDK_LOCK:
        if _RUST_SDK_CACHE is not None and not force:
            return _RUST_SDK_CACHE
        sdk_out = os.path.join(BUILD_ROOT, "_rust_sdk")
        os.makedirs(sdk_out, exist_ok=True)
        abi_rlib = os.path.join(sdk_out, "libabi.rlib")
        sdk_rlib = os.path.join(sdk_out, "libkern_sdk.rlib")
        stamp_path = os.path.join(sdk_out, ".stamp.json")

        sdk_inputs = (
            _collect_rs_files(os.path.join(REPO_ROOT, "src", "abi", "src"))
            + _collect_rs_files(os.path.join(SDK, "rust", "src"))
        )
        digest = _hash_paths(sdk_inputs)

        if not force and os.path.isfile(abi_rlib) and os.path.isfile(sdk_rlib) and os.path.isfile(stamp_path):
            try:
                prev = json.loads(Path(stamp_path).read_text(encoding="utf-8"))
                if prev.get("digest") == digest:
                    _RUST_SDK_CACHE = (sdk_out, abi_rlib, sdk_rlib, digest)
                    return _RUST_SDK_CACHE
            except Exception:
                pass

        common = [
            "rustc", "--edition", "2024", "--target", "thumbv6m-none-eabi",
            "-C", "opt-level=z", "-C", "panic=abort", "-C", "relocation-model=pic",
            "-C", "codegen-units=1", "-C", "debuginfo=0", "-C", "embed-bitcode=yes",
            "--crate-type", "rlib",
        ]
        run(*common, "--crate-name", "abi", os.path.join(REPO_ROOT, "src", "abi", "src", "lib.rs"), "-o", abi_rlib)
        run(*common, "--crate-name", "kern_sdk", "-L", f"dependency={sdk_out}", "--extern", f"abi={abi_rlib}",
            os.path.join(SDK, "rust", "src", "lib.rs"), "-o", sdk_rlib)
        Path(stamp_path).write_text(json.dumps({"digest": digest}) + "\n", encoding="utf-8")
        _RUST_SDK_CACHE = (sdk_out, abi_rlib, sdk_rlib, digest)
        return _RUST_SDK_CACHE


def _collect_unit_deps(src_path: str, src_dir: str, out_dir: str) -> list[str]:
    """Transitively collect local `mod`, `#include "..."`, `include_*!`, and `.incbin` deps."""
    seen: set[str] = set()
    stack: list[str] = [os.path.abspath(src_path)]
    while stack:
        cur = stack.pop()
        if cur in seen or not os.path.isfile(cur):
            continue
        seen.add(cur)
        try:
            text = Path(cur).read_text(encoding="utf-8", errors="ignore")
        except OSError:
            continue
        cur_dir = os.path.dirname(cur)
        cands: list[str] = []
        if cur.endswith(".rs"):
            for m in _RS_MOD_RE.finditer(text):
                name = m.group(1)
                cands.append(os.path.join(cur_dir, f"{name}.rs"))
                cands.append(os.path.join(cur_dir, name, "mod.rs"))
                cands.append(os.path.join(src_dir, f"{name}.rs"))
                cands.append(os.path.join(src_dir, name, "mod.rs"))
            for m in _RS_PATH_RE.finditer(text):
                cands.append(os.path.join(cur_dir, m.group(1)))
            for m in _RS_INC_RE.finditer(text):
                cands.append(os.path.join(cur_dir, m.group(1)))
                cands.append(os.path.join(out_dir, m.group(1)))
        else:
            for m in _C_INC_RE.finditer(text):
                cands.append(os.path.join(cur_dir, m.group(1)))
                cands.append(os.path.join(src_dir, m.group(1)))
                cands.append(os.path.join(out_dir, m.group(1)))
            for m in _ASM_INCBIN_RE.finditer(text):
                cands.append(os.path.join(cur_dir, m.group(1)))
                cands.append(os.path.join(src_dir, m.group(1)))
                cands.append(os.path.join(out_dir, m.group(1)))
        for c in cands:
            ac = os.path.abspath(c)
            if ac not in seen and os.path.isfile(ac):
                stack.append(ac)
    return sorted(seen)


def _unit_fingerprint(spec: UnitSpec, sdk_digest: str) -> str:
    src_path = os.path.join(spec.src_dir, spec.source)
    deps = _collect_unit_deps(src_path, spec.src_dir, spec.out_dir)
    deps.extend(spec.blob_outputs)
    h = hashlib.sha256()
    h.update(_tool_digest().encode("ascii"))
    h.update(b"\x00")
    h.update(sdk_digest.encode("ascii"))
    h.update(b"\x00")
    h.update(
        f"{spec.source}|{spec.limit}|{spec.stack_max}|{spec.call_stack_max}".encode("utf-8")
    )
    h.update(b"\x00")
    h.update(_hash_paths(deps).encode("ascii"))
    return h.hexdigest()


def measure_max_stack(elf: str) -> tuple[int, str, int, str]:
    """Compute worst-case single-function frame AND cumulative call-graph stack depth across ALL entry/callback roots."""
    funcs = stackcheck.parse_functions(elf)
    best_frame, best_fn = 0, ""
    for f in funcs.values():
        if f["frame"] > best_frame:
            best_frame, best_fn = f["frame"], f["name"]
    if not funcs:
        return 0, "", 0, ""
    # Scan every function as a potential root so indirect service/hook callbacks (e.g. `svc_handler`) are caught too.
    call_depth, best_path = 0, []
    for addr in funcs:
        d, path = stackcheck.deepest_path(funcs, addr)
        if d > call_depth:
            call_depth, best_path = d, path
    chain = " -> ".join(f"{funcs[a]['name'].split('::')[-1]}({funcs[a]['frame']})" for a in best_path)
    return best_frame, best_fn, call_depth, chain


def _short_fn(name: str) -> str:
    return name.split("::")[-1] if name else ""


def _compile_unit(
    spec: UnitSpec,
    *,
    force: bool = False,
    sdk_info: tuple[str, str, str, str] | None = None,
) -> UnitResult:
    """Compile one flat PIC unit (C or Rust) with per-unit caching and full diagnostics."""
    t0 = time.monotonic()
    stem = os.path.splitext(os.path.basename(spec.source))[0]
    src_path = os.path.join(spec.src_dir, spec.source)
    rel_src = os.path.relpath(src_path, REPO_ROOT)
    elf = os.path.join(spec.out_dir, stem + ".elf")
    bin_path = os.path.join(spec.out_dir, stem + ".bin")
    meta_path = os.path.join(spec.out_dir, stem + ".unit.json")
    is_rs = spec.source.endswith(".rs")

    if is_rs:
        if sdk_info is None:
            sdk_info = ensure_rust_sdk_rlibs(force=False)
        sdk_out, abi_rlib, sdk_rlib, sdk_digest = sdk_info
    else:
        sdk_digest = _c_sdk_digest()

    fp = _unit_fingerprint(spec, sdk_digest)
    if not force and os.path.isfile(bin_path) and os.path.isfile(meta_path):
        try:
            prev = json.loads(Path(meta_path).read_text(encoding="utf-8"))
            if prev.get("fp") == fp and prev.get("size") == os.path.getsize(bin_path):
                return UnitResult(
                    pkg_rel=spec.pkg_rel,
                    name=stem,
                    source=spec.source,
                    role=spec.role,
                    block_id=spec.block_id,
                    bin_path=bin_path,
                    size=int(prev["size"]),
                    limit=spec.limit,
                    max_frame=int(prev["frame"]),
                    max_frame_fn=str(prev["frame_fn"]),
                    call_stack=int(prev["call"]),
                    call_chain=str(prev["chain"]),
                    status="cached",
                    duration_s=time.monotonic() - t0,
                )
        except Exception:
            pass

    if is_rs:
        ld_script = os.path.join(SDK, "krx.ld")
        cmd = [
            "rustc", "--edition", "2024", "--crate-type", "bin",
            "--target", "thumbv6m-none-eabi",
            "-C", "opt-level=z", "-C", "panic=abort", "-C", "relocation-model=pic",
            "-C", "codegen-units=1", "-C", "debuginfo=0", "-C", "lto=fat",
            "-C", "linker=arm-none-eabi-gcc",
            "-C", "link-arg=-nostdlib",
            "-C", "link-arg=-mthumb",
            "-C", "link-arg=-mcpu=cortex-m0plus",
            "-C", f"link-arg=-T{ld_script}",
            "-C", "link-arg=-Wl,--gc-sections",
            "-C", "link-arg=-Wl,--emit-relocs",
            "-C", "link-arg=-Wl,--no-dynamic-linker",
            "-C", "link-arg=-Wl,--build-id=none",
            "-C", "link-arg=-Wl,-e,0",
            "-L", f"dependency={sdk_out}",
            "--extern", f"abi={abi_rlib}",
            "--extern", f"kern_sdk={sdk_rlib}",
            "-o", elf, src_path,
        ]
    else:
        cmd = ["arm-none-eabi-gcc", *CFLAGS, "-I", spec.src_dir, f"-Wa,-I{spec.out_dir}", "-o", elf, src_path]

    proc = subprocess.run(cmd, capture_output=True, text=True)
    if proc.returncode != 0:
        raise UnitBuildError(
            "COMPILE",
            spec.pkg_rel,
            stem,
            rel_src,
            f"compile failed ({os.path.basename(cmd[0])})",
            (proc.stderr or proc.stdout).strip(),
        )

    size = len(objcopy(elf))

    # Single `arm-none-eabi-nm` pass checks undefined symbols, entry at 0, and GOT.
    nm_out = run("arm-none-eabi-nm", elf)
    undefs: list[str] = []
    entry: list[str] = []
    got = False
    for line in nm_out.splitlines():
        parts = line.split()
        if len(parts) == 2 and parts[0] == "U":
            undefs.append(parts[1])
        elif len(parts) == 3:
            addr_s, sym_t, sym_name = parts
            if sym_name == "_GLOBAL_OFFSET_TABLE_":
                got = True
            if sym_t in "Tt":
                try:
                    if (int(addr_s, 16) & ~1) == 0:
                        entry.append(sym_name)
                except ValueError:
                    pass

    reloc_out = run("arm-none-eabi-readelf", "-r", elf)
    in_debug = False
    bad_relocs: list[str] = []
    for ln in reloc_out.splitlines():
        if ln.startswith("Relocation section '"):
            sec = ln.split("'")[1]
            in_debug = sec.startswith(".rel.debug") or sec.startswith(".rela.debug") or sec.startswith(".rel.ARM")
            continue
        if not in_debug and any(t in ln for t in _BAD_RELOC_TOKENS):
            bad_relocs.append(ln.strip())

    max_stk, max_stk_fn, call_stk, call_chain = measure_max_stack(elf)

    if undefs:
        raise UnitBuildError(
            "UNDEF_SYM", spec.pkg_rel, stem, rel_src,
            f"{len(undefs)} undefined symbol(s): {', '.join(undefs[:8])}",
            "\n".join(undefs),
        )
    if bad_relocs:
        raise UnitBuildError(
            "BAD_RELOC", spec.pkg_rel, stem, rel_src,
            f"{len(bad_relocs)} non-PIC relocation(s) (must be 0)",
            "\n".join(bad_relocs[:12]),
        )
    if got:
        raise UnitBuildError(
            "GOT", spec.pkg_rel, stem, rel_src,
            "emitted _GLOBAL_OFFSET_TABLE_ (forbidden in flat KRX PIC)",
        )
    if not entry:
        raise UnitBuildError(
            "NO_ENTRY", spec.pkg_rel, stem, rel_src,
            'no function at offset 0; mark entry with `#[unsafe(link_section = ".text.entry")]`',
        )
    if spec.limit is not None and size > spec.limit:
        over = size - spec.limit
        raise UnitBuildError(
            "SIZE_OVERFLOW", spec.pkg_rel, stem, rel_src,
            f"{size:,} / {spec.limit:,} B (+{over:,} B over window)",
        )
    if spec.stack_max > 0 and max_stk > spec.stack_max:
        over = max_stk - spec.stack_max
        raise UnitBuildError(
            "STACK_FRAME", spec.pkg_rel, stem, rel_src,
            f"max frame {max_stk} / {spec.stack_max} B (+{over} B over) in `{_short_fn(max_stk_fn)}`",
            f"move large locals/buffers to SharedState",
        )
    if spec.call_stack_max > 0 and call_stk > spec.call_stack_max:
        over = call_stk - spec.call_stack_max
        raise UnitBuildError(
            "STACK_CALL", spec.pkg_rel, stem, rel_src,
            f"call-graph stack {call_stk} / {spec.call_stack_max} B (+{over} B over)",
            f"chain: {call_chain}",
        )

    Path(meta_path).write_text(
        json.dumps({
            "fp": fp,
            "size": size,
            "frame": max_stk,
            "frame_fn": max_stk_fn,
            "call": call_stk,
            "chain": call_chain,
        }) + "\n",
        encoding="utf-8",
    )

    return UnitResult(
        pkg_rel=spec.pkg_rel,
        name=stem,
        source=spec.source,
        role=spec.role,
        block_id=spec.block_id,
        bin_path=bin_path,
        size=size,
        limit=spec.limit,
        max_frame=max_stk,
        max_frame_fn=max_stk_fn,
        call_stack=call_stk,
        call_chain=call_chain,
        status="built",
        duration_s=time.monotonic() - t0,
    )


def build_unit(
    src_dir: str,
    out_dir: str,
    source: str,
    limit: int | None,
    stack_max: int = DEFAULT_STACK_MAX,
    call_stack_max: int = DEFAULT_CALL_STACK_MAX,
    *,
    force_sdk: bool = False,
    quiet: bool = False,
) -> tuple[str, int, int]:
    """Compile one flat PIC unit (public helper preserved for external callers)."""
    sdk_info = ensure_rust_sdk_rlibs(force=force_sdk) if source.endswith(".rs") else None
    spec = UnitSpec(
        pkg_rel=os.path.relpath(out_dir, BUILD_ROOT),
        pkg_dir=os.path.dirname(src_dir),
        src_dir=src_dir,
        out_dir=out_dir,
        source=source,
        role="unit",
        block_id=None,
        limit=limit,
        stack_max=stack_max,
        call_stack_max=call_stack_max,
    )
    try:
        res = _compile_unit(spec, force=force_sdk, sdk_info=sdk_info)
    except UnitBuildError as exc:
        msg = f"{exc.unit}: {exc.message}"
        if exc.detail:
            msg += f"\n{exc.detail}"
        fail(msg)
    if not quiet:
        print(f"  {res.name}: {res.size} B (frame <= {res.max_frame} B, call <= {res.call_stack} B)")
    return res.bin_path, res.max_frame, res.call_stack


def discover_packages() -> dict[str, str]:
    """Return {short_or_rel_name: pkg_dir} for all packages under `packages/`."""
    found: dict[str, str] = {}
    for group in PKG_GROUPS:
        gdir = os.path.join(ROOT, group)
        if not os.path.isdir(gdir):
            continue
        for entry in sorted(os.listdir(gdir)):
            pdir = os.path.join(gdir, entry)
            if os.path.isfile(os.path.join(pdir, "krx.toml")):
                found[entry] = pdir
                found[f"{group}/{entry}"] = pdir
    for entry in sorted(os.listdir(ROOT)):
        pdir = os.path.join(ROOT, entry)
        if os.path.isfile(os.path.join(pdir, "krx.toml")):
            found[entry] = pdir
    return found


@dataclass
class PackagePlan:
    rel_name: str
    pkg_dir: str
    manifest: dict[str, Any]
    src_dir: str
    out_dir: str
    output: str
    stamp_path: str
    page_size: int
    stack_max: int
    call_stack_max: int
    combined_stack_max: int
    app_class: int
    profile: int
    blobs: list[dict[str, Any]]
    units: list[UnitSpec]
    uses_rust: bool
    media_info: dict[str, Any]


def _prepare_package(name: str, pkg_map: dict[str, str]) -> PackagePlan:
    pkg_dir = pkg_map.get(name) or os.path.join(ROOT, name)
    manifest_path = os.path.join(pkg_dir, "krx.toml")
    if not os.path.isfile(manifest_path):
        raise UnitBuildError("MANIFEST", name, name, manifest_path, f"unknown package '{name}' (no krx.toml)")
    with open(manifest_path, "rb") as f:
        m = tomllib.load(f)
    rel_name = os.path.relpath(pkg_dir, ROOT)
    default_src = "src" if os.path.isdir(os.path.join(pkg_dir, "src")) else "."
    src_dir = os.path.join(pkg_dir, m.get("src", default_src))
    out_dir = os.path.join(BUILD_ROOT, rel_name)
    os.makedirs(out_dir, exist_ok=True)
    output = os.path.join(pkg_dir, m["output"])
    stamp_path = os.path.join(out_dir, ".build.stamp")

    runtime_mode = m.get("runtime", m.get("profile", "resident"))
    try:
        app_class, profile = pack_krx.resolve_runtime_mode(runtime_mode)
    except ValueError as exc:
        raise UnitBuildError("MANIFEST", rel_name, rel_name, manifest_path, str(exc))

    page_size = int(m.get("page_size", m.get("leaf_max", DEFAULT_PAGE_SIZE)))
    pkg_type_name = m.get("type", "app")
    is_bg_pkg = pkg_type_name in ("driver", "service", "daemon")
    stack_max = int(m.get("stack_max", DEFAULT_STACK_MAX))
    call_stack_max = int(
        m.get("call_stack_max", DEFAULT_BG_CALL_STACK_MAX if is_bg_pkg else DEFAULT_CALL_STACK_MAX)
    )
    combined_stack_max = int(
        m.get("combined_stack_max", DEFAULT_BG_CALL_STACK_MAX if is_bg_pkg else DEFAULT_COMBINED_STACK_MAX)
    )

    units: list[UnitSpec] = []
    uses_rust = False
    if "root" in m:
        src = m["root"]
        uses_rust = uses_rust or src.endswith(".rs")
        units.append(UnitSpec(
            pkg_rel=rel_name, pkg_dir=pkg_dir, src_dir=src_dir, out_dir=out_dir,
            source=src, role="root", block_id=None, limit=m.get("root_max", None),
            stack_max=stack_max, call_stack_max=call_stack_max,
        ))
    blocks = m.get("blocks", [])
    for block_id, source in enumerate(blocks, start=1 if "root" in m else 0):
        uses_rust = uses_rust or source.endswith(".rs")
        units.append(UnitSpec(
            pkg_rel=rel_name, pkg_dir=pkg_dir, src_dir=src_dir, out_dir=out_dir,
            source=source, role="block", block_id=block_id, limit=page_size,
            stack_max=stack_max, call_stack_max=call_stack_max,
        ))

    def _has_icon(key: str) -> bool:
        if key in m:
            return True
        return any(key in act for act in m.get("action", []))

    icons = [k for k in ("icon_8", "icon_16", "icon_tray") if _has_icon(k)]
    assets_list = m.get("asset", [])
    resources_list = m.get("resource", [])
    assets_bytes = sum(
        os.path.getsize(os.path.join(pkg_dir, a["file"]))
        for a in assets_list
        if os.path.isfile(os.path.join(pkg_dir, a["file"]))
    )
    resources_bytes = sum(
        os.path.getsize(os.path.join(pkg_dir, r["file"]))
        for r in resources_list
        if os.path.isfile(os.path.join(pkg_dir, r["file"]))
    )
    media_info = {
        "icons": icons,
        "assets_count": len(assets_list),
        "assets_bytes": assets_bytes,
        "resources_count": len(resources_list),
        "resources_bytes": resources_bytes,
        "string_table": m.get("string_table", ""),
        "strings_count": 0,
        "strings_bytes": 0,
    }

    return PackagePlan(
        rel_name=rel_name,
        pkg_dir=pkg_dir,
        manifest=m,
        src_dir=src_dir,
        out_dir=out_dir,
        output=output,
        stamp_path=stamp_path,
        page_size=page_size,
        stack_max=stack_max,
        call_stack_max=call_stack_max,
        combined_stack_max=combined_stack_max,
        app_class=app_class,
        profile=profile,
        blobs=m.get("blob", []),
        units=units,
        uses_rust=uses_rust,
        media_info=media_info,
    )


def _build_blobs(plan: PackagePlan) -> list[str]:
    outputs: list[str] = []
    for blob in plan.blobs:
        source = os.path.join(plan.pkg_dir, blob["src"])
        elf = os.path.join(plan.out_dir, os.path.splitext(os.path.basename(source))[0] + ".elf")
        proc = subprocess.run(
            [
                "arm-none-eabi-gcc", *CPU, "-Wl,--build-id=none", f"-Wl,-e,{blob['entry']}", "-Ttext=0",
                f"-Wa,-I{os.path.dirname(source)}", source, "-o", elf,
            ],
            capture_output=True, text=True,
        )
        if proc.returncode != 0:
            raise UnitBuildError(
                "COMPILE", plan.rel_name, os.path.basename(source),
                os.path.relpath(source, REPO_ROOT),
                "blob compile failed", (proc.stderr or proc.stdout).strip(),
            )
        bin_bytes = objcopy(elf)
        out_bin = elf[:-4] + ".bin"
        outputs.append(out_bin)
        if len(bin_bytes) > blob["max"]:
            raise UnitBuildError(
                "SIZE_OVERFLOW", plan.rel_name, os.path.basename(source),
                os.path.relpath(source, REPO_ROOT),
                f"{len(bin_bytes):,} / {blob['max']:,} B (+{len(bin_bytes) - blob['max']:,} B over blob limit)",
            )
    return outputs


def _hook_id(point: str) -> int:
    h = 2166136261
    for b in point.encode("utf-8"):
        h = ((h ^ b) * 16777619) & 0xFFFFFFFF
    return 1 if h == 0 else h


def _pack_fingerprint(plan: PackagePlan, unit_results: list[UnitResult]) -> str:
    h = hashlib.sha256()
    h.update(_tool_digest().encode("ascii"))
    h.update(b"\x00")
    h.update(_hash_file_cached(os.path.join(plan.pkg_dir, "krx.toml")).encode("ascii"))
    h.update(b"\x00")
    extra_files: list[str] = []
    for a in plan.manifest.get("asset", []):
        extra_files.append(os.path.join(plan.pkg_dir, a["file"]))
    for r in plan.manifest.get("resource", []):
        extra_files.append(os.path.join(plan.pkg_dir, r["file"]))
    if "string_table" in plan.manifest:
        extra_files.append(os.path.join(plan.pkg_dir, plan.manifest["string_table"]))
    h.update(_hash_paths(extra_files).encode("ascii"))
    h.update(b"\x00")
    for ur in unit_results:
        h.update(f"{ur.role}:{ur.block_id}:{ur.name}:{ur.size}:".encode("utf-8"))
        h.update(_hash_file_cached(ur.bin_path).encode("ascii"))
        h.update(b"\x00")
    return h.hexdigest()


def _krx_arena_bytes(krx_path: str) -> tuple[int, bool] | None:
    """Measure exact runtime SRAM arena footprint from a built KRX2 binary header."""
    if not os.path.isfile(krx_path):
        return None
    data = open(krx_path, "rb").read()
    if len(data) < 24 or data[:4] != b"\xC0\xDE\x01\xFE":
        return None
    sec_cnt, hdr_len = struct.unpack_from("<HH", data, 6)
    off = 24
    is_bg = False
    exec_bytes: bytes | None = None
    for _ in range(sec_cnt):
        if off + 4 > hdr_len:
            break
        sid, slen = struct.unpack_from("<HH", data, off)
        if slen < 4 or off + slen > hdr_len:
            break
        if sid == 9 and slen >= 5:
            is_bg = data[off + 4] in (2, 3, 4)
        elif sid == 2 and slen >= 32:
            exec_bytes = data[off + 4 : off + 32]
        off += (slen + 3) & ~3
    if exec_bytes is None:
        return None
    # SectionExecution: entry(4), page_size(2), cache_blocks(1), flags(1), min_heap(4), payload_sz(4), min_stack(2), rpin(2), got_off(4), ...
    page_sz, cache_blks = struct.unpack_from("<HB", exec_bytes, 4)
    min_heap, pay_sz = struct.unpack_from("<II", exec_bytes, 8)
    got_off = struct.unpack_from("<I", exec_bytes, 20)[0]
    prof = exec_bytes[26]
    if is_bg:
        slot = max(pay_sz, got_off + 16) + min_heap
        return ((slot + 7) & ~7), True
    if prof == pack_krx.PROFILE_P1_PAGED:
        root_end = (got_off + 7) & ~7
        return root_end + (page_sz or 2048) * max(cache_blks, 1), False
    return (((max(pay_sz, got_off + 16) + min_heap) + 7) & ~7), False


def _check_source_safety_gates(plan: PackagePlan) -> None:
    """Refuse to build non-example packages with raw 'EXIT:' text or premature api.commit() in render."""
    if plan.rel_name.startswith("examples/"):
        return
    src_root = os.path.join(plan.pkg_dir, plan.manifest.get("src", "src"))
    if not os.path.isdir(src_root):
        return
    for dp, _, fns in os.walk(src_root):
        for fn in fns:
            if not fn.endswith(".rs"):
                continue
            full = os.path.join(dp, fn)
            rel = os.path.relpath(full, REPO_ROOT)
            txt = open(full, "r", encoding="utf-8", errors="replace").read()
            lines = txt.splitlines()
            for lineno, line in enumerate(lines, 1):
                code = line.split("//", 1)[0]
                if "EXIT:" in code:
                    raise UnitBuildError(
                        "UI_BADGE", plan.rel_name, fn, rel,
                        f"line {lineno}: raw 'EXIT:' text forbidden — use keycap badge widget",
                    )
            # Detect premature `api.commit()` inside KRX_OP_RENDER (causes status-bar blank flicker)
            if "KRX_OP_RENDER" in txt and "api.commit()" in txt:
                in_render = False
                depth = 0
                for lineno, line in enumerate(lines, 1):
                    code = line.split("//", 1)[0]
                    if "KRX_OP_RENDER" in code:
                        in_render = True
                        depth = code.count("{") - code.count("}")
                        continue
                    if in_render:
                        depth += code.count("{") - code.count("}")
                        if "api.commit()" in code:
                            raise UnitBuildError(
                                "RENDER_COMMIT", plan.rel_name, fn, rel,
                                f"line {lineno}: premature api.commit() inside KRX_OP_RENDER flushes blank status bar",
                            )
                        if depth <= 0 and "=>" in code:
                            in_render = False


def _finalize_package(plan: PackagePlan, unit_results: list[UnitResult], *, force: bool = False) -> dict[str, Any]:
    t0 = time.monotonic()
    m = plan.manifest
    rel_name = plan.rel_name
    _check_source_safety_gates(plan)
    root_res = next((u for u in unit_results if u.role == "root"), None)
    block_res = sorted((u for u in unit_results if u.role == "block"), key=lambda u: u.block_id or 0)

    # Hard Zone A / Zone B RAM & coexistence budget gate (prevents L7 InsufficientRam at build time)
    is_bg = m.get("type", "app") in ("driver", "daemon", "service")
    root_sz = root_res.size if root_res else 0
    if is_bg:
        arena_used = ((root_sz + 16) + 7) & ~7
        arena_limit = ZONE_A_MAX_BYTES
    elif plan.profile == pack_krx.PROFILE_P1_PAGED:
        arena_used = ((root_sz + 7) & ~7) + plan.page_size * max(int(m.get("cache_blocks", 1)), 1)
        arena_limit = TRANSIENT_ARENA_BYTES
    else:
        arena_used = ((root_sz + 16) + 7) & ~7
        arena_limit = TRANSIENT_ARENA_BYTES

    if arena_used > arena_limit:
        raise UnitBuildError(
            "ARENA_RAM", rel_name, m["output"],
            os.path.relpath(os.path.join(plan.pkg_dir, "krx.toml"), REPO_ROOT),
            f"arena footprint {arena_used:,} / {arena_limit:,} B (+{arena_used - arena_limit:,} B over {'Zone A' if is_bg else 'TRANSIENT_ARENA'})",
        )

    coexist_info: dict[str, Any] | None = None
    for fg_pkg, drv_pkg in COEXIST_PAIRS:
        if rel_name in (fg_pkg, drv_pkg):
            peer = drv_pkg if rel_name == fg_pkg else fg_pkg
            peer_toml = os.path.join(REPO_ROOT, "packages", peer, "krx.toml")
            if os.path.isfile(peer_toml):
                pm = tomllib.loads(Path(peer_toml).read_text(encoding="utf-8"))
                peer_out = os.path.join(REPO_ROOT, "packages", peer, pm["output"])
                peer_meas = _krx_arena_bytes(peer_out)
                if peer_meas is not None:
                    peer_used, _ = peer_meas
                    comb = arena_used + peer_used
                    coexist_info = {
                        "peer": peer,
                        "combined": comb,
                        "limit": TRANSIENT_ARENA_BYTES,
                        "free": TRANSIENT_ARENA_BYTES - comb,
                    }
                    if comb > TRANSIENT_ARENA_BYTES:
                        raise UnitBuildError(
                            "ARENA_COEXIST", rel_name, m["output"],
                            os.path.relpath(os.path.join(plan.pkg_dir, "krx.toml"), REPO_ROOT),
                            f"coexistence overflow with {peer}: {arena_used:,} + {peer_used:,} = {comb:,} / {TRANSIENT_ARENA_BYTES:,} B (+{comb - TRANSIENT_ARENA_BYTES:,} B over -> would fail with L7 InsufficientRam)",
                        )

    arena_summary = {
        "used": arena_used,
        "limit": arena_limit,
        "free": arena_limit - arena_used,
        "zone": "Zone A" if is_bg else "Zone B",
        "coexist": coexist_info,
    }

    peak_frame = max((u.max_frame for u in unit_results), default=0)
    peak_frame_u = max(unit_results, key=lambda u: u.max_frame, default=None)
    root_call = root_res.call_stack if root_res else 0
    worst_page = max(block_res, key=lambda u: u.call_stack, default=None)
    worst_page_call = worst_page.call_stack if worst_page else 0
    combined_stack = root_call + worst_page_call

    if plan.combined_stack_max > 0 and combined_stack > plan.combined_stack_max:
        over = combined_stack - plan.combined_stack_max
        wp_name = worst_page.name if worst_page else "page"
        chain = f"root={root_call} ({root_res.call_chain if root_res else ''}) + {wp_name}={worst_page_call} ({worst_page.call_chain if worst_page else ''})"
        raise UnitBuildError(
            "STACK_COMBINED", rel_name, wp_name,
            os.path.relpath(os.path.join(plan.pkg_dir, "krx.toml"), REPO_ROOT),
            f"combined stack {combined_stack} / {plan.combined_stack_max} B (+{over} B over: root {root_call} + {wp_name} {worst_page_call})",
            chain,
        )

    pack_fp = _pack_fingerprint(plan, unit_results)
    units_built = sum(1 for u in unit_results if u.status == "built")
    units_cached = len(unit_results) - units_built

    stack_summary = {
        "max_frame": peak_frame,
        "max_frame_unit": peak_frame_u.name if peak_frame_u else "",
        "max_frame_fn": _short_fn(peak_frame_u.max_frame_fn) if peak_frame_u else "",
        "root_call": root_call,
        "worst_page": worst_page.name if worst_page else "",
        "worst_page_call": worst_page_call,
        "combined_call": combined_stack,
        "combined_limit": plan.combined_stack_max,
        "combined_headroom": plan.combined_stack_max - combined_stack,
    }

    if not force and units_built == 0 and os.path.isfile(plan.output) and os.path.isfile(plan.stamp_path):
        try:
            prev = json.loads(Path(plan.stamp_path).read_text(encoding="utf-8"))
            if prev.get("pack_fp") == pack_fp:
                sz = os.path.getsize(plan.output)
                if "media" in prev:
                    plan.media_info.update(prev["media"])
                return {
                    "pkg": rel_name,
                    "output": m["output"],
                    "size": sz,
                    "max_stack": peak_frame,
                    "stack": stack_summary,
                    "arena": arena_summary,
                    "media": plan.media_info,
                    "units_built": 0,
                    "units_cached": units_cached,
                    "units": [u.to_dict() for u in unit_results],
                    "status": "cached",
                    "duration_s": round(sum(u.duration_s for u in unit_results) + (time.monotonic() - t0), 3),
                }
        except Exception:
            pass

    builder = pack_krx.KrxPackageBuilder(m["name"], plan.app_class, plan.profile)
    version = tuple(int(p) for p in m.get("version", "1.0.0").split("."))
    icon = pack_krx.resolve_mask("KRX_ICON", m["icon"]) if "icon" in m else 1
    builder.set_identity(m["name"], m.get("author", "KERN-TEAM"), version, icon)
    flags = 0
    for flag in m.get("lifecycle", []):
        flags |= FLAGS[flag]
    builder.set_lifecycle(TYPES[m.get("type", "app")], flags)
    if "caps" in m:
        builder.caps = pack_krx.resolve_mask("KRX_CAP", m["caps"])
    if m.get("sign", False) or rel_name.startswith("sys/"):
        builder.sign = True

    if plan.profile == pack_krx.PROFILE_P1_PAGED:
        builder.page_size = plan.page_size
        if "cache_blocks" in m:
            builder.cache_blocks = int(m["cache_blocks"])

    if root_res is not None:
        with open(root_res.bin_path, "rb") as f:
            builder.set_payload(f.read())
    else:
        builder.set_payload(b"\x70\x47")  # Thumb `bx lr`: paged images enter through block 0

    for br in block_res:
        builder.add_block_file(br.block_id or 0, br.bin_path)

    if not block_res and plan.profile == pack_krx.PROFILE_P1_PAGED:
        if len(builder.payload) > builder.page_size and not m.get("auto_page", False):
            raise UnitBuildError(
                "SIZE_OVERFLOW", rel_name, root_res.name if root_res else "root",
                os.path.relpath(os.path.join(plan.pkg_dir, "krx.toml"), REPO_ROOT),
                f"paged root {len(builder.payload):,} / {builder.page_size:,} B (+{len(builder.payload) - builder.page_size:,} B over page_size)",
                "set `auto_page = true` for single-crate paging or declare explicit `blocks`",
            )
        builder.auto_page = True

    for action in m.get("action", []):
        raw_scope = action.get("scope", 0)
        action_id = action.get("id", 0)
        a_flags = action.get("flags", action.get("arg", 0))
        hook = action.get("hook")
        if isinstance(raw_scope, str) and raw_scope.strip().upper() == "HOOK":
            scope = 16
        elif raw_scope == 0 and hook is not None:
            scope = 16
        else:
            scope = pack_krx.resolve_mask("KRX_SCOPE", raw_scope)
        if hook is not None:
            action_id = _hook_id(str(hook).strip())
            scope |= 16
        builder.add_action(action_id, scope, action["label"], a_flags)

    def _find_icon(key: str):
        if key in m:
            return m[key]
        for act in m.get("action", []):
            if key in act:
                return act[key]
        return None

    for key, asset_id, w, h in (("icon_8", 1, 8, 8), ("icon_16", 2, 16, 16), ("icon_tray", 3, 5, 5)):
        art = _find_icon(key)
        if art is not None:
            builder.add_icon_ascii(asset_id, w, h, art)

    for asset in m.get("asset", []):
        a_path = os.path.join(plan.pkg_dir, asset["file"])
        with open(a_path, "rb") as af:
            builder.add_raw_asset(
                int(asset["kind"]),
                int(asset.get("width", 0)),
                int(asset.get("height", 0)),
                af.read(),
            )

    for res in m.get("resource", []):
        r_path = os.path.join(plan.pkg_dir, res["file"])
        with open(r_path, "rb") as rf:
            builder.block_files.append((int(res["id"]) & 0xFF, int(res.get("flags", 0)) & 0xFF, rf.read()))

    if "string_table" in m:
        st_in = os.path.join(plan.pkg_dir, m["string_table"])
        records = bytearray()
        count = 0
        with open(st_in, "r", encoding="utf-8") as sf:
            for line_no, raw in enumerate(sf, 1):
                line = raw.strip()
                if not line or line.startswith("#"):
                    continue
                parts = line.split("|")
                for p in parts:
                    if len(p) > 30:
                        raise UnitBuildError(
                            "MEDIA", rel_name, m["string_table"],
                            os.path.relpath(st_in, REPO_ROOT),
                            f"line {line_no} exceeds 30 chars: {p!r}",
                        )
                if count < 8 and len(parts) >= 2:
                    blob = (parts[0] + "\x00" + "\n".join(parts[1:]) + "\x00").encode("ascii")
                else:
                    blob = ("\n".join(parts) + "\x00").encode("ascii")
                if len(blob) > 96:
                    raise UnitBuildError(
                        "MEDIA", rel_name, m["string_table"],
                        os.path.relpath(st_in, REPO_ROOT),
                        f"line {line_no} record #{count} is {len(blob)} / 96 B (+{len(blob) - 96} B over)",
                    )
                records.extend(blob.ljust(128, b"\x00"))
                count += 1
        hdr = struct.pack("<4sHHHHI", b"MSTR", 1, count, 128, 0, 0)
        builder.block_files.append((0xFF, 0, hdr + records))
        plan.media_info["strings_count"] = count
        plan.media_info["strings_bytes"] = len(hdr) + len(records)

    image = builder.build()
    try:
        pack_krx.verify_package(image)
    except ValueError as exc:
        raise UnitBuildError(
            "VERIFY", rel_name, m["output"],
            os.path.relpath(plan.output, REPO_ROOT), str(exc),
        )
    with open(plan.output, "wb") as f:
        f.write(image)
    Path(plan.stamp_path).write_text(
        json.dumps({
            "pack_fp": pack_fp,
            "max_stack": peak_frame,
            "combined_stack": combined_stack,
            "media": plan.media_info,
        }) + "\n",
        encoding="utf-8",
    )

    return {
        "pkg": rel_name,
        "output": m["output"],
        "size": len(image),
        "max_stack": peak_frame,
        "stack": stack_summary,
        "arena": arena_summary,
        "media": plan.media_info,
        "units_built": units_built,
        "units_cached": units_cached,
        "units": [u.to_dict() for u in unit_results],
        "status": "built",
        "duration_s": round(time.monotonic() - t0, 3),
    }


_ERROR_BADGES = {
    "COMPILE": ("BUILD", "\x1b[31m"),
    "UNDEF_SYM": ("LINK", "\x1b[31m"),
    "BAD_RELOC": ("LINK", "\x1b[31m"),
    "GOT": ("LINK", "\x1b[31m"),
    "NO_ENTRY": ("LINK", "\x1b[31m"),
    "SIZE_OVERFLOW": ("SIZE", "\x1b[33m"),
    "STACK_FRAME": ("STACK", "\x1b[33m"),
    "STACK_CALL": ("STACK", "\x1b[33m"),
    "STACK_COMBINED": ("STACK", "\x1b[33m"),
    "MEDIA": ("MEDIA", "\x1b[31m"),
    "MANIFEST": ("PKG", "\x1b[31m"),
    "VERIFY": ("PKG", "\x1b[31m"),
}


def _print_errors(errors: list[UnitBuildError]) -> None:
    cli_ui.section(f"Build Failures ({len(errors)})", stream=sys.stderr)
    labels = [f"{e.pkg} · {e.unit}" for e in errors]
    label_w = max((len(lbl) for lbl in labels), default=0)
    for e, lbl in zip(errors, labels):
        tag, color = _ERROR_BADGES.get(e.kind, ("FAIL", "\x1b[31m"))
        badge = cli_ui._badge(tag, color, sys.stderr)
        loc = cli_ui.gray(e.file, stream=sys.stderr)
        if e.kind == "COMPILE":
            print(f" {badge} {cli_ui.bold(lbl, stream=sys.stderr)}  {loc}", file=sys.stderr)
            if e.detail:
                for ln in e.detail.splitlines()[:40]:
                    print(f"         {cli_ui.gray(ln, stream=sys.stderr)}", file=sys.stderr)
        else:
            pad_lbl = f"{lbl:<{label_w}}"
            print(
                f" {badge} {cli_ui.bold(pad_lbl, stream=sys.stderr)}  {e.message}  {loc}",
                file=sys.stderr,
            )
            if e.detail:
                for ln in e.detail.splitlines()[:12]:
                    print(f"         {cli_ui.gray(ln, stream=sys.stderr)}", file=sys.stderr)


def _fmt_headroom(h: int | None) -> str:
    if h is None:
        return "—"
    s = f"+{h:,} B" if h >= 0 else f"{h:,} B"
    if h < 0:
        return cli_ui.red(s)
    if h <= 32:
        return cli_ui.yellow(s)
    return s


def _print_verbose_package(res: dict[str, Any]) -> None:
    status_tag = cli_ui.green("built") if res["status"] == "built" else cli_ui.gray("cached")
    cli_ui.section(f"{res['pkg']}  [{status_tag}]")
    sz_str = f"{res['size']:,} B"
    cli_ui.kv("Artifact", f"{res['output']} ({cli_ui.bold(sz_str)})")
    cli_ui.kv("Units", f"{res['units_built']} built · {res['units_cached']} cached")
    st = res.get("stack", {})
    if st.get("worst_page") and st.get("combined_limit", 0) > 0:
        print(cli_ui.memory_bar("STACK", int(st["combined_call"]), int(st["combined_limit"])))
        print(
            cli_ui.gray(
                f"  root({st['root_call']} B) + {st['worst_page']}({st['worst_page_call']} B) "
                f"= {st['combined_call']} / {st['combined_limit']} B · peak frame {st['max_frame']} B ({st['max_frame_unit']})"
            )
        )
    elif st.get("max_frame", 0) > 0:
        cli_ui.kv("Stack", f"frame <= {st['max_frame']} B ({st['max_frame_unit']}) · call <= {st['root_call']} B")
    ar = res.get("arena", {})
    if ar.get("limit", 0) > 0:
        co = ar.get("coexist")
        if co:
            print(cli_ui.memory_bar("ARENA", int(co["combined"]), int(co["limit"])))
            print(
                cli_ui.gray(
                    f"  {ar['zone']}({ar['used']:,} B) + {co['peer']}({co['combined'] - ar['used']:,} B) "
                    f"= {co['combined']:,} / {co['limit']:,} B ({co['free']:+,} B free)"
                )
            )
        else:
            print(cli_ui.memory_bar("ARENA", int(ar["used"]), int(ar["limit"])))
    md = res.get("media", {})
    media_parts = []
    if md.get("icons"):
        media_parts.append(f"icons={','.join(md['icons'])}")
    if md.get("assets_count"):
        media_parts.append(f"assets={md['assets_count']} ({md['assets_bytes']:,} B)")
    if md.get("resources_count"):
        media_parts.append(f"res={md['resources_count']} ({md['resources_bytes']:,} B)")
    if md.get("strings_count"):
        media_parts.append(f"strings={md['strings_count']} ({md['strings_bytes']:,} B)")
    if media_parts:
        cli_ui.kv("Media", " · ".join(media_parts))
    units = res.get("units", [])
    if units:
        print()
        cli_ui.table(
            ("Unit", "Role", "Size / Limit", "Headroom", "Frame", "Call Stack", "Status"),
            (
                (
                    u["name"],
                    u["role"] if u["block_id"] is None else f"blk {u['block_id']}",
                    f"{u['size']:,}" if u["limit"] is None else f"{u['size']:,} / {u['limit']:,}",
                    _fmt_headroom(u["headroom"]),
                    f"{u['frame']} B",
                    f"{u['call']} B",
                    cli_ui.green("built") if u["status"] == "built" else cli_ui.gray("cached"),
                )
                for u in units
            ),
            right_align=(2, 3, 4, 5),
        )


def build_package(
    name: str,
    pkg_map: dict[str, str] | None = None,
    *,
    force: bool = False,
    quiet: bool = False,
    jobs: int | None = None,
) -> dict[str, object]:
    """Build a single package with parallel unit compilation across its pages."""
    t0 = time.monotonic()
    if pkg_map is None:
        pkg_map = discover_packages()
    try:
        plan = _prepare_package(name, pkg_map)
        blob_outs = _build_blobs(plan)
    except UnitBuildError as exc:
        _print_errors([exc])
        raise SystemExit(cli_ui.EXIT_ERR)

    for u in plan.units:
        u.blob_outputs = blob_outs

    sdk_info = ensure_rust_sdk_rlibs(force=force) if plan.uses_rust else None
    workers = jobs or (os.cpu_count() or 4)
    unit_results: list[UnitResult] = []
    errors: list[UnitBuildError] = []

    if len(plan.units) > 1 and workers > 1:
        with concurrent.futures.ThreadPoolExecutor(max_workers=min(workers, len(plan.units))) as pool:
            futs = [pool.submit(_compile_unit, u, force=force, sdk_info=sdk_info) for u in plan.units]
            for fut in concurrent.futures.as_completed(futs):
                try:
                    unit_results.append(fut.result())
                except UnitBuildError as exc:
                    errors.append(exc)
    else:
        for u in plan.units:
            try:
                unit_results.append(_compile_unit(u, force=force, sdk_info=sdk_info))
            except UnitBuildError as exc:
                errors.append(exc)

    if errors:
        errors.sort(key=lambda e: (e.pkg, e.unit))
        _print_errors(errors)
        raise SystemExit(cli_ui.EXIT_ERR)

    unit_results.sort(key=lambda u: (0 if u.role == "root" else 1, u.block_id or 0, u.name))
    try:
        res = _finalize_package(plan, unit_results, force=force)
    except UnitBuildError as exc:
        _print_errors([exc])
        raise SystemExit(cli_ui.EXIT_ERR)
    res["duration_s"] = round(time.monotonic() - t0, 3)

    if not quiet:
        _print_verbose_package(res)
    return res


def _expand_targets(raw_names: list[str], pkg_map: dict[str, str]) -> list[str]:
    """Expand 'all' or group names ('core', 'sys', 'usb', 'apps', 'examples') into package IDs."""
    all_ids: list[str] = []
    seen_dirs: set[str] = set()
    for k, pdir in sorted(pkg_map.items()):
        if "/" in k and pdir not in seen_dirs:
            seen_dirs.add(pdir)
            all_ids.append(k)
    if not raw_names or "all" in raw_names:
        return all_ids
    out: list[str] = []
    for n in raw_names:
        if n in PKG_GROUPS:
            for pid in all_ids:
                if pid.startswith(f"{n}/") and pid not in out:
                    out.append(pid)
        elif n not in out:
            out.append(n)
    return out


def _snapshot_pkg_inputs(names: list[str], pkg_map: dict[str, str]) -> dict[str, float]:
    snap: dict[str, float] = {}
    dirs = [SDK, os.path.join(REPO_ROOT, "src", "abi", "src")] + [pkg_map.get(n, os.path.join(ROOT, n)) for n in names]
    for d in dirs:
        if not os.path.isdir(d):
            continue
        for r, _, fns in os.walk(d):
            for fn in fns:
                if fn.endswith((".c", ".h", ".rs", ".s", ".S", ".toml", ".ld", ".txt", ".bin", ".icn", ".fnt", ".lng")):
                    p = os.path.join(r, fn)
                    try:
                        snap[p] = os.path.getmtime(p)
                    except OSError:
                        pass
    return snap


def _build_many(names: list[str], pkg_map: dict[str, str], args: argparse.Namespace) -> int:
    t_all = time.monotonic()
    stages: list[tuple[str, float]] = []
    errors: list[UnitBuildError] = []
    plans: list[PackagePlan] = []

    t_prep = time.monotonic()
    for name in names:
        try:
            plan = _prepare_package(name, pkg_map)
            blob_outs = _build_blobs(plan)
            for u in plan.units:
                u.blob_outputs = blob_outs
            plans.append(plan)
        except UnitBuildError as exc:
            errors.append(exc)
    stages.append(("prep", time.monotonic() - t_prep))

    if not plans and errors:
        if args.json:
            print(json.dumps({"ok": False, "duration_s": round(time.monotonic() - t_all, 3), "errors": [e.to_dict() for e in errors]}, indent=2))
        else:
            _print_errors(errors)
        return cli_ui.EXIT_ERR

    any_rust = any(p.uses_rust for p in plans)
    sdk_info: tuple[str, str, str, str] | None = None
    t_sdk = time.monotonic()
    if any_rust:
        try:
            sdk_info = ensure_rust_sdk_rlibs(force=args.force)
        except subprocess.CalledProcessError as e:
            err = UnitBuildError("COMPILE", "_rust_sdk", "abi/kern_sdk", "sdk/rust", "Rust SDK rlib build failed", (e.stderr or e.stdout or "").strip())
            if args.json:
                print(json.dumps({"ok": False, "duration_s": round(time.monotonic() - t_all, 3), "errors": [err.to_dict()]}, indent=2))
            else:
                _print_errors([err])
            return cli_ui.EXIT_ERR
    stages.append(("sdk", time.monotonic() - t_sdk))

    all_units: list[UnitSpec] = [u for p in plans for u in p.units]
    unit_by_pkg: dict[str, list[UnitResult]] = {p.rel_name: [] for p in plans}
    failed_pkgs: set[str] = set()
    total_units = len(all_units)
    workers = max(1, min(args.jobs, total_units or 1))
    silent = args.json or args.quiet

    if not silent:
        cli_ui.header(
            "Farad KRX Package Builder",
            f"{len(plans)} pkg · {total_units} units · {workers} jobs"
            + (" · force" if args.force else ""),
        )

    # Build ALL units (root + every page across every package) in ONE flat parallel pool!
    t_units = time.monotonic()
    if total_units > 1 and workers > 1:
        done = 0
        with cli_ui.LiveStep("PKG", f"Compiling {total_units} unit(s) across {len(plans)} pkg(s) ({workers} jobs)", quiet=silent) as live:
            with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as pool:
                futs = {
                    pool.submit(_compile_unit, u, force=args.force, sdk_info=sdk_info): u
                    for u in all_units
                }
                for fut in concurrent.futures.as_completed(futs):
                    u = futs[fut]
                    done += 1
                    try:
                        res = fut.result()
                        unit_by_pkg[u.pkg_rel].append(res)
                        live.update(f"{done}/{total_units} · {u.pkg_rel}/{res.name} ({res.status})")
                    except UnitBuildError as exc:
                        errors.append(exc)
                        failed_pkgs.add(exc.pkg)
                        live.update(f"{done}/{total_units} · FAIL {exc.pkg}/{exc.unit}")
            ok_u = total_units - sum(1 for e in errors if e.kind != "MANIFEST")
            live.finish(not errors, f"{ok_u}/{total_units} units ok across {len(plans)} package(s)")
    else:
        for u in all_units:
            try:
                unit_by_pkg[u.pkg_rel].append(_compile_unit(u, force=args.force, sdk_info=sdk_info))
            except UnitBuildError as exc:
                errors.append(exc)
                failed_pkgs.add(exc.pkg)
    stages.append(("units", time.monotonic() - t_units))

    t_pack = time.monotonic()
    results: list[dict[str, Any]] = []
    for p in plans:
        if p.rel_name in failed_pkgs:
            continue
        ures = sorted(unit_by_pkg[p.rel_name], key=lambda u: (0 if u.role == "root" else 1, u.block_id or 0, u.name))
        try:
            results.append(_finalize_package(p, ures, force=args.force))
        except UnitBuildError as exc:
            errors.append(exc)
            failed_pkgs.add(exc.pkg)
    stages.append(("pack", time.monotonic() - t_pack))

    results.sort(key=lambda r: str(r["pkg"]))
    errors.sort(key=lambda e: (e.pkg, e.unit))
    total_s = time.monotonic() - t_all
    total_bytes = sum(int(r["size"]) for r in results)
    built_pkgs = sum(1 for r in results if r["status"] == "built")
    cached_pkgs = len(results) - built_pkgs
    built_units = sum(int(r["units_built"]) for r in results)
    cached_units = sum(int(r["units_cached"]) for r in results)
    peak_stk = max((int(r["max_stack"]) for r in results), default=0)

    if args.json:
        print(json.dumps({
            "ok": not errors,
            "duration_s": round(total_s, 3),
            "jobs": workers,
            "total_bytes": total_bytes,
            "peak_stack": peak_stk,
            "packages_built": built_pkgs,
            "packages_cached": cached_pkgs,
            "units_built": built_units,
            "units_cached": cached_units,
            "packages": results,
            "errors": [e.to_dict() for e in errors],
        }, indent=2))
        return cli_ui.EXIT_ERR if errors else cli_ui.EXIT_OK

    if not args.quiet:
        if args.verbose or len(plans) == 1:
            for r in results:
                _print_verbose_package(r)
        elif results:
            title = "Packages Ready" if not errors else f"Packages Built ({len(results)} ok, {len(failed_pkgs)} failed)"
            cli_ui.section(title)

            def _fmt_stack(r: dict[str, Any]) -> str:
                st = r["stack"]
                comb = f"{st['combined_call']}/{st['combined_limit']}"
                hr = int(st.get("combined_headroom", 0))
                if hr < 0:
                    comb = cli_ui.red(comb)
                elif hr <= 16:
                    comb = cli_ui.yellow(comb)
                return f"<= {int(r['max_stack'])} B / {comb}"

            cli_ui.table(
                ("Package", "Status", "Units", "Size", "Stack (Frame / Comb)", "Media", "Output"),
                (
                    (
                        r["pkg"],
                        cli_ui.green("built") if r["status"] == "built" else cli_ui.gray("cached"),
                        f"{r['units_built']}b/{r['units_cached']}c",
                        f"{int(r['size']):,} B",
                        _fmt_stack(r),
                        _short_media(r["media"]),
                        r["output"],
                    )
                    for r in results
                ),
                right_align=(2, 3),
            )

    if errors:
        _print_errors(errors)
        if not args.quiet:
            print()
            print(cli_ui.timing_strip(stages))
        return cli_ui.EXIT_ERR

    if not args.quiet:
        print()
        print(
            cli_ui.gray(
                f"  {len(results)} pkg ({built_pkgs} built, {cached_pkgs} cached) · "
                f"{built_units + cached_units} units ({built_units} built, {cached_units} cached) · "
                f"{total_bytes:,} B · peak frame <= {peak_stk} B"
            )
        )
        print(cli_ui.timing_strip(stages))
    return cli_ui.EXIT_OK


def _short_media(md: dict[str, Any]) -> str:
    parts = []
    if md.get("icons"):
        parts.append(f"{len(md['icons'])}i")
    if md.get("assets_count"):
        parts.append(f"{md['assets_count']}a")
    if md.get("resources_count"):
        parts.append(f"{md['resources_count']}r")
    if md.get("strings_count"):
        parts.append(f"{md['strings_count']}s")
    return " ".join(parts) if parts else "—"


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        prog="farad pkg",
        description="Build, watch, or list KRX packages from packages/<group>/<name>/krx.toml manifests.",
    )
    ap.add_argument("packages", nargs="*", help="Package or group name(s) (e.g. core, sys, usb, settings, or 'all')")
    ap.add_argument("-l", "--list", action="store_true", help="List all discovered KRX packages")
    ap.add_argument("-f", "--force", action="store_true", help="Force rebuild even when cached inputs are unchanged")
    ap.add_argument("-w", "--watch", action="store_true", help="Watch package & SDK sources and rebuild changed packages on save")
    ap.add_argument("--clean", action="store_true", help="Remove target/packages build cache before building (or exit if no targets)")
    ap.add_argument("-j", "--jobs", type=int, default=(os.cpu_count() or 4), help="Parallel unit workers (default: CPU count)")
    ap.add_argument("-v", "--verbose", action="store_true", help="Print per-unit size, headroom, stack, and media details")
    ap.add_argument("-q", "--quiet", action="store_true", help="Suppress tables on success; print errors only")
    ap.add_argument("--json", action="store_true", help="Output package list or rich build summary as JSON")
    args = ap.parse_args(argv)

    if args.clean:
        if os.path.isdir(BUILD_ROOT):
            shutil.rmtree(BUILD_ROOT, ignore_errors=True)
        cli_ui.ok("Cleaned target/packages cache.")
        if not args.packages and not args.list and not args.watch:
            return cli_ui.EXIT_OK

    pkg_map = discover_packages()
    if args.list:
        seen: set[str] = set()
        rows: list[dict[str, str]] = []
        for k, pdir in sorted(pkg_map.items()):
            if "/" in k and pdir not in seen:
                seen.add(pdir)
                with open(os.path.join(pdir, "krx.toml"), "rb") as f:
                    m = tomllib.load(f)
                rows.append({
                    "id": k,
                    "name": str(m.get("name", k)),
                    "type": str(m.get("type", "app")),
                    "runtime": str(m.get("runtime", m.get("profile", "resident"))),
                    "output": str(m.get("output", "")),
                })
        if args.json:
            print(json.dumps(rows, indent=2))
        else:
            cli_ui.header(f"KRX Packages ({len(rows)})")
            cli_ui.table(
                ("Package", "Name", "Type", "Runtime", "Output"),
                ((r["id"], r["name"], r["type"], r["runtime"], r["output"]) for r in rows),
            )
        return cli_ui.EXIT_OK

    names = _expand_targets(args.packages, pkg_map)
    if args.watch:
        cli_ui.header("KRX Package Watch Mode", f"Watching {len(names)} package(s) + SDK · Ctrl+C to stop")
        prev = _snapshot_pkg_inputs(names, pkg_map)
        _build_many(names, pkg_map, args)
        while True:
            time.sleep(0.4)
            cur = _snapshot_pkg_inputs(names, pkg_map)
            changed = [k for k, v in cur.items() if prev.get(k) != v] + [k for k in prev if k not in cur]
            if changed:
                prev = cur
                rel = ", ".join(os.path.relpath(c, REPO_ROOT) for c in changed[:3])
                cli_ui.header("Package Change Detected", rel)
                _build_many(names, pkg_map, args)
    return _build_many(names, pkg_map, args)


if __name__ == "__main__":
    cli_ui.run_main(main)
