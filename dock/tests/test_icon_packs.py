"""Unit tests for multi-set System UI icon packs, live preview rendering, and provisioning."""

from __future__ import annotations

import json
import subprocess
import sys
import unittest
from pathlib import Path

ROOT_DIR = Path(__file__).resolve().parents[2]
TOOLS_DIR = ROOT_DIR / "tools"
DOCK_SRC = ROOT_DIR / "dock" / "src"
for p in (str(DOCK_SRC), str(TOOLS_DIR)):
    if p not in sys.path:
        sys.path.insert(0, p)

import kernfs_mount  # noqa: E402
from farad_dock.device import media  # noqa: E402


class TestIconPacksAndProvisioning(unittest.TestCase):
    def test_all_four_system_icon_themes_compiled_and_distinct(self) -> None:
        packs = media.discover_local_icon_packs()
        themes = {p["theme_id"]: p for p in packs if p["role"] == "sys_theme"}
        self.assertEqual(set(themes.keys()), {"classic", "bold", "minimal", "retro"})

        crcs = set()
        counts = set()
        for tid, pk in themes.items():
            self.assertTrue(pk["valid"], tid)
            self.assertEqual(pk["width"], 8, tid)
            self.assertEqual(pk["height"], 8, tid)
            self.assertEqual(pk["base_id"], 22, tid)
            self.assertEqual(pk["remote_path"], media.SYS_ICONS_PATH, tid)
            counts.add(pk["count"])
            crcs.add(pk["crc32"])

        self.assertEqual(len(counts), 1, "All system icon themes must cover identical glyph count")
        self.assertGreaterEqual(next(iter(counts)), 100)
        self.assertEqual(len(crcs), 4, "Each icon theme must produce visually distinct glyphs")

    def test_render_icn_preview_rgba_for_8x8_and_16x16_packs(self) -> None:
        packs = media.discover_local_icon_packs()
        self.assertGreaterEqual(len(packs), 5)
        for pk in packs:
            raw = Path(pk["path"]).read_bytes()
            w, h, rgba = media.render_icn_preview_rgba(raw, max_glyphs=6, scale=2)
            self.assertGreater(w, 0, pk["name"])
            self.assertEqual(h, pk["height"] * 2, pk["name"])
            self.assertEqual(len(rgba), w * h * 4, pk["name"])
            # Ensure at least one foreground pixel was rendered (non-blank preview)
            self.assertTrue(any(rgba[i + 3] == 255 for i in range(0, len(rgba), 4)), pk["name"])

        self.assertEqual(media.render_icn_preview_rgba(b"not-an-icn"), (0, 0, b""))

    def test_provision_icon_packs_and_detect_active_theme_switch(self) -> None:
        mem_fs = kernfs_mount.MemoryFsBackend()
        self.assertFalse(media.detect_active_sys_icon_theme(mem_fs)["installed"])

        # Provision 'bold' theme + symbol kits
        n = media.provision_icon_packs(mem_fs, sys_theme="bold")
        self.assertGreaterEqual(n, 2)
        active = media.detect_active_sys_icon_theme(mem_fs)
        self.assertTrue(active["installed"])
        self.assertEqual(active["theme_id"], "bold")

        # Hot-swap to 'minimal' theme
        media.provision_icon_packs(mem_fs, sys_theme="minimal")
        active2 = media.detect_active_sys_icon_theme(mem_fs)
        self.assertEqual(active2["theme_id"], "minimal")

        # Custom /sys/icons.icn reports 'custom' cleanly
        mem_fs.write_bytes(media.SYS_ICONS_PATH, b"ICN1" + b"\x00" * 32)
        active3 = media.detect_active_sys_icon_theme(mem_fs)
        self.assertTrue(active3["installed"])
        self.assertEqual(active3["theme_id"], "custom")

    def test_cli_provision_icons_only_dry_run_json(self) -> None:
        res = subprocess.run(
            [sys.executable, str(TOOLS_DIR / "provision.py"), "--icons-only", "--icons", "retro", "--dry-run", "--json"],
            cwd=str(ROOT_DIR),
            capture_output=True,
            text=True,
            check=True,
        )
        items = json.loads(res.stdout)
        remotes = {it["remote"]: it for it in items}
        self.assertIn("/sys/icons.icn", remotes)
        self.assertEqual(remotes["/sys/icons.icn"]["item"], "icons:retro")
        self.assertIn("/sys/icons/symbols.icn", remotes)

    def test_safety_policy_allows_sys_media_and_blocks_calibration(self) -> None:
        policy = kernfs_mount.SafetyPolicy(allow_sys_write=False)
        for allowed in (
            "/sys/icons.icn",
            "/sys/icons/symbols.icn",
            "/sys/fonts/tiny5.fnt",
        ):
            policy.check_write(allowed, b"ICN1" + b"\x00" * 16)
            policy.check_delete(allowed)

        for blocked in ("/sys/calib.dat", "/sys/calib.sig", "/sys/hw.cfg"):
            with self.assertRaises(PermissionError):
                policy.check_write(blocked, b"\x00" * 16)
            with self.assertRaises(PermissionError):
                policy.check_delete(blocked)


if __name__ == "__main__":
    unittest.main()
