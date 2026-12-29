#!/usr/bin/env python3
"""Unit tests for `tools/diag_fault.py` (fault & arena symbolizer)."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import diag_fault  # noqa: E402


class TestDiagFault(unittest.TestCase):
    def test_classify_arena_offsets(self) -> None:
        self.assertIn("below TRANSIENT_ARENA", diag_fault.classify_arena_offset(-16))
        self.assertIn("Zone A daemons or Zone B", diag_fault.classify_arena_offset(0x0800))
        self.assertIn("TOP SCRATCH TAIL", diag_fault.classify_arena_offset(0x1400))
        self.assertIn("TOP SCRATCH TAIL", diag_fault.classify_arena_offset(0x19FF))
        self.assertIn("KERNEL_IO_SCRATCH", diag_fault.classify_arena_offset(0x1A00))
        self.assertIn("KERNEL_IO_SCRATCH", diag_fault.classify_arena_offset(0x1BFF))
        self.assertIn("past arena", diag_fault.classify_arena_offset(0x1C00))

    def test_resolve_relative_offset(self) -> None:
        res = diag_fault.resolve_address("+0x1A00")
        self.assertEqual(res["kind"], "arena_offset")
        self.assertEqual(res["offset"], 0x1A00)
        self.assertIn("KERNEL_IO_SCRATCH", res["diagnosis"])

    def test_resolve_bootloader_region_note(self) -> None:
        res = diag_fault.resolve_address("0x08001000")
        self.assertEqual(res["kind"], "rom")
        self.assertIn("bootloader", res["note"] or "")

    def test_format_fault_frame_handles_missing_and_valid(self) -> None:
        self.assertIn("No hardware fault frame", diag_fault.format_fault_frame(None))
        txt = diag_fault.format_fault_frame([1, 2, 3, 4, 12, 0x08005001, 0x20003420, 0x61000000])
        self.assertIn("HardFault Frame:", txt)
        self.assertIn("PC=0x20003420", txt)
        self.assertIn("LR=0x08005001", txt)

    def test_arena_memory_map_when_elf_present(self) -> None:
        if not diag_fault.DEFAULT_ELF.is_file():
            self.skipTest("release ELF not built")
        m = diag_fault.arena_memory_map()
        self.assertIsNotNone(m["arena_base"])
        self.assertEqual(len(m["regions"]), 3)

    def test_extract_tokens_from_raw_fault_dialog(self) -> None:
        self.assertEqual(diag_fault.extract_tokens(["APP FAULT: Home +0x1A00"]), ["+0x1A00"])
        self.assertEqual(
            diag_fault.extract_tokens(["PC=0x08005001 LR=0x20003420"]),
            ["0x08005001", "0x20003420"],
        )

    def test_audit_arena_packages(self) -> None:
        rep = diag_fault.audit_arena_packages()
        self.assertTrue(rep["ok"], rep["overflows"])
        self.assertGreater(rep["count"], 0)
        self.assertIsNotNone(rep["worst_zone_b"])


if __name__ == "__main__":
    unittest.main()
