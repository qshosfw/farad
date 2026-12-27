#!/usr/bin/env python3
"""
live_audit.py — Fast (< 0.2s) live-bug prevention suite for Farad (`./farad verify --suite live-audit`).

Catches the exact classes of subtle hardware/runtime/UI regressions that compile cleanly
but break live feel on the 128x64 PY32F071 radio:
  1. Audio/beep-lag regressions (SysTick -> PendSV lowest-priority dispatch & syscall locking).
  2. Drawing/visual bugs (`fill_rect_dither` range overflow `<<`/literal > 16, negative-coord misuse).
  3. Icon geometry & visual density checks across all `packages/*/*/krx.toml` (catches blank or
     solid-black-blob 16x16 icons and missing app icons).
  4. Built KRX2 binary header & `SEC_ASSETS` integrity check across all `.pkg`/`.mod`/`.drv`/`.dmn`.
  5. Exit-to-home latency regression guard (`home.pkg` `KRX_OP_START` never scans `home.quick` hooks).
"""

from __future__ import annotations

import os
import re
import struct
import time
import tomllib
from pathlib import Path

from verify import FAIL, PASS, SuiteResult

REPO_ROOT = Path(__file__).resolve().parent.parent.parent

DITHER_CALL_RE = re.compile(r"fill_rect_dither(?:_i)?\s*\(([^)]+)\)")
KRX2_MAGIC = b"\xC0\xDE\x01\xFE"


def _strip_comments(text: str) -> str:
    return "\n".join(line.split("//", 1)[0] for line in text.splitlines())


def _audit_audio_irq() -> list[str]:
    errs: list[str] = []
    main_rs = (REPO_ROOT / "src/firmware/src/main.rs").read_text(encoding="utf-8")
    services_rs = (REPO_ROOT / "src/firmware/src/services.rs").read_text(encoding="utf-8")
    syscall_rs = (REPO_ROOT / "src/firmware/src/runtime/syscall.rs").read_text(encoding="utf-8")

    if "on_systick_audio" not in main_rs:
        errs.append("audio-irq: SysTick in src/firmware/src/main.rs missing on_systick_audio()")
    if "fn PendSV()" not in main_rs or "on_pendsv_audio" not in main_rs:
        errs.append("audio-irq: PendSV handler missing on_pendsv_audio() in src/firmware/src/main.rs")
    if "enable_audio_irq()" not in main_rs:
        errs.append("audio-irq: boot handoff missing services::enable_audio_irq()")
    if "0xC0 << 16" not in services_rs or "0xE000_ED20" not in services_rs:
        errs.append("audio-irq: enable_audio_irq() must set PendSV to lowest priority (0xC0 << 16 in SHPR3)")
    if "AUDIO_IRQ_LOCK_OPS" not in syscall_rs or "audio_irq_lock()" not in syscall_rs:
        errs.append("audio-irq: kern_call missing AUDIO_IRQ_LOCK_OPS guard for radio/audio syscalls")
    return errs


def _audit_drawing_invariants() -> list[str]:
    errs: list[str] = []
    for base in (REPO_ROOT / "src", REPO_ROOT / "packages"):
        for rs in sorted(base.rglob("*.rs")):
            if "/target/" in str(rs):
                continue
            rel = rs.relative_to(REPO_ROOT)
            raw = rs.read_text(encoding="utf-8", errors="ignore")
            # Ignore unit tests inside #[cfg(test)]
            cut = raw.find("#[cfg(test)]")
            code = _strip_comments(raw[:cut] if cut >= 0 else raw)
            for m in DITHER_CALL_RE.finditer(code):
                args = [a.strip() for a in m.group(1).split(",")]
                if len(args) < 5:
                    continue
                prog = args[-1]
                if "<<" in prog:
                    errs.append(f"draw-dither: {rel}: fill_rect_dither progress uses left-shift '{prog}' (expected 0..=16)")
                elif prog.isdigit() and int(prog) > 16:
                    errs.append(f"draw-dither: {rel}: fill_rect_dither literal progress {prog} > 16")
    return errs


def _audit_home_latency() -> list[str]:
    errs: list[str] = []
    home_main = (REPO_ROOT / "packages/core/home/src/main.rs").read_text(encoding="utf-8")
    m = re.search(r"KRX_OP_START\s*=>\s*\{([\s\S]*?)KRX_OP_EVENT\s*=>", home_main)
    if not m:
        return ["home-latency: could not locate KRX_OP_START block in packages/core/home/src/main.rs"]
    start_body = _strip_comments(m.group(1))
    if "CMD_SCAN_HOOKS" in start_body or "scan_hooks_step" in start_body:
        errs.append("home-latency: home.pkg KRX_OP_START must not scan home.quick hooks synchronously")
    if "visible_app_lo" not in start_body:
        errs.append("home-latency: home.pkg KRX_OP_START must pre-aim win_start via visible_app_lo() before BLK_SCAN")
    return errs


def _audit_icons_and_krx() -> tuple[list[str], int, int]:
    errs: list[str] = []
    icon_count = 0
    bin_count = 0
    pkgs_root = REPO_ROOT / "packages"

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

        # Verify compiled KRX2 binary if present on disk
        out_name = m.get("output")
        if out_name:
            bin_path = mf.parent / out_name
            if bin_path.is_file():
                bin_count += 1
                data = bin_path.read_bytes()
                if len(data) < 24 or data[:4] != KRX2_MAGIC:
                    errs.append(f"krx-bin: {rel}/{out_name} invalid KRX2 format identifier")
                    continue
                sec_cnt, hdr_len = struct.unpack_from("<HH", data, 6)
                if hdr_len < 24 or hdr_len > len(data):
                    errs.append(f"krx-bin: {rel}/{out_name} invalid header length {hdr_len} (size {len(data)})")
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
                    off += (slen + 3) & ~3
                if (i8 is not None or i16 is not None) and not has_assets:
                    errs.append(f"krx-bin: {rel}/{out_name} missing SEC_ASSETS despite icon_8/icon_16 in krx.toml")

    return errs, icon_count, bin_count


def suite_live_audit(**_opts: object) -> SuiteResult:
    """Fast static & binary audit for live audio timing, drawing bugs, icons, and KRX latency."""
    t0 = time.monotonic()
    failures: list[str] = []
    failures.extend(_audit_audio_irq())
    failures.extend(_audit_drawing_invariants())
    failures.extend(_audit_home_latency())
    icon_errs, icon_cnt, bin_cnt = _audit_icons_and_krx()
    failures.extend(icon_errs)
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
        summary=f"audio IRQ, dither/draw, home latency, {icon_cnt} icons & {bin_cnt} KRX2 bins verified",
        duration_s=dt,
    )
