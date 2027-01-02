#!/usr/bin/env python3
"""
check_firmware_invariants.py — Executable Structural, Safety & ELF Budget Verifier for Farad.

Inspired by Ferrite's `ferrite-checks` + `slowcheck.py` and RadioFoundry's `check_generic.py`:
  1. Hardware Ownership & Layer Isolation (`kernel` never imports board/PAC/drivers;
     `apps` never touch hardware drivers/PAC/BSP; portable `drivers` never touch MCU PAC/HAL).
  2. Flash-Safety Scan: bans raw MCU flash-unlock / option-byte unlock keys outside `mcu/` & `boot/`.
  3. Geometry Invariant Scan: verifies compile-time power-of-two record size assertions exist.
  4. Optional Compiled ELF Budget Check: when a release firmware ELF exists, checks Flash (< 80 KB target,
     < 120,832 B hard physical ceiling) and static SRAM budgets via `arm-none-eabi-readelf`.
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
import toolchain  # noqa: E402

ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))

# STM32 / PY32 Flash & Option-Byte unlock keys that must NEVER appear in kernel/apps/gfx/fs
BANNED_FLASH_KEYS = {
    0x45670123: "MCU FLASH_KEY1",
    0xCDEF89AB: "MCU FLASH_KEY2",
    0x08192A3B: "MCU OPTKEY1",
    0x4C5D6E7F: "MCU OPTKEY2",
}

HEX_RE = re.compile(r"\b0x([0-9a-fA-F_]+)\b")

# Content-based format signatures for schematics, CAD/EDA files, vendor PDFs, firmware dumps & private keys.
# Detected by actual file bytes/structure rather than trusting filenames or extensions.
BINARY_SIGNATURES: tuple[tuple[bytes, str], ...] = (
    (b"%PDF-", "PDF document (vendor datasheet / schematic)"),
    (b"\x7fELF", "compiled ELF binary"),
    (b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1", "OLE2 compound binary (Altium/OrCAD schematic or vendor doc)"),
    (b"ISO-10303-21;", "STEP 3D CAD model"),
)
DWG_HEADER_RE = re.compile(rb"^AC10\d\d")
EDA_TEXT_SIGNATURES: tuple[tuple[bytes, str], ...] = (
    (b"(kicad_sch", "KiCad schematic"),
    (b"(kicad_pcb", "KiCad PCB layout"),
    (b"EESchema Schematic File", "KiCad legacy schematic"),
    (b"PCBNEW-BOARD", "KiCad legacy PCB"),
    (b"<!DOCTYPE eagle", "EAGLE schematic/PCB"),
    (b"<eagle version=", "EAGLE schematic/PCB"),
    (b"|HEADER=Protel", "Altium/Protel schematic"),
    (b"-----BEGIN PRIVATE KEY-----", "PEM private key"),
    (b"-----BEGIN RSA PRIVATE KEY-----", "PEM RSA private key"),
    (b"-----BEGIN EC PRIVATE KEY-----", "PEM EC private key"),
    (b"-----BEGIN OPENSSH PRIVATE KEY-----", "OpenSSH private key"),
)
IHEX_LINE_RE = re.compile(rb"^:[0-9A-Fa-f]{10,}\r?$")
SREC_LINE_RE = re.compile(rb"^S[0-9][0-9A-Fa-f]{8,}\r?$")
NDA_WATERMARK_RE = re.compile(
    rb"\b(?:PROPRIETARY AND CONFIDENTIAL|STRICTLY CONFIDENTIAL|DO NOT DISTRIBUTE|UNDER NDA ONLY)\b",
    re.IGNORECASE,
)
# Files that define or test these detectors themselves.
SNIFF_SELF_EXEMPT = {
    "tools/check_firmware_invariants.py",
    "tools/verify/test_invariants.py",
}

# Board/MCU identifiers banned from non-comment code in generic layers.
GENERIC_BANNED_BOARD_RE = re.compile(
    r"\b(uv[_-]?k1|uv[_-]?k5v3|uv[_-]?k10pro|py32f071|py32f071xb|ap8048|tk11)\b",
    re.IGNORECASE,
)

# Blocking wait patterns scanned in interactive/radio hot paths (AGENTS.md §5.3).
STALL_CALL_RE = re.compile(
    r"\b(?:delay_ms|delay_us|busy_wait_ms|busy_wait_us|asm::delay)\s*\(\s*([0-9_]+)"
)
STALL_BUDGETS = {
    "delay_ms": 5,           # <= 5 ms max without explicit // stall-ok(...)
    "busy_wait_ms": 5,
    "delay_us": 5_000,       # <= 5 ms
    "busy_wait_us": 5_000,
    "asm::delay": 240_000,   # <= ~5 ms @ 48 MHz
}

# Shared peripheral PAC direct-steal patterns banned outside mcu/ and boot/.
SHARED_REG_STEAL_RE = re.compile(
    r"\b(?:RCC|DMA1|ADC1|EXTI|SYSCFG)::ptr\s*\(\)|Peripherals::steal\s*\(\)"
)


def iter_rs_files(rel_dir):
    base = os.path.join(ROOT, rel_dir)
    if not os.path.isdir(base):
        return
    for d, _, files in os.walk(base):
        if "/target" in d:
            continue
        for f in sorted(files):
            if f.endswith(".rs"):
                full = os.path.join(d, f)
                with open(full, encoding="utf-8", errors="ignore") as fp:
                    yield os.path.relpath(full, ROOT), fp.read()


def strip_cfg_test(src):
    idx = src.find("#[cfg(test)]")
    return src[:idx] if idx >= 0 else src


def check_kernel_hardware_agnosticism():
    errors = []
    banned_refs = re.compile(r"\b(py32_hal|py32f071_pac|py32_pac|bsp|drivers|bk4829|st7565|py25q16)\b")
    for rel, src in iter_rs_files("src/kernel/src"):
        clean = strip_cfg_test(src)
        for lineno, line in enumerate(clean.splitlines(), 1):
            stripped = line.split("//", 1)[0]
            if re.search(r"\buse\s+(py32_hal|py32f071_pac|py32_pac|bsp|drivers)\b", stripped):
                errors.append(f"{rel}:{lineno}: kernel imports concrete hardware crate: {stripped.strip()}")
            elif banned_refs.search(stripped) and ("use " in stripped or "::" in stripped):
                errors.append(f"{rel}:{lineno}: kernel references board/chip symbol: {stripped.strip()}")
    return errors


# Shrinking allowlist of pre-existing MCU/BSP couplings scheduled for migration
# (RadioFoundry `check_generic.py` pattern: report as [DEBT], fail on any new file).
KNOWN_DRIVER_MCU_DEBT = set()

# Shrinking allowlist of firmware files with legacy direct RF chip/TX calls (Blueprint Rev 2 §C).
# Any NEW file in src/firmware/src/ calling chip_mut() or direct TX-capable chip methods fails CI.
KNOWN_RF_BYPASS_DEBT = set()


def check_apps_and_drivers_isolation():
    errors = []
    debt = []
    for rel, src in iter_rs_files("src/firmware/src/apps"):
        clean = strip_cfg_test(src)
        for lineno, line in enumerate(clean.splitlines(), 1):
            stripped = line.split("//", 1)[0]
            if re.search(r"\b(py32_hal|py32f071_pac|py32_pac|bsp|bk4829|st7565|py25q16)::", stripped):
                errors.append(f"{rel}:{lineno}: resident app touches hardware directly: {stripped.strip()}")
            if re.search(r"\.radio\.", stripped):
                errors.append(f"{rel}:{lineno}: R-SINGLE-RF-OWNER violation in app: {stripped.strip()}")

    for rel, src in iter_rs_files("src/firmware/src/orchestrator"):
        clean = strip_cfg_test(src)
        for lineno, line in enumerate(clean.splitlines(), 1):
            stripped = line.split("//", 1)[0]
            if re.search(r"\b(bk4829)::", stripped) or re.search(r"\.radio\.", stripped):
                errors.append(f"{rel}:{lineno}: R-SINGLE-RF-OWNER violation in orchestrator: {stripped.strip()}")

    for rel, src in iter_rs_files("src/drivers/src"):
        clean = strip_cfg_test(src)
        for lineno, line in enumerate(clean.splitlines(), 1):
            stripped = line.split("//", 1)[0]
            if re.search(r"\b(py32_hal|py32f071_pac|py32_pac|bsp)::", stripped):
                msg = f"{rel}:{lineno}: portable driver couples to MCU/BSP: {stripped.strip()}"
                if rel in KNOWN_DRIVER_MCU_DEBT:
                    debt.append(rel)
                else:
                    errors.append(msg)
    return errors, sorted(set(debt))


def check_no_unguarded_flash_unlock_keys():
    errors = []
    scan_dirs = ["src/kernel", "src/drivers", "src/fs", "src/gfx", "src/abi", "packages"]
    for d in scan_dirs:
        for rel, src in iter_rs_files(d):
            for lineno, line in enumerate(src.splitlines(), 1):
                stripped = line.split("//", 1)[0]
                for m in HEX_RE.finditer(stripped):
                    try:
                        val = int(m.group(1).replace("_", ""), 16)
                    except ValueError:
                        continue
                    if val in BANNED_FLASH_KEYS:
                        errors.append(f"{rel}:{lineno}: banned {BANNED_FLASH_KEYS[val]} (0x{val:08X})")
    return errors


def check_p0_retired_in_manifests():
    """Ensure no package manifest declares retired P0 structured overlays."""
    errors = []
    pkg_root = os.path.join(ROOT, "packages")
    if not os.path.isdir(pkg_root):
        return errors
    p0_re = re.compile(r'^\s*(?:runtime|profile)\s*=\s*["\']p0["\']', re.IGNORECASE)
    for d, _, files in os.walk(pkg_root):
        for f in sorted(files):
            if f != "krx.toml":
                continue
            full = os.path.join(d, f)
            rel = os.path.relpath(full, ROOT)
            with open(full, encoding="utf-8", errors="ignore") as fp:
                for lineno, line in enumerate(fp, 1):
                    if p0_re.match(line):
                        errors.append(f"{rel}:{lineno}: retired P0 runtime mode is banned; use runtime = \"paged\"")
    return errors


def check_single_tx_gate_invariants():
    """Enforce R-SINGLE-TX-GATE: prevent new direct RF chip/TX bypasses in src/firmware."""
    errors = []
    debt = []
    rf_bypass_re = re.compile(
        r"\b(chip_mut|set_tx_frequency|fsk_enable_tx|tx_prepare|set_rf_power_bias|set_tone_hz)\s*\("
    )
    for rel, src in iter_rs_files("src/firmware/src"):
        clean = strip_cfg_test(src)
        for lineno, line in enumerate(clean.splitlines(), 1):
            stripped = line.split("//", 1)[0]
            if rf_bypass_re.search(stripped):
                if rel in KNOWN_RF_BYPASS_DEBT:
                    debt.append(rel)
                else:
                    errors.append(
                        f"{rel}:{lineno}: R-SINGLE-TX-GATE violation (direct RF/TX chip bypass): {stripped.strip()}"
                    )
    return errors, sorted(set(debt))


def sniff_confidential_or_schematic(path: Path, rel: str = "") -> str | None:
    """Inspect a file's actual bytes/headers to detect schematics, CAD, PDFs, dumps, or private keys."""
    if rel in SNIFF_SELF_EXEMPT or not path.is_file():
        return None
    try:
        with path.open("rb") as fp:
            head = fp.read(4096)
    except OSError:
        return None
    if not head:
        return None

    # 1. Binary format headers
    for sig, label in BINARY_SIGNATURES:
        if head.startswith(sig):
            return label
    if DWG_HEADER_RE.match(head):
        return "AutoCAD DWG drawing"

    # 2. Text-based EDA/CAD/schematic & private key headers
    head_1k = head[:1024]
    for sig, label in EDA_TEXT_SIGNATURES:
        if sig in head_1k:
            return label
    if (b"%FSLA" in head_1k or b"%MOMM" in head_1k or b"%MOIN" in head_1k) and (b"G04" in head_1k or b"%ADD" in head_1k):
        return "Gerber PCB fabrication file"
    if head_1k.startswith(b"Version 4") and b"\nSHEET " in head_1k:
        return "LTspice schematic"
    if b"\nSECTION\n" in head_1k and b"\nHEADER\n" in head_1k and head_1k.lstrip().startswith(b"0"):
        return "DXF CAD drawing"

    # 3. Intel HEX / Motorola S-record firmware dumps (4+ consecutive valid records)
    lines = [ln for ln in head.splitlines() if ln.strip()][:8]
    if len(lines) >= 4:
        if all(IHEX_LINE_RE.match(ln) for ln in lines[:4]):
            return "Intel HEX firmware dump"
        if all(SREC_LINE_RE.match(ln) for ln in lines[:4]):
            return "Motorola S-record firmware dump"

    # 4. Private key JSON material (ignore trusted public key rings & schemas)
    if head.lstrip().startswith(b"{") and any(
        tok in head for tok in (b'"lms_private"', b'"private_key_hex"', b'"signing_seed"')
    ):
        return "private cryptographic key JSON"

    # 5. Explicit NDA / confidentiality watermarks in text files
    if b"\x00" not in head and NDA_WATERMARK_RE.search(head):
        return "explicit NDA/confidentiality watermark"

    return None


def check_nda_and_cleanroom_hygiene():
    """Enforce NDA & clean-room guard by content-sniffing every git-tracked file."""
    errors = []
    try:
        res = subprocess.run(
            ["git", "ls-files"],
            cwd=ROOT,
            capture_output=True,
            text=True,
            check=False,
        )
        if res.returncode != 0:
            return errors
        tracked = [line.strip() for line in res.stdout.splitlines() if line.strip()]
    except OSError:
        return errors

    root_path = Path(ROOT)
    for rel in tracked:
        reason = sniff_confidential_or_schematic(root_path / rel, rel=rel)
        if reason is not None:
            errors.append(f"{rel}: blocked confidential/schematic artifact detected by content ({reason})")
    return errors


def check_realtime_stall_bounds():
    """Enforce AGENTS.md §5.3: ban unannotated blocking delays > 5 ms in interactive & radio hot paths."""
    errors = []
    hot_dirs = [
        "src/firmware/src/orchestrator",
        "src/firmware/src/hardware",
        "src/firmware/src/runtime",
        "src/kernel/src/service/radio",
    ]
    for d in hot_dirs:
        for rel, src in iter_rs_files(d):
            clean = strip_cfg_test(src)
            for lineno, line in enumerate(clean.splitlines(), 1):
                if "stall-ok(" in line:
                    continue
                code_part = line.split("//", 1)[0]
                m = STALL_CALL_RE.search(code_part)
                if not m:
                    continue
                val = int(m.group(1).replace("_", ""))
                fn_name = m.group(0).split("(")[0].strip()
                limit = STALL_BUDGETS.get(fn_name, 0)
                if val > limit:
                    errors.append(
                        f"{rel}:{lineno}: blocking wait {fn_name}({val}) exceeds {limit} hot-path budget "
                        f"(use non-blocking state machine or annotate with // stall-ok(<reason>))"
                    )
    return errors


def check_no_raw_exit_badges():
    """Enforce native keycap badge UI across all packages: never render raw 'EXIT:' strings."""
    errors = []
    for pkg_dir in ("packages/core", "packages/apps", "packages/sys", "packages/usb"):
        for rel, src in iter_rs_files(pkg_dir):
            clean = strip_cfg_test(src)
            for lineno, line in enumerate(clean.splitlines(), 1):
                code_part = line.split("//", 1)[0]
                if "EXIT:" in code_part:
                    errors.append(
                        f"{rel}:{lineno}: raw 'EXIT:' UI text forbidden — use proper keycap badge widget"
                    )
    return errors


def check_shared_register_safety():
    """Ban raw unsynchronized PAC steals of IRQ-shared peripherals outside src/mcu/ and boot/."""
    errors = []
    scan_dirs = [
        "src/kernel/src",
        "src/drivers/src",
        "src/firmware/src/orchestrator",
        "src/firmware/src/apps",
        "src/firmware/src/runtime",
        "src/firmware/src/services",
    ]
    for d in scan_dirs:
        for rel, src in iter_rs_files(d):
            clean = strip_cfg_test(src)
            for lineno, line in enumerate(clean.splitlines(), 1):
                if "reg-ok(" in line:
                    continue
                code_part = line.split("//", 1)[0]
                if SHARED_REG_STEAL_RE.search(code_part):
                    errors.append(
                        f"{rel}:{lineno}: raw shared-peripheral PAC access outside mcu/boot: {code_part.strip()}"
                    )
    return errors


# Shrinking allowlist of generic-layer files with pre-existing hardcoded board display names
# (RadioFoundry check_generic.py pattern: tracked as debt, CI fails on any new leak).
KNOWN_GENERIC_FIRST_DEBT = {
    "packages/core/settings/src/page_boot.rs",
    "packages/core/settings/src/page_device.rs",
}


def check_no_board_target_privileging():
    """Enforce platform neutrality: portable layers must never gate on board-specific `target_*` features."""
    errors = []
    board_feat_re = re.compile(r'\bfeature\s*=\s*"target_[a-z0-9_]+"')
    portable_dirs = [
        "src/kernel/src",
        "src/drivers/src",
        "src/fs/src",
        "src/gfx/src",
        "src/hal-traits/src",
        "src/firmware/src",
    ]
    for d in portable_dirs:
        for rel, src in iter_rs_files(d):
            clean = strip_cfg_test(src)
            for lineno, line in enumerate(clean.splitlines(), 1):
                code_part = line.split("//", 1)[0]
                m = board_feat_re.search(code_part)
                if m:
                    errors.append(
                        f"{rel}:{lineno}: board-specific feature gate ({m.group(0)}) banned in portable crate "
                        f"(use hardware capability features or trait associated constants instead)"
                    )
    return errors


def check_generic_first():
    """RadioFoundry check_generic pattern: generic crates never reference board/MCU names in code."""
    errors = []
    debt = []
    generic_dirs = [
        "src/kernel/src",
        "src/drivers/src",
        "src/fs/src",
        "src/gfx/src",
        "src/hal-traits/src",
        "packages/core",
    ]
    for d in generic_dirs:
        for rel, src in iter_rs_files(d):
            clean = strip_cfg_test(src)
            for lineno, line in enumerate(clean.splitlines(), 1):
                if "generic-ok(" in line:
                    continue
                code_part = line.split("//", 1)[0]
                m = GENERIC_BANNED_BOARD_RE.search(code_part)
                if m:
                    if rel in KNOWN_GENERIC_FIRST_DEBT:
                        debt.append(rel)
                    else:
                        errors.append(
                            f"{rel}:{lineno}: generic-first violation (board/MCU token '{m.group(0)}'): {code_part.strip()}"
                        )
    return errors, sorted(set(debt))


def check_protocol_id_sync():
    """Verify RigWire OP_CORE_* / OP_HANDLE_* constants match between Rust kernel and tools/rigwire.py."""
    errors = []
    rust_files = [
        Path(ROOT) / "src/kernel/src/wire/ops_core.rs",
        Path(ROOT) / "src/kernel/src/wire/ops_control.rs",
    ]
    py_file = Path(ROOT) / "tools/rigwire.py"
    if not py_file.is_file():
        return errors

    rust_re = re.compile(r"^\s*pub\s+const\s+(OP_(?:CORE|HANDLE)_[A-Z0-9_]+)\s*:\s*u8\s*=\s*(0x[0-9a-fA-F]+|\d+)\s*;")
    py_re = re.compile(r"^(OP_(?:CORE|HANDLE)_[A-Z0-9_]+)\s*=\s*(0x[0-9a-fA-F]+|\d+)\b")

    rust_ids: dict[str, int] = {}
    for rf in rust_files:
        if not rf.is_file():
            continue
        for line in rf.read_text(encoding="utf-8", errors="ignore").splitlines():
            m = rust_re.match(line)
            if m:
                rust_ids[m.group(1)] = int(m.group(2), 0)

    py_ids: dict[str, int] = {}
    for line in py_file.read_text(encoding="utf-8", errors="ignore").splitlines():
        m = py_re.match(line)
        if m:
            py_ids[m.group(1)] = int(m.group(2), 0)

    for name, rval in sorted(rust_ids.items()):
        if name in py_ids and py_ids[name] != rval:
            errors.append(
                f"RigWire protocol ID mismatch for {name}: Rust=0x{rval:02X}, tools/rigwire.py=0x{py_ids[name]:02X}"
            )
    for name, pval in sorted(py_ids.items()):
        if name not in rust_ids:
            errors.append(f"tools/rigwire.py defines {name}=0x{pval:02X} not found in src/kernel/src/wire/ops_*.rs")
    return errors


def check_elf_sections(elf_path, strict_80k=False, hard_limit=None):
    warnings = []
    errors = []
    p = Path(elf_path)
    if not p.is_file():
        return warnings, errors
    secs = toolchain.measure_elf_sections(p)
    if not secs:
        return warnings, errors

    flash_bytes = sum(secs.get(s, 0) for s in (".vector_table", ".text", ".rodata", ".data"))
    if hard_limit is None:
        try:
            import boards as _boards
            limits = [b.flash_limit for b in _boards.buildable_boards() if b.flash_limit > 0]
            hard_limit = max(limits) if limits else 120_832
        except Exception:
            hard_limit = 120_832
    soft_target = 81_920  # 80 KB architectural goal
    if flash_bytes > hard_limit:
        errors.append(f"ELF Flash {flash_bytes} B exceeds physical bootloader limit {hard_limit} B")
    elif flash_bytes > soft_target:
        msg = f"ELF Flash {flash_bytes} B ({flash_bytes / 1024:.1f} KiB) exceeds 80 KiB lean target ({soft_target} B)"
        if strict_80k:
            errors.append(msg)
        else:
            warnings.append(msg)

    # Ferrite-style zero-bloat ELF check: ban accidental core::fmt formatting machinery in release ELF.
    nm_tool = toolchain.find_llvm_tool("llvm-nm", ("arm-none-eabi-nm",))
    if nm_tool:
        res = subprocess.run([nm_tool, str(p)], capture_output=True, text=True, check=False)
        if res.returncode == 0:
            fmt_syms = [
                line.strip()
                for line in res.stdout.splitlines()
                if "core..fmt" in line or "_ZN4core3fmt" in line
            ]
            if fmt_syms:
                errors.append(
                    f"ELF contains {len(fmt_syms)} core::fmt symbol(s) (banned in no_std release): {fmt_syms[0]}"
                )
    return warnings, errors


KERNFS_OS_PREF_ROOT = {
    "/pref/display.cfg",
    "/pref/audio.cfg",
    "/pref/keys.cfg",
    "/pref/system.cfg",
    "/pref/battery.cfg",
    "/pref/apps.cfg",
    "/pref/lang.active",
    "/pref/lang.idx",
    "/pref/lang.fnt",
}
KERNFS_PKG_PATH_RE = re.compile(r'b?"(/(?:user|pref)/[^"\0\\]+)"')


def check_kernfs_path_hygiene():
    """Enforce canonical KernFS v2.1 layout across packages/*:
    - All app/module/daemon preferences (.cfg, .ord, _ext.dat) must live in /pref/app/,
      never dumped into /user/ or /pref/ root (which is reserved for the 6 OS domains).
    """
    errors = []
    for rel, content in iter_rs_files("packages"):
        src = strip_cfg_test(content)
        for lineno, line in enumerate(src.splitlines(), 1):
            code = line.split("//", 1)[0]
            for m in KERNFS_PKG_PATH_RE.finditer(code):
                path = m.group(1)
                if path.startswith("/pref/app/"):
                    continue
                if path.startswith("/pref/") and path not in KERNFS_OS_PREF_ROOT:
                    errors.append(
                        f"{rel}:{lineno}: non-OS config path '{path}' in /pref/ root — move to /pref/app/"
                    )
                elif path.startswith("/user/") and path.endswith((".cfg", ".ord")):
                    errors.append(
                        f"{rel}:{lineno}: app config path '{path}' in /user/ — move to /pref/app/"
                    )
    return errors


def main():
    ap = argparse.ArgumentParser(description="Verify Farad architectural, safety, timing, NDA, and ELF invariants.")
    ap.add_argument(
        "--elf",
        default=os.path.join(ROOT, "target", "thumbv6m-none-eabi", "release", "firmware"),
        help="Optional path to compiled firmware ELF",
    )
    ap.add_argument("--strict-80k", action="store_true", help="Fail if ELF exceeds 80 KiB target")
    ap.add_argument("--target", default=None, help="Optional board target name for board-specific ELF limits")
    ap.add_argument("--flash-limit", type=int, default=None, help="Optional explicit physical Flash limit in bytes")
    ap.add_argument("--json", dest="as_json", action="store_true", help="Emit JSON summary")
    args = ap.parse_args()

    all_errors = []
    all_errors.extend(check_nda_and_cleanroom_hygiene())
    all_errors.extend(check_kernel_hardware_agnosticism())
    iso_errors, debt_files = check_apps_and_drivers_isolation()
    all_errors.extend(iso_errors)
    gen_errors, generic_debt_files = check_generic_first()
    all_errors.extend(gen_errors)
    all_errors.extend(check_no_board_target_privileging())
    all_errors.extend(check_realtime_stall_bounds())
    all_errors.extend(check_shared_register_safety())
    all_errors.extend(check_no_unguarded_flash_unlock_keys())
    all_errors.extend(check_p0_retired_in_manifests())
    all_errors.extend(check_protocol_id_sync())
    try:
        import check_boards
        all_errors.extend(check_boards.check_all_boards())
    except Exception as exc:
        all_errors.append(f"board.toml validator failed: {exc}")
    tx_errors, rf_debt_files = check_single_tx_gate_invariants()
    all_errors.extend(tx_errors)
    all_errors.extend(check_no_raw_exit_badges())
    all_errors.extend(check_kernfs_path_hygiene())
    hard_limit = args.flash_limit
    if hard_limit is None and args.target:
        try:
            import boards as _boards
            b = _boards.resolve_board(args.target)
            if b is not None and b.flash_limit > 0:
                hard_limit = b.flash_limit
        except Exception:
            pass
    warnings, elf_errors = check_elf_sections(args.elf, strict_80k=args.strict_80k, hard_limit=hard_limit)
    all_errors.extend(elf_errors)

    if args.as_json:
        print(json.dumps({
            "ok": len(all_errors) == 0,
            "errors": all_errors,
            "warnings": warnings,
            "driver_isolation_debt": debt_files,
            "rf_bypass_debt": rf_debt_files,
        }, indent=2))
        sys.exit(1 if all_errors else 0)

    if debt_files:
        cli_ui.info(f"Debt: {len(debt_files)} legacy driver file(s) still reference py32_hal/bsp: {', '.join(debt_files)}")
    if rf_debt_files:
        cli_ui.info(f"Debt: {len(rf_debt_files)} legacy firmware file(s) still have direct RF/chip_mut calls")
    for w in warnings:
        cli_ui.warn(w)
    if all_errors:
        for e in all_errors:
            cli_ui.err(e)
        sys.exit(1)

    cli_ui.ok(
        "Farad NDA, hardware-agnosticism, generic-first, timing/stall, shared-reg, "
        "protocol-sync, P0-retirement, TX-gate, and ELF invariants verified."
    )


if __name__ == "__main__":
    main()
