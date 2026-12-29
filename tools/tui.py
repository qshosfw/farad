#!/usr/bin/env python3
"""Farad Interactive Terminal TUI (`./farad tui`).

Zero-dependency (stdlib `curses` + ANSI) live radio console over RigWire v2:
  • Live 128×64 ST7565 Braille screen mirror (delta RLE streaming)
  • Real-time VFO frequency, modulation, RSSI, battery, sysclk, RTT & transport profile
  • Direct keyboard control (Arrows/WASD, Enter=MENU, Esc=EXIT, 0-9, *=Star, #=Hash)
  • 1-key live icon theme cycling (`i`), torch toggle (`t`), RTC sync (`s`), ping (`p`)
  • Scriptable `--snapshot` / `--json` mode for headless diagnostics & automated tests
"""

from __future__ import annotations

import argparse
import curses
import json
import sys
import time
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
REPO_ROOT = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
import rigwire  # noqa: E402

ICON_THEMES: tuple[str, ...] = ("classic", "bold", "minimal", "retro")


def collect_snapshot(client: rigwire.RigWireClient) -> dict[str, object]:
    """Fetch a complete live snapshot (telemetry, radio, screen, RTT) over an open RigWire session."""
    t0 = time.monotonic()
    sys_t = client.get_system_telemetry()
    rad_t = client.get_radio_telemetry()
    fb = client.screencap(delta=True)
    rtt_ms = round(client.last_rtt_ms or (time.monotonic() - t0) * 1000.0, 2)
    return {
        "transport": "USB CDC (NAK)" if client._is_flow_controlled() else "UART/Emu (DMA)",
        "mtu": client.max_payload,
        "rtt_ms": rtt_ms,
        "system": sys_t,
        "radio": rad_t,
        "screen_braille": rigwire.render_canvas_braille(fb),
    }


def _swap_icon_theme(client: rigwire.RigWireClient, theme: str) -> str:
    fname = "sys_icons.icn" if theme == "classic" else f"sys_icons_{theme}.icn"
    p = REPO_ROOT / "assets" / "media" / fname
    if not p.is_file():
        return f"Missing {fname}"
    client.push_bytes(p.read_bytes(), "/sys/icons.icn", quiet=True)
    return f"Icon theme -> {theme}"


def _run_curses_tui(stdscr: "curses.window", client: rigwire.RigWireClient, port: str) -> None:
    curses.curs_set(0)
    stdscr.nodelay(True)
    stdscr.keypad(True)

    theme_idx = 0
    status_msg = f"Connected to {port} · {'USB CDC' if client._is_flow_controlled() else 'UART/Emu'} (MTU {client.max_payload} B)"
    last_telem = 0.0
    sys_t: dict[str, object] = {}
    rad_t: dict[str, object] = {}
    fb = bytes(1024)

    key_map = {
        curses.KEY_UP: "up",
        curses.KEY_DOWN: "down",
        curses.KEY_LEFT: "4",
        curses.KEY_RIGHT: "6",
        ord("\n"): "menu",
        ord("\r"): "menu",
        27: "exit",
        ord("*"): "star",
        ord("#"): "hash",
    }
    for d in "0123456789":
        key_map[ord(d)] = d

    while True:
        now = time.monotonic()
        ch = stdscr.getch()
        if ch != -1:
            if ch in (ord("q"), ord("Q")):
                break
            elif ch in (ord("t"), ord("T")):
                client.set_flashlight(2)
                status_msg = "Toggled flashlight"
            elif ch in (ord("p"), ord("P")):
                p = client.ping()
                status_msg = f"PING OK · RTT {p['rtt_ms']:.1f} ms · uptime {p['uptime_ms']} ms"
            elif ch in (ord("s"), ord("S")):
                ts = client.time_sync()
                status_msg = f"Clock synced · RTT {ts[4]} µs"
            elif ch in (ord("i"), ord("I")):
                theme_idx = (theme_idx + 1) % len(ICON_THEMES)
                status_msg = _swap_icon_theme(client, ICON_THEMES[theme_idx])
            elif ch in key_map:
                kname = key_map[ch]
                code = rigwire.KEY_CODES[kname]
                client.inject_key(code, rigwire.KEY_STATES["press"])
                client.inject_key(code, rigwire.KEY_STATES["release"])
                status_msg = f"Key: {kname.upper()}"

        try:
            fb = client.screencap(delta=True)
            if now - last_telem >= 0.45:
                sys_t = client.get_system_telemetry()
                rad_t = client.get_radio_telemetry()
                last_telem = now
        except Exception as exc:
            status_msg = f"Link error: {exc}"
            time.sleep(0.15)

        stdscr.erase()
        max_y, max_x = stdscr.getmaxyx()
        freq_mhz = float(rad_t.get("rx_freq_hz", 0)) / 1_000_000.0
        mod = rad_t.get("mod_name", "FM")
        rssi = rad_t.get("rssi_dbm", -127)
        batt_mv = int(sys_t.get("battery_mv", 0))
        batt_pct = int(sys_t.get("battery_pct", 0))
        clk_mhz = int(sys_t.get("sysclk_hz", 0)) // 1_000_000

        hdr = f" ⚡ Farad TUI · {port} · {freq_mhz:8.5f} MHz {mod} · {rssi} dBm · {batt_mv/1000:.2f}V ({batt_pct}%) · {clk_mhz}MHz · {client.last_rtt_ms:.1f}ms "
        stdscr.addnstr(0, 0, hdr, max_x - 1, curses.A_REVERSE)

        for idx, line in enumerate(rigwire.render_canvas_braille(fb).splitlines(), start=2):
            if idx >= max_y - 3:
                break
            stdscr.addnstr(idx, 1, line, max_x - 2)

        if max_y >= 4:
            stdscr.addnstr(max_y - 2, 0, f" {status_msg}", max_x - 1)
            help_bar = " Arrows/0-9: Keys · Enter: MENU · Esc: EXIT · [i] Icon Theme · [t] Torch · [s] Sync · [p] Ping · [q] Quit "
            stdscr.addnstr(max_y - 1, 0, help_bar, max_x - 1, curses.A_DIM)
        stdscr.refresh()
        time.sleep(0.03)


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(
        prog="farad tui",
        description="Interactive zero-dependency terminal TUI for Farad radios over RigWire v2",
    )
    ap.add_argument("-p", "--port", default=rigwire.detect_default_port(), help="Serial port or tcp://host:port")
    ap.add_argument("-b", "--baud", type=int, default=115200, help="Serial baud rate (default: 115200)")
    ap.add_argument("--snapshot", action="store_true", help="Render one live dashboard frame and exit (no curses)")
    ap.add_argument("--json", dest="as_json", action="store_true", help="Emit live snapshot as JSON and exit")
    args = ap.parse_args(argv)

    try:
        client = rigwire.RigWireClient(args.port, args.baud, timeout=1.2)
    except Exception as exc:
        cli_ui.err(f"Could not connect to {args.port}: {exc}")
        return cli_ui.EXIT_ERR

    try:
        client.hello()
        if args.snapshot or args.as_json:
            snap = collect_snapshot(client)
            if args.as_json:
                print(json.dumps(snap, indent=2))
            else:
                rad = snap["radio"]
                sys_t = snap["system"]
                freq_mhz = float(rad.get("rx_freq_hz", 0)) / 1_000_000.0
                cli_ui.header(
                    "Farad Live Radio Snapshot",
                    f"{args.port} · {snap['transport']} · MTU {snap['mtu']} B · RTT {snap['rtt_ms']} ms",
                )
                cli_ui.kv("RF", f"{freq_mhz:.5f} MHz {rad.get('mod_name', 'FM')} · RSSI {rad.get('rssi_dbm', -127)} dBm")
                cli_ui.kv("Power", f"{int(sys_t.get('battery_mv', 0))/1000:.2f} V ({sys_t.get('battery_pct', 0)}%) · {int(sys_t.get('sysclk_hz', 0))//1_000_000} MHz")
                print(snap["screen_braille"])
            return cli_ui.EXIT_OK

        curses.wrapper(_run_curses_tui, client, args.port)
        return cli_ui.EXIT_OK
    finally:
        client.close()


if __name__ == "__main__":
    cli_ui.run_main(main)
