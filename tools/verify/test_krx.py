"""Unit tests for KRX binary container packing, verification, and security auditing."""

from __future__ import annotations

import os
import struct
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import audit_krx  # noqa: E402
import pack_krx  # noqa: E402


def _build_pkg(**kwargs) -> bytes:
    app_class, prof = pack_krx.resolve_runtime_mode(kwargs.get("runtime", "resident"))
    b = pack_krx.KrxPackageBuilder(kwargs.get("name", "Sample"), app_class, prof)
    b.set_identity(kwargs.get("name", "Sample"), "TEST", (1, 2, 3), 1)
    b.caps = pack_krx.resolve_mask("KRX_CAP", kwargs.get("caps", "DISPLAY_DIRECT|KEYPAD"))
    b.target_arch = kwargs.get("arch", pack_krx.ARCH_UNIVERSAL)
    b.sign = kwargs.get("sign", False)
    b.set_payload(kwargs.get("payload", struct.pack("<H", 0x4770) * 8))
    if kwargs.get("with_icon"):
        b.add_icon_ascii(1, 8, 8, "\n".join(["########"] * 8))
    if kwargs.get("with_cap_import"):
        b.add_cap_import(0x1234, 0, 1, True)
    return b.build()


def _rehash(buf: bytearray) -> bytes:
    hdr_len = struct.unpack_from("<H", buf, 8)[0]
    pay_crc = zlib.crc32(buf[hdr_len:]) & 0xFFFFFFFF
    hdr_crc = zlib.crc32(buf[24:hdr_len]) & 0xFFFFFFFF
    struct.pack_into("<II", buf, 12, pay_crc, hdr_crc)
    return bytes(buf)


class TestKrxContainer(unittest.TestCase):
    def test_signed_multi_arch_seal_and_tamper_detection(self) -> None:
        raw = _build_pkg(sign=True, arch=pack_krx.ARCH_ARMV7M)
        rep = pack_krx.verify_package(raw, seal_key=pack_krx.KRX_SEAL_KEY)
        self.assertEqual(rep["arch"], pack_krx.ARCH_ARMV7M)
        self.assertEqual(rep["arch_name"], "thumbv7m")
        self.assertTrue(rep["seal_valid"])

        with self.assertRaisesRegex(ValueError, "MAC"):
            pack_krx.verify_package(raw, seal_key=b"WRONG-KEY-123456")

        tampered = bytearray(raw)
        hdr_len = struct.unpack_from("<H", tampered, 8)[0]
        off = 24
        while off + 4 <= hdr_len:
            sid, slen = struct.unpack_from("<HH", tampered, off)
            if sid == pack_krx.SEC_TYPE_LIFECYCLE:
                old_caps = struct.unpack_from("<I", tampered, off + 4 + 8)[0]
                struct.pack_into("<I", tampered, off + 4 + 8, old_caps | 2)
                break
            off += (slen + 3) & ~3
        with self.assertRaisesRegex(ValueError, "binding mismatch"):
            pack_krx.verify_package(_rehash(tampered))

    def test_unknown_target_arch_rejected(self) -> None:
        buf = bytearray(_build_pkg())
        hdr_len = struct.unpack_from("<H", buf, 8)[0]
        off = 24
        while off + 4 <= hdr_len:
            sid, slen = struct.unpack_from("<HH", buf, off)
            if sid == pack_krx.SEC_EXECUTION:
                buf[off + 4 + 27] = 99
                break
            off += (slen + 3) & ~3
        with self.assertRaisesRegex(ValueError, "target ISA"):
            pack_krx.verify_package(_rehash(buf))

    def test_duplicate_section_rejected(self) -> None:
        base = bytearray(_build_pkg())
        hdr_len = struct.unpack_from("<H", base, 8)[0]
        sec_cnt = struct.unpack_from("<H", base, 6)[0]
        dup = struct.pack("<HH", pack_krx.SEC_TYPE_LIFECYCLE, 16) + b"\x01" + b"\x00" * 11
        insert_at = 24 + 44
        merged = bytearray(base[:insert_at]) + dup + bytearray(base[insert_at:])
        struct.pack_into("<HH", merged, 6, sec_cnt + 1, hdr_len + len(dup))
        old_name = struct.unpack_from("<H", merged, 24 + 4)[0]
        struct.pack_into("<H", merged, 24 + 4, old_name + len(dup))
        with self.assertRaisesRegex(ValueError, "Duplicate section"):
            pack_krx.verify_package(_rehash(merged))

    def test_delta_relocation_validation(self) -> None:
        b = pack_krx.KrxPackageBuilder("Reloc", pack_krx.CLASS_NATIVE, pack_krx.PROFILE_N1_PIC)
        b.set_payload(b"\x00" * 32)
        with self.assertRaisesRegex(ValueError, "must be > 0"):
            b.add_delta_relocs([0])
        with self.assertRaisesRegex(ValueError, "4-byte aligned"):
            b.add_delta_relocs([6])
        with self.assertRaisesRegex(ValueError, "Duplicate"):
            b.add_delta_relocs([8, 8])
        with self.assertRaisesRegex(ValueError, "16-bit escape"):
            b.add_delta_relocs([4, 70000])
        b.add_delta_relocs([4, 12, 300])
        self.assertEqual(b.reloc_count, 3)


class TestKrxAudit(unittest.TestCase):
    def test_capability_risk_tiers_icons_and_cap_imports(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            p1 = os.path.join(tmp, "priv.pkg")
            raw1 = _build_pkg(
                name="CalibTool",
                caps="DISPLAY_DIRECT|FACTORY_CALIB",
                arch=pack_krx.ARCH_ARMV7M,
                with_icon=True,
                with_cap_import=True,
            )
            Path(p1).write_bytes(raw1)
            rep1 = audit_krx.audit_file(p1)
            self.assertTrue(rep1.valid)
            self.assertEqual(rep1.risk_tier, "CRITICAL")
            self.assertTrue(rep1.has_icon_8)
            self.assertEqual(rep1.arch, "thumbv7m")
            self.assertIn("FACTORY_CALIB", rep1.caps)
            self.assertFalse(any(c.startswith("UNKNOWN(") for c in rep1.caps))

            p2 = os.path.join(tmp, "ui.pkg")
            Path(p2).write_bytes(_build_pkg(name="UiApp", caps="DISPLAY_DIRECT|KEYPAD", with_icon=True))
            rep2 = audit_krx.audit_file(p2)
            self.assertTrue(rep2.valid)
            self.assertEqual(rep2.risk_tier, "LOW")
            self.assertEqual(rep2.advisories, [])


if __name__ == "__main__":
    unittest.main()
