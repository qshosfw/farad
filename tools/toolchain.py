#!/usr/bin/env python3
"""High-speed Rust/LLVM sysroot toolchain & build-cache helpers (`tools/toolchain.py`).

Resolves rustup's bundled `llvm-tools-preview` (`llvm-size`, `llvm-objcopy`,
`llvm-objdump`, `llvm-nm`, `rust-lld`) directly from `rustc --print sysroot`,
eliminating redundant `cargo size` / `cargo objcopy` invocations (saving ~2-3s
per build) and removing hard dependency on `cargo-binutils` or `arm-none-eabi-size`.
"""

from __future__ import annotations

import functools
import os
import shutil
import subprocess
from pathlib import Path
from typing import Sequence

import cli_ui


@functools.lru_cache(maxsize=1)
def host_rust_target() -> str:
    """Return the active host Rust triple from `rustc -vV` (cached)."""
    res = subprocess.run(
        ["rustc", "-vV"],
        capture_output=True,
        text=True,
        env=cli_ui.cargo_env(),
        check=True,
    )
    for line in res.stdout.splitlines():
        if line.startswith("host:"):
            return line.split(":", 1)[1].strip()
    raise RuntimeError("Could not determine host Rust target from `rustc -vV`")


@functools.lru_cache(maxsize=1)
def rust_sysroot_bin_dir() -> Path | None:
    """Locate `<sysroot>/lib/rustlib/<host>/bin` where rustup installs `llvm-tools-preview`."""
    try:
        sysroot = subprocess.check_output(
            ["rustc", "--print", "sysroot"],
            text=True,
            stderr=subprocess.DEVNULL,
            env=cli_ui.cargo_env(),
        ).strip()
        bindir = Path(sysroot) / "lib" / "rustlib" / host_rust_target() / "bin"
        if bindir.is_dir():
            return bindir
    except Exception:
        pass
    return None


def find_llvm_tool(name: str, fallbacks: Sequence[str] = ()) -> str | None:
    """Find an LLVM binutil in rustup's sysroot first, then on PATH / fallbacks."""
    exe = f"{name}.exe" if os.name == "nt" else name
    bindir = rust_sysroot_bin_dir()
    if bindir is not None:
        cand = bindir / exe
        if cand.is_file():
            return str(cand)
    found = shutil.which(name)
    if found:
        return found
    for fb in fallbacks:
        p = shutil.which(fb)
        if p:
            return p
    return None


def build_env(extra: dict[str, str] | None = None, *, enable_sccache: bool = True) -> dict[str, str]:
    """Build an optimized Cargo environment with `~/.cargo/bin` and optional `sccache`."""
    env = cli_ui.cargo_env(extra)
    if enable_sccache and "RUSTC_WRAPPER" not in env and shutil.which("sccache"):
        env["RUSTC_WRAPPER"] = "sccache"
    return env


def measure_elf_sections(elf_path: Path) -> dict[str, int]:
    """Measure ELF section sizes directly via sysroot `llvm-size` (~10ms, zero Cargo overhead)."""
    tool = find_llvm_tool("llvm-size", ("arm-none-eabi-size",))
    if not tool or not elf_path.is_file():
        return {}
    res = subprocess.run(
        [tool, "-A", str(elf_path)],
        capture_output=True,
        text=True,
        env=cli_ui.cargo_env(),
    )
    if res.returncode != 0:
        return {}
    sections: dict[str, int] = {}
    for line in res.stdout.splitlines():
        parts = line.split()
        if len(parts) >= 3 and parts[0].startswith("."):
            try:
                sections[parts[0]] = int(parts[1])
            except ValueError:
                pass
    return sections


def extract_binary(elf_path: Path, out_bin: Path) -> tuple[bool, str]:
    """Extract raw binary directly via sysroot `llvm-objcopy` (~10ms, zero Cargo overhead)."""
    tool = find_llvm_tool("llvm-objcopy", ("arm-none-eabi-objcopy",))
    if not tool:
        return False, "No llvm-objcopy or arm-none-eabi-objcopy found (run: rustup component add llvm-tools-preview)"
    res = subprocess.run(
        [tool, "-O", "binary", str(elf_path), str(out_bin)],
        capture_output=True,
        text=True,
        env=cli_ui.cargo_env(),
    )
    if res.returncode != 0:
        return False, (res.stderr or res.stdout).strip()
    return True, tool


def git_commit_epoch(repo_root: Path) -> int | None:
    """Return UNIX timestamp of HEAD commit for deterministic `SOURCE_DATE_EPOCH` builds."""
    try:
        out = subprocess.check_output(
            ["git", "log", "-1", "--format=%ct"],
            cwd=str(repo_root),
            stderr=subprocess.DEVNULL,
            text=True,
        ).strip()
        return int(out) if out else None
    except Exception:
        return None
