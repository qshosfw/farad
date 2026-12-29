"""Unit tests for Farad's mechanical platform guardrails (`check_firmware_invariants.py` & `check_boards.py`)."""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import boards  # noqa: E402
import check_boards  # noqa: E402
import check_firmware_invariants as inv  # noqa: E402


class TestMechanicalGuardrails(unittest.TestCase):
    def test_nda_hygiene_passes_on_repo(self) -> None:
        self.assertEqual(inv.check_nda_and_cleanroom_hygiene(), [])

    def test_content_sniffer_detects_disguised_schematics_and_secrets(self) -> None:
        cases = [
            ("disguised.txt", b"%PDF-1.7\n%vendor datasheet\n", "PDF"),
            ("notes.md", b"(kicad_sch (version 20231120) (generator eeschema))\n", "KiCad"),
            ("blob.dat", b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1\x00\x00\x00\x00", "OLE2"),
            ("cam.txt", b"G04 Layer*\n%FSLAX46Y46*%\n%MOMM*%\n", "Gerber"),
            ("dump.txt", b":10000000214601360121470136007EFE09D2190140\n" * 4, "Intel HEX"),
            ("key.txt", b"-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG\n", "PEM"),
            ("doc.txt", b"Header\nPROPRIETARY AND CONFIDENTIAL - DO NOT SHARE\n", "NDA"),
        ]
        with tempfile.TemporaryDirectory() as td:
            for name, payload, expected in cases:
                p = Path(td) / name
                p.write_bytes(payload)
                got = inv.sniff_confidential_or_schematic(p, rel=name)
                self.assertIsNotNone(got, f"failed to detect {name}")
                assert got is not None
                self.assertIn(expected, got)

            clean = Path(td) / "clean.rs"
            clean.write_text("pub fn add(a: u32, b: u32) -> u32 { a + b }\n", encoding="utf-8")
            self.assertIsNone(inv.sniff_confidential_or_schematic(clean, rel="clean.rs"))

    def test_stall_budget_regex_catches_blocking_waits(self) -> None:
        m = inv.STALL_CALL_RE.search("py32_hal::delay::delay_ms(50);")
        self.assertIsNotNone(m)
        assert m is not None
        self.assertEqual(int(m.group(1)), 50)
        self.assertGreater(int(m.group(1)), inv.STALL_BUDGETS["delay_ms"])

    def test_shared_register_steal_regex(self) -> None:
        self.assertIsNotNone(inv.SHARED_REG_STEAL_RE.search("unsafe { (*RCC::ptr()).ahbenr.modify(...) }"))
        self.assertIsNotNone(inv.SHARED_REG_STEAL_RE.search("let p = Peripherals::steal();"))
        self.assertIsNone(inv.SHARED_REG_STEAL_RE.search("cortex_m::interrupt::free(|_| rcc_enable())"))

    def test_generic_first_token_regex(self) -> None:
        self.assertIsNotNone(inv.GENERIC_BANNED_BOARD_RE.search('let s = "UV-K1";'))
        self.assertIsNotNone(inv.GENERIC_BANNED_BOARD_RE.search("use py32f071::Peripherals;"))
        self.assertIsNone(inv.GENERIC_BANNED_BOARD_RE.search("let cap = Cap::RadioRx;"))

    def test_protocol_id_sync_passes(self) -> None:
        self.assertEqual(inv.check_protocol_id_sync(), [])

    def test_platforms_and_boards_cross_validate(self) -> None:
        platforms = boards.discover_platforms()
        self.assertIn("puya.py32f071xB", platforms)
        self.assertIn("mvsilicon.ap8048", platforms)
        self.assertEqual(check_boards.check_all_boards(), [])
        buildable = [b.display for b in boards.buildable_boards()]
        self.assertIn("UV-K1", buildable)
        self.assertIn("UV-K10Pro", buildable)

    def test_board_validator_rejects_platform_mismatch(self) -> None:
        platforms = check_boards.load_platforms()
        bad_toml = """
schema = 1
id = "test.bad"
mcu = "puya.py32f071xB"
isa = "armv7m"
clock_hz = 48_000_000

[flash]
internal_base = 0x0800_0000
internal_bytes = 131_072
bootloader_bytes = 10_240
app_origin = 0x0800_2800
app_limit = 120_832
erase_bytes = 4_096
page_bytes = 256

[sram]
base = 0x2000_0000
bytes = 16_384

[tx_safety]
pa_kill_mechanism = "test"
reset_default = "off"
ptt_pin = "PB10"
boot_release_required = true

[pins]
ptt = "PB10"

[[rf.chain]]
id = 0
chip = "test"
bands_hz = [[144_000_000, 148_000_000]]

[build]
display = "BAD"
buildable = false
"""
        with tempfile.TemporaryDirectory() as td:
            p = Path(td) / "board.toml"
            p.write_text(bad_toml, encoding="utf-8")
            # Override ROOT temporarily only for relative_to display
            orig_root = check_boards.ROOT
            try:
                check_boards.ROOT = Path(td)
                errs = check_boards.validate_board_toml(p, platforms=platforms)
            finally:
                check_boards.ROOT = orig_root
            self.assertTrue(any("disagrees with platform.toml" in e for e in errs), errs)


if __name__ == "__main__":
    unittest.main()
