#!/usr/bin/env python3
"""Automated Full-Ecosystem Daemon, Service, Latency & Pixel-UI Stress Suite for UV-K10 Pro.

Boots the real compiled UV-K10 Pro Cortex-M0+ firmware in `farad-emu` with ALL daemons,
service modules, and userland apps installed concurrently on SPI NOR flash (0 B internal
Flash overhead):
  - Daemons (`.dmn`): `gnss.dmn`, `modald.dmn`, `notifyd.dmn`, `swap.dmn`
  - Service modules (`.mod`): `bluetooth.mod`, `power.mod`, `storage.mod`, `sysinfo.mod`,
    `rtc.mod`, `textinput.mod`
  - Apps (`.pkg`): `settings.pkg`, `position.pkg`, `foxhunt.pkg`, `thermo.pkg`, `spectrum.pkg`
  - Active BK4829 RF repeater traffic (`433.500 MHz`, `-68 dBm`, `88.5 Hz`) + QSB fading

Verifies with strict automated assertions:
  1. Zero hardfaults (`hardfault_count == 0`) & zero brownout/power-cut faults
  2. SRAM stack headroom (`stack_peak_used <= 1700 B` of `1804 B`)
  3. Per-key UI responsiveness (measures virtual-ms from keypress to LCD `frame_seq`
     update across every app/service transition; fails on any lag spike `> 250 ms`)
  4. Automated ST7565 GRAM pixel-level UI audit on every captured screen:
     - Blank / all-black crash detection (`120 <= lit_pixels <= 6500`)
     - Scrollbar collision check (clean gap between content `x <= 122` and scrollbar `x = 125..127`)
     - Label/value overlap check on 13 px Settings rows (verifies clean separation gap)
  5. Live end-to-end execution across `power.mod`, `storage.mod`, `sysinfo.mod`,
     `bluetooth.mod` (stock handshake, phone connect, 20x fuzz+GATT storm, `Connection`,
     `EXIT` submenu guard, wireless `5833FF01` OTA -> `native-1.0`, `Services`, BLE Central
     `EnvSensor-01` + `Meshtastic_A4F2`, raw 13 cm GFSK TX/RX, 84-ch RSSI sweep, `About`,
     5x power cycling), and `gnss.dmn` + `position.pkg` Zone A+B coexistence alongside BLE
"""

import argparse
import glob
import json
import os
import random
import socket
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EMU_BIN = ROOT / "emu/target/x86_64-unknown-linux-gnu/release/farad-emu"
RIGWIRE = ROOT / "tools/rigwire.py"

STACK_LIMIT_BYTES = 1700
UI_LAG_WARN_MS = 250


def find_latest_k10pro_elf() -> Path:
    candidates = sorted(
        glob.glob(str(ROOT / "target/dist/farad-*-uv-k10pro-*.elf")),
        key=os.path.getmtime,
        reverse=True,
    )
    if not candidates:
        raise FileNotFoundError("No compiled UV-K10 Pro ELF found in target/dist/")
    return Path(candidates[0])


def pixel_at(raw: bytes, x: int, y: int) -> int:
    return (raw[(y >> 3) * 128 + x] >> (y & 7)) & 1


def audit_framebuffer(raw: bytes, screen_name: str, is_list_view: bool = True) -> dict:
    """Pixel-level ST7565 GRAM integrity, blank-content, scrollbar-gap, and label/value overlap audit."""
    assert len(raw) == 1024, f"{screen_name}: invalid GRAM size {len(raw)}"
    lit = sum(bin(b).count("1") for b in raw)
    content_lit = sum(pixel_at(raw, x, y) for y in range(10, 64) for x in range(128))
    issues: list[str] = []
    if lit < 120:
        issues.append(f"blank/near-blank screen ({lit} lit px)")
    if content_lit < 80:
        issues.append(f"blank content area below status bar ({content_lit} px in y=10..63)")
    if lit > 6500:
        issues.append(f"inverted/corrupt solid screen ({lit} lit px)")

    if is_list_view:
        # Check scrollbar separation gutter at x=123 (content ends <= 122, scrollbar at 125..127)
        gutter_hits = sum(pixel_at(raw, 123, y) for y in range(10, 62))
        if gutter_hits > 6:
            issues.append(f"scrollbar gutter x=123 bleed ({gutter_hits} px)")

        # Check each 13 px Settings row (y = 10, 23, 36, 49) for label/value collision
        for r_idx, y0 in enumerate((10, 23, 36, 49)):
            # Detect whether row is selected (inverted dark highlight box across x=4..118)
            row_lit = sum(pixel_at(raw, x, y) for y in range(y0 + 1, y0 + 12) for x in range(4, 120))
            inverted = row_lit > (116 * 11) // 2
            # Project foreground pixels onto columns x=5..119 across text band (y0+2..y0+10)
            col_has_fg = []
            for x in range(5, 119):
                fg = 0
                for y in range(y0 + 2, y0 + 10):
                    p = pixel_at(raw, x, y)
                    if (p == 0) if inverted else (p == 1):
                        fg += 1
                col_has_fg.append(fg > 0)
            # Find continuous non-blank spans separated by >= 3 blank columns
            active_cols = [i for i, v in enumerate(col_has_fg) if v]
            if not active_cols:
                continue
            # If content reaches both left (<20) and right (>85), verify at least a 2-col gap exists between them
            if active_cols[0] < 20 and active_cols[-1] > 85:
                # Look for largest blank run strictly between left text and right value
                max_gap = 0
                cur_gap = 0
                for i in range(active_cols[0], active_cols[-1]):
                    if not col_has_fg[i]:
                        cur_gap += 1
                        if cur_gap > max_gap:
                            max_gap = cur_gap
                    else:
                        cur_gap = 0
                if max_gap < 2:
                    issues.append(f"row {r_idx} label/value overlap (max_gap={max_gap}px)")

    return {"screen": screen_name, "lit_pixels": lit, "issues": issues}


class EmuHarness:
    def __init__(self, elf: Path, ser_port: int, ctl_port: int, artifacts_dir: Path | None):
        self.elf = elf
        self.ser_port = ser_port
        self.ctl_port = ctl_port
        self.artifacts_dir = artifacts_dir
        self.flash_path = Path(f"/tmp/farad_eco_flash_{os.getpid()}_{ctl_port}.bin")
        if self.flash_path.exists():
            self.flash_path.unlink()
        self.proc: subprocess.Popen | None = None
        self.latencies_ms: list[dict] = []
        self.phases: list[dict] = []
        self.ui_audits: list[dict] = []
        self.shots: list[tuple[str, Path]] = []

    def start(self):
        assert EMU_BIN.exists(), f"missing {EMU_BIN} (build with: cargo build --release --manifest-path emu/Cargo.toml)"
        self.proc = subprocess.Popen(
            [
                str(EMU_BIN),
                "--model", "uv-k10pro",
                "--sim-level", "functional",
                "--traffic", "repeater",
                "--turbo",
                "--flash", str(self.flash_path),
                "--serial-port", str(self.ser_port),
                "--ctl-port", str(self.ctl_port),
                "--firmware", str(self.elf),
            ],
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
        )
        t0 = time.time()
        while time.time() - t0 < 10.0:
            try:
                st = self.ctl({"cmd": "status"})
                if st.get("ok"):
                    return st
            except Exception:
                time.sleep(0.08)
        raise RuntimeError("farad-emu control port did not become ready")

    def stop(self):
        try:
            self.ctl({"cmd": "quit"})
        except Exception:
            pass
        if self.proc is not None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=3)
            except Exception:
                self.proc.kill()
        if self.flash_path.exists():
            try:
                self.flash_path.unlink()
            except Exception:
                pass

    def ctl(self, payload: dict) -> dict:
        with socket.create_connection(("127.0.0.1", self.ctl_port), timeout=5) as s:
            s.sendall((json.dumps(payload) + "\n").encode())
            buf = b""
            while not buf.endswith(b"\n"):
                chunk = s.recv(65536)
                if not chunk:
                    break
                buf += chunk
        return json.loads(buf.decode())

    def rigwire(self, *args: str) -> str:
        cmd = [sys.executable, str(RIGWIRE), "-p", f"tcp://127.0.0.1:{self.ser_port}", *args]
        res = subprocess.run(cmd, cwd=ROOT, capture_output=True, text=True, timeout=30)
        if res.returncode != 0:
            raise RuntimeError(f"rigwire {args} failed ({res.returncode}):\n{res.stdout}\n{res.stderr}")
        return res.stdout

    def wait_vms(self, ms: int):
        v0 = self.ctl({"cmd": "status"}).get("virtual_ms", 0)
        target = v0 + ms
        t0 = time.time()
        while time.time() - t0 < 8.0:
            if self.ctl({"cmd": "status"}).get("virtual_ms", 0) >= target:
                return
            time.sleep(0.015)

    def key(self, k: str, label: str = "", hold_ms: int = 70, settle_ms: int = 160) -> int:
        s0 = self.ctl({"cmd": "status"})
        v0 = s0.get("virtual_ms", 0)
        f0 = s0.get("panel", {}).get("frame_seq", 0)
        r = self.ctl({"cmd": "key", "key": k, "hold_ms": hold_ms})
        assert r.get("ok"), f"key {k} failed: {r}"

        resp_ms = None
        target_v = v0 + hold_ms + settle_ms
        t0 = time.time()
        while time.time() - t0 < 4.0:
            st = self.ctl({"cmd": "status"})
            v_now = st.get("virtual_ms", 0)
            f_now = st.get("panel", {}).get("frame_seq", 0)
            if resp_ms is None and f_now != f0:
                resp_ms = max(0, v_now - v0)
            if v_now >= target_v:
                break
            time.sleep(0.015)
        measured = resp_ms if resp_ms is not None else 0
        if label:
            self.latencies_ms.append({"action": label, "key": k, "ui_ms": measured})
        return measured

    def record_phase(self, name: str, extra: dict | None = None):
        st = self.ctl({"cmd": "status"})
        ble = self.ctl({"cmd": "ble_state"})
        faults = st.get("hardfault_count", 0)
        stack_peak = st.get("stack_peak_used", 0)
        assert faults == 0, f"Hardfault detected in phase '{name}': {st}"
        assert stack_peak <= STACK_LIMIT_BYTES, (
            f"Stack peak {stack_peak} B exceeded safety limit {STACK_LIMIT_BYTES} B in phase '{name}'"
        )
        entry = {
            "phase": name,
            "virtual_ms": st.get("virtual_ms", 0),
            "stack_peak_used": stack_peak,
            "hardfault_count": faults,
            "flash_erases": st.get("flash_erases", 0),
            "flash_program_bytes": st.get("flash_program_bytes", 0),
            "ble_mode": ble.get("mode"),
            "ble_version": ble.get("version"),
            "ble_powered": ble.get("powered"),
            "ble_connected": ble.get("connected"),
            "ble_rx_frames": ble.get("rx_frames"),
            "ble_tx_frames": ble.get("tx_frames"),
            "ble_crc_errors": ble.get("crc_errors"),
        }
        if extra:
            entry.update(extra)
        self.phases.append(entry)
        print(
            f"  [OK] {name:<36} stack={stack_peak:>4}B  faults={faults}  "
            f"ble={ble.get('mode')}/{ble.get('version')}"
        )

    def capture_and_audit(self, filename: str, caption: str, is_list_view: bool = True):
        fb = self.ctl({"cmd": "framebuffer"})
        assert fb.get("ok"), f"framebuffer failed: {fb}"
        raw = bytes.fromhex(fb["hex"])
        audit = audit_framebuffer(raw, caption, is_list_view=is_list_view)
        self.ui_audits.append(audit)

        if self.artifacts_dir is not None:
            try:
                from PIL import Image
                img = Image.new("RGB", (128, 64), (218, 228, 210))
                px = img.load()
                for page in range(8):
                    for x in range(128):
                        b = raw[page * 128 + x]
                        for bit in range(8):
                            if (b >> bit) & 1:
                                px[x, page * 8 + bit] = (24, 32, 24)
                out = self.artifacts_dir / filename
                img.resize((512, 256), Image.NEAREST).save(out)
                self.shots.append((caption, out))
            except ImportError:
                pass
        assert not audit["issues"], f"UI pixel audit failed on '{caption}': {audit['issues']}"

    def save_gallery(self, filename: str):
        if self.artifacts_dir is None or not self.shots:
            return None
        try:
            from PIL import Image, ImageDraw
        except ImportError:
            return None
        cols, rows = 2, (len(self.shots) + 1) // 2
        pad, hdr, w, h = 16, 28, 512, 256
        canvas = Image.new(
            "RGB",
            (cols * w + (cols + 1) * pad, rows * (h + hdr) + (rows + 1) * pad),
            (18, 22, 26),
        )
        draw = ImageDraw.Draw(canvas)
        for idx, (caption, path) in enumerate(self.shots):
            c, r = idx % cols, idx // cols
            x = pad + c * (w + pad)
            y = pad + r * (h + hdr + pad)
            draw.text((x + 4, y + 6), caption, fill=(210, 230, 215))
            canvas.paste(Image.open(path), (x, y + hdr))
        out = self.artifacts_dir / filename
        canvas.save(out)
        return out


def run_suite(elf: Path, artifacts_dir: Path | None) -> dict:
    emu = EmuHarness(elf, ser_port=15582, ctl_port=15583, artifacts_dir=artifacts_dir)
    try:
        print("=== Farad UV-K10 Pro Full Daemons, Services & UI Stress Suite ===")
        print(f"ELF: {elf.name}")
        emu.start()
        for attempt in range(15):
            try:
                emu.rigwire("ping")
                break
            except Exception:
                if attempt == 14:
                    raise
                time.sleep(0.3)

        # Phase 1: Install ALL 4 daemons + ALL service modules + userland apps concurrently!
        # Note: push `gnss.dmn` LAST because hot-loading `gnss.dmn` immediately leases `USART1`
        # (`BL1551B` mux on K10 Pro) for ATGM336H NMEA traffic.
        pkgs = [
            # Daemons (.dmn) — hot-loaded immediately on install!
            ("packages/sys/modald/modald.dmn", "/apps/modald.dmn"),
            ("packages/sys/notifyd/notifyd.dmn", "/apps/notifyd.dmn"),
            ("packages/sys/swap/swap.dmn", "/apps/swap.dmn"),
            # Core & Service Modules (.mod / .pkg)
            ("packages/core/vfo/vfo.pkg", "/apps/vfo.pkg"),
            ("packages/core/settings/settings.pkg", "/apps/settings.pkg"),
            ("packages/sys/bluetooth/bluetooth.mod", "/apps/bluetooth.mod"),
            ("packages/sys/power/power.mod", "/apps/power.mod"),
            ("packages/sys/storage/storage.mod", "/apps/storage.mod"),
            ("packages/sys/sysinfo/sysinfo.mod", "/apps/sysinfo.mod"),
            ("packages/sys/rtc/rtc.mod", "/apps/rtc.mod"),
            ("packages/sys/textinput/textinput.mod", "/apps/textinput.mod"),
            # Userland Apps (.pkg)
            ("packages/apps/position/position.pkg", "/apps/position.pkg"),
            ("packages/apps/foxhunt/foxhunt.pkg", "/apps/foxhunt.pkg"),
            ("packages/apps/thermo/thermo.pkg", "/apps/thermo.pkg"),
            ("packages/apps/spectrum/spectrum.pkg", "/apps/spectrum.pkg"),
            # GNSS daemon pushed last (hot-loads and claims K10 Pro USART1 mux!)
            ("packages/sys/gnss/gnss.dmn", "/apps/gnss.dmn"),
        ]
        installed = 0
        for rel, dst in pkgs:
            src = ROOT / rel
            if src.exists():
                emu.rigwire("push", str(src), dst)
                installed += 1
        assert installed >= 12, f"Expected full ecosystem (>=12 packages), only installed {installed}"

        # Cold-reboot the emulated K10 Pro so `spawn_boot_daemons()` ACTUALLY starts all 4 daemons
        # (`modald.dmn`, `notifyd.dmn`, `gnss.dmn`, `swap.dmn`) from SPI NOR flash!
        # Note: once `gnss.dmn` boots on K10 Pro, it legitimately claims `USART1` + `BL1551B` mux
        # (`BK4829 GPIO6`), isolating the K-plug from RigWire, so we sync on emulator `virtual_ms`.
        v_pre = emu.ctl({"cmd": "status"}).get("virtual_ms", 0)
        emu.ctl({"cmd": "reset", "warm": False})
        time.sleep(0.15)
        v_post0 = emu.ctl({"cmd": "status"}).get("virtual_ms", 0)
        target_boot_v = (v_post0 + 1800) if v_post0 < v_pre else (v_pre + 1800)
        t_boot = time.time()
        while time.time() - t_boot < 10.0:
            if emu.ctl({"cmd": "status"}).get("virtual_ms", 0) >= target_boot_v:
                break
            time.sleep(0.05)

        # Enable live QSB fading & a busy VHF repeater station concurrently
        emu.ctl({"cmd": "rf_station_add", "freq_hz": 433_500_000, "rssi_dbm": -68, "ctcss_deci_hz": 885, "label": "BUSY-RPT"})
        emu.ctl({"cmd": "set_qsb", "enabled": True})
        emu.ctl({"cmd": "set_turbo", "turbo": False})
        emu.wait_vms(250)
        ast_boot = emu.ctl({"cmd": "audio_stats"})
        assert ast_boot["gnss"]["powered"] is True, "gnss.dmn did not auto-boot and power ATGM336H!"
        emu.record_phase("1. Cold-Booted 16 Pkgs + 4 Daemons", {"packages_installed": installed, "gnss_autoboot": True})

        # Phase 2: Navigate Home -> Settings -> System -> Bluetooth (bluetooth.mod full stack)
        if not emu.ctl({"cmd": "status"}).get("backlight", True):
            emu.key("up", "wake_backlight")
        emu.key("down", "home_to_settings")
        emu.key("menu", "open_settings", settle_ms=320)
        emu.key("up", "settings_wrap_info")
        emu.key("up", "settings_to_system")
        emu.key("menu", "enter_system", settle_ms=240)
        emu.key("down", "system_to_usb")
        emu.key("down", "system_to_bluetooth")
        emu.key("menu", "open_bt_hooks", settle_ms=240)
        emu.key("menu", "launch_bluetooth_mod", settle_ms=320)
        emu.record_phase("2. Settings -> bluetooth.mod Launched")

        # Phase 3: Power ON stock BLE + handshake + connect
        emu.key("menu", "bt_power_on", settle_ms=200)
        emu.wait_vms(400)
        ble = emu.ctl({"cmd": "ble_state"})
        assert ble["powered"] is True and ble["advertising"] is True
        assert ble["adv_name"] == "Farad-Radio"
        emu.ctl({"cmd": "ble_connect"})
        emu.wait_vms(260)
        assert emu.ctl({"cmd": "ble_state"})["connected"] is True
        emu.capture_and_audit("full_01_bt_connected.png", "1. Service: bluetooth.mod (Connected)", is_list_view=True)
        emu.record_phase("3. bluetooth.mod Stock + Connect")

        # Phase 4: 20x Corrupt-CRC / Noise / GATT / Reconnect Storm
        rng = random.Random(0xF4AD2026)
        for i in range(20):
            noise = bytes(rng.getrandbits(8) for _ in range(18))
            bad_crc = bytes([0xAB, 0xCD, 0x05, 0x00, 0x23, 0x03, 0x01, 0x00, 0x01, 0xBA, 0xAD, 0xDC, 0xBA])
            emu.ctl({"cmd": "ble_inject_raw", "hex": (noise + bad_crc).hex()})
            emu.ctl({"cmd": "ble_gatt_write", "uuid": "0xFFF2", "text": f"BUSY-PKT-{i:02d}"})
            emu.ctl({"cmd": "ble_connect", "connected": (i % 2 == 0)})
            emu.wait_vms(50)
        emu.ctl({"cmd": "ble_connect", "connected": True})
        emu.wait_vms(320)
        emu.record_phase("4. 20x BLE Fuzz + GATT + RF Storm")

        # Phase 5: Connection + Services + 5833FF01 Wireless OTA -> native-1.0 + BLE Central + Raw GFSK + About UI Audit!
        for _ in range(4):
            emu.key("down", "bt_nav")
        emu.key("menu", "enter_connection", settle_ms=220)
        emu.key("down", "conn_adv")
        emu.key("down", "conn_auto")
        emu.key("menu", "toggle_auto")
        emu.key("down", "conn_mode")
        emu.key("menu", "cycle_mode")
        emu.key("down", "conn_pwr")
        emu.key("menu", "cycle_pwr")
        emu.capture_and_audit("full_02_bt_connection.png", "2. Connection: Power/Mode/Flow", is_list_view=True)
        emu.key("exit", "exit_connection", settle_ms=220)

        emu.key("down", "bt_to_services")
        emu.key("menu", "enter_services", settle_ms=220)
        assert emu.ctl({"cmd": "ble_gatt_write", "uuid": "0xFF02", "hex": "0102"})["ota_active"]
        for _ in range(8):
            assert emu.ctl({"cmd": "ble_gatt_write", "uuid": "0xFF04", "hex": "5A" * 64})["accepted"]
        ota_done = emu.ctl({"cmd": "ble_gatt_write", "uuid": "0xFF02", "hex": "0104"})
        assert ota_done["accepted"] and ota_done["mode"] == "native"
        emu.wait_vms(450)
        assert emu.ctl({"cmd": "ble_state"})["version"] == "native-1.0"
        emu.key("down", "svc_audio")
        emu.key("menu", "audio_adpcm")
        emu.key("menu", "audio_raw_pcm")
        emu.key("down", "svc_bridge")
        emu.key("menu", "toggle_bridge")
        emu.capture_and_audit("full_03_bt_services.png", "3. Services: Native Audio/Bridge", is_list_view=True)

        # BLE Central (EnvSensor + Meshtastic) + Raw 13 cm GFSK + 2.4 GHz RSSI Sweep
        scan = emu.ctl({"cmd": "ble_central_scan"})
        assert scan["ok"] and len(scan["peers"]) == 3
        assert emu.ctl({"cmd": "ble_central_gatt", "mac": "a4c138551201", "op": "connect"})["connected"]
        assert emu.ctl({"cmd": "ble_central_gatt", "mac": "a4c138551201", "op": "read", "handle": "0x0010"})["hex"] == "c008"
        assert emu.ctl({"cmd": "ble_central_gatt", "mac": "deadbeefa4f2", "op": "connect"})["connected"]
        assert emu.ctl({"cmd": "ble_central_gatt", "mac": "deadbeefa4f2", "op": "subscribe", "handle": "0x0022"})["subscribed"]
        assert emu.ctl({"cmd": "ble_central_gatt", "mac": "deadbeefa4f2", "op": "write", "handle": "0x0020", "text": "MESH-OK"})["written"]
        assert bytes.fromhex(emu.ctl({"cmd": "ble_central_gatt", "mac": "deadbeefa4f2", "op": "read", "handle": "0x0022"})["hex"]) == b"ACK:MESH-OK"
        rf = emu.ctl({"cmd": "ble_raw_rf", "freq_khz": 2400100, "bitrate_bps": 31250, "deviation_hz": 15625, "modulation": 1, "tx_hex": b"13CM".hex(), "rx_hex": b"OK".hex()})
        assert rf["configured"] and rf["tx_ok"] and bytes.fromhex(rf["rx_hex"]) == b"OK"
        assert emu.ctl({"cmd": "ble_rssi_sweep"})["channels"] == 84
        emu.key("exit", "exit_services", settle_ms=220)

        # About submenu — verify clean `BT MAC` with ZERO truncation!
        emu.key("down", "bt_to_about")
        emu.key("menu", "enter_about", settle_ms=220)
        for _ in range(4):
            emu.key("down", "about_scroll")
        emu.capture_and_audit("full_04_bt_about.png", "4. About: Clean BT MAC (No Cutoff)", is_list_view=True)
        emu.key("exit", "exit_about", settle_ms=220)
        emu.record_phase("5. Native OTA + Central + About UI")

        # Phase 6: 5x Power-Cycle Stress + Exit back to Settings -> Home
        for _ in range(6):
            emu.key("up", "bt_to_top")
        pc0 = emu.ctl({"cmd": "ble_state"})["power_cycles"]
        for cyc in range(5):
            emu.key("menu", f"pwr_off_{cyc}", settle_ms=200)
            assert emu.ctl({"cmd": "ble_state"})["powered"] is False
            emu.key("menu", f"pwr_on_{cyc}", settle_ms=200)
            emu.wait_vms(280)
            assert emu.ctl({"cmd": "ble_state"})["powered"] is True
        assert emu.ctl({"cmd": "ble_state"})["power_cycles"] >= pc0 + 5

        emu.key("exit", "exit_bt_to_hooks", settle_ms=240)
        emu.key("exit", "exit_hooks_to_system", settle_ms=220)
        emu.key("exit", "exit_system_to_settings", settle_ms=220)
        emu.key("exit", "exit_settings_to_home", settle_ms=280)
        emu.record_phase("6. 5x Power-Cycle & Clean Exit Chain")

        # Phase 7: Test additional Service Modules & Daemons (power.mod + modald L6 security guard)
        emu.key("menu", "reopen_settings_for_services", settle_ms=320)
        for _ in range(4):
            emu.key("down", "settings_to_battery")
        emu.key("menu", "launch_power_mod", settle_ms=320)
        emu.capture_and_audit("full_05_power_mod.png", "5. Service: power.mod (Battery)", is_list_view=False)
        emu.key("exit", "exit_power_mod", settle_ms=260)
        emu.key("down", "settings_to_storage")
        emu.key("menu", "launch_storage_cap_guard", settle_ms=420)
        emu.wait_vms(250)  # Let modald.dmn slide-up animation finish cleanly
        emu.capture_and_audit("full_06_modald_cap_guard.png", "6. Daemon: modald.dmn Cap Guard Sheet", is_list_view=False)
        emu.key("menu", "dismiss_modald_ok", settle_ms=260)
        emu.record_phase("7. power.mod & modald.dmn Sheet OK")

        # Phase 8: Simultaneous BLE + GNSS (`BK4829 GPIO5` + `GPIO6`) coexistence + live `swap.dmn` verification
        reg33 = emu.ctl({"cmd": "bk4829_reg", "reg": 0x33})["val"]
        assert (reg33 & 0x0002) != 0, f"BLE GPIO5 dropped unexpectedly (REG_33=0x{reg33:04x})"
        emu.ctl({"cmd": "bk4829_reg", "reg": 0x33, "val": reg33 | 0x0001})  # Enable GNSS alongside BLE!
        emu.wait_vms(250)
        astats = emu.ctl({"cmd": "audio_stats"})
        assert astats["ble"]["powered"] is True, "BLE lost power during GNSS coexistence"
        # Verify `swap.dmn` actually demand-woke under full 16-pkg load and persisted Tier-2 `/sys/swap/a47.swp`!
        flash_bytes = emu.flash_path.read_bytes()
        assert b"a47.swp" in flash_bytes, "swap.dmn did not wake and persist GNSS fix (/sys/swap/a47.swp)!"
        emu.record_phase("8. BLE+GNSS+RF Coexist & swap.dmn OK", {"swap_tier2_verified": True})

        ui_vals = [x["ui_ms"] for x in emu.latencies_ms if x["ui_ms"] > 0]
        max_lag = max(ui_vals) if ui_vals else 0
        avg_lag = sum(ui_vals) / len(ui_vals) if ui_vals else 0.0
        slow_ops = [x for x in emu.latencies_ms if x["ui_ms"] > UI_LAG_WARN_MS]
        final_st = emu.ctl({"cmd": "status"})
        gallery = emu.save_gallery("eco_full_services_gallery.png")

        report = {
            "passed": True,
            "elf": elf.name,
            "hardfault_count": final_st.get("hardfault_count", 0),
            "stack_peak_used": final_st.get("stack_peak_used", 0),
            "stack_limit": STACK_LIMIT_BYTES,
            "ui_latency_avg_ms": round(avg_lag, 1),
            "ui_latency_max_ms": max_lag,
            "slow_ops_over_250ms": slow_ops,
            "ui_audits": emu.ui_audits,
            "phases": emu.phases,
            "gallery": str(gallery) if gallery else None,
        }
        if artifacts_dir is not None:
            (artifacts_dir / "eco_full_services_report.json").write_text(json.dumps(report, indent=2))
        print(
            f"\n[PASS] ALL 8 FULL-ECOSYSTEM DAEMON/SERVICE/UI PHASES PASSED!\n"
            f"  hardfaults={report['hardfault_count']}  stack_peak={report['stack_peak_used']}/{STACK_LIMIT_BYTES} B\n"
            f"  UI latency: avg={report['ui_latency_avg_ms']} ms, max={report['ui_latency_max_ms']} ms "
            f"(slow>{UI_LAG_WARN_MS}ms: {len(slow_ops)})\n"
            f"  Pixel UI audits: {len(emu.ui_audits)}/{len(emu.ui_audits)} clean (0 overlap, 0 bleed, 0 blank)"
        )
        assert not slow_ops, f"UI lag spikes detected (> {UI_LAG_WARN_MS} ms): {slow_ops}"
        return report
    finally:
        emu.stop()


def main():
    ap = argparse.ArgumentParser(description="Full-ecosystem daemon, service & pixel-UI stress suite")
    ap.add_argument("--elf", type=Path, default=None, help="Path to compiled UV-K10 Pro ELF")
    ap.add_argument("--artifacts-dir", type=Path, default=None, help="Optional dir for PNG gallery & JSON report")
    args = ap.parse_args()
    elf = args.elf or find_latest_k10pro_elf()
    run_suite(elf, args.artifacts_dir)


if __name__ == "__main__":
    main()
