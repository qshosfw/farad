#!/usr/bin/env python3
"""Unit tests for tools/verify/live_audit.py proving every firmware bug detector catches regressions."""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

from verify import live_audit  # noqa: E402


class LiveAuditDetectorTests(unittest.TestCase):
    def test_catches_dither_shift_and_overflow(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            p = root / "packages/core/home/src/bad.rs"
            p.parent.mkdir(parents=True)
            p.write_text(
                "fn r() { api.fill_rect_dither(0, 8, 128, 56, cover << 4); api.fill_rect_dither(0, 0, 8, 8, 24); }",
                encoding="utf-8",
            )
            errs = live_audit.audit_drawing_invariants(root)
            self.assertEqual(len(errs), 2)
            self.assertTrue(any("left-shift" in e for e in errs))
            self.assertTrue(any("> 16" in e for e in errs))

    def test_catches_clear_corners_geometry_mismatch(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            p = root / "packages/core/home/src/bad_box.rs"
            p.parent.mkdir(parents=True)
            p.write_text(
                "fn r() { api.fill_rect(10, 12, 40, 20, COLOR_FILL); api.clear_corners(10, 12, 38, 20); }",
                encoding="utf-8",
            )
            errs = live_audit.audit_drawing_invariants(root)
            self.assertTrue(any("draw-corners" in e for e in errs))

    def test_catches_hardcoded_x_in_sliding_drawer(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            p = root / "packages/core/home/src/page_drawer.rs"
            p.parent.mkdir(parents=True)
            p.write_text(
                "fn render_drawer() { api.draw_text(117, 10, b\"ON\", 0, 1, 2); }",
                encoding="utf-8",
            )
            errs = live_audit.audit_drawing_invariants(root)
            self.assertTrue(any("draw-slide" in e for e in errs))

    def test_catches_giant_local_stack_array(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            p = root / "src/firmware/src/bad_stack.rs"
            p.parent.mkdir(parents=True)
            p.write_text("fn boom() { let mut buf = [0u8; 1024]; }", encoding="utf-8")
            errs = live_audit.audit_zero_heap_and_stack(root)
            self.assertTrue(any("stack-array" in e for e in errs))

    def test_catches_unbalanced_audio_irq_lock(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "src/firmware/src/runtime").mkdir(parents=True)
            (root / "src/firmware/src/main.rs").write_text(
                "fn SysTick() { on_systick_audio(); } fn PendSV() { on_pendsv_audio(); } fn handoff() { enable_audio_irq(); }",
                encoding="utf-8",
            )
            (root / "src/firmware/src/services.rs").write_text(
                "fn enable_audio_irq() { let p = 0xE000_ED20; let v = 0xC0 << 16; }",
                encoding="utf-8",
            )
            (root / "src/firmware/src/system.rs").write_text("fn loop_fn() {}", encoding="utf-8")
            (root / "src/firmware/src/runtime/syscall.rs").write_text(
                "static OP_HANDLERS: [Op; 2] = [service::op_sys_prop, audio::op_aud];\n"
                "const AUDIO_IRQ_LOCK_OPS: u32 = (1 << 0) | (1 << 1);\n"
                "fn kern_call() { audio_irq_lock(); audio_irq_unlock(); }\n",
                encoding="utf-8",
            )
            (root / "src/firmware/src/leak.rs").write_text(
                "fn oops() { audio_irq_lock(); }",
                encoding="utf-8",
            )
            errs = live_audit.audit_audio_irq(root)
            self.assertTrue(any("audio-lock-balance" in e for e in errs))

    def test_catches_abi_prop_option_count_mismatch(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            p = root / "src/abi/src/prop.rs"
            p.parent.mkdir(parents=True)
            p.write_text(
                'FOO_MODE = (1, 1) 0..=2 / 1,\npub const FOO_MODE: &str = "A\\0B\\0";\n',
                encoding="utf-8",
            )
            errs = live_audit.audit_abi_tables(root)
            self.assertTrue(any("has 2 choices" in e for e in errs))

    def test_catches_pa_claims_clobber(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            p = root / "src/drivers/src/bad_driver.rs"
            p.parent.mkdir(parents=True)
            p.write_text("fn mute(pa: &mut P) { pa.set_claims(0); }", encoding="utf-8")
            errs = live_audit.audit_pa_claims_isolation(root)
            self.assertTrue(any("pa-claims" in e for e in errs))

    def test_catches_solid_blob_icon_and_bad_krx2_bin(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            pkg = root / "packages/apps/blob"
            pkg.mkdir(parents=True)
            blob16 = "\n".join(["################"] * 16)
            ok8 = "\n".join(["........", ".######.", "#......#", "#......#", "#......#", ".######.", "........", "........"])
            (pkg / "krx.toml").write_text(
                f'name = "Blob"\noutput = "blob.pkg"\ntype = "app"\nicon_8 = """\n{ok8}\n"""\nicon_16 = """\n{blob16}\n"""\n',
                encoding="utf-8",
            )
            (pkg / "blob.pkg").write_bytes(b"BAD!" + b"\x00" * 32)
            errs, _, _ = live_audit.audit_icons_and_krx(root)
            self.assertTrue(any("icon-density" in e for e in errs))
            self.assertTrue(any("krx-bin" in e for e in errs))

    def test_catches_blocking_delay_in_isr(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            p = root / "src/firmware/src/main.rs"
            p.parent.mkdir(parents=True)
            p.write_text("fn SysTick() { py32_hal::delay::delay_ms(5); }", encoding="utf-8")
            errs = live_audit.audit_isr_safety(root)
            self.assertTrue(any("isr-safety: SysTick()" in e for e in errs))

    def test_catches_stale_audio_irq_lock_bitmask(self) -> None:
        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            (root / "src/firmware/src/runtime").mkdir(parents=True)
            (root / "src/firmware/src/main.rs").write_text(
                "fn SysTick() { on_systick_audio(); } fn PendSV() { on_pendsv_audio(); } fn handoff() { enable_audio_irq(); }",
                encoding="utf-8",
            )
            (root / "src/firmware/src/services.rs").write_text(
                "fn enable_audio_irq() { let p = 0xE000_ED20; let v = 0xC0 << 16; }",
                encoding="utf-8",
            )
            (root / "src/firmware/src/system.rs").write_text("fn loop_fn() {}", encoding="utf-8")
            (root / "src/firmware/src/runtime/syscall.rs").write_text(
                "static OP_HANDLERS: [Op; 3] = [service::op_sys_prop, radio::op_rf_tune, audio::op_aud];\n"
                "const AUDIO_IRQ_LOCK_OPS: u32 = (1 << 0) | (1 << 1);\n"
                "fn kern_call() { audio_irq_lock(); audio_irq_unlock(); }\n",
                encoding="utf-8",
            )
            errs = live_audit.audit_audio_irq(root)
            self.assertTrue(any("AUDIO_IRQ_LOCK_OPS bits" in e for e in errs))

    def test_real_repo_passes_all_domains(self) -> None:
        res = live_audit.suite_live_audit()
        self.assertEqual(res.status, "PASS", res.output)


if __name__ == "__main__":
    unittest.main()
