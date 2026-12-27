#!/usr/bin/env python3
"""Build KRX packages from their `packages/<group>/<name>/krx.toml` manifest.

One compiler invocation, one linker script (`sdk/krx.ld`) and one set of
position-independence guards for every unit of every package.
"""

import argparse
import concurrent.futures
import hashlib
import json
import os
import re
import struct
import subprocess
import sys
import threading
import time
import tomllib
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
import pack_krx  # noqa: E402
import stackcheck  # noqa: E402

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


_RUST_SDK_CACHE: tuple[str, str, str, str] | None = None
_RUST_SDK_LOCK = threading.Lock()


def _hash_paths(paths: list[str]) -> str:
    h = hashlib.sha256()
    for p in sorted(set(paths)):
        if os.path.isfile(p):
            h.update(p.encode("utf-8"))
            h.update(b"\x00")
            with open(p, "rb") as fh:
                while chunk := fh.read(65536):
                    h.update(chunk)
            h.update(b"\x00")
    return h.hexdigest()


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


DEFAULT_STACK_MAX = 288
DEFAULT_CALL_STACK_MAX = 544
DEFAULT_BG_CALL_STACK_MAX = 320
DEFAULT_COMBINED_STACK_MAX = 768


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
    """Compile one flat PIC unit (C or Rust) and enforce the loader's invariants on it."""
    stem = os.path.splitext(os.path.basename(source))[0]
    elf = os.path.join(out_dir, stem + ".elf")
    src_path = os.path.join(src_dir, source)
    if source.endswith(".rs"):
        sdk_out, abi_rlib, sdk_rlib, _sdk_digest = ensure_rust_sdk_rlibs(force=force_sdk)
        ld_script = os.path.join(SDK, "krx.ld")
        run(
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
        )
    else:
        run("arm-none-eabi-gcc", *CFLAGS, "-I", src_dir, f"-Wa,-I{out_dir}", "-o", elf, src_path)
    size = len(objcopy(elf))
    undefs = run("arm-none-eabi-nm", "-u", elf).split()
    reloc_out = run("arm-none-eabi-readelf", "-r", elf)
    in_debug = False
    bad_relocs: list[str] = []
    for ln in reloc_out.splitlines():
        if ln.startswith("Relocation section '"):
            sec = ln.split("'")[1]
            in_debug = sec.startswith(".rel.debug") or sec.startswith(".rela.debug") or sec.startswith(".rel.ARM")
            continue
        if not in_debug and any(t in ln for t in ("R_ARM_ABS", "R_ARM_GOT", "R_ARM_TARGET", "R_ARM_SBREL", "R_ARM_RELATIVE")):
            bad_relocs.append(ln.strip())
    relocs = len(bad_relocs)
    symbols = [line.split() for line in run("arm-none-eabi-nm", elf).splitlines()]
    entry = [s[2] for s in symbols if len(s) == 3 and s[1] in "Tt" and int(s[0], 16) & ~1 == 0]
    got = any(s[2] == "_GLOBAL_OFFSET_TABLE_" for s in symbols if len(s) == 3)
    max_stk, max_stk_fn, call_stk, call_chain = measure_max_stack(elf)
    if not quiet:
        print(f"  {stem}: {size} B (frame <= {max_stk} B, call <= {call_stk} B)")
    if undefs or relocs or got:
        fail(f"{stem}: must have 0 undefined symbols, 0 non-PIC relocations and no GOT (undefs={undefs}, relocs={relocs})")
    if not entry:
        fail(f"{stem}: no function at offset 0; mark the entry `section(\".text.entry\")`")
    if limit is not None and size > limit:
        fail(f"{stem}: {size} B exceeds its {limit} B window")
    if stack_max > 0 and max_stk > stack_max:
        fail(f"{stem}: max stack frame {max_stk} B ({max_stk_fn}) exceeds {stack_max} B ceiling (move buffers to SharedState!)")
    if call_stack_max > 0 and call_stk > call_stack_max:
        fail(
            f"{stem}: call-graph stack {call_stk} B exceeds {call_stack_max} B ceiling "
            f"[{call_chain}] (move locals to SharedState or flatten call chain!)"
        )
    return elf[:-4] + ".bin", max_stk, call_stk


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


def _pkg_fingerprint(pkg_dir: str, m: dict) -> str:
    """Compute a content hash of all package inputs + shared SDK headers for incremental caching."""
    files: list[str] = [
        os.path.join(pkg_dir, "krx.toml"),
        os.path.join(SDK, "krx.ld"),
        os.path.join(SDK, "c", "krx_ops.h"),
        os.path.join(TOOLS_DIR, "pkg.py"),
        os.path.join(TOOLS_DIR, "pack_krx.py"),
    ]
    uses_rust = False
    for root, _, fnames in os.walk(pkg_dir):
        for fn in fnames:
            if fn.endswith((".c", ".h", ".rs", ".s", ".S", ".inc", ".txt", ".bin", ".icn", ".fnt", ".lng")):
                p = os.path.join(root, fn)
                files.append(p)
                if fn.endswith(".rs"):
                    uses_rust = True
    if uses_rust:
        files.extend(_collect_rs_files(os.path.join(REPO_ROOT, "src", "abi", "src")))
        files.extend(_collect_rs_files(os.path.join(SDK, "rust", "src")))
    return _hash_paths(files)


def build_package(
    name: str,
    pkg_map: dict[str, str] | None = None,
    *,
    force: bool = False,
    quiet: bool = False,
) -> dict[str, object]:
    t0 = time.monotonic()
    if pkg_map is None:
        pkg_map = discover_packages()
    pkg_dir = pkg_map.get(name) or os.path.join(ROOT, name)
    manifest_path = os.path.join(pkg_dir, "krx.toml")
    if not os.path.isfile(manifest_path):
        fail(f"unknown package '{name}' (no {manifest_path})")
    with open(manifest_path, "rb") as f:
        m = tomllib.load(f)
    rel_name = os.path.relpath(pkg_dir, ROOT)
    default_src = "src" if os.path.isdir(os.path.join(pkg_dir, "src")) else "."
    src_dir = os.path.join(pkg_dir, m.get("src", default_src))
    out_dir = os.path.join(BUILD_ROOT, rel_name)
    os.makedirs(out_dir, exist_ok=True)
    output = os.path.join(pkg_dir, m["output"])
    stamp_path = os.path.join(out_dir, ".build.stamp")

    fp = _pkg_fingerprint(pkg_dir, m)
    if not force and os.path.isfile(output) and os.path.isfile(stamp_path):
        try:
            prev = json.loads(Path(stamp_path).read_text(encoding="utf-8"))
            if prev.get("fp") == fp:
                sz = os.path.getsize(output)
                if not quiet:
                    print(f"==> {rel_name} (cached · {sz} B)")
                return {
                    "pkg": rel_name,
                    "output": m["output"],
                    "size": sz,
                    "max_stack": int(prev.get("max_stack", 0)),
                    "status": "cached",
                    "duration_s": time.monotonic() - t0,
                }
        except Exception:
            pass

    if not quiet:
        print(f"==> {rel_name}")

    for blob in m.get("blob", []):
        source = os.path.join(pkg_dir, blob["src"])
        elf = os.path.join(out_dir, os.path.splitext(os.path.basename(source))[0] + ".elf")
        run("arm-none-eabi-gcc", *CPU, "-Wl,--build-id=none", f"-Wl,-e,{blob['entry']}", "-Ttext=0",
            f"-Wa,-I{os.path.dirname(source)}", source, "-o", elf)
        size = len(objcopy(elf))
        if not quiet:
            print(f"  {os.path.basename(elf)[:-4]}: {size} B (limit {blob['max']} B)")
        if size > blob["max"]:
            fail(f"{blob['src']}: {size} B exceeds {blob['max']} B")

    runtime_mode = m.get("runtime", m.get("profile", "resident"))
    try:
        app_class, profile = pack_krx.resolve_runtime_mode(runtime_mode)
    except ValueError as exc:
        fail(f"{rel_name}: {exc}")
    builder = pack_krx.KrxPackageBuilder(m["name"], app_class, profile)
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

    page_size = m.get("page_size", m.get("leaf_max", DEFAULT_PAGE_SIZE))
    if profile == pack_krx.PROFILE_P1_PAGED:
        builder.page_size = page_size
        if "cache_blocks" in m:
            builder.cache_blocks = int(m["cache_blocks"])
    pkg_type_name = m.get("type", "app")
    is_bg_pkg = pkg_type_name in ("driver", "service", "daemon")
    stack_max = int(m.get("stack_max", DEFAULT_STACK_MAX))
    call_stack_max = int(
        m.get("call_stack_max", DEFAULT_BG_CALL_STACK_MAX if is_bg_pkg else DEFAULT_CALL_STACK_MAX)
    )
    combined_stack_max = int(
        m.get("combined_stack_max", DEFAULT_BG_CALL_STACK_MAX if is_bg_pkg else DEFAULT_COMBINED_STACK_MAX)
    )
    peak_stack = 0
    root_call_stk = 0
    max_page_call_stk = 0
    worst_page_name = ""
    if "root" in m:
        root_limit = m.get("root_max", None)
        bin_p, stk, root_call_stk = build_unit(
            src_dir, out_dir, m["root"], root_limit, stack_max, call_stack_max,
            force_sdk=force, quiet=quiet,
        )
        peak_stack = max(peak_stack, stk)
        with open(bin_p, "rb") as f:
            builder.set_payload(f.read())
    else:
        builder.set_payload(b"\x70\x47")  # Thumb `bx lr`: paged images enter through block 0
    blocks = m.get("blocks", [])
    if blocks:
        for block_id, source in enumerate(blocks, start=1 if "root" in m else 0):
            bin_p, stk, page_call_stk = build_unit(
                src_dir, out_dir, source, builder.page_size, stack_max, call_stack_max,
                force_sdk=force, quiet=quiet,
            )
            peak_stack = max(peak_stack, stk)
            if page_call_stk > max_page_call_stk:
                max_page_call_stk = page_call_stk
                worst_page_name = os.path.splitext(os.path.basename(source))[0]
            builder.add_block_file(block_id, bin_p)
    combined_stack = root_call_stk + max_page_call_stk
    if blocks and not quiet:
        print(f"  stack total: root({root_call_stk}) + {worst_page_name}({max_page_call_stk}) = {combined_stack} B (limit {combined_stack_max} B)")
    if combined_stack_max > 0 and combined_stack > combined_stack_max:
        fail(
            f"{rel_name}: combined call-graph stack {combined_stack} B "
            f"(root {root_call_stk} B + {worst_page_name or 'page'} {max_page_call_stk} B) "
            f"exceeds {combined_stack_max} B ceiling (move buffers to SharedState!)"
        )
    if not blocks and profile == pack_krx.PROFILE_P1_PAGED:
        if len(builder.payload) > builder.page_size and not m.get("auto_page", False):
            fail(
                f"{rel_name}: paged root ({len(builder.payload)} B) exceeds page_size ({builder.page_size} B); "
                "set `auto_page = true` for single-crate paging or declare explicit `blocks`"
            )
        builder.auto_page = True
        if m.get("auto_page", False) and not quiet:
            step = builder.page_size if builder.page_size in (512, 1024) else 1024
            n_pages = (len(builder.payload) + step - 1) // step
            print(f"  auto_page: {len(builder.payload)} B -> {n_pages} x {step} B demand pages")
    def hook_id(point: str) -> int:
        h = 2166136261
        for b in point.encode("utf-8"):
            h = ((h ^ b) * 16777619) & 0xFFFFFFFF
        folded = (h ^ (h >> 16)) & 0xFFFF
        return 1 if folded == 0 else folded

    for action in m.get("action", []):
        raw_scope = action.get("scope", 0)
        action_id = action.get("id", 0)
        flags = action.get("flags", action.get("arg", 0))
        hook = action.get("hook")
        if isinstance(raw_scope, str) and raw_scope.strip().upper() == "HOOK":
            scope = 16
        elif raw_scope == 0 and hook is not None:
            scope = 16
        else:
            scope = pack_krx.resolve_mask("KRX_SCOPE", raw_scope)
        if hook is not None:
            action_id = hook_id(str(hook).strip())
            scope |= 16
        builder.add_action(action_id, scope, action["label"], flags)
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
        a_path = os.path.join(pkg_dir, asset["file"])
        with open(a_path, "rb") as af:
            builder.add_raw_asset(
                int(asset["kind"]),
                int(asset.get("width", 0)),
                int(asset.get("height", 0)),
                af.read(),
            )

    for res in m.get("resource", []):
        r_path = os.path.join(pkg_dir, res["file"])
        with open(r_path, "rb") as rf:
            builder.block_files.append((int(res["id"]) & 0xFF, int(res.get("flags", 0)) & 0xFF, rf.read()))

    if "string_table" in m:
        st_in = os.path.join(pkg_dir, m["string_table"])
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
                        fail(f"{rel_name}: {m['string_table']}:{line_no} line > 30 chars: {p!r}")
                if count < 8 and len(parts) >= 2:
                    blob = (parts[0] + "\x00" + "\n".join(parts[1:]) + "\x00").encode("ascii")
                else:
                    blob = ("\n".join(parts) + "\x00").encode("ascii")
                if len(blob) > 96:
                    fail(f"{rel_name}: {m['string_table']}:{line_no} record #{count} exceeds 96 B ({len(blob)} B)")
                records.extend(blob.ljust(128, b"\x00"))
                count += 1
        hdr = struct.pack("<4sHHHHI", b"MSTR", 1, count, 128, 0, 0)
        builder.block_files.append((0xFF, 0, hdr + records))

    image = builder.build()
    try:
        pack_krx.verify_package(image)
    except ValueError as exc:
        fail(f"{rel_name}: {exc}")
    with open(output, "wb") as f:
        f.write(image)
    Path(stamp_path).write_text(
        json.dumps({"fp": fp, "max_stack": peak_stack, "combined_stack": combined_stack}) + "\n",
        encoding="utf-8",
    )
    if not quiet:
        print(f"  -> {m['output']} ({len(image)} B)")
    return {
        "pkg": rel_name,
        "output": m["output"],
        "size": len(image),
        "max_stack": peak_stack,
        "status": "built",
        "duration_s": time.monotonic() - t0,
    }


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        prog="farad pkg",
        description="Build or list KRX packages from packages/<group>/<name>/krx.toml manifests.",
    )
    ap.add_argument("packages", nargs="*", help="Package name(s) (e.g. core/settings, dfu, or 'all')")
    ap.add_argument("-l", "--list", action="store_true", help="List all discovered KRX packages")
    ap.add_argument("-f", "--force", action="store_true", help="Force rebuild even when cached inputs are unchanged")
    ap.add_argument("-j", "--jobs", type=int, default=min(os.cpu_count() or 4, 8), help="Parallel build workers (default: CPU count)")
    ap.add_argument("-v", "--verbose", action="store_true", help="Print per-unit compiler details (runs serially)")
    ap.add_argument("--json", action="store_true", help="Output package list or build summary as JSON")
    args = ap.parse_args(argv)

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

    names = [n for n in args.packages if n != "all"]
    if not names:
        seen = set()
        names = []
        for k, pdir in pkg_map.items():
            if "/" in k and pdir not in seen:
                seen.add(pdir)
                names.append(k)

    t_all = time.monotonic()
    results: list[dict[str, object]] = []
    use_parallel = (len(names) > 1) and (args.jobs > 1) and (not args.verbose)

    try:
        if not use_parallel:
            for name in names:
                results.append(build_package(name, pkg_map, force=args.force, quiet=args.json))
        else:
            # Pre-warm Rust SDK rlibs once before fanning out across worker threads
            if any(
                any(fn.endswith(".rs") for _, _, fns in os.walk(pkg_map.get(n, "")) for fn in fns)
                for n in names
            ):
                ensure_rust_sdk_rlibs(force=args.force)

            done = 0
            total = len(names)
            with cli_ui.LiveStep("PKG", f"Building {total} KRX packages ({args.jobs} jobs)", quiet=args.json) as live:
                with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
                    futs = {
                        pool.submit(build_package, n, pkg_map, force=args.force, quiet=True): n
                        for n in names
                    }
                    for fut in concurrent.futures.as_completed(futs):
                        res = fut.result()
                        results.append(res)
                        done += 1
                        live.update(f"{done}/{total} · {res['pkg']} ({res['status']})")
                built_n = sum(1 for r in results if r["status"] == "built")
                cached_n = total - built_n
                live.finish(True, f"{total} packages ready ({built_n} built, {cached_n} cached)")
    except subprocess.CalledProcessError as e:
        sys.stderr.write(e.stderr or "")
        fail(f"`{' '.join(e.cmd[:1])}` failed")

    results.sort(key=lambda r: str(r["pkg"]))
    total_s = time.monotonic() - t_all
    if args.json:
        print(json.dumps({"duration_s": round(total_s, 3), "packages": results}, indent=2))
    elif use_parallel:
        cli_ui.table(
            ("Package", "Status", "Size", "Stack", "Output"),
            (
                (
                    r["pkg"],
                    cli_ui.green("built") if r["status"] == "built" else cli_ui.gray("cached"),
                    f"{int(r['size']):,} B",
                    f"<= {int(r['max_stack'])} B",
                    r["output"],
                )
                for r in results
            ),
            right_align=(2, 3),
        )
    return cli_ui.EXIT_OK


if __name__ == "__main__":
    cli_ui.run_main(main)
