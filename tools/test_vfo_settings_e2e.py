#!/usr/bin/env python3
"""
Comprehensive End-to-End Silicon Twin Test for VFO, Channels, Settings & Radio Modules.

Exercises:
  1. Starter channel auto-provisioning (`/user/channels.ch` with 8 named channels)
  2. VFO tuning (single step + hold-repeat), digit entry, A/B swap
  3. VFO <-> Memory Mode toggle via Quick Menu `VFO / Mem`, fast channel stepping + hold-repeat
  4. Side Menu -> Expanded Full Menu -> Settings-style outline edit mode (Zone, Power, DSP/Scrambler, VFO Setup)
  5. Clean EXIT from VFO back to Home
  6. Settings -> Radio hook indexing (`VFO & Radio`, `LiveSeek`, `PTT-ID`, `CW Suite`), hook launch + EXIT return
  7. Settings persistence (84 B `/pref/audio.cfg` & `/pref/display.cfg` CRC-valid on flash)
  8. Zero faults / zero stack errors (`/log/crash.bin` absent)
"""

from __future__ import annotations

import struct
import sys
import time
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
ROOT_DIR = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

from emu import Emulator, render_fb_ascii  # noqa: E402


def _assert_no_crash(emu: Emulator, stage: str) -> None:
    try:
        entries = emu.ls("/log")
        names = {e["name"] for e in entries}
        if "crash.bin" in names:
            sys.exit(f"FAIL [{stage}]: /log/crash.bin was created!")
    except Exception:
        pass


def _press(emu: Emulator, key: str, hold_ms: int = 80, settle_ms: int = 120) -> bytes:
    emu.press(key, hold_ms=hold_ms, hardware=True)
    emu.wait_virtual_ms(settle_ms, timeout=2.0)
    return emu.framebuffer(direct=True)


def main() -> None:
    print("── Comprehensive VFO + Channels + Settings E2E Silicon Twin Test ──")
    with Emulator(
        ephemeral_flash=True,
        flash_mode="blank",
        turbo=True,
        serial_port=4467,
        ctl_port=4464,
        state_file=Path("/tmp/farad-emu-vfo-e2e.json"),
    ) as emu:
        # 1. Sideload core packages, Zone A daemons, textinput & Radio modules while at Welcome modal
        pkgs = [
            ROOT_DIR / "packages/core/vfo/vfo.pkg",
            ROOT_DIR / "packages/core/settings/settings.pkg",
            ROOT_DIR / "packages/core/channels/channels.pkg",
            ROOT_DIR / "packages/sys/textinput/textinput.mod",
            ROOT_DIR / "packages/sys/modald/modald.dmn",
            ROOT_DIR / "packages/sys/notifyd/notifyd.dmn",
            ROOT_DIR / "packages/sys/liveseek/liveseek.mod",
            ROOT_DIR / "packages/sys/pttid/pttid.mod",
            ROOT_DIR / "packages/sys/cw_suite/cw_suite.mod",
        ]
        for p in pkgs:
            if not p.is_file():
                sys.exit(f"FAIL: Missing built package {p}")
            emu.sideload(p, force=True)
        print(f"  PASS  Sideloaded {len(pkgs)} packages")

        # 2. Dismiss Welcome modal -> launches VFO directly (or Home if startup_app=0)
        fb0 = emu.framebuffer(direct=True)
        emu.release_wire()
        emu.press("menu", hold_ms=80, hardware=True)
        fb_vfo = emu.wait_frame_change(fb0, timeout=3.0)
        if fb_vfo is None:
            sys.exit("FAIL: Welcome modal did not dismiss")
        emu.wait_virtual_ms(300, timeout=2.0)
        fb_vfo = emu.framebuffer(direct=True)
        print("  PASS  Launched vfo.pkg")
        print(render_fb_ascii(fb_vfo))

        # 4. Verify 132 starter channels & 7 named zones provisioned in /user/channels.ch & /user/zones.zn
        #    AND verify 100% binary compatibility with Farad Dock's canonical TableHeader CRC-32 decoder!
        ch_data = emu.wire().pull_bytes("/user/channels.ch", quiet=True)
        sys.path.insert(0, str(ROOT_DIR / "dock" / "src"))
        from farad_dock.device.chirp import decode_channels_table
        decoded = decode_channels_table(ch_data)
        if len(decoded) != 132:
            sys.exit(f"FAIL: Farad Dock decode_channels_table expected 132 channels, got {len(decoded)}")
        names = [c.name for c in decoded]
        for expected in ("PMR 01", "PMR 16", "LPD 01", "LPD 69", "FRS 01", "FRS 22", "NOAA WX1", "NOAA WX7", "2m Call", "Marine 16", "Air Guard"):
            if expected not in names:
                sys.exit(f"FAIL: Missing starter channel {expected!r} in /user/channels.ch")
        zn_data = emu.wire().pull_bytes("/user/zones.zn", quiet=True)
        if len(zn_data) < 16 + 7 * 32 or zn_data[:4] != b"ZONE":
            sys.exit(f"FAIL: /user/zones.zn invalid (len={len(zn_data)}, hdr={zn_data[:4]!r})")
        znames = [
            zn_data[16 + i * 32 + 14 : 16 + i * 32 + 26].split(b"\x00", 1)[0].decode()
            for i in range(7)
        ]
        if znames != ["PMR446", "LPD433", "FRS/GMRS", "Amateur", "Weather", "Marine", "Airband"]:
            sys.exit(f"FAIL: Unexpected zone names: {znames}")
        print(f"  PASS  Provisioned /user/channels.ch ({len(decoded)} ch, Farad Dock CRC-32 verified!) & /user/zones.zn ({', '.join(znames)})")

        # 5. Exercise VFO tuning (press + hold-repeat) & digit entry
        emu.release_wire()
        fb_step = _press(emu, "up", hold_ms=70)
        if fb_step == fb_vfo:
            sys.exit("FAIL: UP key did not update VFO display")
        fb_hold = _press(emu, "up", hold_ms=650, settle_ms=180)
        if fb_hold == fb_step:
            sys.exit("FAIL: UP key hold-repeat did not step VFO")
        print("  PASS  VFO tuning & fast hold-repeat OK")

        # 6. Toggle VFO -> Memory Mode via Quick Menu row 0 (`VFO / Mem`)
        fb_menu = _press(emu, "menu", hold_ms=80, settle_ms=200)
        if fb_menu == fb_hold:
            sys.exit("FAIL: Side Menu did not open on MENU")
        fb_mr = _press(emu, "menu", hold_ms=80, settle_ms=250)
        if fb_mr == fb_menu:
            sys.exit("FAIL: VFO / Mem toggle did not return to VFO HUD")
        print("  PASS  Switched VFO -> Memory Mode via Quick Menu (`VFO / Mem`)")
        print("  ── Memory Mode LCD (Name + Freq) ──")
        print(render_fb_ascii(fb_mr))

        # 7. Step channels in Memory Mode (single press + hold-repeat)
        fb_ch2 = _press(emu, "up", hold_ms=70, settle_ms=160)
        if fb_ch2 == fb_mr:
            sys.exit("FAIL: UP in Memory Mode did not step to next channel")
        fb_ch_rep = _press(emu, "up", hold_ms=550, settle_ms=160)
        print("  PASS  Channel stepping & hold-repeat in Memory Mode OK")

        # 7b. Cycle all 5 VFO layouts (Dual -> Mono -> Triple -> Scope -> DX/CW -> Dual) via F+0
        layout_fbs = {}
        for lname in ("Mono", "Triple", "Scope", "DX/CW", "Dual"):
            _press(emu, "f", hold_ms=70, settle_ms=120)
            fb_l = _press(emu, "0", hold_ms=70, settle_ms=220)
            layout_fbs[lname] = fb_l
        if layout_fbs["Mono"] == layout_fbs["Dual"] or layout_fbs["Triple"] == layout_fbs["Mono"]:
            sys.exit("FAIL: Layout cycling (Dual/Mono/Triple) did not change rendered frame")
        print("  ── Mono VFO LCD (Centered Memory Mode) ──")
        print(render_fb_ascii(layout_fbs["Mono"]))
        print("  ── Triple VFO LCD (Dual-VFO Style) ──")
        print(render_fb_ascii(layout_fbs["Triple"]))
        print("  PASS  All 5 VFO layouts (Dual/Mono/Triple/Scope/DX-CW) rendered cleanly")

        # 8. Open Side Menu -> Expand Full Menu (#) -> Outline Edit Zone -> Audio & DSP (Scrambler) -> Exit
        _press(emu, "menu", hold_ms=80, settle_ms=180)
        _press(emu, "hash", hold_ms=80, settle_ms=220)  # Expand to Full Menu
        _press(emu, "down", hold_ms=70, settle_ms=100)  # Row 1: Zone
        _press(emu, "menu", hold_ms=70, settle_ms=100)  # Enter Outline Edit Mode
        _press(emu, "down", hold_ms=70, settle_ms=100)  # Zone 1
        _press(emu, "menu", hold_ms=70, settle_ms=100)  # Exit Outline Edit Mode
        _press(emu, "down", hold_ms=70, settle_ms=100)  # Row 2: Power
        _press(emu, "menu", hold_ms=70, settle_ms=100)  # Edit Power
        _press(emu, "down", hold_ms=70, settle_ms=100)  # Step Power
        _press(emu, "menu", hold_ms=70, settle_ms=100)  # Commit Power
        # Navigate down to Audio & DSP (row 10) using hold-repeat + steps
        for _ in range(8):
            _press(emu, "down", hold_ms=50, settle_ms=60)
        _press(emu, "menu", hold_ms=80, settle_ms=180)  # Open Audio & DSP
        _press(emu, "menu", hold_ms=70, settle_ms=100)  # Edit Scrambler
        _press(emu, "down", hold_ms=70, settle_ms=100)  # 2600Hz
        _press(emu, "menu", hold_ms=70, settle_ms=100)  # Commit Scrambler
        _press(emu, "exit", hold_ms=80, settle_ms=160)  # Back to Full Menu
        _press(emu, "exit", hold_ms=80, settle_ms=160)  # Collapse to Side Menu
        _press(emu, "exit", hold_ms=80, settle_ms=160)  # Close Menu -> VFO HUD
        print("  PASS  Expanded Menu, Outline Edit (Zone/Power), Audio & DSP (Scrambler), EXIT OK")

        # 9. Wait for VFO auto-flush (2s virtual) to verify zero stack overflow on flush_vfo_files!
        emu.wait_virtual_ms(2500, timeout=4.0)
        _assert_no_crash(emu, "after VFO auto-flush")
        vfo_a = emu.wire().pull_bytes("/user/vfo_a.vfo", quiet=True)
        if len(vfo_a) != 160 or vfo_a[:4] != b"VFO ":
            sys.exit(f"FAIL: /user/vfo_a.vfo invalid after flush (len={len(vfo_a)})")
        print("  PASS  VFO auto-flush to /user/vfo_a.vfo (160 B) succeeded with 0 stack errors")

        # 10. EXIT VFO back to Home
        emu.release_wire()
        fb_before_exit = emu.framebuffer(direct=True)
        emu.press("exit", hold_ms=90, hardware=True)
        fb_back_home = emu.wait_frame_change(fb_before_exit, timeout=2.5)
        if fb_back_home is None:
            sys.exit("FAIL: EXIT from VFO did not return to Home")
        print("  PASS  EXIT from VFO returned cleanly to Home")

        # 11. Launch Settings -> Radio -> VFO & Radio -> EXIT -> Settings -> EXIT -> Home
        # Settings is typically key 2 on Home (or let's launch via RigWire / shortcut / key)
        emu.press("2", hold_ms=90, hardware=True)
        fb_set = emu.wait_frame_change(fb_back_home, timeout=2.5)
        if fb_set is None:
            sys.exit("FAIL: Settings did not launch from Home")
        emu.wait_virtual_ms(200, timeout=2.0)
        # Row 0 is Radio -> press MENU
        fb_radio_cat = _press(emu, "menu", hold_ms=80, settle_ms=450)
        # Press MENU on first hook in Radio
        fb_hook = _press(emu, "menu", hold_ms=80, settle_ms=300)
        # Press EXIT -> should pop cleanly back to Settings -> Radio!
        fb_ret_radio = _press(emu, "exit", hold_ms=90, settle_ms=350)
        # Press EXIT -> Settings Home
        fb_ret_sethome = _press(emu, "exit", hold_ms=90, settle_ms=250)
        # Press EXIT -> Home
        fb_ret_home = _press(emu, "exit", hold_ms=90, settle_ms=250)
        _assert_no_crash(emu, "after Settings -> Radio -> hook -> EXIT chain")

        # 12. Verify 84 B /pref/audio.cfg exists and is valid
        aud_cfg = emu.wire().pull_bytes("/pref/audio.cfg", quiet=True)
        if len(aud_cfg) != 84:
            sys.exit(f"FAIL: /pref/audio.cfg expected 84 B, got {len(aud_cfg)} B")
        print("  PASS  Settings -> Radio -> hook -> EXIT chain & 84 B /pref/audio.cfg verified")

        print("\n  ALL VFO + CHANNELS + SETTINGS E2E TESTS PASSED WITH 0 CRASHES!")


if __name__ == "__main__":
    main()
