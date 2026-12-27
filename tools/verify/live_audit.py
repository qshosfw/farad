#!/usr/bin/env python3
"""
live_audit.py — Fast (< 0.25s) comprehensive live-bug audit net for Farad (`./farad verify --suite live-audit`).

Catches high-impact embedded firmware, driver, runtime, UI, and package regressions that
compile cleanly but cause live glitches, hangs, races, or bloat on PY32F071 hardware:
  1. Real-time audio IRQ dispatch & `AUDIO_IRQ_LOCK_OPS` exact bitmask alignment with `OP_HANDLERS`.
  2. ISR/exception safety (no blocking delays/FS/WFI in ISRs; lock-free PVD brownout quench).
  3. Zero-heap & `#![no_std]` hygiene (no `alloc`/heap containers or `std::` in firmware/kernel/drivers).
  4. Non-blocking UI & exit-to-home latency (no `delay_ms` in UI/orchestrator/home; no sync hook scan).
  5. Drawing invariants (`fill_rect_dither` 0..=16 range, sliding drawer X-anchor, dirty-mask arms).
  6. Icon geometry, coverage & monochrome pixel density across all `packages/*/*/krx.toml`.
  7. Compiled KRX2 binary header, section table, and `SEC_ASSETS` icon record integrity.
  8. Power, STOP-mode sleep, TX failsafe, and Watchdog feeding invariants.
  9. ABI `OP_HANDLERS` / `OP_TABLE` alignment and null-terminated `prop::options::*` integrity.
 10. Optional compiled ELF check (PendSV/SysTick present, zero accidental heap/float fmt bloat).
"""

from __future__ import annotations

import re
import shutil
import struct
import subprocess
import time
import tomllib
from pathlib import Path

from verify import FAIL, PASS, SuiteResult

REPO_ROOT = Path(__file__).resolve().parent.parent.parent

DITHER_CALL_RE = re.compile(r"fill_rect_dither(?:_i)?\s*\(([^)]+)\)")
KRX2_MAGIC = b"\xC0\xDE\x01\xFE"
RADIO_AUDIO_OP_PREFIXES = ("service::op_sys_prop", "radio::op_rf_", "audio::op_aud", "io::op_io_bus")


def strip_comments_and_tests(text: str) -> str:
    m = re.search(r"#\[cfg\(test\)\]\s*mod\s+", text)
    body = text[: m.start()] if m else text
    return "\n".join(line.split("//", 1)[0] for line in body.splitlines())


def _extract_fn_body(src: str, header_re: str) -> str | None:
    m = re.search(header_re, src)
    if not m:
        return None
    brace = src.find("{", m.end() - 1)
    if brace < 0:
        return None
    depth = 0
    for idx in range(brace, len(src)):
        ch = src[idx]
        if ch == "{":
            depth += 1
        elif ch == "}":
            depth -= 1
            if depth == 0:
                return src[brace + 1 : idx]
    return None


def audit_audio_irq(root: Path = REPO_ROOT) -> list[str]:
    errs: list[str] = []
    main_rs = strip_comments_and_tests((root / "src/firmware/src/main.rs").read_text(encoding="utf-8"))
    services_rs = strip_comments_and_tests((root / "src/firmware/src/services.rs").read_text(encoding="utf-8"))
    syscall_rs = strip_comments_and_tests((root / "src/firmware/src/runtime/syscall.rs").read_text(encoding="utf-8"))
    system_rs = strip_comments_and_tests((root / "src/firmware/src/system.rs").read_text(encoding="utf-8"))

    if "on_systick_audio" not in main_rs:
        errs.append("audio-irq: SysTick in src/firmware/src/main.rs missing on_systick_audio()")
    if "fn PendSV()" not in main_rs or "on_pendsv_audio" not in main_rs:
        errs.append("audio-irq: PendSV handler missing on_pendsv_audio() in src/firmware/src/main.rs")
    if "enable_audio_irq()" not in main_rs:
        errs.append("audio-irq: boot handoff missing services::enable_audio_irq()")
    if "0xC0 << 16" not in services_rs or "0xE000_ED20" not in services_rs:
        errs.append("audio-irq: enable_audio_irq() must set PendSV to lowest priority (0xC0 << 16 in SHPR3)")

    # Verify AUDIO_IRQ_LOCK_OPS bitmask matches exact OP_HANDLERS indices!
    m_handlers = re.search(r"static\s+OP_HANDLERS\s*:[^=]+=\s*\[([\s\S]*?)\];", syscall_rs)
    m_mask = re.search(r"const\s+AUDIO_IRQ_LOCK_OPS\s*:\s*u32\s*=\s*([^;]+);", syscall_rs)
    if not m_handlers or not m_mask:
        errs.append("audio-irq: kern_call missing OP_HANDLERS or AUDIO_IRQ_LOCK_OPS guard")
    else:
        entries = [e.strip() for e in m_handlers.group(1).split(",") if e.strip()]
        expected_bits = {
            i for i, e in enumerate(entries) if any(e.startswith(p) for p in RADIO_AUDIO_OP_PREFIXES)
        }
        actual_bits = {int(b) for b in re.findall(r"1\s*<<\s*(\d+)", m_mask.group(1))}
        if actual_bits != expected_bits:
            errs.append(
                f"audio-irq: AUDIO_IRQ_LOCK_OPS bits {sorted(actual_bits)} != expected radio/audio handler indices {sorted(expected_bits)}"
            )
    if "audio_irq_lock()" not in syscall_rs or "audio_irq_unlock()" not in syscall_rs:
        errs.append("audio-irq: kern_call must pair audio_irq_lock() and audio_irq_unlock()")

    # Ensure system.rs does not re-introduce unguarded ARM main-loop tone polling
    for m in re.finditer(r"tick_tones_on|tick_dac_tone", system_rs):
        ctx = system_rs[max(0, m.start() - 120) : m.start()]
        if 'not(target_arch = "arm")' not in ctx:
            errs.append("audio-irq: system.rs calls tick_tones_on/tick_dac_tone without host/test cfg guard")
            break
    return errs


def audit_isr_safety(root: Path = REPO_ROOT) -> list[str]:
    errs: list[str] = []
    main_rs = strip_comments_and_tests((root / "src/firmware/src/main.rs").read_text(encoding="utf-8"))
    isrs = ("SysTick", "PendSV", "TIM16", "EXTI4_15", "TIM6_LPTIM1_DAC", "PVD", "USART1", "USB")
    banned_in_isr = ("delay_ms(", "wfi(", "kern_fs(", "storage_mut(")
    for name in isrs:
        body = _extract_fn_body(main_rs, rf"fn\s+{name}\s*\(\s*\)")
        if body is None:
            continue
        for tok in banned_in_isr:
            if tok in body:
                errs.append(f"isr-safety: {name}() in main.rs contains forbidden blocking/FS call '{tok}'")
        if name == "PVD":
            if "RADIO_STATE" in body or "kern_hw(" in body:
                errs.append("isr-safety: PVD() must stay lock-free (never touch RADIO_STATE or kern_hw)")
            if "bk4829_fault_quench" not in body or "PVD_TX_QUENCHED" not in body:
                errs.append("isr-safety: PVD() missing bk4829_fault_quench() or PVD_TX_QUENCHED latch")
        if name == "TIM16" and "sr().write_volatile(0)" not in body:
            errs.append("isr-safety: TIM16() must clear SR flags to prevent IRQ storm")
    return errs


def audit_zero_heap_and_nostd(root: Path = REPO_ROOT) -> list[str]:
    errs: list[str] = []
    banned_re = re.compile(r"\b(extern\s+crate\s+alloc|alloc::|std::|Box::new)\b")
    for crate_dir in ("src/abi/src", "src/kernel/src", "src/drivers/src", "src/gfx/src", "src/fs/src", "src/firmware/src"):
        base = root / crate_dir
        if not base.is_dir():
            continue
        for rs in sorted(base.rglob("*.rs")):
            rel_s = str(rs.relative_to(root))
            if rs.name == "tests.rs" or "/tests/" in rel_s or "/bin/" in rel_s:
                continue
            clean = strip_comments_and_tests(rs.read_text(encoding="utf-8", errors="ignore"))
            m = banned_re.search(clean)
            if m:
                errs.append(f"zero-heap: {rel_s} references forbidden '{m.group(1)}'")
    return errs


def audit_ui_nonblocking(root: Path = REPO_ROOT) -> list[str]:
    errs: list[str] = []
    # Interactive UI/event paths must never stall in delay_ms
    no_delay_paths = (
        root / "src/firmware/src/apps",
        root / "src/firmware/src/orchestrator",
        root / "src/firmware/src/system.rs",
        root / "packages/core/home/src",
    )
    delay_call_re = re.compile(r"(?<![A-Za-z0-9_])delay_ms\s*\(")
    for target in no_delay_paths:
        files = [target] if target.is_file() else sorted(target.rglob("*.rs"))
        for rs in files:
            if rs.name == "tests.rs":
                continue
            clean = strip_comments_and_tests(rs.read_text(encoding="utf-8", errors="ignore"))
            if delay_call_re.search(clean):
                errs.append(f"ui-nonblocking: {rs.relative_to(root)} calls blocking delay_ms() in interactive UI path")

    home_main = strip_comments_and_tests(
        (root / "packages/core/home/src/main.rs").read_text(encoding="utf-8")
    )
    m = re.search(r"KRX_OP_START\s*=>\s*\{([\s\S]*?)KRX_OP_EVENT\s*=>", home_main)
    if not m:
        errs.append("home-latency: could not locate KRX_OP_START block in packages/core/home/src/main.rs")
    else:
        start_body = m.group(1)
        if "CMD_SCAN_HOOKS" in start_body or "scan_hooks_step" in start_body:
            errs.append("home-latency: home.pkg KRX_OP_START must not scan home.quick hooks synchronously")
        if "visible_app_lo" not in start_body:
            errs.append("home-latency: home.pkg KRX_OP_START must pre-aim win_start via visible_app_lo() before BLK_SCAN")
    return errs


def audit_drawing_invariants(root: Path = REPO_ROOT) -> list[str]:
    errs: list[str] = []
    for base in (root / "src", root / "packages"):
        if not base.is_dir():
            continue
        for rs in sorted(base.rglob("*.rs")):
            if "/target/" in str(rs):
                continue
            rel = rs.relative_to(root)
            code = strip_comments_and_tests(rs.read_text(encoding="utf-8", errors="ignore"))
            for m in DITHER_CALL_RE.finditer(code):
                args = [a.strip() for a in m.group(1).split(",")]
                if len(args) < 5:
                    continue
                prog = args[-1]
                if "<<" in prog:
                    errs.append(f"draw-dither: {rel}: fill_rect_dither progress uses left-shift '{prog}' (expected 0..=16)")
                elif prog.isdigit() and int(prog) > 16:
                    errs.append(f"draw-dither: {rel}: fill_rect_dither literal progress {prog} > 16")

    # Sliding drawer in home.pkg must anchor widgets to `sx + ...` rather than hardcoded x >= 100
    drawer_path = root / "packages/core/home/src/page_drawer.rs"
    if drawer_path.is_file():
        drawer_code = strip_comments_and_tests(drawer_path.read_text(encoding="utf-8"))
        render_body = _extract_fn_body(drawer_code, r"fn\s+render_drawer\b")
        if render_body:
            for call in re.finditer(r"api\.(?:draw_icon|draw_text|draw_scrollbar)\s*\(\s*(\d+)\s*,", render_body):
                x_val = int(call.group(1))
                if x_val >= 100:
                    errs.append(f"draw-slide: page_drawer.rs hardcodes x={x_val} inside sliding drawer (anchor to sx + offset)")
    return errs


def audit_power_and_wdt(root: Path = REPO_ROOT) -> list[str]:
    errs: list[str] = []
    system_rs = strip_comments_and_tests((root / "src/firmware/src/system.rs").read_text(encoding="utf-8"))
    power_rs = strip_comments_and_tests((root / "src/firmware/src/system/power.rs").read_text(encoding="utf-8"))
    remote_rs = strip_comments_and_tests((root / "src/firmware/src/system/remote.rs").read_text(encoding="utf-8"))

    loop_body = _extract_fn_body(system_rs, r"pub\s+fn\s+run_system_loop\b")
    if not loop_body or "Watchdog::feed()" not in loop_body:
        errs.append("power-wdt: run_system_loop() missing Watchdog::feed()")
    for fn_name in ("handle_deep_sleep_mode", "handle_critical_battery_cutoff"):
        body = _extract_fn_body(power_rs, rf"fn\s+{fn_name}\b")
        if body is not None and "AudioIrqGuard::lock()" not in body:
            errs.append(f"power-wdt: {fn_name}() must acquire AudioIrqGuard::lock() before suspending radio/peripherals")
    failsafe_body = _extract_fn_body(remote_rs, r"fn\s+enforce_tx_failsafe\b")
    if failsafe_body is not None:
        if "stop_tx_now()" not in failsafe_body or "AudioIrqGuard::lock()" not in failsafe_body:
            errs.append("power-wdt: enforce_tx_failsafe() must guard stop_tx_now() with AudioIrqGuard::lock()")
    return errs


def audit_abi_tables(root: Path = REPO_ROOT) -> list[str]:
    errs: list[str] = []
    prop_rs = strip_comments_and_tests((root / "src/abi/src/prop.rs").read_text(encoding="utf-8"))
    for m in re.finditer(r'pub\s+const\s+([A-Z0-9_]+)\s*:\s*&str\s*=\s*"([^"]*)";', prop_rs):
        name, val = m.group(1), m.group(2)
        if not val.endswith("\\0"):
            errs.append(f"abi-prop: prop::options::{name} must end with trailing '\\0'")
        if "\\0\\0" in val:
            errs.append(f"abi-prop: prop::options::{name} contains empty choice ('\\0\\0')")
    return errs


def audit_icons_and_krx(root: Path = REPO_ROOT) -> tuple[list[str], int, int]:
    errs: list[str] = []
    icon_count = 0
    bin_count = 0
    pkgs_root = root / "packages"
    if not pkgs_root.is_dir():
        return errs, 0, 0

    for mf in sorted(pkgs_root.glob("*/*/krx.toml")):
        rel = str(mf.parent.relative_to(pkgs_root))
        m = tomllib.loads(mf.read_text(encoding="utf-8"))
        pkg_type = m.get("type", "app")
        is_example = rel.startswith("examples/")

        def find_icon(k: str) -> str | None:
            if k in m:
                return m[k]
            for act in m.get("action", []):
                if k in act:
                    return act[k]
            return None

        i8 = find_icon("icon_8")
        i16 = find_icon("icon_16")
        if pkg_type == "app" and not is_example and rel not in ("core/home", "core/vfo"):
            if i8 is None:
                errs.append(f"icon-missing: {rel}/krx.toml (app) missing icon_8")
            if i16 is None:
                errs.append(f"icon-missing: {rel}/krx.toml (app) missing icon_16")

        for label, art, exp_w, exp_h, min_pct, max_pct in (
            ("icon_8", i8, 8, 8, 8, 72),
            ("icon_16", i16, 16, 16, 8, 65),
        ):
            if art is None:
                continue
            icon_count += 1
            rows = [r.strip() for r in art.strip().splitlines() if r.strip()]
            if len(rows) != exp_h or any(len(r) != exp_w for r in rows):
                errs.append(f"icon-geom: {rel} {label} is not {exp_w}x{exp_h}")
                continue
            if any(set(r) - set(".#") for r in rows):
                errs.append(f"icon-char: {rel} {label} contains characters outside '.' and '#'")
                continue
            filled = sum(r.count("#") for r in rows)
            pct = (filled * 100) // (exp_w * exp_h)
            if pct < min_pct or pct > max_pct:
                errs.append(
                    f"icon-density: {rel} {label} fill={pct}% outside crisp range {min_pct}%..={max_pct}% (blob/blank risk)"
                )

        out_name = m.get("output")
        if out_name:
            bin_path = mf.parent / out_name
            if bin_path.is_file():
                bin_count += 1
                data = bin_path.read_bytes()
                if len(data) < 24 or data[:4] != KRX2_MAGIC:
                    errs.append(f"krx-bin: {rel}/{out_name} invalid KRX2 format identifier")
                    continue
                ver = data[5]
                sec_cnt, hdr_len = struct.unpack_from("<HH", data, 6)
                if ver == 0 or ver > 5 or hdr_len < 24 or hdr_len >= len(data):
                    errs.append(f"krx-bin: {rel}/{out_name} invalid ver={ver} hdr_len={hdr_len} size={len(data)}")
                    continue
                off = 24
                has_assets = False
                for _ in range(sec_cnt):
                    if off + 4 > hdr_len:
                        errs.append(f"krx-bin: {rel}/{out_name} truncated section table")
                        break
                    sid, slen = struct.unpack_from("<HH", data, off)
                    if slen < 4 or off + slen > hdr_len:
                        errs.append(f"krx-bin: {rel}/{out_name} invalid section 0x{sid:04x} len {slen}")
                        break
                    if sid == 0x0004:
                        has_assets = True
                        a = off + 4
                        aend = off + slen
                        while a + 4 <= aend:
                            kind, _w, _h, alen = data[a], data[a + 1], data[a + 2], data[a + 3]
                            if a + 4 + alen > aend:
                                errs.append(f"krx-bin: {rel}/{out_name} truncated SEC_ASSETS record kind={kind}")
                                break
                            if kind == 1 and alen != 8:
                                errs.append(f"krx-bin: {rel}/{out_name} ASSET_ICON_8 has len {alen} != 8")
                            elif kind == 2 and alen != 32:
                                errs.append(f"krx-bin: {rel}/{out_name} ASSET_ICON_16 has len {alen} != 32")
                            a += 4 + ((alen + 3) & ~3)
                    off += (slen + 3) & ~3
                if (i8 is not None or i16 is not None) and not has_assets:
                    errs.append(f"krx-bin: {rel}/{out_name} missing SEC_ASSETS despite icon_8/icon_16 in krx.toml")

    return errs, icon_count, bin_count


def audit_elf_symbols(root: Path = REPO_ROOT) -> list[str]:
    elf = root / "target/thumbv6m-none-eabi/release/firmware"
    nm = shutil.which("arm-none-eabi-nm") or shutil.which("nm")
    if not elf.is_file() or not nm:
        return []
    r = subprocess.run([nm, "-C", str(elf)], capture_output=True, text=True)
    if r.returncode != 0:
        return []
    syms = r.stdout
    errs: list[str] = []
    for req in (" T SysTick", " T PendSV"):
        if req not in syms:
            errs.append(f"elf-sym: compiled firmware ELF missing required handler '{req.strip()}'")
    for banned in ("core::fmt::float", "alloc::raw_vec", "__rust_alloc"):
        if banned in syms:
            errs.append(f"elf-sym: compiled firmware ELF pulled forbidden bloat symbol '{banned}'")
    return errs


def suite_live_audit(**_opts: object) -> SuiteResult:
    """Fast 10-domain static & binary audit for audio IRQ, ISR safety, zero-heap, draw, icons, KRX2 & power."""
    t0 = time.monotonic()
    failures: list[str] = []
    failures.extend(audit_audio_irq())
    failures.extend(audit_isr_safety())
    failures.extend(audit_zero_heap_and_nostd())
    failures.extend(audit_ui_nonblocking())
    failures.extend(audit_drawing_invariants())
    failures.extend(audit_power_and_wdt())
    failures.extend(audit_abi_tables())
    icon_errs, icon_cnt, bin_cnt = audit_icons_and_krx()
    failures.extend(icon_errs)
    failures.extend(audit_elf_symbols())
    dt = time.monotonic() - t0
    if failures:
        return SuiteResult(
            name="live-audit",
            status=FAIL,
            summary=f"{len(failures)} live-bug invariant violation(s)",
            duration_s=dt,
            details=failures[:12],
            output="\n".join(failures),
        )
    return SuiteResult(
        name="live-audit",
        status=PASS,
        summary=f"10 FW domains, {icon_cnt} icons & {bin_cnt} KRX2 bins verified",
        duration_s=dt,
    )
