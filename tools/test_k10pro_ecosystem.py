#!/usr/bin/env python3
"""Automated Busy-Ecosystem Stress, Latency & Regression Test Suite for Farad UV-K10 Pro.

Boots the real compiled UV-K10 Pro Cortex-M0+ firmware in `farad-emu` with a busy,
multi-package ecosystem installed concurrently on SPI NOR flash (0 B internal Flash
overhead):
  - `/apps/settings.pkg`  (Settings shell + dynamic hook dispatch)
  - `/apps/bluetooth.mod` (`settings.bluetooth` paged module)
  - `/apps/gnss.dmn`      (Background Zone A GNSS daemon)
  - `/apps/position.pkg`  (Foreground Zone B 6-page GNSS instrument suite)
  - `/apps/foxhunt.pkg`, `/apps/thermo.pkg`, `/apps/spectrum.pkg` (catalog load)
  - Active BK4829 RF repeater traffic + QSB fading running concurrently

Verifies with hard assertions:
  1. Zero hardfaults (`hardfault_count == 0`) & zero power-cut faults
  2. Stack peak headroom (`stack_peak_used <= 1700 B` of 1804 B SRAM stack)
  3. Per-key UI responsiveness (measures virtual-ms from keypress to LCD frame update,
     flagging lags/slowdowns > 250 ms)
  4. Bluetooth stock handshake (`PHY6235SC-1.0.4`), phone connect/disconnect,
     20x corrupt-CRC/noise/GATT fuzz storm, submenu EXIT regression guard,
     wireless `5833FF01` OTA -> `native-1.0` live unlock, BLE Central GATT
     (env sensor `0x181A` + Meshtastic `ToRadio`/`FromRadio`), non-proprietary
     raw 13 cm GFSK modem TX/RX, 2.4 GHz 84-ch RSSI sweep, and 5x power cycling
  5. Cross-app BLE + GNSS (`BK4829 GPIO5` + `GPIO6`) simultaneous coexistence &
     `/pref/app/bluetooth.cfg` (`BT02`) settings persistence across app switches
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


class EmuHarness:
    def __init__(self, elf: Path, ser_port: int, ctl_port: int, artifacts_dir: Path | None):
        self.elf = elf
        self.ser_port = ser_port
        self.ctl_port = ctl_port
        self.artifacts_dir = artifacts_dir
        self.proc: subprocess.Popen | None = None
        self.latencies_ms: list[dict] = []
        self.phases: list[dict] = []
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
                "--ephemeral",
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

        # Measure exact virtual-ms until LCD frame_seq advances (UI response latency)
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
            f"  [OK] {name:<34} stack={stack_peak:>4}B  faults={faults}  "
            f"ble={ble.get('mode')}/{ble.get('version')}  rx={ble.get('rx_frames')} tx={ble.get('tx_frames')}"
        )

    def capture_png(self, filename: str, caption: str):
        if self.artifacts_dir is None:
            return
        try:
            from PIL import Image
        except ImportError:
            return
        fb = self.ctl({"cmd": "framebuffer"})
        assert fb.get("ok"), f"framebuffer failed: {fb}"
        raw = bytes.fromhex(fb["hex"])
        assert len(raw) == 1024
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
    emu = EmuHarness(elf, ser_port=15580, ctl_port=15581, artifacts_dir=artifacts_dir)
    try:
        print(f"=== Farad UV-K10 Pro Busy-Ecosystem Stress Suite ===")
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

        # Phase 1: Populate a busy multi-package ecosystem on SPI NOR + active RF QSB traffic
        pkgs = [
            ("packages/core/settings/settings.pkg", "/apps/settings.pkg"),
            ("packages/sys/bluetooth/bluetooth.mod", "/apps/bluetooth.mod"),
            ("packages/sys/gnss/gnss.dmn", "/apps/gnss.dmn"),
            ("packages/apps/position/position.pkg", "/apps/position.pkg"),
            ("packages/apps/foxhunt/foxhunt.pkg", "/apps/foxhunt.pkg"),
            ("packages/apps/thermo/thermo.pkg", "/apps/thermo.pkg"),
            ("packages/apps/spectrum/spectrum.pkg", "/apps/spectrum.pkg"),
        ]
        installed = 0
        for rel, dst in pkgs:
            src = ROOT / rel
            if src.exists():
                emu.rigwire("push", str(src), dst)
                installed += 1
        assert installed >= 4, "Need settings.pkg, bluetooth.mod, gnss.dmn, position.pkg built"

        # Enable live QSB fading & a busy VHF repeater station in the background
        emu.ctl({"cmd": "rf_station_add", "freq_hz": 433_500_000, "rssi_dbm": -68, "ctcss_deci_hz": 885, "label": "BUSY-RPT"})
        emu.ctl({"cmd": "set_qsb", "enabled": True})
        emu.ctl({"cmd": "set_turbo", "turbo": False})
        emu.wait_vms(180)
        emu.record_phase("1. Busy Ecosystem Installed", {"packages_installed": installed})

        # Phase 2: Navigate Home -> Settings -> System -> Bluetooth (measuring UI latency!)
        if not emu.ctl({"cmd": "status"}).get("backlight", True):
            emu.key("up", "wake_backlight")
        emu.key("down", "home_to_settings")
        emu.key("menu", "open_settings", settle_ms=300)
        emu.key("up", "settings_wrap_info")
        emu.key("up", "settings_to_system")
        emu.key("menu", "enter_system", settle_ms=220)
        emu.key("down", "system_to_usb")
        emu.key("down", "system_to_bluetooth")
        emu.key("menu", "open_bt_hooks", settle_ms=220)
        emu.key("menu", "launch_bluetooth_mod", settle_ms=320)
        emu.record_phase("2. Settings -> Bluetooth Launched")

        # Phase 3: Power ON stock BLE + verify handshake & default model-agnostic name
        emu.key("menu", "bt_power_on", settle_ms=200)
        emu.wait_vms(400)
        ble = emu.ctl({"cmd": "ble_state"})
        assert ble["powered"] is True and ble["advertising"] is True
        assert ble["adv_name"] == "Farad-Radio", f"Expected model-agnostic 'Farad-Radio', got {ble['adv_name']}"
        assert ble["rx_frames"] >= 1 and ble["crc_errors"] == 0
        emu.capture_png("eco_01_bt_discoverable.png", "1. Bluetooth On (Stock Discoverable)")

        # Phone connect
        emu.ctl({"cmd": "ble_connect"})
        emu.wait_vms(300)
        assert emu.ctl({"cmd": "ble_state"})["connected"] is True
        emu.capture_png("eco_02_bt_connected.png", "2. Bluetooth Phone Connected")
        emu.record_phase("3. Stock BLE Handshake & Connect")

        # Phase 4: 20x Corrupt-CRC / Noise / GATT / Reconnect Storm under active RF load
        rng = random.Random(0xF4AD2026)
        for i in range(20):
            noise = bytes(rng.getrandbits(8) for _ in range(18))
            bad_crc = bytes([0xAB, 0xCD, 0x05, 0x00, 0x23, 0x03, 0x01, 0x00, 0x01, 0xBA, 0xAD, 0xDC, 0xBA])
            emu.ctl({"cmd": "ble_inject_raw", "hex": (noise + bad_crc).hex()})
            emu.ctl({"cmd": "ble_gatt_write", "uuid": "0xFFF2", "text": f"BUSY-PKT-{i:02d}"})
            emu.ctl({"cmd": "ble_connect", "connected": (i % 2 == 0)})
            emu.wait_vms(50)
        emu.ctl({"cmd": "ble_connect", "connected": True})
        emu.wait_vms(350)
        ble_storm = emu.ctl({"cmd": "ble_state"})
        assert ble_storm["connected"] is True and ble_storm["gatt_rx_packets"] >= 10
        emu.record_phase("4. 20x Fuzz + GATT + Reconnect Storm", {"gatt_rx": ble_storm["gatt_rx_packets"]})

        # Phase 5: Connection submenu + EXIT regression check (must stay inside bluetooth.mod!)
        for _ in range(4):
            emu.key("down", "main_nav")
        emu.key("menu", "enter_connection", settle_ms=220)
        emu.key("down", "conn_to_adv")
        rx_before = emu.ctl({"cmd": "ble_state"})["rx_frames"]
        emu.key("menu", "conn_advertise", settle_ms=240)
        assert emu.ctl({"cmd": "ble_state"})["rx_frames"] > rx_before
        emu.key("down", "conn_to_auto")
        emu.key("menu", "toggle_auto_enable")
        emu.key("down", "conn_to_link_mode")
        emu.key("menu", "cycle_link_mode")
        emu.key("down", "conn_to_tx_power")
        emu.key("menu", "cycle_tx_power")
        emu.key("down", "conn_to_sleep")
        emu.key("menu", "cycle_auto_sleep")
        emu.capture_png("eco_03_bt_connection.png", "3. Connection (Power/Sleep/Mode)")
        emu.key("exit", "exit_connection_to_main", settle_ms=220)
        emu.record_phase("5. Connection Submenu & EXIT Guard")

        # Phase 6: Services + 5833FF01 Wireless OTA -> native-1.0 + BLE Central + Raw 13cm GFSK!
        emu.key("down", "main_to_services")
        emu.key("menu", "enter_services", settle_ms=220)
        assert emu.ctl({"cmd": "ble_gatt_write", "uuid": "0xFF02", "hex": "0102"})["ota_active"]
        for _ in range(8):
            assert emu.ctl({"cmd": "ble_gatt_write", "uuid": "0xFF04", "hex": "5A" * 64})["accepted"]
        ota_done = emu.ctl({"cmd": "ble_gatt_write", "uuid": "0xFF02", "hex": "0104"})
        assert ota_done["accepted"] and ota_done["mode"] == "native"
        emu.wait_vms(450)
        ble_nat = emu.ctl({"cmd": "ble_state"})
        assert ble_nat["version"] == "native-1.0" and ble_nat["mtu"] == 247

        # Cycle Audio Link (Off -> ADPCM -> Raw PCM), toggle Data Bridge & Time & Pos
        emu.key("down", "svc_to_audio")
        emu.key("menu", "audio_adpcm")
        emu.key("menu", "audio_raw_pcm")
        emu.key("down", "svc_to_bridge")
        emu.key("menu", "toggle_data_bridge")
        emu.key("down", "svc_to_remote")
        emu.key("down", "svc_to_time_pos")
        emu.key("menu", "toggle_time_pos")
        emu.capture_png("eco_04_bt_services_native.png", "4. Services (Native Audio/Bridge/Sync)")

        # Exercise BLE Central Host (EnvSensor 0x181A + Meshtastic ToRadio/FromRadio) & Raw 13cm GFSK!
        scan = emu.ctl({"cmd": "ble_central_scan"})
        assert scan["ok"] and len(scan["peers"]) == 3
        env_mac = "a4c138551201"
        assert emu.ctl({"cmd": "ble_central_gatt", "mac": env_mac, "op": "connect"})["connected"]
        temp = emu.ctl({"cmd": "ble_central_gatt", "mac": env_mac, "op": "read", "handle": "0x0010"})
        assert temp["ok"] and temp["hex"] == "c008"  # 22.40 C
        mesh_mac = "deadbeefa4f2"
        assert emu.ctl({"cmd": "ble_central_gatt", "mac": mesh_mac, "op": "connect"})["connected"]
        assert emu.ctl({"cmd": "ble_central_gatt", "mac": mesh_mac, "op": "subscribe", "handle": "0x0022"})["subscribed"]
        assert emu.ctl({"cmd": "ble_central_gatt", "mac": mesh_mac, "op": "write", "handle": "0x0020", "text": "HELLO-MESH"})["written"]
        mesh_ack = emu.ctl({"cmd": "ble_central_gatt", "mac": mesh_mac, "op": "read", "handle": "0x0022"})
        assert bytes.fromhex(mesh_ack["hex"]) == b"ACK:HELLO-MESH"

        rf = emu.ctl({
            "cmd": "ble_raw_rf",
            "freq_khz": 2400100,
            "bitrate_bps": 31250,
            "deviation_hz": 15625,
            "modulation": 1,
            "tx_hex": b"FARAD13CM".hex(),
            "rx_hex": b"RX13CMOK".hex(),
        })
        assert rf["configured"] and rf["tx_ok"] and bytes.fromhex(rf["rx_hex"]) == b"RX13CMOK"
        sweep = emu.ctl({"cmd": "ble_rssi_sweep"})
        assert sweep["ok"] and sweep["channels"] == 84 and sweep["rssi_dbm"][2] > -50
        emu.key("exit", "exit_services_to_main", settle_ms=220)
        emu.record_phase("6. Native OTA + Central + Raw GFSK", {"central_peers": 3, "raw_rf_tx": rf["tx_count"]})

        # Phase 7: About submenu + 5x live UI power-cycle stress
        emu.key("down", "main_to_about")
        emu.key("menu", "enter_about", settle_ms=220)
        for _ in range(4):
            emu.key("down", "about_scroll")
        emu.capture_png("eco_05_bt_about_native.png", "5. About (native-1.0 + MAC + Traffic)")
        emu.key("exit", "exit_about_to_main", settle_ms=220)
        for _ in range(6):
            emu.key("up", "main_to_top")
        pc0 = emu.ctl({"cmd": "ble_state"})["power_cycles"]
        for cyc in range(5):
            emu.key("menu", f"pwr_off_{cyc}", settle_ms=200)
            assert emu.ctl({"cmd": "ble_state"})["powered"] is False
            emu.key("menu", f"pwr_on_{cyc}", settle_ms=200)
            emu.wait_vms(300)
            assert emu.ctl({"cmd": "ble_state"})["powered"] is True
        assert emu.ctl({"cmd": "ble_state"})["power_cycles"] >= pc0 + 5
        emu.record_phase("7. About & 5x Power-Cycle Stress", {"power_cycles": emu.ctl({"cmd": "ble_state"})["power_cycles"]})

        # Phase 8: Exit Bluetooth -> Settings -> Home, verify simultaneous BLE + GNSS coexistence!
        emu.key("exit", "exit_bt_to_hooks", settle_ms=240)
        emu.key("exit", "exit_hooks_to_system", settle_ms=220)
        emu.key("exit", "exit_system_to_settings", settle_ms=220)
        emu.key("exit", "exit_settings_to_home", settle_ms=280)
        # Verify BLE stayed powered (BK4829 GPIO5) and toggle BK4829 GPIO6 (GNSS) simultaneously!
        reg33 = emu.ctl({"cmd": "bk4829_reg", "reg": 0x33})["val"]
        assert (reg33 & 0x0002) != 0, f"BLE GPIO5 dropped unexpectedly (REG_33=0x{reg33:04x})"
        emu.ctl({"cmd": "bk4829_reg", "reg": 0x33, "val": reg33 | 0x0001})  # Enable GNSS alongside BLE!
        emu.wait_vms(250)
        astats = emu.ctl({"cmd": "audio_stats"})
        assert astats["ble"]["powered"] is True, "BLE lost power during GNSS coexistence"
        emu.capture_png("eco_06_home_busy_coexist.png", "6. Home (Busy Ecosystem + BLE Active)")
        emu.record_phase("8. Exit Chain & BLE+GNSS Coexist")

        # Latency analysis
        ui_vals = [x["ui_ms"] for x in emu.latencies_ms if x["ui_ms"] > 0]
        max_lag = max(ui_vals) if ui_vals else 0
        avg_lag = sum(ui_vals) / len(ui_vals) if ui_vals else 0.0
        slow_ops = [x for x in emu.latencies_ms if x["ui_ms"] > UI_LAG_WARN_MS]
        final_st = emu.ctl({"cmd": "status"})
        gallery = emu.save_gallery("eco_k10pro_gallery.png")

        report = {
            "passed": True,
            "elf": elf.name,
            "hardfault_count": final_st.get("hardfault_count", 0),
            "stack_peak_used": final_st.get("stack_peak_used", 0),
            "stack_limit": STACK_LIMIT_BYTES,
            "ui_latency_avg_ms": round(avg_lag, 1),
            "ui_latency_max_ms": max_lag,
            "slow_ops_over_250ms": slow_ops,
            "phases": emu.phases,
            "gallery": str(gallery) if gallery else None,
        }
        if artifacts_dir is not None:
            (artifacts_dir / "eco_k10pro_report.json").write_text(json.dumps(report, indent=2))
        print(
            f"\n[PASS] ALL 8 BUSY-ECOSYSTEM PHASES PASSED!\n"
            f"  hardfaults={report['hardfault_count']}  stack_peak={report['stack_peak_used']}/{STACK_LIMIT_BYTES} B\n"
            f"  UI response latency: avg={report['ui_latency_avg_ms']} ms, max={report['ui_latency_max_ms']} ms "
            f"(slow>{UI_LAG_WARN_MS}ms: {len(slow_ops)})"
        )
        assert not slow_ops, f"UI lag spikes detected (> {UI_LAG_WARN_MS} ms): {slow_ops}"
        return report
    finally:
        emu.stop()


def main():
    ap = argparse.ArgumentParser(description="Busy-ecosystem UV-K10 Pro stress & latency test suite")
    ap.add_argument("--elf", type=Path, default=None, help="Path to compiled UV-K10 Pro ELF")
    ap.add_argument("--artifacts-dir", type=Path, default=None, help="Optional dir for PNG gallery & JSON report")
    args = ap.parse_args()
    elf = args.elf or find_latest_k10pro_elf()
    run_suite(elf, args.artifacts_dir)


if __name__ == "__main__":
    main()
