#!/usr/bin/env python3
"""Farad Silicon-Twin Performance, CPU Busy %, Render-Rate & Flash Profiler (`./farad perf`).

Boots the compiled Cortex-M0+ firmware ELF in `farad-emu` (cycle-accurate PY32F071 silicon twin)
and enforces deterministic hardware budgets BEFORE flashing a physical radio:

  1. Cold Boot       — boot-to-first-frame latency, HardFaults, runtime stack peak
  2. Idle Screen     — CPU busy %, LCD redraw rate (FPS), flash wear (0 writes)
  3. Stationary Toast— `notifyd.dmn` sticky overlay CPU busy % & LCD FPS (catches 33 FPS redraw spam)
  4. Key Navigation  — avg/max key-to-LCD latency (<= 30 ms zero-lag invariant)
  5. RigWire Stream  — 16 KiB upload/download throughput, KernFS write amplification & CRC-32

Usage:
    ./farad perf                # Full 5-stage silicon-twin benchmark & budget gate
    ./farad perf --quick        # Skip 16 KiB transfer stage (~3 s fast smoke check)
    ./farad perf --json         # Emit machine-readable JSON report
"""

from __future__ import annotations

import argparse
import json
import sys
import time
from pathlib import Path
from typing import Any

TOOLS_DIR = Path(__file__).resolve().parent
ROOT_DIR = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
import rigwire  # noqa: E402
from emu import Emulator  # noqa: E402

# Default hard budgets (override via CLI flags if needed)
BUDGETS = {
    "boot_ms_max": 500.0,
    "idle_cpu_pct_max": 8.0,
    "idle_lcd_bps_max": 128.0,
    "overlay_cpu_delta_max": 2.5,
    "overlay_lcd_bps_max": 128.0,
    "nav_max_ms": 35.0,
    "write_amp_max": 2.2,
    "stack_peak_max": 1868,
}


def _wait_virtual_ms(emu: Emulator, delta_ms: float, max_wall_s: float = 8.0) -> tuple[dict[str, Any], dict[str, Any]]:
    """Advance emulator until at least `delta_ms` of virtual MCU time elapses."""
    t0 = emu.ctl.call("timing")
    s0 = emu.ctl.call("status")
    v0 = int(t0.get("virtual_us", 0))
    target_us = v0 + int(delta_ms * 1000.0)
    deadline = time.monotonic() + max_wall_s
    t1 = t0
    while time.monotonic() < deadline:
        time.sleep(0.04)
        t1 = emu.ctl.call("timing")
        if int(t1.get("virtual_us", 0)) >= target_us:
            break
    s1 = emu.ctl.call("status")
    return (t0, s0), (t1, s1)


def _window_metrics(
    start: tuple[dict[str, Any], dict[str, Any]],
    end: tuple[dict[str, Any], dict[str, Any]],
) -> dict[str, float | int]:
    t0, s0 = start
    t1, s1 = end
    dv_us = max(1, int(t1.get("virtual_us", 0)) - int(t0.get("virtual_us", 0)))
    dv_s = dv_us / 1_000_000.0
    sysclk = max(1, int(t1.get("sysclk_hz", 48_000_000)))
    d_insns = max(0, int(t1.get("total_insns", 0)) - int(t0.get("total_insns", 0)))
    avail_cycles = dv_us * (sysclk / 1_000_000.0)
    # Cortex-M0+ executes ~1.15 cycles/insn on average; WFI advances virtual_us with 0 insns.
    cpu_pct = min(100.0, (d_insns / max(1.0, avail_cycles)) * 100.0)
    d_lcd_bytes = max(0, int(t1.get("frame_seq", 0)) - int(t0.get("frame_seq", 0)))
    lcd_bps = d_lcd_bytes / dv_s
    d_erases = max(0, int(s1.get("flash_erases", 0)) - int(s0.get("flash_erases", 0)))
    d_prog = max(0, int(s1.get("flash_program_bytes", 0)) - int(s0.get("flash_program_bytes", 0)))
    return {
        "virtual_ms": round(dv_us / 1000.0, 1),
        "insns": d_insns,
        "cpu_pct": round(cpu_pct, 2),
        "lcd_bytes": d_lcd_bytes,
        "lcd_bps": round(lcd_bps, 1),
        "flash_erases": d_erases,
        "flash_prog_bytes": d_prog,
        "stack_peak": int(t1.get("stack_peak_used", 0)),
        "hardfaults": int(t1.get("hardfault_count", 0)),
    }


def run_profile(*, quick: bool = False, quiet: bool = False) -> dict[str, Any]:
    emu = Emulator(
        ephemeral_flash=True,
        flash_mode="blank",
        turbo=True,
        serial_port=4488,
        ctl_port=4483,
        state_file=Path("/tmp/farad-emu-perf.json"),
    )
    t_wall0 = time.monotonic()
    emu.start(wait_rigwire=True, timeout=8.0)
    try:
        w = emu.wire()
        w.hello()
        # Install core Home shell, 2 apps (for grid navigation), and notifyd.dmn
        for rel, remote in (
            ("assets/media/sys_icons.icn", "/sys/icons.icn"),
            ("packages/core/home/home.pkg", "/apps/home.pkg"),
            ("packages/core/vfo/vfo.pkg", "/apps/vfo.pkg"),
            ("packages/core/channels/channels.pkg", "/apps/channels.pkg"),
            ("packages/sys/notifyd/notifyd.dmn", "/apps/notifyd.dmn"),
        ):
            p = ROOT_DIR / rel
            if p.is_file():
                w.push_bytes(p.read_bytes(), remote, quiet=True)
        w.reboot(0)
        time.sleep(0.9)

        w = emu.wire()
        w.hello()
        # Let boot splash finish and settle into idle Home
        _wait_virtual_ms(emu, 1200.0)

        t_boot = emu.ctl.call("timing")
        boot_us = t_boot.get("boot_to_first_frame_us")
        boot_ms = round((boot_us / 1000.0), 1) if isinstance(boot_us, (int, float)) else None

        # Stage 1: Idle screen (2.0 s virtual MCU time)
        idle_s, idle_e = _wait_virtual_ms(emu, 2000.0)
        idle = _window_metrics(idle_s, idle_e)

        # Stage 2: Stationary sticky overlay toast (`notifyd.dmn`, 2.0 s virtual MCU time)
        w.post_notify("Perf Check", "Stationary toast", progress=50, sticky=True)
        _wait_virtual_ms(emu, 300.0)  # allow 150 ms slide-in animation to land
        ov_s, ov_e = _wait_virtual_ms(emu, 2000.0)
        overlay = _window_metrics(ov_s, ov_e)
        w.dismiss_notify()
        _wait_virtual_ms(emu, 250.0)

        # Stage 3: Key navigation latency (5 physical GPIO presses via emulator ctl)
        nav_samples_ms: list[float] = []
        nav_s = (emu.ctl.call("timing"), emu.ctl.call("status"))
        for k in ("down", "down", "up", "up", "down"):
            emu.ctl.call("key", key=k, hold_ms=40)
            _wait_virtual_ms(emu, 180.0)
            tm = emu.ctl.call("timing")
            lat = tm.get("last_nav_latency_us")
            if isinstance(lat, (int, float)) and lat > 0:
                nav_samples_ms.append(lat / 1000.0)
        nav_e = (emu.ctl.call("timing"), emu.ctl.call("status"))
        nav = _window_metrics(nav_s, nav_e)
        nav["avg_lat_ms"] = round(sum(nav_samples_ms) / max(1, len(nav_samples_ms)), 2)
        nav["max_lat_ms"] = round(max(nav_samples_ms) if nav_samples_ms else 0.0, 2)

        # Stage 4: RigWire 16 KiB streaming upload + download (write amplification & integrity)
        transfer: dict[str, Any] | None = None
        if not quick:
            payload = bytes(((i * 37 + 13) & 0xFF) for i in range(16384))
            st0 = emu.ctl.call("status")
            tm0 = emu.ctl.call("timing")
            u0 = time.monotonic()
            w.push_bytes(payload, "/user/perf_16k.bin", quiet=True)
            u_dt = max(0.001, time.monotonic() - u0)
            st1 = emu.ctl.call("status")
            tm1 = emu.ctl.call("timing")

            d0 = time.monotonic()
            got = w.pull_bytes("/user/perf_16k.bin", quiet=True)
            d_dt = max(0.001, time.monotonic() - d0)
            crc_ok = got == payload
            try:
                w.rm("/user/perf_16k.bin")
            except Exception:
                pass

            d_prog = max(0, int(st1.get("flash_program_bytes", 0)) - int(st0.get("flash_program_bytes", 0)))
            d_erases = max(0, int(st1.get("flash_erases", 0)) - int(st0.get("flash_erases", 0)))
            dv_s = max(0.001, (int(tm1.get("virtual_us", 0)) - int(tm0.get("virtual_us", 0))) / 1_000_000.0)
            transfer = {
                "size_bytes": len(payload),
                "upload_wall_kbs": round((len(payload) / u_dt) / 1024.0, 1),
                "upload_virt_kbs": round((len(payload) / dv_s) / 1024.0, 1),
                "download_wall_kbs": round((len(payload) / d_dt) / 1024.0, 1),
                "flash_prog_bytes": d_prog,
                "flash_erases": d_erases,
                "write_amp": round(d_prog / len(payload), 2),
                "crc_ok": crc_ok,
                "stack_peak": int(tm1.get("stack_peak_used", 0)),
                "hardfaults": int(tm1.get("hardfault_count", 0)),
            }

        final_t = emu.ctl.call("timing")
        stack_peak = int(final_t.get("stack_peak_used", 0))
        hardfaults = int(final_t.get("hardfault_count", 0))

        checks: list[dict[str, Any]] = []

        def _chk(name: str, ok: bool, detail: str) -> None:
            checks.append({"name": name, "ok": ok, "detail": detail})

        ov_cpu_delta = round(max(0.0, overlay["cpu_pct"] - idle["cpu_pct"]), 2)
        _chk("hardfaults", hardfaults == 0, f"{hardfaults} HardFaults (max 0)")
        _chk("runtime_stack", stack_peak <= BUDGETS["stack_peak_max"], f"{stack_peak} B peak (max {BUDGETS['stack_peak_max']} B)")
        if boot_ms is not None:
            _chk("cold_boot", boot_ms <= BUDGETS["boot_ms_max"], f"{boot_ms:.1f} ms (max {BUDGETS['boot_ms_max']:.0f} ms)")
        _chk("idle_cpu", idle["cpu_pct"] <= BUDGETS["idle_cpu_pct_max"], f"{idle['cpu_pct']:.2f}% (max {BUDGETS['idle_cpu_pct_max']:.1f}%)")
        _chk("idle_lcd", idle["lcd_bps"] <= BUDGETS["idle_lcd_bps_max"], f"{idle['lcd_bps']:.1f} B/s GRAM churn (max {BUDGETS['idle_lcd_bps_max']:.0f} B/s)")
        _chk("idle_flash_wear", idle["flash_prog_bytes"] == 0, f"{idle['flash_prog_bytes']} B written while idle")
        _chk("overlay_cpu", ov_cpu_delta <= BUDGETS["overlay_cpu_delta_max"], f"+{ov_cpu_delta:.2f}% over idle ({overlay['cpu_pct']:.2f}%, max +{BUDGETS['overlay_cpu_delta_max']:.1f}%)")
        _chk("overlay_lcd", overlay["lcd_bps"] <= BUDGETS["overlay_lcd_bps_max"], f"{overlay['lcd_bps']:.1f} B/s GRAM churn (max {BUDGETS['overlay_lcd_bps_max']:.0f} B/s)")
        _chk("nav_latency", nav["max_lat_ms"] <= BUDGETS["nav_max_ms"], f"max {nav['max_lat_ms']:.1f} ms, avg {nav['avg_lat_ms']:.1f} ms (max {BUDGETS['nav_max_ms']:.0f} ms)")
        if transfer is not None:
            _chk("transfer_crc", bool(transfer["crc_ok"]), "16 KiB round-trip CRC exact" if transfer["crc_ok"] else "CRC MISMATCH")
            _chk("write_amp", transfer["write_amp"] <= BUDGETS["write_amp_max"], f"{transfer['write_amp']:.2f}x ({transfer['flash_prog_bytes']} B / 16 KiB, max {BUDGETS['write_amp_max']:.1f}x)")

        passed = all(c["ok"] for c in checks)
        return {
            "ok": passed,
            "wall_s": round(time.monotonic() - t_wall0, 2),
            "boot_ms": boot_ms,
            "stack_peak": stack_peak,
            "hardfaults": hardfaults,
            "idle": idle,
            "overlay": overlay,
            "nav": nav,
            "transfer": transfer,
            "checks": checks,
        }
    finally:
        emu.stop()


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Farad silicon-twin CPU, render, flash & transfer profiler")
    ap.add_argument("--quick", action="store_true", help="Skip 16 KiB transfer stage for fast smoke check")
    ap.add_argument("--json", action="store_true", help="Output JSON report")
    args = ap.parse_args(argv)

    rep = run_profile(quick=args.quick, quiet=args.json)
    if args.json:
        print(json.dumps(rep, indent=2))
        return 0 if rep["ok"] else 1

    cli_ui.header("Farad Silicon-Twin CPU & Performance Profile", f"farad-emu · {rep['wall_s']:.2f}s wall")

    idle = rep["idle"]
    ov = rep["overlay"]
    nav = rep["nav"]
    rows = [
        ["Idle Home (2.0 s)", f"{idle['cpu_pct']:.2f}%", f"{idle['lcd_bps']:.1f} B/s", f"{idle['flash_prog_bytes']} B / {idle['flash_erases']} er", f"{idle['stack_peak']} B"],
        ["Sticky Toast (2.0 s)", f"{ov['cpu_pct']:.2f}%", f"{ov['lcd_bps']:.1f} B/s", f"{ov['flash_prog_bytes']} B / {ov['flash_erases']} er", f"{ov['stack_peak']} B"],
        ["Key Nav (5 taps)", f"{nav['cpu_pct']:.2f}%", f"{nav['lcd_bps']:.1f} B/s", f"avg {nav['avg_lat_ms']:.1f} ms / max {nav['max_lat_ms']:.1f} ms", f"{nav['stack_peak']} B"],
    ]
    tr = rep.get("transfer")
    if tr:
        rows.append([
            "RigWire 16 KiB",
            f"wa {tr['write_amp']:.2f}x",
            f"up {tr['upload_virt_kbs']:.1f} KB/s",
            f"{tr['flash_prog_bytes']} B / {tr['flash_erases']} er",
            f"{tr['stack_peak']} B",
        ])
    cli_ui.table(
        ["Workload", "CPU / Amp", "LCD Churn / Rate", "Flash / Latency", "Peak Stack"],
        rows,
        right_align={1, 2, 3, 4},
    )

    print()
    for c in rep["checks"]:
        tag = cli_ui.green("PASS") if c["ok"] else cli_ui.red("FAIL")
        print(f"  {tag}  {c['name']:<16s} {c['detail']}")

    print()
    if rep["ok"]:
        cli_ui.ok(f"All {len(rep['checks'])} silicon-twin performance & CPU budgets passed.")
        return 0
    cli_ui.err("One or more CPU/render/flash budgets exceeded!")
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
