#!/usr/bin/env python3
"""Farad Silicon-Twin Performance, CPU Busy %, Render-Rate, RF, App-Switch & Flash Profiler (`./farad perf`).

Boots the compiled Cortex-M0+ firmware ELF in `farad-emu` (cycle-accurate PY32F071 silicon twin)
and runs an 8-stage hardware-in-the-loop benchmark & regression gate BEFORE flashing a radio:

  1. Cold Boot          — boot-to-first-frame latency, HardFaults, runtime stack peak
  2. Idle Home          — CPU busy %, WFI sleep %, LCD GRAM churn (B/s), 0 flash wear
  3. Sticky Toast       — `notifyd.dmn` stationary overlay CPU delta & LCD churn (catches redraw spam)
  4. Key Navigation     — avg/max key-to-LCD latency (<= 30 ms zero-lag invariant)
  5. VFO Idle + RF RX   — 51 KiB P1-paged VFO idle CPU % & live RF carrier S-meter CPU %
  6. App Switch Stability— Home <-> VFO <-> Channels lifecycle transitions, peak stack & 0 HardFaults
  7. Fragmented Stream  — 32 KiB upload under sticky toast + overwrite GC flatness, write-amp & CRC-32
  8. Wire RPC Burst     — 24-op RigWire ping/telemetry burst P50/P99 RTT & zero-drop recovery

Usage:
    ./farad perf                   # Full 8-stage silicon-twin benchmark & budget gate
    ./farad perf --quick           # Fast 4-stage smoke check (boot, idle, toast, nav)
    ./farad perf --save-baseline   # Save metrics to target/perf_baseline.json for delta tracking
    ./farad perf --json            # Emit machine-readable JSON report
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
import diag_fault  # noqa: E402
import rigwire  # noqa: E402
from emu import Emulator  # noqa: E402

DOCK_SRC = ROOT_DIR / "dock" / "src"
if DOCK_SRC.is_dir() and str(DOCK_SRC) not in sys.path:
    sys.path.insert(0, str(DOCK_SRC))

BASELINE_PATH = ROOT_DIR / "target" / "perf_baseline.json"

# Hard engineering budgets — never relax to hide firmware regressions.
BUDGETS = {
    "boot_ms_max": 500.0,
    "idle_cpu_pct_max": 8.0,
    "idle_lcd_bps_max": 128.0,
    "overlay_cpu_delta_max": 2.5,
    "overlay_lcd_bps_max": 128.0,
    "nav_max_ms": 30.0,
    "vfo_idle_cpu_pct_max": 12.0,
    "vfo_rf_cpu_pct_max": 18.0,
    "write_amp_max": 2.2,
    "gc_flatness_min": 0.45,
    "rpc_p99_ms_max": 25.0,
    "stack_peak_max": 1868,
}


def _wait_virtual_ms(
    emu: Emulator, delta_ms: float, max_wall_s: float = 10.0
) -> tuple[dict[str, Any], dict[str, Any]]:
    """Advance emulator until at least `delta_ms` of virtual MCU time elapses."""
    t0 = emu.ctl.call("timing")
    s0 = emu.ctl.call("status")
    v0 = int(t0.get("virtual_us", 0))
    target_us = v0 + int(delta_ms * 1000.0)
    deadline = time.monotonic() + max_wall_s
    t1 = t0
    while time.monotonic() < deadline:
        time.sleep(0.03)
        t1 = emu.ctl.call("timing")
        if int(t1.get("virtual_us", 0)) >= target_us:
            break
    s1 = emu.ctl.call("status")
    return (t0, s0), (t1, s1)


def _lcd_page_diff(fb0: bytes, fb1: bytes) -> list[int]:
    """Return ST7565 page indices (0..7) whose pixels changed between `fb0` and `fb1`."""
    return [p for p in range(8) if fb0[p * 128 : (p + 1) * 128] != fb1[p * 128 : (p + 1) * 128]]


def _selected_tile_3x2(fb: bytes) -> int:
    """Identify which 3x2 grid tile (0..5) holds the inverted selection capsule on the ST7565 LCD."""
    best_idx, best_lit = -1, -1
    for idx in range(6):
        col, row = idx % 3, idx // 3
        x0, y0 = 2 + col * 42, 9 + row * 27
        lit = 0
        for y in range(y0, y0 + 25):
            page, bit, row_off = y >> 3, 1 << (y & 7), (y >> 3) * 128
            for x in range(x0, x0 + 40):
                if fb[row_off + x] & bit:
                    lit += 1
        if lit > best_lit:
            best_lit, best_idx = lit, idx
    return best_idx


def _window_metrics(
    start: tuple[dict[str, Any], dict[str, Any]],
    end: tuple[dict[str, Any], dict[str, Any]],
    diff_pages: list[int] | None = None,
) -> dict[str, Any]:
    t0, s0 = start
    t1, s1 = end
    dv_us = max(1, int(t1.get("virtual_us", 0)) - int(t0.get("virtual_us", 0)))
    dv_s = dv_us / 1_000_000.0
    sysclk = max(1, int(t1.get("sysclk_hz", 48_000_000)))
    d_insns = max(0, int(t1.get("total_insns", 0)) - int(t0.get("total_insns", 0)))
    avail_cycles = dv_us * (sysclk / 1_000_000.0)
    cpu_pct = min(100.0, (d_insns / max(1.0, avail_cycles)) * 100.0)
    d_lcd_bytes = max(0, int(t1.get("frame_seq", 0)) - int(t0.get("frame_seq", 0)))
    lcd_bps = d_lcd_bytes / dv_s
    d_erases = max(0, int(s1.get("flash_erases", 0)) - int(s0.get("flash_erases", 0)))
    d_prog = max(0, int(s1.get("flash_program_bytes", 0)) - int(s0.get("flash_program_bytes", 0)))
    return {
        "virtual_ms": round(dv_us / 1000.0, 1),
        "insns": d_insns,
        "cpu_pct": round(cpu_pct, 2),
        "wfi_pct": round(max(0.0, 100.0 - cpu_pct), 2),
        "lcd_bytes": d_lcd_bytes,
        "lcd_bps": round(lcd_bps, 1),
        "flash_erases": d_erases,
        "flash_prog_bytes": d_prog,
        "stack_peak": int(t1.get("stack_peak_used", 0)),
        "hardfaults": int(t1.get("hardfault_count", 0)),
        "diff_pages": diff_pages or [],
    }


def _launch_app(w: rigwire.RigWireClient, emu: Emulator, path: str) -> None:
    """Launch a `.pkg` app over RigWire and wait for it to settle."""
    try:
        w.launch_app(path)
    except Exception:
        # Fallback: DOMAIN_APP invoke if launch_app helper isn't present
        w.handle_invoke(rigwire.DOMAIN_APP, 0, rigwire.FACET_APP_LIFECYCLE, 1, path.encode("utf-8"))
    _wait_virtual_ms(emu, 350.0)


def _stream_with_buckets(
    w: rigwire.RigWireClient, emu: Emulator, payload: bytes, remote_path: str
) -> dict[str, Any]:
    """Upload `payload` measuring first-quarter vs last-quarter speed flatness & flash write amp."""
    st0 = emu.ctl.call("status")
    tm0 = emu.ctl.call("timing")
    bucket_speeds: list[float] = []
    b_start_v = [int(tm0.get("virtual_us", 0))]
    b_start_bytes = [0]

    def _on_prog(sent: int, total: int, _spd: float) -> None:
        if sent - b_start_bytes[0] >= 8192 or sent == total:
            tm = emu.ctl.call("timing")
            v_now = int(tm.get("virtual_us", 0))
            dv_s = max(0.001, (v_now - b_start_v[0]) / 1_000_000.0)
            db = sent - b_start_bytes[0]
            if db > 0:
                bucket_speeds.append((db / dv_s) / 1024.0)
            b_start_v[0] = v_now
            b_start_bytes[0] = sent

    u0 = time.monotonic()
    w.push_bytes(payload, remote_path, progress_cb=_on_prog, quiet=True)
    u_dt = max(0.001, time.monotonic() - u0)
    st1 = emu.ctl.call("status")
    tm1 = emu.ctl.call("timing")

    d0 = time.monotonic()
    got = w.pull_bytes(remote_path, quiet=True)
    d_dt = max(0.001, time.monotonic() - d0)

    d_prog = max(0, int(st1.get("flash_program_bytes", 0)) - int(st0.get("flash_program_bytes", 0)))
    d_erases = max(0, int(st1.get("flash_erases", 0)) - int(st0.get("flash_erases", 0)))
    dv_s = max(0.001, (int(tm1.get("virtual_us", 0)) - int(tm0.get("virtual_us", 0))) / 1_000_000.0)
    flatness = 1.0
    if len(bucket_speeds) >= 2 and bucket_speeds[0] > 0.1:
        flatness = min(bucket_speeds[-1] / bucket_speeds[0], 2.0)
    return {
        "size_bytes": len(payload),
        "upload_wall_kbs": round((len(payload) / u_dt) / 1024.0, 1),
        "upload_virt_kbs": round((len(payload) / dv_s) / 1024.0, 1),
        "download_wall_kbs": round((len(payload) / d_dt) / 1024.0, 1),
        "bucket_kbs": [round(x, 1) for x in bucket_speeds],
        "flatness": round(flatness, 2),
        "flash_prog_bytes": d_prog,
        "flash_erases": d_erases,
        "write_amp": round(d_prog / len(payload), 2),
        "crc_ok": got == payload,
        "stack_peak": int(tm1.get("stack_peak_used", 0)),
        "hardfaults": int(tm1.get("hardfault_count", 0)),
    }


def run_profile(*, quick: bool = False) -> dict[str, Any]:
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
        for rel, remote in (
            ("assets/media/sys_icons.icn", "/sys/icons.icn"),
            ("packages/core/home/home.pkg", "/apps/home.pkg"),
            ("packages/core/vfo/vfo.pkg", "/apps/vfo.pkg"),
            ("packages/core/channels/channels.pkg", "/apps/channels.pkg"),
            ("packages/core/settings/settings.pkg", "/apps/settings.pkg"),
            ("packages/sys/notifyd/notifyd.dmn", "/apps/notifyd.dmn"),
            ("packages/sys/modald/modald.dmn", "/apps/modald.dmn"),
            ("packages/sys/swap/swap.dmn", "/apps/swap.dmn"),
        ):
            p = ROOT_DIR / rel
            if p.is_file():
                w.push_bytes(p.read_bytes(), remote, quiet=True)
        w.reboot(0)
        time.sleep(0.9)

        w = emu.wire()
        w.hello()
        _wait_virtual_ms(emu, 1200.0)

        t_boot = emu.ctl.call("timing")
        boot_us = t_boot.get("boot_to_first_frame_us")
        boot_ms = round((boot_us / 1000.0), 1) if isinstance(boot_us, (int, float)) else None

        # Stage 1: Idle Home (2.0 s virtual MCU time) + page diff tracking
        fb_idle0 = emu.framebuffer(direct=True)
        idle_s, idle_e = _wait_virtual_ms(emu, 2000.0)
        fb_idle1 = emu.framebuffer(direct=True)
        idle = _window_metrics(idle_s, idle_e, _lcd_page_diff(fb_idle0, fb_idle1))

        # Stage 2: Stationary sticky overlay toast (`notifyd.dmn`, 2.0 s virtual MCU time)
        w.post_notify("Perf Check", "Stationary toast", progress=50, sticky=True)
        _wait_virtual_ms(emu, 300.0)
        fb_ov0 = emu.framebuffer(direct=True)
        ov_s, ov_e = _wait_virtual_ms(emu, 2000.0)
        fb_ov1 = emu.framebuffer(direct=True)
        overlay = _window_metrics(ov_s, ov_e, _lcd_page_diff(fb_ov0, fb_ov1))
        w.dismiss_notify()
        _wait_virtual_ms(emu, 250.0)

        # Stage 3: Key navigation latency (5 physical GPIO taps) + anti-runaway vaccine
        nav_samples_ms: list[float] = []
        nav_s = (emu.ctl.call("timing"), emu.ctl.call("status"))
        for k in ("down", "down", "up", "up", "down"):
            emu.ctl.call("key", key=k, hold_ms=40)
            _wait_virtual_ms(emu, 180.0)
            tm = emu.ctl.call("timing")
            lat = tm.get("last_nav_latency_us")
            if isinstance(lat, (int, float)) and lat > 0:
                nav_samples_ms.append(lat / 1000.0)
        tile_after_tap = _selected_tile_3x2(emu.framebuffer(direct=True))
        _wait_virtual_ms(emu, 600.0)
        tile_after_idle = _selected_tile_3x2(emu.framebuffer(direct=True))
        # Orphan PRESS (no RELEASE) must advance once and never runaway-repeat
        w.inject_key(rigwire.KEY_CODES["down"], rigwire.KEY_STATES["press"])
        _wait_virtual_ms(emu, 160.0)
        tile_orphan0 = _selected_tile_3x2(emu.framebuffer(direct=True))
        _wait_virtual_ms(emu, 600.0)
        tile_orphan1 = _selected_tile_3x2(emu.framebuffer(direct=True))
        # Return to tile 1 so Stage 4's 'up' lands on tile 0 (VFO)
        w.inject_key(rigwire.KEY_CODES["up"], rigwire.KEY_STATES["press"])
        w.inject_key(rigwire.KEY_CODES["up"], rigwire.KEY_STATES["release"])
        _wait_virtual_ms(emu, 150.0)
        nav_e = (emu.ctl.call("timing"), emu.ctl.call("status"))
        nav = _window_metrics(nav_s, nav_e)
        nav["avg_lat_ms"] = round(sum(nav_samples_ms) / max(1, len(nav_samples_ms)), 2)
        nav["max_lat_ms"] = round(max(nav_samples_ms) if nav_samples_ms else 0.0, 2)
        nav["anti_runaway_ok"] = (tile_after_tap == tile_after_idle) and (tile_orphan0 == tile_orphan1)

        vfo_idle: dict[str, Any] | None = None
        vfo_rf: dict[str, Any] | None = None
        app_switch: dict[str, Any] | None = None
        dock_live_update: dict[str, Any] | None = None
        transfer: dict[str, Any] | None = None
        rpc_burst: dict[str, Any] | None = None

        if not quick:
            # Stage 4: VFO App (51 KiB P1-paged) Idle (quiet RF) + Active Steady RF Carrier RX
            # Clear built-in emulator demo RF stations (e.g. 433.500 MHz) so VFO Idle is truly quiet.
            try:
                emu.ctl.call("rf_station_clear")
            except Exception:
                pass
            emu.set_rf_signal(-120, carrier=False)
            # Open VFO (tile 0 on Home -> press 'up' back to tile 0, then 'menu')
            emu.ctl.call("key", key="up", hold_ms=40)
            _wait_virtual_ms(emu, 150.0)
            emu.ctl.call("key", key="menu", hold_ms=40)
            _wait_virtual_ms(emu, 700.0)

            fb_vi0 = emu.framebuffer(direct=True)
            vi_s, vi_e = _wait_virtual_ms(emu, 1500.0)
            fb_vi1 = emu.framebuffer(direct=True)
            vfo_idle = _window_metrics(vi_s, vi_e, _lcd_page_diff(fb_vi0, fb_vi1))

            # Inject live RF carrier (-72 dBm, squelch open) for 1.5 s virtual time
            emu.set_rf_signal(-72, carrier=True)
            _wait_virtual_ms(emu, 200.0)
            fb_vr0 = emu.framebuffer(direct=True)
            vr_s, vr_e = _wait_virtual_ms(emu, 1500.0)
            fb_vr1 = emu.framebuffer(direct=True)
            vfo_rf = _window_metrics(vr_s, vr_e, _lcd_page_diff(fb_vr0, fb_vr1))
            emu.set_rf_signal(-120, carrier=False)
            _wait_virtual_ms(emu, 200.0)

            # Stage 5: App Switching Stability (VFO -> Home -> Channels -> Home x2)
            sw_s = (emu.ctl.call("timing"), emu.ctl.call("status"))
            for _ in range(2):
                # Exit VFO -> Home
                emu.ctl.call("key", key="exit", hold_ms=40)
                _wait_virtual_ms(emu, 350.0)
                # Move to Channels (tile 1) -> Menu
                emu.ctl.call("key", key="down", hold_ms=40)
                _wait_virtual_ms(emu, 150.0)
                emu.ctl.call("key", key="menu", hold_ms=40)
                _wait_virtual_ms(emu, 350.0)
                # Exit Channels -> Home -> back to VFO (tile 0) -> Menu
                emu.ctl.call("key", key="exit", hold_ms=40)
                _wait_virtual_ms(emu, 350.0)
                emu.ctl.call("key", key="up", hold_ms=40)
                _wait_virtual_ms(emu, 150.0)
                emu.ctl.call("key", key="menu", hold_ms=40)
                _wait_virtual_ms(emu, 350.0)
            # Return cleanly to Home
            emu.ctl.call("key", key="exit", hold_ms=40)
            _wait_virtual_ms(emu, 350.0)
            sw_e = (emu.ctl.call("timing"), emu.ctl.call("status"))
            app_switch = _window_metrics(sw_s, sw_e)

            # Stage 6: 32 KiB Streaming Upload (with sticky toast active) + Overwrite GC Flatness
            payload = bytes(((i * 37 + 13) & 0xFF) for i in range(32768))
            w.post_notify("Upload", "perf_32k.bin", progress=25, sticky=True)
            _wait_virtual_ms(emu, 200.0)
            # First pass seeds blocks; second overwrite pass exercises CoW obsolete marking + flatness
            _ = _stream_with_buckets(w, emu, payload, "/user/perf_32k.bin")
            transfer = _stream_with_buckets(w, emu, payload, "/user/perf_32k.bin")
            w.dismiss_notify()
            try:
                w.rm("/user/perf_32k.bin")
            except Exception:
                pass
            _wait_virtual_ms(emu, 200.0)

            # Stage 6b: Dock Live-Update Vaccine (real DockLink + live poll thread updating active home.pkg!)
            try:
                from farad_dock.core.events import EventBus
                from farad_dock.core.security import SecurityController
                from farad_dock.device.link import DockLink

                emu.release_wire()
                dl_s = (emu.ctl.call("timing"), emu.ctl.call("status"))
                bus = EventBus()
                sec = SecurityController(bus)
                link = DockLink(bus, sec)
                link.connect("tcp://127.0.0.1:4488")
                dl_err = None
                try:
                    time.sleep(0.25)
                    link.sideload("packages/core/home/home.pkg", force=True, notify_progress=True)
                    _wait_virtual_ms(emu, 450.0)
                    for k in ("down", "star", "star", "star"):
                        emu.ctl.call("key", key=k, hold_ms=40)
                        _wait_virtual_ms(emu, 200.0)
                except Exception as exc:
                    dl_err = str(exc)
                finally:
                    link.disconnect()
                dl_e = (emu.ctl.call("timing"), emu.ctl.call("status"))
                dock_live_update = _window_metrics(dl_s, dl_e)
                dock_live_update["ok"] = dl_err is None and dock_live_update["hardfaults"] == 0
                dock_live_update["error"] = dl_err
                w = emu.wire()
                w.hello()
            except Exception as exc:
                dock_live_update = {"ok": False, "error": str(exc), "hardfaults": 0, "cpu_pct": 0.0, "lcd_bps": 0.0, "flash_prog_bytes": 0, "flash_erases": 0, "stack_peak": 0}

            # Stage 7: RigWire RPC Burst (24 mixed calls: ping + radio + storage telemetry)
            rtts: list[float] = []
            errors = 0
            rb_s = (emu.ctl.call("timing"), emu.ctl.call("status"))
            for i in range(24):
                t0 = time.monotonic()
                try:
                    if i % 3 == 0:
                        w.ping()
                    elif i % 3 == 1:
                        w.handle_get(rigwire.DOMAIN_STORAGE, 0, 0)
                    else:
                        w.handle_get(rigwire.DOMAIN_RADIO, 0, rigwire.FACET_RADIO_TUNING)
                    rtts.append((time.monotonic() - t0) * 1000.0)
                except Exception:
                    errors += 1
            rb_e = (emu.ctl.call("timing"), emu.ctl.call("status"))
            rtts_sorted = sorted(rtts)
            p50 = rtts_sorted[len(rtts_sorted) // 2] if rtts_sorted else 999.0
            p99 = rtts_sorted[min(len(rtts_sorted) - 1, int(len(rtts_sorted) * 0.99))] if rtts_sorted else 999.0
            rpc_burst = _window_metrics(rb_s, rb_e)
            rpc_burst["ops"] = 24
            rpc_burst["errors"] = errors
            rpc_burst["p50_ms"] = round(p50, 2)
            rpc_burst["p99_ms"] = round(p99, 2)

        final_t = emu.ctl.call("timing")
        final_studio = emu.ctl.call("studio_state")
        stack_peak = int(final_t.get("stack_peak_used", 0))
        hardfaults = int(final_t.get("hardfault_count", 0))
        fault_frame = final_studio.get("fault_frame")

        checks: list[dict[str, Any]] = []

        def _chk(name: str, ok: bool, detail: str) -> None:
            checks.append({"name": name, "ok": ok, "detail": detail})

        ov_cpu_delta = round(max(0.0, overlay["cpu_pct"] - idle["cpu_pct"]), 2)
        _chk("hardfaults", hardfaults == 0, f"{hardfaults} HardFaults (max 0)")
        _chk("runtime_stack", stack_peak <= BUDGETS["stack_peak_max"], f"{stack_peak} B peak (max {BUDGETS['stack_peak_max']} B)")
        if boot_ms is not None:
            _chk("cold_boot", boot_ms <= BUDGETS["boot_ms_max"], f"{boot_ms:.1f} ms (max {BUDGETS['boot_ms_max']:.0f} ms)")
        _chk("idle_cpu", idle["cpu_pct"] <= BUDGETS["idle_cpu_pct_max"], f"{idle['cpu_pct']:.2f}% ({idle['wfi_pct']:.1f}% WFI, max {BUDGETS['idle_cpu_pct_max']:.1f}%)")
        _chk("idle_lcd", idle["lcd_bps"] <= BUDGETS["idle_lcd_bps_max"], f"{idle['lcd_bps']:.1f} B/s GRAM churn (pages {idle['diff_pages']}, max {BUDGETS['idle_lcd_bps_max']:.0f} B/s)")
        _chk("idle_flash_wear", idle["flash_prog_bytes"] == 0, f"{idle['flash_prog_bytes']} B written while idle")
        _chk("overlay_cpu", ov_cpu_delta <= BUDGETS["overlay_cpu_delta_max"], f"+{ov_cpu_delta:.2f}% over idle ({overlay['cpu_pct']:.2f}%, max +{BUDGETS['overlay_cpu_delta_max']:.1f}%)")
        _chk("overlay_lcd", overlay["lcd_bps"] <= BUDGETS["overlay_lcd_bps_max"], f"{overlay['lcd_bps']:.1f} B/s GRAM churn (pages {overlay['diff_pages']}, max {BUDGETS['overlay_lcd_bps_max']:.0f} B/s)")
        _chk("nav_latency", nav["max_lat_ms"] <= BUDGETS["nav_max_ms"], f"max {nav['max_lat_ms']:.1f} ms, avg {nav['avg_lat_ms']:.1f} ms (max {BUDGETS['nav_max_ms']:.0f} ms)")
        _chk("anti_runaway", bool(nav["anti_runaway_ok"]), "light-tap & orphan-PRESS zero runaway" if nav["anti_runaway_ok"] else "RUNAWAY SCROLL DETECTED")

        if vfo_idle is not None:
            _chk("vfo_idle_cpu", vfo_idle["cpu_pct"] <= BUDGETS["vfo_idle_cpu_pct_max"], f"{vfo_idle['cpu_pct']:.2f}% (pages {vfo_idle['diff_pages']}, max {BUDGETS['vfo_idle_cpu_pct_max']:.1f}%)")
            _chk("vfo_idle_flash", vfo_idle["flash_prog_bytes"] == 0, f"{vfo_idle['flash_prog_bytes']} B written while VFO idle")
        if vfo_rf is not None:
            _chk("vfo_rf_cpu", vfo_rf["cpu_pct"] <= BUDGETS["vfo_rf_cpu_pct_max"], f"{vfo_rf['cpu_pct']:.2f}% under -72 dBm carrier (max {BUDGETS['vfo_rf_cpu_pct_max']:.1f}%)")
        if dock_live_update is not None:
            _chk("dock_live_upd", bool(dock_live_update["ok"]), "live Dock home.pkg update + 3-view nav clean" if dock_live_update["ok"] else f"FAILED: {dock_live_update.get('error') or 'HardFault'}")
        if transfer is not None:
            _chk("transfer_crc", bool(transfer["crc_ok"]), "32 KiB overwrite round-trip CRC exact" if transfer["crc_ok"] else "CRC MISMATCH")
            _chk("write_amp", transfer["write_amp"] <= BUDGETS["write_amp_max"], f"{transfer['write_amp']:.2f}x ({transfer['flash_prog_bytes']} B / 32 KiB, max {BUDGETS['write_amp_max']:.1f}x)")
            _chk("speed_flatness", transfer["flatness"] >= BUDGETS["gc_flatness_min"], f"{transfer['flatness']:.2f}x last/first ({transfer['bucket_kbs']} KB/s, min {BUDGETS['gc_flatness_min']:.2f}x)")
        if rpc_burst is not None:
            _chk("rpc_burst", rpc_burst["errors"] == 0 and rpc_burst["p99_ms"] <= BUDGETS["rpc_p99_ms_max"], f"0 err, P50 {rpc_burst['p50_ms']:.2f} ms / P99 {rpc_burst['p99_ms']:.2f} ms (max {BUDGETS['rpc_p99_ms_max']:.0f} ms)")

        passed = all(c["ok"] for c in checks)
        return {
            "ok": passed,
            "wall_s": round(time.monotonic() - t_wall0, 2),
            "boot_ms": boot_ms,
            "stack_peak": stack_peak,
            "hardfaults": hardfaults,
            "fault_frame": fault_frame,
            "idle": idle,
            "overlay": overlay,
            "nav": nav,
            "vfo_idle": vfo_idle,
            "vfo_rf": vfo_rf,
            "app_switch": app_switch,
            "dock_live_update": dock_live_update,
            "transfer": transfer,
            "rpc_burst": rpc_burst,
            "checks": checks,
        }
    finally:
        emu.stop()


def _fmt_delta(cur: float, base: float | None, unit: str = "", lower_better: bool = True) -> str:
    if base is None:
        return ""
    d = cur - base
    if abs(d) < 0.05:
        return ""
    sign = "+" if d > 0 else ""
    good = (d < 0) if lower_better else (d > 0)
    txt = f" ({sign}{d:.1f}{unit})"
    return cli_ui.green(txt) if good else cli_ui.yellow(txt)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Farad silicon-twin CPU, render, RF, app-switch & flash profiler")
    ap.add_argument("--quick", action="store_true", help="Run fast 4-stage smoke check (boot, idle, toast, nav)")
    ap.add_argument("--save-baseline", action="store_true", help="Save results to target/perf_baseline.json")
    ap.add_argument("--json", action="store_true", help="Output JSON report")
    args = ap.parse_args(argv)

    base: dict[str, Any] = {}
    if BASELINE_PATH.is_file():
        try:
            base = json.loads(BASELINE_PATH.read_text(encoding="utf-8"))
        except Exception:
            base = {}

    import contextlib
    import io

    with contextlib.redirect_stdout(io.StringIO()):
        rep = run_profile(quick=args.quick)
    if args.save_baseline:
        BASELINE_PATH.parent.mkdir(parents=True, exist_ok=True)
        BASELINE_PATH.write_text(json.dumps(rep, indent=2), encoding="utf-8")

    if args.json:
        print(json.dumps(rep, indent=2))
        return 0 if rep["ok"] else 1

    cli_ui.header("Farad Silicon-Twin CPU & Performance Profile", f"farad-emu · {rep['wall_s']:.2f}s wall")

    idle = rep["idle"]
    ov = rep["overlay"]
    nav = rep["nav"]
    b_idle = (base.get("idle") or {}).get("cpu_pct")
    b_ov = (base.get("overlay") or {}).get("cpu_pct")
    rows = [
        ["Idle Home (2.0 s)", f"{idle['cpu_pct']:.2f}%{_fmt_delta(idle['cpu_pct'], b_idle, '%')}", f"{idle['lcd_bps']:.1f} B/s", f"{idle['flash_prog_bytes']} B / {idle['flash_erases']} er", f"{idle['stack_peak']} B"],
        ["Sticky Toast (2.0 s)", f"{ov['cpu_pct']:.2f}%{_fmt_delta(ov['cpu_pct'], b_ov, '%')}", f"{ov['lcd_bps']:.1f} B/s", f"{ov['flash_prog_bytes']} B / {ov['flash_erases']} er", f"{ov['stack_peak']} B"],
        ["Key Nav (5 taps)", f"{nav['cpu_pct']:.2f}%", f"{nav['lcd_bps']:.1f} B/s", f"avg {nav['avg_lat_ms']:.1f} / max {nav['max_lat_ms']:.1f} ms", f"{nav['stack_peak']} B"],
    ]
    if rep.get("vfo_idle"):
        vi = rep["vfo_idle"]
        rows.append(["VFO Idle (1.5 s)", f"{vi['cpu_pct']:.2f}%", f"{vi['lcd_bps']:.1f} B/s", f"{vi['flash_prog_bytes']} B / {vi['flash_erases']} er", f"{vi['stack_peak']} B"])
    if rep.get("vfo_rf"):
        vr = rep["vfo_rf"]
        rows.append(["VFO RF RX -72dBm", f"{vr['cpu_pct']:.2f}%", f"{vr['lcd_bps']:.1f} B/s", f"{vr['flash_prog_bytes']} B / {vr['flash_erases']} er", f"{vr['stack_peak']} B"])
    if rep.get("app_switch"):
        sw = rep["app_switch"]
        rows.append(["App Switch x2", f"{sw['cpu_pct']:.2f}%", f"{sw['lcd_bps']:.1f} B/s", f"{sw['flash_prog_bytes']} B / {sw['flash_erases']} er", f"{sw['stack_peak']} B"])
    if rep.get("transfer"):
        tr = rep["transfer"]
        rows.append([
            "RigWire 32K+Toast",
            f"wa {tr['write_amp']:.2f}x",
            f"up {tr['upload_virt_kbs']:.1f} KB/s",
            f"{tr['flash_prog_bytes']} B / {tr['flash_erases']} er (flat {tr['flatness']:.2f}x)",
            f"{tr['stack_peak']} B",
        ])
    if rep.get("dock_live_update"):
        dl = rep["dock_live_update"]
        rows.append([
            "Dock Live Update",
            f"{dl['cpu_pct']:.2f}%",
            "OK" if dl["ok"] else "FAULT",
            f"{dl['flash_prog_bytes']} B / {dl['flash_erases']} er",
            f"{dl['stack_peak']} B",
        ])
    if rep.get("rpc_burst"):
        rb = rep["rpc_burst"]
        rows.append([
            "RPC Burst (24 ops)",
            f"{rb['cpu_pct']:.2f}%",
            f"err {rb['errors']}",
            f"P50 {rb['p50_ms']:.2f} / P99 {rb['p99_ms']:.2f} ms",
            f"{rb['stack_peak']} B",
        ])
    cli_ui.table(
        ["Workload", "CPU / Amp", "LCD / Rate", "Flash / Latency", "Peak Stack"],
        rows,
        right_align={1, 2, 3, 4},
    )

    print()
    for c in rep["checks"]:
        tag = cli_ui.green("PASS") if c["ok"] else cli_ui.red("FAIL")
        print(f"  {tag}  {c['name']:<16s} {c['detail']}")

    if rep.get("fault_frame"):
        print()
        cli_ui.warn("Hardware Fault Detected — Auto-Symbolized Root Cause:")
        print(diag_fault.format_fault_frame(rep["fault_frame"]))

    print()
    if rep["ok"]:
        cli_ui.ok(f"All {len(rep['checks'])} silicon-twin performance & vaccine budgets passed.")
        return 0
    cli_ui.err("One or more CPU/render/RF/flash/vaccine budgets exceeded!")
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
