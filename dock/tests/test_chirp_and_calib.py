"""Tests for bidirectional CHIRP CSV <-> /user/channels.ch and Stock Calibration forensics."""

from __future__ import annotations

import json
import struct
import sys
import unittest
from pathlib import Path

_DOCK_SRC = str(Path(__file__).resolve().parents[1] / "src")
if _DOCK_SRC not in sys.path:
    sys.path.insert(0, _DOCK_SRC)

from farad_dock.device.chirp import (
    CHANNEL_RECORD_SIZE,
    FLAG_SCAN_SKIP,
    FLAG_TX_INHIBIT,
    FLAG_WIDE_FILTER,
    MOD_AM,
    MOD_FM,
    MOD_USB,
    TABLE_HEADER_SIZE,
    decode_channels_table,
    export_chirp_csv,
    import_chirp_csv,
)
from farad_dock.device.stock_calib import (
    CALIB_SIZE,
    inspect_calib,
    pack_calib_backup_json,
    sanitize_calib_bytes,
    unpack_calib_backup_json,
)

SAMPLE_CHIRP_CSV = """\
Location,Name,Frequency,Duplex,Offset,Tone,rToneFreq,cToneFreq,DtcsCode,DtcsPolarity,RxDtcsCode,CrossMode,Mode,TStep,Skip,Power,Comment
1,2M CALL,146.520000,,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,FM,5.00,,5.0W,Simplex
2,LOCAL RPT,145.700000,-,0.600000,Tone,88.5,88.5,023,NN,023,Tone->Tone,NFM,12.50,,5.0W,Repeater
3,UHF TSQL,444.500000,+,5.000000,TSQL,100.0,100.0,023,NN,023,Tone->Tone,NFM,25.00,S,2.5W,Tone squelch
4,DCS INV,462.562500,,0.000000,DTCS,88.5,88.5,023,NR,023,Tone->Tone,NFM,12.50,,1.0W,FRS
5,AIR TWR,118.700000,off,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,AM,8.33,,1.0W,Airband RX only
6,HF USB,28.400000,,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,USB,5.00,,5.0W,10m SSB
7,OUT OF BAND,3.500000,,0.000000,,88.5,88.5,023,NN,023,Tone->Tone,LSB,5.00,,5.0W,Skipped
"""


class TestChirpAndStockCalib(unittest.TestCase):
    def test_chirp_csv_import_and_exact_roundtrip(self):
        res = import_chirp_csv(SAMPLE_CHIRP_CSV)
        assert len(res.channels) == 6
        assert res.skipped == 1
        assert len(res.warnings) == 1
        assert len(res.table_bytes) == TABLE_HEADER_SIZE + 6 * CHANNEL_RECORD_SIZE

        decoded = decode_channels_table(res.table_bytes)
        assert len(decoded) == 6

        # 1: Simplex FM wide
        assert decoded[0].name == "2M CALL"
        assert decoded[0].rx_hz == 146_520_000
        assert decoded[0].tx_hz == 146_520_000
        assert decoded[0].modulation == MOD_FM
        assert decoded[0].flags & FLAG_WIDE_FILTER

        # 2: Negative repeater offset with TX CTCSS 88.5 Hz
        assert decoded[1].rx_hz == 145_700_000
        assert decoded[1].tx_hz == 145_100_000
        assert decoded[1].tx_subaudible == 885
        assert decoded[1].rx_subaudible == 0

        # 3: Positive offset + TSQL + Skip + Med power
        assert decoded[2].rx_hz == 444_500_000
        assert decoded[2].tx_hz == 449_500_000
        assert decoded[2].rx_subaudible == 1000
        assert decoded[2].tx_subaudible == 1000
        assert decoded[2].flags & FLAG_SCAN_SKIP
        assert decoded[2].power_mw == 2500

        # 4: DTCS 023 with NR polarity (TX Normal, RX Inverted)
        assert decoded[3].tx_subaudible == (0x8000 | 0o023)
        assert decoded[3].rx_subaudible == (0x8000 | 0x4000 | 0o023)

        # 5: Airband AM + TX Inhibit
        assert decoded[4].modulation == MOD_AM
        assert decoded[4].flags & FLAG_TX_INHIBIT

        # 6: USB
        assert decoded[5].modulation == MOD_USB

        # Export -> re-import must be byte-for-byte identical!
        exported = export_chirp_csv(res.table_bytes)
        reimported = import_chirp_csv(exported)
        assert reimported.table_bytes == res.table_bytes

    def test_stock_calib_inspector_sanitizer_and_backup_bundle(self):
        # Simulate a corrupted 2026 PCB calibration dump (battery ADC clobber on 0x000..0x00B + erased XTAL)
        raw = bytearray([0xFF] * CALIB_SIZE)
        raw[0:12] = bytes([0xFA, 0x08, 0xFC, 0x08, 0x4C, 0x08, 0xA0, 0x08, 0xFA, 0x08, 0x28, 0x0A])
        # Valid 2026 high-gain UHF PA bias (0x8C)
        for b in range(7):
            off = 0x080 + b * 16
            raw[off : off + 9] = bytes([45, 48, 50, 90, 95, 100, 0x8C, 0x8C, 0x8C])
        struct.pack_into("<6H", raw, 0x140, 1438, 2037, 2124, 2210, 2298, 2600)

        info = inspect_calib(bytes(raw))
        assert "2026" in info.pcb_revision
        assert not info.is_clean
        assert any("UHF" in s for s in info.issues)
        assert any("XTAL" in s for s in info.issues)

        clean, repairs = sanitize_calib_bytes(bytes(raw))
        assert len(repairs) >= 2
        rechecked = inspect_calib(clean)
        assert rechecked.is_clean

        # Backup JSON roundtrip + CRC verification
        bundle = pack_calib_backup_json(clean, model="UV-K1")
        restored = unpack_calib_backup_json(bundle)
        assert restored == clean

        # Tampered JSON CRC must be rejected
        tampered = json.loads(bundle)
        tampered["crc32"] = "deadbeef"
        with self.assertRaisesRegex(ValueError, "CRC-32"):
            unpack_calib_backup_json(json.dumps(tampered))

    def test_stock_calib_inspector_handles_real_calib_corpus(self):
        repo_root = Path(__file__).resolve().parents[2]
        dumps_dir = repo_root / "specs" / "impl" / "caldata"
        dumps = sorted(dumps_dir.glob("*.bin")) if dumps_dir.is_dir() else []
        if not dumps:
            self.skipTest("local specs/impl/caldata *.bin corpus not present in clean checkout")
        assert len(dumps) >= 8
        for p in dumps:
            raw = p.read_bytes()
            if len(raw) != CALIB_SIZE:
                continue
            _ = inspect_calib(raw)
            clean, _ = sanitize_calib_bytes(raw)
            assert inspect_calib(clean).is_clean

    def test_k10pro_stock_calib_inspector_and_farad_conversion(self):
        from farad_dock.device.stock_calib import convert_k10pro_to_farad_calib, is_k10pro_calib_layout

        raw = bytearray([0xFF] * CALIB_SIZE)
        struct.pack_into("<6H", raw, 0x118, 1500, 2129, 2293, 2458, 2628, 2800)
        for band in (2, 5):
            o = band * 24
            raw[o : o + 12] = bytes([100, 8, 90, 8, 60, 253, 70, 253, 20, 0, 10, 0])
            struct.pack_into("<4H", raw, o + 16, 140, 170, 210, 250)
        for band in range(7):
            o = 0x0A8 + band * 16
            raw[o : o + 9] = bytes([30, 32, 34, 60, 62, 64, 110, 114, 118])
            raw[o + 9] = 58
        raw[0x158:0x15D] = bytes([4, 8, 12, 16, 20])
        struct.pack_into("<hH", raw, 0x160, -42, 32772)

        assert is_k10pro_calib_layout(bytes(raw))
        info = inspect_calib(bytes(raw))
        assert info.layout == "uv-k10pro"
        assert info.is_clean
        assert info.xtal_trim == -42
        assert info.si4732_refclk_hz == 32772
        assert info.battery_curve == [1500, 2129, 2293, 2458, 2628, 2800]

        kern_blk = convert_k10pro_to_farad_calib(bytes(raw))
        assert len(kern_blk) == CALIB_SIZE
        assert struct.unpack_from("<6H", kern_blk, 0x140) == (1500, 2129, 2293, 2458, 2628, 2800)
        assert struct.unpack_from("<h", kern_blk, 0x188)[0] == -42
        assert struct.unpack_from("<H", kern_blk, 0x190)[0] == 32772
        assert kern_blk[0x060 + 3] == 116  # VHF open_rssi lvl 3 = 100 + 2*8

    def test_full_channel_dsp_reorder_vfo_snapshot_and_audio_cfg_v5(self):
        from farad_dock.device.chirp import (
            BANDWIDTH_OPTIONS_HZ,
            FLAG_FAVORITE,
            FLAG_REVERSE,
            FLAG_TALKAROUND,
            ChannelEntry,
            encode_channels_table,
        )
        from farad_dock.device.media import (
            AUDIO_CFG_VERSION,
            BUILTIN_ROGER_PRESETS,
            encode_kt_ton,
            parse_audio_cfg,
            patch_audio_cfg,
        )
        from farad_dock.device.memories import (
            VFO_SNAPSHOT_SIZE,
            VfoSnapshot,
            ZoneEntry,
            decode_vfo_snapshot,
            encode_vfo_snapshot,
            export_full_codeplug_json,
            import_full_codeplug_json,
            move_channel,
            sort_channels,
            swap_channels,
        )
        from farad_dock.device.radio_config import CONFIG_DOMAINS, read_field_from_bytes

        # 1. Lossless 64 B ChannelRecord round-trip with granular BW, scrambler, compander, roger, user_tag
        assert len(BANDWIDTH_OPTIONS_HZ) == 13
        ch1 = ChannelEntry(
            location=0,
            name="SCRAM-AIR",
            rx_hz=118_700_000,
            tx_hz=118_700_000,
            step_hz=8_330,
            bandwidth_hz=8_350,
            modulation=MOD_AM,
            squelch_level=3,
            zone_mask=0x0005,
            flags=FLAG_FAVORITE | FLAG_TALKAROUND | FLAG_REVERSE,
            power_mw=2000,
            proto_ref=0x1234,
            proto=2,
            scram_mode=1,
            scram_param=5,
            scram_hop=3,
            compand=1,
            mic_gain=24,
            ste=2,
            roger=4,
            tx_limit=120,
            audio_flags=0x05,
            user_tag=b"TEXT\x01ABC",
        )
        ch2 = ChannelEntry(location=1, name="OPEN-40K", rx_hz=446_006_250, tx_hz=446_006_250, bandwidth_hz=40_000, zone_mask=0x0002)
        ch3 = ChannelEntry(location=2, name="VNAR-6K", rx_hz=144_800_000, tx_hz=144_800_000, bandwidth_hz=6_250, zone_mask=0x0001)

        tbl = encode_channels_table([ch1, ch2, ch3])
        dec = decode_channels_table(tbl)
        assert len(dec) == 3
        d0 = dec[0]
        assert d0.bandwidth_hz == 8_350
        assert d0.scram_mode == 1 and d0.scram_param == 5 and d0.scram_hop == 3
        assert d0.compand == 1 and d0.mic_gain == 24 and d0.ste == 2 and d0.roger == 4
        assert d0.tx_limit == 120 and d0.audio_flags == 0x05
        assert d0.proto == 2 and d0.proto_ref == 0x1234
        assert d0.user_tag == b"TEXT\x01ABC"
        assert (d0.flags & (FLAG_FAVORITE | FLAG_TALKAROUND | FLAG_REVERSE)) == (FLAG_FAVORITE | FLAG_TALKAROUND | FLAG_REVERSE)

        # 2. Move / swap / sort channel ordering helpers
        move_channel(dec, 0, 2)
        assert [c.name for c in dec] == ["OPEN-40K", "VNAR-6K", "SCRAM-AIR"]
        assert [c.location for c in dec] == [0, 1, 2]
        assert swap_channels(dec, 0, 1)
        assert [c.name for c in dec] == ["VNAR-6K", "OPEN-40K", "SCRAM-AIR"]
        sort_channels(dec, key="freq")
        assert [c.name for c in dec] == ["SCRAM-AIR", "VNAR-6K", "OPEN-40K"]
        sort_channels(dec, key="bw")
        assert [c.name for c in dec] == ["VNAR-6K", "SCRAM-AIR", "OPEN-40K"]

        # 3. 160 B VfoSnapshot encode/decode & CRC-32 validation
        snap = VfoSnapshot(
            slot=1,
            channel=ch1,
            op_mode=1,
            mem_idx=42,
            active_zone=3,
            active_slot=1,
            fine_dhz=-150,
            step_idx=7,
            shadow_freq_hz=433_500_000,
        )
        raw_vfo = encode_vfo_snapshot(snap)
        assert len(raw_vfo) == VFO_SNAPSHOT_SIZE
        parsed_vfo = decode_vfo_snapshot(raw_vfo)
        assert parsed_vfo.slot == 1 and parsed_vfo.op_mode == 1 and parsed_vfo.mem_idx == 42
        assert parsed_vfo.active_zone == 3 and parsed_vfo.fine_dhz == -150 and parsed_vfo.step_idx == 7
        assert parsed_vfo.shadow_freq_hz == 433_500_000
        assert parsed_vfo.channel.scram_param == 5 and parsed_vfo.channel.roger == 4
        tampered_vfo = bytearray(raw_vfo)
        tampered_vfo[40] ^= 0xFF
        with self.assertRaisesRegex(ValueError, "CRC"):
            decode_vfo_snapshot(bytes(tampered_vfo))

        # 4. Full codeplug JSON v2 round-trip (channels + zones + VFOs + custom rogers)
        assert len(BUILTIN_ROGER_PRESETS) == 12
        ton_bytes = encode_kt_ton([(1500, 45), (0, 20), (1500, 45)], name="MotoTRBO")
        cp_blob = export_full_codeplug_json(
            dec,
            zones=[ZoneEntry(zone_id=1, name="PMR446"), ZoneEntry(zone_id=2, name="LPD433")],
            vfos=[snap],
            rogers={"02_mototrbo.ton": ton_bytes},
        )
        restored = import_full_codeplug_json(cp_blob)
        assert len(restored["channels"]) == 3
        assert len(restored["zones"]) == 2
        assert len(restored["vfos"]) == 1 and restored["vfos"][0].mem_idx == 42
        assert restored["rogers"]["02_mototrbo.ton"] == ton_bytes

        # 5. AudioConfig v6 88-byte binary parity between media.py and radio_config.py
        aud_raw = patch_audio_cfg(
            None,
            roger_beep=1,
            audio_profile=5,
            eq_rx_lo=6,
            eq_tx_hi=7,
            roger_path="/user/rogers/02_mototrbo.ton",
            jingle_path="/user/jingles/01_chime.ton",
        )
        assert len(aud_raw) == 88 and aud_raw[0] == AUDIO_CFG_VERSION == 6
        aud_parsed = parse_audio_cfg(aud_raw)
        assert aud_parsed["roger_path"] == "/user/rogers/02_mototrbo.ton"
        assert aud_parsed["eq_rx_lo"] == 6 and aud_parsed["eq_tx_hi"] == 7
        audio_dom = next(d for d in CONFIG_DOMAINS if d.id == "audio")
        f_map = {f.key: f for f in audio_dom.fields}
        assert read_field_from_bytes(aud_raw, f_map["roger_path"]) == "/user/rogers/02_mototrbo.ton"
        assert read_field_from_bytes(aud_raw, f_map["eq_rx_lo"]) == 6
        assert read_field_from_bytes(aud_raw, f_map["eq_tx_hi"]) == 7

    def test_appended_channel_recovery_repeaterbook_csv_and_native_chirp_driver(self):
        from farad_dock.device.chirp import ChannelEntry, encode_channels_table

        # 1. Trailing records appended on-radio (without rewriting header.count) must NOT be dropped
        ch1 = ChannelEntry(location=1, name="PMR 01", rx_hz=446_006_250, tx_hz=446_006_250, power_mw=500)
        ch2 = ChannelEntry(location=2, name="SAVED VFO", rx_hz=146_520_000, tx_hz=146_520_000, power_mw=5000)
        tbl = encode_channels_table([ch1]) + ch2.to_bytes()
        decoded = decode_channels_table(tbl)
        assert [c.name for c in decoded] == ["PMR 01", "SAVED VFO"]

        # 2. Raw RepeaterBook CSV import
        rb_csv = (
            "Output Freq,Input Freq,Uplink Tone,Downlink Tone,Callsign,Nearest City\n"
            "146.9400,146.3400,100.0,100.0,W1AW,Newington\n"
            "444.1000,449.1000,88.5,,K1TEST,Boston\n"
        )
        rb_res = import_chirp_csv(rb_csv)
        assert len(rb_res.channels) == 2
        assert rb_res.channels[0].name == "W1AW"
        assert rb_res.channels[0].rx_hz == 146_940_000 and rb_res.channels[0].tx_hz == 146_340_000
        assert rb_res.channels[0].tx_subaudible == 1000 and rb_res.channels[0].rx_subaudible == 1000
        assert rb_res.channels[1].tx_hz == 449_100_000 and rb_res.channels[1].tx_subaudible == 885

        # 3. Standalone sdk/chirp/farad_chirp.py RigWire v2 framing & loopback transfer test
        chirp_sdk = str(Path(__file__).resolve().parents[2] / "sdk" / "chirp")
        if chirp_sdk not in sys.path:
            sys.path.insert(0, chirp_sdk)
        prev_dwbc = sys.dont_write_bytecode
        sys.dont_write_bytecode = True
        try:
            import farad_chirp as fc
        finally:
            sys.dont_write_bytecode = prev_dwbc

        # Verify bit-for-bit table codec parity with dock/chirp.py
        recs = fc.unpack_channels_table(tbl)
        assert len(recs) == 2
        repacked = fc.pack_channels_table(recs)
        assert len(decode_channels_table(repacked)) == 2

        # Simulated RigWire v2 radio loopback pipe for HELLO + pull_bytes + push_bytes
        class _MockRigWirePipe:
            def __init__(self, initial_file: bytes):
                self.files = {"/user/channels.ch": bytearray(initial_file)}
                self._out = bytearray()
                self._rx = bytearray()
                self._write_buf = bytearray()

            @property
            def in_waiting(self) -> int:
                return len(self._out)

            def _reply(self, svc: int, op: int, seq: int, payload: bytes):
                hdr = struct.pack("<BBBBHH", fc.WIRE_IDENT, fc.FLAG_RESP, svc, op, seq, len(payload))
                raw = hdr + payload
                raw += struct.pack("<H", fc.crc16_ccitt(raw))
                self._out.extend(fc.cobs_encode(raw) + b"\x00")

            def write(self, data: bytes) -> int:
                self._rx.extend(data)
                while b"\x00" in self._rx:
                    nul = self._rx.index(0)
                    frame = bytes(self._rx[:nul])
                    del self._rx[: nul + 1]
                    if not frame:
                        continue
                    raw = fc.cobs_decode(frame)
                    assert struct.unpack("<H", raw[-2:])[0] == fc.crc16_ccitt(raw[:-2])
                    _id, _fl, svc, op, seq, plen = struct.unpack("<BBBBHH", raw[:8])
                    body = raw[8 : 8 + plen]
                    if svc == fc.SERVICE_CORE and op == fc.OP_CORE_HELLO:
                        self._reply(svc, op, seq, struct.pack("<BHIHII", 1, 208, 1, 1, 0x00010001, 0x00050000))
                    elif svc == fc.SERVICE_DATA and op == fc.OP_TRANSFER_OPEN:
                        mode, _tot, csz, plen_p = struct.unpack("<BIHB", body[:8])
                        path = body[8 : 8 + plen_p].decode()
                        if mode == fc.TRANSFER_MODE_READ:
                            data_f = self.files[path]
                            self._reply(svc, op, seq, struct.pack("<HHI", 1, min(csz, 128), len(data_f)))
                        else:
                            self._write_buf.clear()
                            self._reply(svc, op, seq, struct.pack("<HHI", 2, min(csz, 128), 0))
                    elif svc == fc.SERVICE_DATA and op == fc.OP_TRANSFER_CHUNK:
                        tid, off, clen = struct.unpack("<HIH", body[:8])
                        if tid == 1:
                            part = bytes(self.files["/user/channels.ch"][off : off + clen])
                            self._reply(svc, op, seq, struct.pack("<HIH", tid, off, len(part)) + part)
                        else:
                            self._write_buf.extend(body[8 : 8 + clen])
                            self._reply(svc, op, seq, struct.pack("<HIH", tid, off, clen))
                    elif svc == fc.SERVICE_DATA and op == fc.OP_TRANSFER_CLOSE:
                        tid, exp_crc = struct.unpack("<HI", body[:6])
                        if tid == 2:
                            assert fc.crc32_ieee(bytes(self._write_buf)) == exp_crc
                            self.files["/user/channels.ch"] = bytearray(self._write_buf)
                        self._reply(svc, op, seq, b"")
                return len(data)

            def read(self, n: int) -> bytes:
                out = bytes(self._out[:n])
                del self._out[:n]
                return out

        pipe = _MockRigWirePipe(repacked)
        link = fc.RigWireLink(pipe)
        hello = link.hello()
        assert hello["max_payload"] == 208
        pulled = link.pull_bytes("/user/channels.ch")
        assert pulled == repacked
        updated = encode_channels_table([ch2, ch1])
        link.push_bytes("/user/channels.ch", updated)
        assert bytes(pipe.files["/user/channels.ch"]) == updated

    def test_lpd433_presets_dedup_and_batch_operations(self):
        from farad_dock.device.chirp import FLAG_SCAN_SKIP, FLAG_TX_INHIBIT, FLAG_WIDE_FILTER
        from farad_dock.device.memories import (
            MEMORY_PRESETS,
            batch_update_channels,
            build_bandplan_preset,
            build_preset_channels,
            deduplicate_channels,
        )

        preset_ids = {p[0] for p in MEMORY_PRESETS}
        assert {"pmr446", "lpd433", "eu_pmr_lpd", "murs", "uhf_cb_au", "farad_starter"}.issubset(preset_ids)

        lpd = build_preset_channels("lpd433")
        assert len(lpd) == 69
        assert lpd[0].name == "LPD 01" and lpd[0].rx_hz == 433_075_000
        assert lpd[-1].name == "LPD 69" and lpd[-1].rx_hz == 434_775_000
        assert all(c.zone_mask == (1 << 1) and c.power_mw == 500 for c in lpd)

        eu = build_preset_channels("eu_pmr_lpd")
        assert len(eu) == 16 + 69

        au = build_preset_channels("uhf_cb_au")
        assert len(au) == 80
        assert au[21].flags & FLAG_TX_INHIBIT  # Ch 22 telemetry RX-only

        starter = build_preset_channels("farad_starter")
        assert len(starter) >= 130

        # ITU Region 1 bandplan includes LPD433
        r1 = build_bandplan_preset("itu_r1")
        assert any(b.name == "LPD433" for b in r1)

        # Deduplicate & batch update
        dup_list = lpd[:3] + lpd[:2]
        removed = deduplicate_channels(dup_list)
        assert removed == 2 and len(dup_list) == 3

        changed = batch_update_channels(
            dup_list,
            [0, 2],
            power_mw=2000,
            bandwidth_hz=25_000,
            zone_bit=4,
            set_flag=FLAG_SCAN_SKIP,
        )
        assert changed == 2
        assert dup_list[0].power_mw == 2000 and (dup_list[0].flags & FLAG_WIDE_FILTER) and (dup_list[0].flags & FLAG_SCAN_SKIP)
        assert dup_list[0].zone_mask == (1 << 4)
        assert dup_list[1].power_mw == 500

    def test_memory_icons_icn_pack_and_zone_icon_roundtrip(self):
        from farad_dock.device.chirp import ChannelEntry
        from farad_dock.device.memories import (
            ZoneEntry,
            decode_zones_table,
            encode_zones_table,
            export_full_codeplug_json,
            import_full_codeplug_json,
        )
        from farad_dock.device.memory_icons import (
            BUILTIN_CHANNEL_ICONS,
            MemoryIconRef,
            decode_channel_icon,
            decode_zone_icon,
            encode_channel_icon,
            encode_icn_pack_bytes,
            encode_zone_icon,
            load_symbol_icons,
            parse_icn_pack_bytes,
            resolve_auto_channel_icon,
            resolve_bitmap_for_ref,
        )

        # 1. Real assets/media/symbols.icn loads 192 8x8 glyphs
        kw, kh, kglyphs = load_symbol_icons()
        assert (kw, kh) == (8, 8) and len(kglyphs) == 192

        # 2. Custom ICN1 binary pack encode/decode roundtrip
        pack = encode_icn_pack_bytes(8, 8, list(BUILTIN_CHANNEL_ICONS[:4]))
        pw, ph, pglyphs = parse_icn_pack_bytes(pack)
        assert (pw, ph) == (8, 8) and pglyphs == list(BUILTIN_CHANNEL_ICONS[:4])

        # 3. Channel user_tag ICO\x01 / KIT\x01 exact radio parity
        ref_ico = MemoryIconRef(kind="builtin", index=3)
        tag_ico = encode_channel_icon(ref_ico, favorite=True)
        assert tag_ico == b"ICO\x01\x03\x01\x00\x00"
        assert decode_channel_icon(tag_ico) == ref_ico

        ref_kit = MemoryIconRef(kind="kit", index=42)
        tag_kit = encode_channel_icon(ref_kit, favorite=False)
        assert tag_kit == b"KIT\x01\x2a\x00\x00\x00"
        assert decode_channel_icon(tag_kit) == ref_kit
        assert resolve_bitmap_for_ref(ref_kit) == (8, 8, kglyphs[42])

        # 4. Auto icon resolution (LPD433 -> Handy=6, Repeater -> Tower=1)
        ch_lpd = ChannelEntry(location=0, name="LPD 01", rx_hz=433_075_000, tx_hz=433_075_000)
        assert resolve_auto_channel_icon(ch_lpd) == 6
        ch_rpt = ChannelEntry(location=1, name="RPT", rx_hz=145_700_000, tx_hz=145_100_000)
        assert resolve_auto_channel_icon(ch_rpt) == 1

        # 5. ZoneEntry.icon_id 32 B binary roundtrip + codeplug JSON v2 persistence
        z_ref = MemoryIconRef(kind="kit", index=19)
        z = ZoneEntry(zone_id=2, name="LPD433", icon_id=encode_zone_icon(z_ref))
        assert decode_zone_icon(z.icon_id) == z_ref
        z_dec = decode_zones_table(encode_zones_table([z]))
        assert len(z_dec) == 1 and z_dec[0].icon_id == z.icon_id
        cp = export_full_codeplug_json([ch_lpd], zones=[z])
        cp_back = import_full_codeplug_json(cp)
        assert cp_back["zones"][0].icon_id == z.icon_id

        # 6. farad_chirp.py zones table & /pref/*.cfg CRC-32 sealing parity
        chirp_sdk = str(Path(__file__).resolve().parents[2] / "sdk" / "chirp")
        if chirp_sdk not in sys.path:
            sys.path.insert(0, chirp_sdk)
        prev_dwbc = sys.dont_write_bytecode
        sys.dont_write_bytecode = True
        try:
            import farad_chirp as fc
        finally:
            sys.dont_write_bytecode = prev_dwbc

        ztbl = fc.pack_zones_table([(1, "PMR446", 7), (2, "LPD433", 36)])
        z_parsed = fc.unpack_zones_table(ztbl)
        assert z_parsed == [(1, "PMR446", 7), (2, "LPD433", 36)]
        assert len(decode_zones_table(ztbl)) == 2

        pref_raw = bytearray(24)
        pref_raw[0] = 1
        pref_raw[1] = 3
        sealed = fc.seal_pref_cfg(pref_raw)
        assert struct.unpack_from("<I", sealed, 20)[0] == fc.crc32_ieee(sealed[:20])


if __name__ == "__main__":
    unittest.main()
