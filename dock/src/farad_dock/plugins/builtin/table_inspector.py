"""Built-in Plugin: Radio Memories Manager (Antenna-style Gtk.ColumnView Spreadsheet + Multi-Format I/O).

Decodes & edits canonical firmware power-of-two record formats byte-for-byte against:
  • `src/kernel/src/store.rs` (`TableHeader`)
  • `src/kernel/src/service/radio/record.rs` (`ChannelRecord`, 64 B)
  • `src/kernel/src/service/radio/modulation.rs` (`ModulationMode` — all 11 modes)
  • `src/abi/src/tables.rs` (`ZoneRecord`, `ContactRecord`, `BandPlanRecord`, `ScanHitRecord`, `FmStationRecord`)

Supports pluggable import/export formats (`ctx.memory_formats`) including Farad `.ch`,
CHIRP `.csv`, Quansheng Stock/F4HWN/Egzumer/DeltaFW EEPROM `.bin`/`.img`, JSON, and plugins.
"""

from __future__ import annotations

import csv
import io
import struct
import threading
import zlib
from pathlib import Path
from typing import Any

import rigwire

from ...device.chirp import (
    BANDWIDTH_OPTIONS_HZ,
    COMPANDER_CHOICES,
    FLAG_BUSY_LOCKOUT,
    FLAG_FAVORITE,
    FLAG_REVERSE,
    FLAG_SCAN_SKIP,
    FLAG_TALKAROUND,
    FLAG_TX_INHIBIT,
    FLAG_WIDE_FILTER,
    ROGER_CHANNEL_CHOICES,
    SCRAMBLER_CHOICES,
    STE_CHOICES,
    ChannelEntry,
    crc16_ccitt,
    decode_channels_table,
    decode_subaudible,
    encode_channels_table,
    export_chirp_csv,
)
from ...device.memories import (
    ALL_MODES,
    BANDPLAN_PRESETS,
    BP_FLAG_TX_ALLOWED,
    ID_TO_MODE,
    MEMORY_PRESETS,
    MODE_TO_ID,
    BandPlanEntry,
    FmPresetEntry,
    MemoryFormatSpec,
    ZoneEntry,
    batch_update_channels,
    build_bandplan_preset,
    build_preset_channels,
    decode_bandplans_table,
    decode_fm_table,
    decode_zones_table,
    deduplicate_channels,
    encode_bandplans_table,
    encode_fm_table,
    encode_zones_table,
    format_tone_string,
    move_channel,
    parse_tone_string,
    sort_channels,
)
from ...device.memory_icons import (
    BANK_SYMBOLIC_ICONS,
    BUILTIN_CHANNEL_ICON_NAMES,
    BUILTIN_CHANNEL_ICONS,
    CONTACT_KIND_ICONS,
    MemoryIconRef,
    decode_channel_icon,
    decode_zone_icon,
    encode_channel_icon,
    encode_zone_icon,
    load_icn_pack_cached,
    load_symbol_icons,
    make_mono_icon_widget,
    resolve_bitmap_for_ref,
)
from ..api import PluginContext, PluginManifest

RADIO_TABLES: tuple[tuple[str, bytes, int, str], ...] = (
    ("/user/channels.ch", b"CHAN", 64, "Channels"),
    ("/user/zones.zn", b"ZONE", 32, "Zones"),
    ("/user/contacts.ct", b"CONT", 32, "Contacts"),
    ("/user/bandplans.bnd", b"BNDP", 32, "Band Plans"),
    ("/user/scanner.hit", b"HITS", 32, "Scanner Hits"),
    ("/user/fm_radio.fm", b"FMBC", 16, "FM Presets"),
)

_MOD_NAMES: dict[int, str] = dict(rigwire.MOD_NAMES)

_DUPLEX_CHOICES: tuple[str, ...] = ("Simplex", "+", "−", "Split", "Off")
_BW_CHOICES: tuple[tuple[str, int], ...] = BANDWIDTH_OPTIONS_HZ
_POWER_CHOICES: tuple[tuple[str, int], ...] = (("5 W", 5000), ("2 W", 2000), ("1 W", 1000), ("0.5 W", 500))
_STEP_CHOICES: tuple[tuple[str, int], ...] = (
    ("2.5 kHz", 2_500),
    ("5 kHz", 5_000),
    ("6.25 kHz", 6_250),
    ("12.5 kHz", 12_500),
    ("25 kHz", 25_000),
    ("50 kHz", 50_000),
    ("100 kHz", 100_000),
)

# Canonical #[repr(C)] layouts matching firmware Rust structs byte-for-byte
_HDR_KERNEL = struct.Struct("<4sBBHHHI")                  # store.rs::TableHeader (16 B)
_HDR_CPX = struct.Struct("<4sHHHHBBH")                   # tables.rs::TableFileHeader (16 B)
_CHAN_STRUCT = struct.Struct("<IIHHBBHHHHHHHB9B16s8sH")  # record.rs::ChannelRecord (64 B)
_ZONE_STRUCT = struct.Struct("<HHHHHHBB16sH")            # tables.rs::ZoneRecord (32 B)
_CONT_STRUCT = struct.Struct("<8sHHBBBBbB14s")           # tables.rs::ContactRecord (32 B)
_BNDP_STRUCT = struct.Struct("<IIIhHHHBBBB8s")           # tables.rs::BandPlanRecord (32 B)
_HITS_STRUCT = struct.Struct("<IIHHHHbBBBH10s")          # tables.rs::ScanHitRecord (32 B)
_FMBC_STRUCT = struct.Struct("<IHBb8s")                  # tables.rs::FmStationRecord (16 B)


def _decode_str(raw: bytes) -> str:
    return raw.split(b"\x00", 1)[0].decode("utf-8", errors="ignore").strip()


def _fmt_subaudible(raw_word: int) -> str:
    kind, val, inv = decode_subaudible(raw_word)
    if kind == "ctcss":
        return f"{val:.1f} Hz"
    if kind == "dcs":
        return f"D{int(val):03d}{'I' if inv else 'N'}"
    return ""


def _fmt_power_mw(mw: int) -> str:
    if mw <= 0:
        return ""
    if mw >= 1000:
        w = mw / 1000.0
        return f"{w:.0f} W" if abs(w - round(w)) < 0.05 else f"{w:.1f} W"
    return f"{mw} mW"


def _parse_header(raw: bytes, expected_fourcc: bytes, default_stride: int) -> dict[str, Any]:
    if len(raw) < 16:
        raise ValueError(f"Truncated memory file ({len(raw)} B)")
    ident = raw[:4]
    if ident != expected_fourcc and ident != expected_fourcc[::-1]:
        raise ValueError(f"Unexpected format '{ident.decode('ascii', errors='replace')}'")

    _, k_ver, stride_shift, k_flags, k_cap, k_cnt, k_crc = _HDR_KERNEL.unpack_from(raw, 0)
    k_crc_ok = (zlib.crc32(raw[:12]) & 0xFFFFFFFF) == k_crc
    if 4 <= stride_shift <= 9 and (k_crc_ok or (1 << stride_shift) == default_stride):
        return {
            "fourcc": expected_fourcc.decode("ascii"),
            "version": k_ver,
            "stride": 1 << stride_shift,
            "header_count": k_cnt,
            "capacity": k_cap,
            "flags": k_flags,
            "crc_ok": k_crc_ok,
        }

    _, c_ver, c_cnt, c_max, c_stride, _bank, c_flags, c_crc = _HDR_CPX.unpack_from(raw, 0)
    if c_stride in (16, 32, 64, 128):
        return {
            "fourcc": expected_fourcc.decode("ascii"),
            "version": c_ver,
            "stride": c_stride,
            "header_count": c_cnt,
            "capacity": c_max,
            "flags": c_flags,
            "crc_ok": crc16_ccitt(raw[:14]) == c_crc,
        }

    return {
        "fourcc": expected_fourcc.decode("ascii"),
        "version": k_ver,
        "stride": default_stride,
        "header_count": 0,
        "capacity": (len(raw) - 16) // default_stride,
        "flags": 0,
        "crc_ok": False,
    }


def parse_binary_table(raw: bytes, expected_fourcc: bytes, record_size: int) -> dict[str, Any]:
    """Decode a Farad memory file using exact canonical firmware struct layouts."""
    hdr = _parse_header(raw, expected_fourcc, record_size)
    eff_stride = int(hdr["stride"])
    payload = raw[16:]
    n_slots = len(payload) // eff_stride
    decoded: list[dict[str, Any]] = []

    for idx in range(min(n_slots, 1024)):
        chunk = payload[idx * eff_stride : (idx + 1) * eff_stride]
        if not any(chunk):
            continue

        item: dict[str, Any] = {
            "index": idx,
            "offset": 16 + idx * eff_stride,
            "name": f"#{idx + 1}",
            "raw": chunk,
            "detail": "",
        }

        if expected_fourcc == b"CHAN" and len(chunk) >= _CHAN_STRUCT.size:
            unpacked = _CHAN_STRUCT.unpack_from(chunk, 0)
            rx_hz, tx_hz = unpacked[0], unpacked[1]
            mod = unpacked[4]
            rx_sub, tx_sub = unpacked[6], unpacked[7]
            flags, power_mw = unpacked[9], unpacked[10]
            name = _decode_str(unpacked[23])
            rec_crc = unpacked[25]
            if rx_hz == 0 and tx_hz == 0 and not name:
                continue
            item["name"] = name or f"Channel {idx + 1}"
            item["rx_hz"] = rx_hz
            item["tx_hz"] = tx_hz
            item["rx_mhz"] = f"{rx_hz / 1e6:.5f} MHz" if rx_hz else "—"
            item["tx_mhz"] = f"{tx_hz / 1e6:.5f} MHz" if tx_hz else "—"
            item["mod"] = mod
            item["mod_name"] = _MOD_NAMES.get(mod, f"M{mod}")
            item["crc_ok"] = (rec_crc == 0) or (crc16_ccitt(chunk[:62]) == rec_crc)

            parts: list[str] = [f"{rx_hz / 1e6:.4f} MHz" if rx_hz else "No RX"]
            if flags & FLAG_TX_INHIBIT:
                parts.append("RX Only")
            elif tx_hz and tx_hz != rx_hz:
                parts.append(f"TX {(tx_hz - rx_hz) / 1e6:+.3f}")
            parts.append(item["mod_name"])
            tx_t, rx_t = _fmt_subaudible(tx_sub), _fmt_subaudible(rx_sub)
            if tx_t and tx_t == rx_t:
                parts.append(f"Tone {tx_t}")
            elif tx_t:
                parts.append(f"TX {tx_t}")
            elif rx_t:
                parts.append(f"RX {rx_t}")
            pwr_s = _fmt_power_mw(power_mw)
            if pwr_s and not (flags & FLAG_TX_INHIBIT):
                parts.append(pwr_s)
            item["detail"] = " · ".join(parts)

        elif expected_fourcc == b"ZONE" and len(chunk) >= _ZONE_STRUCT.size:
            zid, zflags, home_uid, _p1, _p2, _lh, _res, dwell, zname_b, zcrc = _ZONE_STRUCT.unpack_from(chunk, 0)
            name = _decode_str(zname_b)
            if not (zflags & 1) and not name:
                continue
            item["name"] = name or f"Zone {zid or (idx + 1)}"
            item["crc_ok"] = (zcrc == 0) or (crc16_ccitt(chunk[:30]) == zcrc)
            bits = [f"ID {zid}"]
            if home_uid:
                bits.append(f"Home #{home_uid}")
            if zflags & (1 << 1):
                bits.append("Scan")
            if dwell:
                bits.append(f"Dwell {dwell / 10.0:.1f} s")
            item["detail"] = " · ".join(bits)

        elif expected_fourcc == b"CONT" and len(chunk) >= _CONT_STRUCT.size:
            cid_b, _pg, _cflags, kind, _scheme, _tr, _rp, rssi, _lm, cname_b = _CONT_STRUCT.unpack_from(chunk, 0)
            name = _decode_str(cname_b)
            if not name and not any(cid_b):
                continue
            kind_lbl = {0: "Station", 1: "Group", 2: "Topic", 3: "Repeater"}.get(kind, "Contact")
            id_hex = cid_b.rstrip(b"\x00").hex().upper() or "—"
            item["name"] = name or id_hex
            bits = [kind_lbl]
            if id_hex != "—" and id_hex != item["name"]:
                bits.append(id_hex[:12])
            if rssi > -128:
                bits.append(f"{rssi} dBm")
            item["detail"] = " · ".join(bits)

        elif expected_fourcc == b"BNDP" and len(chunk) >= _BNDP_STRUCT.size:
            lo_hz, hi_hz, _last, _off, max_mw, _step, bflags, def_mod, _bw, _ci, _pa, bname_b = _BNDP_STRUCT.unpack_from(chunk, 0)
            name = _decode_str(bname_b)
            if lo_hz == 0 and hi_hz == 0 and not name:
                continue
            item["name"] = name or f"Band {idx + 1}"
            mod_s = _MOD_NAMES.get(def_mod, "FM")
            tx_s = "TX Allowed" if (bflags & (1 << 1) and max_mw > 0) else "RX Only"
            item["detail"] = f"{lo_hz / 1e6:.3f} – {hi_hz / 1e6:.3f} MHz · {mod_s} · {tx_s}"

        elif expected_fourcc == b"HITS" and len(chunk) >= _HITS_STRUCT.size:
            hz, _seen, sub, hits, _dur, _hf, peak_rssi, _nf, hmod, _hbw, _mc, lbl_b = _HITS_STRUCT.unpack_from(chunk, 0)
            if hz == 0:
                continue
            lbl = _decode_str(lbl_b)
            item["name"] = lbl or f"{hz / 1e6:.4f} MHz"
            item["rx_hz"] = hz
            item["mod_name"] = _MOD_NAMES.get(hmod, "FM")
            bits = [f"{hz / 1e6:.4f} MHz", item["mod_name"], f"{hits} hit{'s' if hits != 1 else ''}"]
            if peak_rssi > -128:
                bits.append(f"{peak_rssi} dBm")
            tone_s = _fmt_subaudible(sub)
            if tone_s:
                bits.append(tone_s)
            item["detail"] = " · ".join(bits)

        elif expected_fourcc == b"FMBC" and len(chunk) >= _FMBC_STRUCT.size:
            khz, rds_pi, fflags, rssi, fname_b = _FMBC_STRUCT.unpack_from(chunk, 0)
            if khz == 0 and not (fflags & 1):
                continue
            mhz = (khz / 1000.0) if khz > 10_000 else (khz / 10.0)
            name = _decode_str(fname_b)
            item["name"] = name or f"{mhz:.1f} MHz"
            bits = [f"{mhz:.1f} MHz"]
            if rds_pi:
                bits.append(f"RDS 0x{rds_pi:04X}")
            if rssi > -128:
                bits.append(f"{rssi} dBm")
            item["detail"] = " · ".join(bits)

        decoded.append(item)

    return {
        "fourcc": hdr["fourcc"],
        "version": hdr["version"],
        "stride": eff_stride,
        "header_count": hdr["header_count"],
        "capacity": n_slots,
        "flags": hdr["flags"],
        "crc_ok": hdr["crc_ok"],
        "records": decoded,
    }


def table_to_csv(parsed: dict[str, Any], raw_bytes: bytes = b"") -> str:
    """Serialize decoded memories to CSV (CHIRP CSV for channels when raw bytes are available)."""
    fourcc = parsed.get("fourcc", "")
    if fourcc == "CHAN" and raw_bytes:
        try:
            return export_chirp_csv(raw_bytes)
        except Exception:
            pass
    buf = io.StringIO()
    w = csv.writer(buf)
    if fourcc == "CHAN":
        w.writerow(["Location", "Name", "RX MHz", "TX MHz", "Mode"])
        for r in parsed["records"]:
            w.writerow([r["index"] + 1, r["name"], r.get("rx_mhz", ""), r.get("tx_mhz", ""), r.get("mod_name", "FM")])
    else:
        w.writerow(["Index", "Name", "Details"])
        for r in parsed["records"]:
            w.writerow([r["index"] + 1, r["name"], r.get("detail", "")])
    return buf.getvalue()


def _duplex_of(ch: ChannelEntry) -> tuple[int, float]:
    """Return `(duplex_idx, offset_or_tx_mhz)` for a ChannelEntry."""
    if ch.flags & FLAG_TX_INHIBIT:
        return (4, 0.0)  # Off
    if ch.tx_hz == 0 or ch.tx_hz == ch.rx_hz:
        return (0, 0.0)  # Simplex
    diff = ch.tx_hz - ch.rx_hz
    if abs(diff) <= 15_000_000:
        return (1 if diff > 0 else 2, abs(diff) / 1e6)
    return (3, ch.tx_hz / 1e6)  # Split


def _apply_duplex(ch: ChannelEntry, dup_idx: int, val_mhz: float) -> None:
    if dup_idx == 4:  # Off (RX only)
        ch.flags |= FLAG_TX_INHIBIT
        ch.tx_hz = ch.rx_hz
        return
    ch.flags &= ~FLAG_TX_INHIBIT
    hz = max(0, int(round(val_mhz * 1_000_000)))
    if dup_idx == 0:
        ch.tx_hz = ch.rx_hz
    elif dup_idx == 1:
        ch.tx_hz = ch.rx_hz + hz
    elif dup_idx == 2:
        ch.tx_hz = max(18_000_000, ch.rx_hz - hz)
    elif dup_idx == 3:
        ch.tx_hz = hz if hz >= 18_000_000 else ch.rx_hz


def _make_channel_gobject_class() -> type:
    import gi

    gi.require_version("GObject", "2.0")
    from gi.repository import GObject

    class ChannelRowItem(GObject.Object):
        __gtype_name__ = "FaradChannelRowItem"

        def __init__(self, index: int, entry: ChannelEntry) -> None:
            super().__init__()
            self.index = index
            self.entry = entry

    return ChannelRowItem


_CHANNEL_ROW_CLS: type | None = None


def _get_channel_row_cls() -> type:
    global _CHANNEL_ROW_CLS
    if _CHANNEL_ROW_CLS is None:
        _CHANNEL_ROW_CLS = _make_channel_gobject_class()
    return _CHANNEL_ROW_CLS


_BP_ROW_CLS: type | None = None


def _get_bp_row_cls() -> type:
    global _BP_ROW_CLS
    if _BP_ROW_CLS is None:
        import gi

        gi.require_version("GObject", "2.0")
        from gi.repository import GObject

        class BandPlanRowItem(GObject.Object):
            __gtype_name__ = "FaradBandPlanRowItem"

            def __init__(self, index: int, entry: BandPlanEntry) -> None:
                super().__init__()
                self.index = index
                self.entry = entry

        _BP_ROW_CLS = BandPlanRowItem
    return _BP_ROW_CLS


class TableInspectorPlugin:
    """Radio Memories Manager with Antenna-style Gtk.ColumnView Channel Spreadsheet & Multi-Format I/O."""

    manifest = PluginManifest(
        id="table-inspector",
        name="Memories",
        version="3.1.0",
        description="Antenna-style channel spreadsheet with all 11 modulation modes, regional presets, CHIRP CSV, Quansheng EEPROM, and plugin formats.",
        capabilities=("events.subscribe", "ui.page", "radio.read", "radio.control", "fs.read", "fs.write"),
        icon="view-list-symbolic",
        builtin=True,
    )

    def __init__(self) -> None:
        self._ctx: PluginContext | None = None
        self._parsed: dict[str, Any] | None = None
        self._raw_bytes: bytes = b""
        self._channels: list[ChannelEntry] = []
        self._bandplans: list[BandPlanEntry] = []
        self._zones: list[ZoneEntry] = []
        self._fm_presets: list[FmPresetEntry] = []
        self._dirty: bool = False
        self._bp_dirty: bool = False
        self._zones_dirty: bool = False
        self._fm_dirty: bool = False
        self._cur_table_idx: int = 0
        self._search_debounce_id: int = 0
        self._list_store: Any = None
        self._selection: Any = None
        self._col_view: Any = None
        self._bp_store: Any = None
        self._bp_selection: Any = None
        self._bp_col_view: Any = None
        self._bp_presets_btn: Any = None
        self._list_box: Any = None
        self._stack: Any = None
        self._empty: Any = None
        self._meta_lbl: Any = None
        self._search_entry: Any = None
        self._read_btn: Any = None
        self._write_btn: Any = None
        self._add_btn: Any = None
        self._move_up_btn: Any = None
        self._move_dn_btn: Any = None
        self._sort_btn: Any = None
        self._tune_btn: Any = None
        self._dup_btn: Any = None
        self._del_btn: Any = None
        self._cols_btn: Any = None
        self._presets_btn: Any = None
        self._io_btn: Any = None
        self._hex_btn: Any = None
        self._io_menu: Any = None
        self._io_actions: Any = None
        self._root_widget: Any = None
        self._subbar: Any = None
        self._batch_btn: Any = None
        self._undo_btn: Any = None
        self._zone_dd: Any = None
        self._search_bar: Any = None
        self._ctx_popover: Any = None
        self._undo_stack: list[list[bytes]] = []
        self._clipboard_channel: bytes | None = None
        self._filter_mode: str = "all"
        self._zone_filter: int = 0
        self._visible_indices: list[int] = []
        self._bank_btns: list[Any] = []
        self._custom_icn_path: str = ""
        self._group_icons: dict[int, MemoryIconRef] = {}

    def activate(self, ctx: PluginContext) -> None:
        self._ctx = ctx
        ctx.subscribe("link.connected", lambda _e: self._on_link_change(), main_thread=True)
        ctx.subscribe("link.disconnected", lambda _e: self._on_link_change(), main_thread=True)
        if ctx.memory_formats is not None:
            ctx.memory_formats.on_change(self._rebuild_io_menu_idle)
        ctx.register_page(
            "memories",
            "Memories",
            "view-list-symbolic",
            self._build_page,
            section="Radio",
            order=12,
            subtitle="Channels, presets, CHIRP & firmware codeplugs",
        )

    def deactivate(self) -> None:
        self._ctx = None
        self._list_box = None
        self._col_view = None
        self._stack = None
        self._root_widget = None

    def _rebuild_io_menu_idle(self) -> None:
        from gi.repository import GLib

        GLib.idle_add(lambda: (self._rebuild_io_menu(), False)[1])

    def _is_channels_bank(self) -> bool:
        return self._cur_table_idx == 0

    def _is_zones_bank(self) -> bool:
        return self._cur_table_idx == 1

    def _is_bandplans_bank(self) -> bool:
        return self._cur_table_idx == 3

    def _is_hits_bank(self) -> bool:
        return self._cur_table_idx == 4

    def _is_fm_bank(self) -> bool:
        return self._cur_table_idx == 5

    def _current_dirty(self) -> bool:
        if self._is_channels_bank():
            return self._dirty
        if self._is_bandplans_bank():
            return self._bp_dirty
        if self._is_zones_bank():
            return self._zones_dirty
        if self._is_fm_bank():
            return self._fm_dirty
        return False

    def _mark_dirty(self, dirty: bool = True) -> None:
        if self._is_channels_bank():
            self._dirty = dirty
        elif self._is_bandplans_bank():
            self._bp_dirty = dirty
        elif self._is_zones_bank():
            self._zones_dirty = dirty
        elif self._is_fm_bank():
            self._fm_dirty = dirty
        self._sync_toolbar_state()

    def _on_link_change(self) -> None:
        self._sync_toolbar_state()
        if self._ctx is None or self._stack is None:
            return
        lk = self._ctx.link
        if lk.connected and lk.link_mode == "rigwire":
            if self._root_widget is not None and self._root_widget.get_mapped():
                self._load_selected()
        elif not (self._is_channels_bank() or self._is_bandplans_bank()):
            self._set_offline()

    def _sync_toolbar_state(self) -> None:
        lk = self._ctx.link if self._ctx else None
        online = bool(lk and lk.connected and lk.link_mode == "rigwire")
        is_ch = self._is_channels_bank()
        is_bp = self._is_bandplans_bank()
        is_zn = self._is_zones_bank()
        is_fm = self._is_fm_bank()
        is_editable = is_ch or is_bp or is_zn or is_fm
        cur_dirty = self._current_dirty()

        if self._read_btn is not None:
            self._read_btn.set_sensitive(online)
        if self._write_btn is not None:
            self._write_btn.set_visible(is_editable)
            if cur_dirty:
                self._write_btn.add_css_class("suggested-action")
            else:
                self._write_btn.remove_css_class("suggested-action")
            has_items = bool(
                (is_ch and self._channels)
                or (is_bp and self._bandplans)
                or (is_zn and self._zones)
                or (is_fm and self._fm_presets)
            )
            self._write_btn.set_sensitive(online and has_items)
        if self._add_btn is not None:
            self._add_btn.set_visible(is_editable)
        if self._move_up_btn is not None:
            self._move_up_btn.set_visible(is_ch)
            self._move_up_btn.set_sensitive(len(self._channels) > 1)
        if self._move_dn_btn is not None:
            self._move_dn_btn.set_visible(is_ch)
            self._move_dn_btn.set_sensitive(len(self._channels) > 1)
        if self._sort_btn is not None:
            self._sort_btn.set_visible(is_ch)
            self._sort_btn.set_sensitive(len(self._channels) > 1)
        if self._subbar is not None:
            self._subbar.set_visible(is_ch)
        if self._batch_btn is not None:
            self._batch_btn.set_sensitive(bool(self._channels))
        if self._undo_btn is not None:
            self._undo_btn.set_sensitive(bool(self._undo_stack))
        if self._dup_btn is not None:
            self._dup_btn.set_visible(is_ch)
        if self._del_btn is not None:
            self._del_btn.set_visible(is_ch or is_bp)
        if self._tune_btn is not None:
            self._tune_btn.set_visible(is_ch)
            self._tune_btn.set_sensitive(online and bool(self._channels))
        if self._cols_btn is not None:
            self._cols_btn.set_visible(is_ch)
        if self._presets_btn is not None:
            self._presets_btn.set_visible(is_ch)
        if self._bp_presets_btn is not None:
            self._bp_presets_btn.set_visible(is_bp)
        if self._hex_btn is not None:
            self._hex_btn.set_sensitive(bool(self._raw_bytes) or (is_ch and bool(self._channels)) or (is_bp and bool(self._bandplans)))
        if self._meta_lbl is not None:
            if is_ch:
                n = len(self._channels)
                vis = len(self._visible_indices)
                cnt_s = f"{vis} of {n} channels" if vis != n else f"{n} channel{'s' if n != 1 else ''}"
                tail = " · Unsaved changes" if self._dirty else (" · Connected" if online else " · Offline editor")
                self._meta_lbl.set_text(f"{cnt_s}{tail}")
            elif is_bp:
                n = len(self._bandplans)
                tail = " · Unsaved changes" if self._bp_dirty else (" · Connected" if online else " · Offline editor")
                self._meta_lbl.set_text(f"{n} band plan{'s' if n != 1 else ''}{tail}")
            elif is_zn:
                n = len(self._zones)
                tail = " · Unsaved changes" if self._zones_dirty else (" · Connected" if online else " · Offline")
                self._meta_lbl.set_text(f"{n} zone{'s' if n != 1 else ''}{tail}")
            elif is_fm:
                n = len(self._fm_presets)
                tail = " · Unsaved changes" if self._fm_dirty else (" · Connected" if online else " · Offline")
                self._meta_lbl.set_text(f"{n} FM preset{'s' if n != 1 else ''}{tail}")

    def _set_offline(self) -> None:
        self._parsed = None
        self._raw_bytes = b""
        if self._is_channels_bank():
            self._refresh_channel_store()
            self._sync_toolbar_state()
            return
        if self._is_bandplans_bank():
            self._refresh_bp_store()
            self._sync_toolbar_state()
            return
        self._sync_toolbar_state()
        if self._meta_lbl is not None:
            self._meta_lbl.set_text("Offline")
        if self._empty is not None and self._stack is not None:
            self._empty.set_title("No Radio Connected")
            self._empty.set_description("Connect a radio to view this memory bank.")
            self._stack.set_visible_child_name("empty")

    def _load_selected(self) -> None:
        if self._ctx is None or self._stack is None:
            return
        self._sync_toolbar_state()
        lk = self._ctx.link
        if not lk.connected or lk.link_mode != "rigwire":
            self._set_offline()
            return
        path, fourcc, rec_sz, label = RADIO_TABLES[self._cur_table_idx]
        if self._meta_lbl is not None:
            self._meta_lbl.set_text(f"Reading {label.lower()}…")

        read_kind = {
            b"CHAN": "channels_read",
            b"BNDP": "bandplans_read",
            b"ZONE": "zones_read",
            b"FMBC": "fm_read",
        }.get(fourcc, "transfer")

        def _on_prog(_frac: float, msg: str) -> None:
            from gi.repository import GLib

            if self._meta_lbl is not None:
                GLib.idle_add(self._meta_lbl.set_text, msg)

        def _w() -> None:
            try:
                if lk.client is not None:
                    raw = lk.pull_curated(path, kind=read_kind, label=label, on_progress=_on_prog)
                else:
                    raw = self._ctx.read_kernfs(path) if self._ctx else b""
                ch_list: list[ChannelEntry] = []
                bp_list: list[BandPlanEntry] = []
                zn_list: list[ZoneEntry] = []
                fm_list: list[FmPresetEntry] = []
                if fourcc == b"CHAN":
                    try:
                        ch_list = decode_channels_table(raw)
                    except Exception:
                        ch_list = []
                elif fourcc == b"BNDP":
                    try:
                        bp_list = decode_bandplans_table(raw)
                    except Exception:
                        bp_list = []
                elif fourcc == b"ZONE":
                    try:
                        zn_list = decode_zones_table(raw)
                    except Exception:
                        zn_list = []
                elif fourcc == b"FMBC":
                    try:
                        fm_list = decode_fm_table(raw)
                    except Exception:
                        fm_list = []
                parsed = parse_binary_table(raw, fourcc, rec_sz)
                err = ""
            except Exception as exc:
                raw = b""
                ch_list, bp_list, zn_list, fm_list = [], [], [], []
                parsed = None
                err = str(exc)

            from gi.repository import GLib

            def _apply() -> bool:
                self._raw_bytes = raw
                self._parsed = parsed
                if self._is_channels_bank():
                    if not err:
                        self._channels = ch_list
                        self._mark_dirty(False)
                    self._refresh_channel_store()
                    self._sync_toolbar_state()
                    return False

                if self._is_bandplans_bank():
                    if not err:
                        self._bandplans = bp_list
                        self._mark_dirty(False)
                    self._refresh_bp_store()
                    self._sync_toolbar_state()
                    return False

                if self._is_zones_bank() and not err:
                    self._zones = zn_list
                    self._zones_dirty = False
                if self._is_fm_bank() and not err:
                    self._fm_presets = fm_list
                    self._fm_dirty = False

                if err or parsed is None:
                    if self._meta_lbl is not None:
                        self._meta_lbl.set_text(f"{label} · not initialized on radio")
                    if self._empty is not None and self._stack is not None:
                        self._empty.set_title(f"No {label}")
                        self._empty.set_description(f"No saved {label.lower()} were found on this radio.")
                        self._stack.set_visible_child_name("empty")
                    self._sync_toolbar_state()
                    return False
                if self._meta_lbl is not None:
                    n = len(parsed["records"])
                    self._meta_lbl.set_text(f"{n} {label.lower()} saved · {parsed['capacity']} slots")
                self._render_records()
                self._sync_toolbar_state()
                return False

            GLib.idle_add(_apply)

        threading.Thread(target=_w, daemon=True).start()

    def _write_current_bank(self) -> None:
        if self._ctx is None:
            return
        lk = self._ctx.link
        if not lk.connected or lk.link_mode != "rigwire":
            self._ctx.toast("Connect a radio first")
            return
        if self._is_channels_bank():
            for i, ch in enumerate(self._channels):
                ch.location = i
            path, blob, label, write_kind = "/user/channels.ch", encode_channels_table(self._channels), f"{len(self._channels)} ch", "channels_write"
        elif self._is_bandplans_bank():
            path, blob, label, write_kind = "/user/bandplans.bnd", encode_bandplans_table(self._bandplans), f"{len(self._bandplans)} plans", "bandplans_write"
        elif self._is_zones_bank():
            path, blob, label, write_kind = "/user/zones.zn", encode_zones_table(self._zones), f"{len(self._zones)} zones", "zones_write"
        elif self._is_fm_bank():
            path, blob, label, write_kind = "/user/fm_radio.fm", encode_fm_table(self._fm_presets), f"{len(self._fm_presets)} FM", "fm_write"
        else:
            return

        if self._meta_lbl is not None:
            self._meta_lbl.set_text(f"Writing {label}…")

        def _on_prog(_frac: float, msg: str) -> None:
            from gi.repository import GLib

            if self._meta_lbl is not None:
                GLib.idle_add(self._meta_lbl.set_text, msg)

        def _w() -> None:
            try:
                if lk.client is not None:
                    lk.push_curated(path, blob, kind=write_kind, label=label, on_progress=_on_prog)
                elif self._ctx:
                    self._ctx.write_kernfs(path, blob)
                err = ""
            except Exception as exc:
                err = str(exc)

            from gi.repository import GLib

            def _done() -> bool:
                if err:
                    if self._ctx:
                        self._ctx.toast(f"Write failed: {err}")
                else:
                    self._raw_bytes = blob
                    self._mark_dirty(False)
                    if self._ctx:
                        self._ctx.toast(f"Saved {label} to radio")
                self._sync_toolbar_state()
                return False

            GLib.idle_add(_done)

        threading.Thread(target=_w, daemon=True).start()

    def _refresh_bp_store(self) -> None:
        if self._bp_store is None or self._stack is None:
            return
        RowCls = _get_bp_row_cls()
        q = self._search_entry.get_text().strip().lower() if self._search_entry is not None else ""
        self._bp_store.remove_all()
        shown = 0
        for idx, bp in enumerate(self._bandplans):
            if q:
                hay = f"{bp.name} {bp.start_hz / 1e6:.3f} {bp.end_hz / 1e6:.3f} {ID_TO_MODE.get(bp.modulation, '')}".lower()
                if q not in hay:
                    continue
            self._bp_store.append(RowCls(idx, bp))
            shown += 1
        if shown == 0:
            self._empty.set_title("No Matching Band Plans" if q else "No Band Plans")
            self._empty.set_description(
                f'No band plans match "{q}".'
                if q
                else "Load an ITU Region preset (Europe, Americas, Asia-Pacific) or click + to add a band."
            )
            self._stack.set_visible_child_name("empty")
        else:
            self._stack.set_visible_child_name("bandplans")
        self._sync_toolbar_state()

    def _apply_bandplan_preset(self, preset_id: str) -> None:
        plans = build_bandplan_preset(preset_id)
        if not plans:
            return
        self._bandplans = plans
        self._bp_dirty = True
        self._refresh_bp_store()
        if self._ctx:
            self._ctx.toast(f"Loaded {len(plans)} regional band plans — click Write to save to radio")

    def _add_current_item(self) -> None:
        if self._is_channels_bank():
            self._add_channel()
        elif self._is_bandplans_bank():
            self._bandplans.append(BandPlanEntry(name=f"Band {len(self._bandplans) + 1}"[:8], start_hz=144_000_000, end_hz=146_000_000))
            self._bp_dirty = True
            self._refresh_bp_store()
        elif self._is_zones_bank():
            zid = max((z.zone_id for z in self._zones), default=0) + 1
            self._zones.append(ZoneEntry(zone_id=zid, name=f"Zone {zid}"))
            self._zones_dirty = True
            self._raw_bytes = encode_zones_table(self._zones)
            self._parsed = parse_binary_table(self._raw_bytes, b"ZONE", 32)
            self._render_records()
            self._sync_toolbar_state()
        elif self._is_fm_bank():
            self._fm_presets.append(FmPresetEntry(name=f"FM {len(self._fm_presets) + 1}", freq_khz=100_000))
            self._fm_dirty = True
            self._raw_bytes = encode_fm_table(self._fm_presets)
            self._parsed = parse_binary_table(self._raw_bytes, b"FMBC", 16)
            self._render_records()
            self._sync_toolbar_state()

    def _save_hit_to_channels(self, rec: dict[str, Any]) -> None:
        hz = int(rec.get("rx_hz") or 0)
        if hz <= 0:
            return
        mod = MODE_TO_ID.get(str(rec.get("mod_name") or "FM").upper(), 0)
        ch = ChannelEntry(
            location=len(self._channels),
            name=str(rec.get("name") or f"{hz / 1e6:.3f}")[:16],
            rx_hz=hz,
            tx_hz=hz,
            modulation=mod,
            bandwidth_hz=12_500,
            step_hz=12_500,
            power_mw=5000,
        )
        self._channels.append(ch)
        self._dirty = True
        if self._ctx:
            self._ctx.toast(f"Added {ch.name} ({hz / 1e6:.4f} MHz) to Channels")

    # ------------------------------------------------------------------ Channel Spreadsheet Store & Sheet Ops
    def _push_undo(self) -> None:
        snap = [ch.to_bytes() for ch in self._channels]
        self._undo_stack.append(snap)
        if len(self._undo_stack) > 20:
            self._undo_stack.pop(0)
        if self._undo_btn is not None:
            self._undo_btn.set_sensitive(True)

    def _undo(self) -> None:
        if not self._undo_stack:
            return
        snap = self._undo_stack.pop()
        self._channels = [ChannelEntry.from_bytes(b, index=i) for i, b in enumerate(snap)]
        self._mark_dirty(True)
        self._refresh_channel_store()
        if self._ctx:
            self._ctx.toast("Undid last channel change")

    def _channel_matches_filters(self, ch: ChannelEntry) -> bool:
        if self._zone_filter > 0:
            zbit = 1 << (self._zone_filter - 1)
            if not (ch.zone_mask & zbit):
                return False
        fm = self._filter_mode
        if fm == "fav":
            return bool(ch.flags & FLAG_FAVORITE)
        if fm == "rpt":
            return ch.tx_hz != 0 and ch.tx_hz != ch.rx_hz
        if fm == "simplex":
            return ch.tx_hz == 0 or ch.tx_hz == ch.rx_hz
        if fm == "vhf":
            return 136_000_000 <= ch.rx_hz < 174_000_000
        if fm == "uhf":
            return 400_000_000 <= ch.rx_hz < 480_000_000
        if fm == "air":
            return ch.modulation == 1 or (108_000_000 <= ch.rx_hz < 137_000_000)
        return True

    def _refresh_channel_store(self, select_phys: int | None = None) -> None:
        if self._list_store is None or self._stack is None:
            return
        RowCls = _get_channel_row_cls()
        q = self._search_entry.get_text().strip().lower() if self._search_entry is not None else ""
        self._list_store.remove_all()
        self._visible_indices = []
        target_row = -1
        for idx, ch in enumerate(self._channels):
            if not self._channel_matches_filters(ch):
                continue
            if q:
                hay = f"{idx + 1} {ch.name} {ch.rx_hz / 1e6:.5f} {ID_TO_MODE.get(ch.modulation, '')}".lower()
                if q not in hay:
                    continue
            if select_phys is not None and idx == select_phys:
                target_row = len(self._visible_indices)
            self._visible_indices.append(idx)
            self._list_store.append(RowCls(idx, ch))

        shown = len(self._visible_indices)
        if shown == 0:
            filtered = bool(q or self._filter_mode != "all" or self._zone_filter > 0)
            self._empty.set_title("No Matching Channels" if filtered else "No Channels")
            self._empty.set_description(
                "No channels match the active filter or search query."
                if filtered
                else "Click Read to load from radio, Add to create a channel, or use Presets / Import."
            )
            self._stack.set_visible_child_name("empty")
        else:
            self._stack.set_visible_child_name("channels")
            if target_row >= 0 and self._selection is not None:
                self._selection.set_selected(target_row)
        self._sync_toolbar_state()

    def _selected_channel_index(self) -> int | None:
        if self._selection is None:
            return None
        item = self._selection.get_selected_item()
        return int(item.index) if item is not None else None

    def _add_channel(self, at_index: int | None = None) -> None:
        self._push_undo()
        pos = len(self._channels) if at_index is None else max(0, min(len(self._channels), at_index))
        ch = ChannelEntry(
            location=pos,
            name=f"CH-{len(self._channels) + 1:03d}",
            rx_hz=145_500_000,
            tx_hz=145_500_000,
            step_hz=12_500,
            bandwidth_hz=12_500,
            modulation=0,
            power_mw=5000,
            zone_mask=(1 << (self._zone_filter - 1)) if self._zone_filter > 0 else 1,
        )
        self._channels.insert(pos, ch)
        for i, c in enumerate(self._channels):
            c.location = i
        self._mark_dirty(True)
        self._refresh_channel_store(select_phys=pos)

    def _duplicate_selected(self, idx: int | None = None) -> None:
        idx = self._selected_channel_index() if idx is None else idx
        if idx is None or not (0 <= idx < len(self._channels)):
            return
        self._push_undo()
        src = self._channels[idx]
        clone = ChannelEntry.from_bytes(src.to_bytes(), index=idx + 1)
        clone.location = idx + 1
        self._channels.insert(idx + 1, clone)
        for i, c in enumerate(self._channels):
            c.location = i
        self._mark_dirty(True)
        self._refresh_channel_store(select_phys=idx + 1)

    def _copy_selected_channel(self, idx: int | None = None) -> None:
        idx = self._selected_channel_index() if idx is None else idx
        if idx is None or not (0 <= idx < len(self._channels)):
            return
        self._clipboard_channel = self._channels[idx].to_bytes()
        if self._ctx:
            self._ctx.toast(f"Copied {self._channels[idx].name or f'CH-{idx + 1}'}")

    def _paste_channel(self, after_idx: int | None = None) -> None:
        if not self._clipboard_channel:
            return
        self._push_undo()
        idx = self._selected_channel_index() if after_idx is None else after_idx
        pos = (idx + 1) if (idx is not None and 0 <= idx < len(self._channels)) else len(self._channels)
        clone = ChannelEntry.from_bytes(self._clipboard_channel, index=pos)
        self._channels.insert(pos, clone)
        for i, c in enumerate(self._channels):
            c.location = i
        self._mark_dirty(True)
        self._refresh_channel_store(select_phys=pos)

    def _move_selected(self, delta: int, idx: int | None = None) -> None:
        idx = self._selected_channel_index() if idx is None else idx
        if idx is None or not (0 <= idx < len(self._channels)):
            return
        target = max(0, min(len(self._channels) - 1, idx + delta))
        if target == idx:
            return
        self._push_undo()
        dst = move_channel(self._channels, idx, target)
        self._mark_dirty(True)
        self._refresh_channel_store(select_phys=dst)

    def _move_to_slot(self, idx: int, dst_slot: int) -> None:
        if not (0 <= idx < len(self._channels)):
            return
        target = max(0, min(len(self._channels) - 1, dst_slot))
        if target == idx:
            return
        self._push_undo()
        dst = move_channel(self._channels, idx, target)
        self._mark_dirty(True)
        self._refresh_channel_store(select_phys=dst)

    def _toggle_channel_flag(self, idx: int, flag_bit: int, label: str) -> None:
        if not (0 <= idx < len(self._channels)):
            return
        self._push_undo()
        ch = self._channels[idx]
        ch.flags ^= flag_bit
        state = "ON" if (ch.flags & flag_bit) else "OFF"
        self._mark_dirty(True)
        self._refresh_channel_store(select_phys=idx)
        if self._ctx:
            self._ctx.toast(f"{ch.name or f'CH-{idx + 1}'}: {label} {state}")

    def _sort_channels(self, key: str) -> None:
        if len(self._channels) < 2:
            return
        self._push_undo()
        sort_channels(self._channels, key=key)
        self._mark_dirty(True)
        self._refresh_channel_store()
        if self._ctx:
            self._ctx.toast(f"Sorted {len(self._channels)} channels by {key}")

    def _batch_apply(self, **kwargs: Any) -> None:
        indices = list(self._visible_indices) if self._visible_indices else list(range(len(self._channels)))
        if not indices:
            return
        self._push_undo()
        n = batch_update_channels(self._channels, indices, **kwargs)
        self._mark_dirty(True)
        self._refresh_channel_store()
        if self._ctx:
            self._ctx.toast(f"Updated {n} channel{'s' if n != 1 else ''}")

    def _deduplicate_channels(self) -> None:
        if len(self._channels) < 2:
            return
        self._push_undo()
        removed = deduplicate_channels(self._channels)
        if removed:
            self._mark_dirty(True)
            self._refresh_channel_store()
            if self._ctx:
                self._ctx.toast(f"Removed {removed} duplicate channel{'s' if removed != 1 else ''}")
        else:
            self._undo_stack.pop()
            if self._ctx:
                self._ctx.toast("No duplicate channels found")

    def _clear_all_channels(self) -> None:
        if not self._channels:
            return
        self._push_undo()
        self._channels.clear()
        self._mark_dirty(True)
        self._refresh_channel_store()
        if self._ctx:
            self._ctx.toast("Cleared all channels (Ctrl+Z to undo)")

    def _delete_selected(self, idx: int | None = None) -> None:
        if self._is_bandplans_bank():
            if self._bp_selection is None:
                return
            item = self._bp_selection.get_selected_item()
            if item is not None and 0 <= item.index < len(self._bandplans):
                self._bandplans.pop(item.index)
                self._bp_dirty = True
                self._refresh_bp_store()
            return
        idx = self._selected_channel_index() if idx is None else idx
        if idx is None or not (0 <= idx < len(self._channels)):
            return
        self._push_undo()
        self._channels.pop(idx)
        for i, c in enumerate(self._channels):
            c.location = i
        self._mark_dirty(True)
        next_sel = min(idx, len(self._channels) - 1) if self._channels else None
        self._refresh_channel_store(select_phys=next_sel)

    def _popup_context_menu(self, widget: Any, x: float, y: float, menu: Any, group_name: str, actions: Any) -> None:
        import gi

        gi.require_version("Gdk", "4.0")
        gi.require_version("Gtk", "4.0")
        from gi.repository import Gdk, Gtk

        if self._ctx_popover is not None:
            try:
                self._ctx_popover.popdown()
                self._ctx_popover.unparent()
            except Exception:
                pass
            self._ctx_popover = None

        widget.insert_action_group(group_name, actions)
        pop = Gtk.PopoverMenu.new_from_model_full(menu, Gtk.PopoverMenuFlags.NESTED)
        pop.set_parent(widget)
        pop.set_has_arrow(False)
        pop.set_halign(Gtk.Align.START)
        rect = Gdk.Rectangle()
        rect.x, rect.y, rect.width, rect.height = int(x), int(y), 1, 1
        pop.set_pointing_to(rect)

        def _cleanup(p: Any) -> None:
            try:
                p.unparent()
            except Exception:
                pass
            if self._ctx_popover is p:
                self._ctx_popover = None

        pop.connect("closed", _cleanup)
        self._ctx_popover = pop
        pop.popup()

    def _open_move_to_slot_dialog(self, idx: int) -> None:
        if self._root_widget is None or not (0 <= idx < len(self._channels)):
            return
        import gi

        gi.require_version("Adw", "1")
        gi.require_version("Gtk", "4.0")
        from gi.repository import Adw, Gtk

        dlg = Adw.AlertDialog(
            heading=f"Move Channel #{idx + 1}",
            body=f"Choose a new slot position (1–{len(self._channels)}) for {self._channels[idx].name or f'CH-{idx + 1}'}:",
        )
        spin = Gtk.SpinButton.new_with_range(1, max(1, len(self._channels)), 1)
        spin.set_value(idx + 1)
        spin.set_halign(Gtk.Align.CENTER)
        dlg.set_extra_child(spin)
        dlg.add_response("cancel", "Cancel")
        dlg.add_response("move", "Move")
        dlg.set_response_appearance("move", Adw.ResponseAppearance.SUGGESTED)
        dlg.set_default_response("move")
        dlg.set_close_response("cancel")
        dlg.connect("response", lambda _d, r: self._move_to_slot(idx, int(spin.get_value()) - 1) if r == "move" else None)
        dlg.present(self._root_widget.get_root())

    def _set_channel_icon(self, idx: int, ref: MemoryIconRef) -> None:
        if not (0 <= idx < len(self._channels)):
            return
        self._push_undo()
        ch = self._channels[idx]
        ch.user_tag = encode_channel_icon(ref, favorite=bool(ch.flags & FLAG_FAVORITE))
        self._mark_dirty(True)
        self._refresh_channel_store(select_phys=idx)

    def _batch_set_icon(self, ref: MemoryIconRef) -> None:
        indices = list(self._visible_indices) if self._visible_indices else list(range(len(self._channels)))
        if not indices:
            return
        self._push_undo()
        for i in indices:
            if 0 <= i < len(self._channels):
                ch = self._channels[i]
                ch.user_tag = encode_channel_icon(ref, favorite=bool(ch.flags & FLAG_FAVORITE))
        self._mark_dirty(True)
        self._refresh_channel_store()
        if self._ctx:
            self._ctx.toast(f"Applied icon ({ref.label()}) to {len(indices)} channel(s)")

    def _set_zone_icon(self, idx: int, ref: MemoryIconRef) -> None:
        if not (0 <= idx < len(self._zones)):
            return
        self._zones[idx].icon_id = encode_zone_icon(ref)
        self._zones_dirty = True
        self._raw_bytes = encode_zones_table(self._zones)
        self._parsed = parse_binary_table(self._raw_bytes, b"ZONE", 32)
        self._render_records()
        self._sync_toolbar_state()

    def _switch_bank(self, idx: int) -> None:
        if idx == self._cur_table_idx:
            return
        self._cur_table_idx = idx
        for i, btn in enumerate(self._bank_btns):
            if btn.get_active() != (i == idx):
                btn.set_active(i == idx)
        self._load_selected()

    def _open_zone_in_channels(self, zone_1based: int) -> None:
        self._zone_filter = max(0, min(16, zone_1based))
        if self._zone_dd is not None:
            self._zone_dd.set_selected(self._zone_filter)
        self._switch_bank(0)
        self._refresh_channel_store()

    def _open_icon_picker(
        self,
        title: str,
        current: MemoryIconRef,
        on_pick: Any,
        *,
        sample_ch: ChannelEntry | None = None,
    ) -> None:
        """GNOME HIG Visual Icon Picker supporting 16 built-in symbols, 192 symbols.icn glyphs & custom .icn packs."""
        if self._root_widget is None:
            return
        import gi

        gi.require_version("Adw", "1")
        gi.require_version("Gtk", "4.0")
        from gi.repository import Adw, Gio, GLib, Gtk

        dlg = Adw.Dialog(title=title, content_width=520, content_height=520)
        tb = Adw.ToolbarView()
        hdr = Adw.HeaderBar()

        stack = Gtk.Stack(transition_type=Gtk.StackTransitionType.CROSSFADE, transition_duration=120)
        switcher = Adw.ViewSwitcher(stack=stack, policy=Adw.ViewSwitcherPolicy.WIDE)
        hdr.set_title_widget(switcher)

        load_icn_btn = Gtk.Button(icon_name="document-open-symbolic", tooltip_text="Load Custom .icn Pack…")
        hdr.pack_end(load_icn_btn)
        tb.add_top_bar(hdr)

        def _choose(ref: MemoryIconRef) -> None:
            on_pick(ref)
            dlg.close()

        # Tab 1: Built-in 16 Radio Symbols
        bi_scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
        bi_scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        bi_flow = Gtk.FlowBox(
            valign=Gtk.Align.START,
            max_children_per_line=4,
            min_children_per_line=4,
            column_spacing=8,
            row_spacing=8,
            selection_mode=Gtk.SelectionMode.NONE,
            margin_top=12,
            margin_bottom=12,
            margin_start=12,
            margin_end=12,
        )
        for i, nm in enumerate(BUILTIN_CHANNEL_ICON_NAMES):
            ref = MemoryIconRef(kind="auto" if i == 0 else "builtin", index=i)
            bmp = resolve_bitmap_for_ref(ref, sample_ch)
            box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=4, halign=Gtk.Align.CENTER, valign=Gtk.Align.CENTER)
            box.append(make_mono_icon_widget(bmp, size=24))
            lbl = Gtk.Label(label=nm)
            lbl.add_css_class("caption")
            box.append(lbl)
            btn = Gtk.Button(child=box)
            btn.add_css_class("icon-tile-btn")
            if (current.kind == "auto" and i == 0) or (current.kind == "builtin" and current.index == i):
                btn.add_css_class("selected-tile")
            btn.connect("clicked", lambda _b, r=ref: _choose(r))
            bi_flow.append(btn)
        bi_scroll.set_child(bi_flow)
        p1 = stack.add_titled(bi_scroll, "builtin", "Built-in (16)")
        p1.set_icon_name("starred-symbolic")

        # Tab 2: Symbols (192 symbols.icn glyphs or loaded custom .icn pack)
        kit_wrap = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        kit_info = Gtk.Label(xalign=0, margin_top=8, margin_start=14, margin_end=14)
        kit_info.add_css_class("caption")
        kit_info.add_css_class("dim-label")
        kit_wrap.append(kit_info)

        kit_scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
        kit_scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        kit_flow = Gtk.FlowBox(
            valign=Gtk.Align.START,
            max_children_per_line=8,
            min_children_per_line=6,
            column_spacing=6,
            row_spacing=6,
            selection_mode=Gtk.SelectionMode.NONE,
            margin_top=6,
            margin_bottom=12,
            margin_start=12,
            margin_end=12,
        )
        kit_scroll.set_child(kit_flow)
        kit_wrap.append(kit_scroll)

        def _populate_kit(pack_path: str = "") -> None:
            child = kit_flow.get_first_child()
            while child is not None:
                nxt = child.get_next_sibling()
                kit_flow.remove(child)
                child = nxt
            if pack_path:
                try:
                    w, h, glyphs = load_icn_pack_cached(pack_path)
                    kind = "icn"
                    kit_info.set_text(f"Custom pack: {Path(pack_path).name} · {len(glyphs)} icons ({w}×{h})")
                except Exception as exc:
                    kit_info.set_text(f"Failed to load .icn pack: {exc}")
                    return
            else:
                w, h, glyphs = load_symbol_icons()
                kind = "kit"
                kit_info.set_text(f"Symbols · {len(glyphs)} icons ({w}×{h}) · synced on radio")
            for idx, bits in enumerate(glyphs):
                ref = MemoryIconRef(kind=kind, index=idx, pack_path=pack_path)
                btn = Gtk.Button(child=make_mono_icon_widget((w, h, bits), size=20), tooltip_text=f"#{idx + 1}")
                btn.add_css_class("icon-tile-btn")
                if current.kind == kind and current.index == idx:
                    btn.add_css_class("selected-tile")
                btn.connect("clicked", lambda _b, r=ref: _choose(r))
                kit_flow.append(btn)

        _populate_kit(self._custom_icn_path)
        p2 = stack.add_titled(kit_wrap, "kit", "Symbol Kit (.icn)")
        p2.set_icon_name("view-grid-symbolic")
        if current.kind in ("kit", "icn"):
            stack.set_visible_child_name("kit")

        def _load_custom_icn(_b: Any) -> None:
            fdlg = Gtk.FileDialog(title="Open Farad .icn Icon Pack")
            flt = Gtk.FileFilter()
            flt.set_name("Farad Icon Pack (*.icn)")
            flt.add_pattern("*.icn")
            store = Gio.ListStore.new(Gtk.FileFilter)
            store.append(flt)
            fdlg.set_filters(store)

            def _done(d: Any, res: Any) -> None:
                try:
                    p = d.open_finish(res).get_path()
                except GLib.Error:
                    return
                if p:
                    self._custom_icn_path = p
                    _populate_kit(p)
                    stack.set_visible_child_name("kit")

            fdlg.open(self._root_widget.get_root(), None, _done)

        load_icn_btn.connect("clicked", _load_custom_icn)
        tb.set_content(stack)
        dlg.set_child(tb)
        dlg.present(self._root_widget.get_root())

    def _open_channel_editor(self, idx: int) -> None:
        """Full Adwaita sheet dialog editing all 64-byte ChannelRecord fields cleanly."""
        if self._root_widget is None or not (0 <= idx < len(self._channels)):
            return
        import gi

        gi.require_version("Adw", "1")
        gi.require_version("Gtk", "4.0")
        from gi.repository import Adw, Gtk

        ch = self._channels[idx]
        dlg = Adw.Dialog(title=f"Edit Channel #{idx + 1}", content_width=520, content_height=620)
        tb = Adw.ToolbarView()
        hdr = Adw.HeaderBar()
        save_btn = Gtk.Button(label="Apply")
        save_btn.add_css_class("suggested-action")
        hdr.pack_end(save_btn)
        tb.add_top_bar(hdr)

        page = Adw.PreferencesPage()

        # Identity & RF
        g_rf = Adw.PreferencesGroup(title="Frequency &amp; Modulation")
        name_row = Adw.EntryRow(title="Channel Name (max 16 chars)", text=ch.name)
        g_rf.add(name_row)

        cur_ico_ref = [decode_channel_icon(ch.user_tag)]
        ico_row = Adw.ActionRow(title="Channel Icon", subtitle=cur_ico_ref[0].label())
        ico_preview_box = Gtk.Box(valign=Gtk.Align.CENTER)
        ico_preview_box.append(make_mono_icon_widget(resolve_bitmap_for_ref(cur_ico_ref[0], ch), size=20))
        ico_row.add_prefix(ico_preview_box)
        pick_ico_btn = Gtk.Button(label="Choose…", valign=Gtk.Align.CENTER)

        def _picked_in_ed(r: MemoryIconRef) -> None:
            cur_ico_ref[0] = r
            ico_row.set_subtitle(r.label())
            c0 = ico_preview_box.get_first_child()
            if c0 is not None:
                ico_preview_box.remove(c0)
            ico_preview_box.append(make_mono_icon_widget(resolve_bitmap_for_ref(r, ch), size=20))

        pick_ico_btn.connect("clicked", lambda _b: self._open_icon_picker(f"Icon for {ch.name or f'CH-{idx + 1}'}", cur_ico_ref[0], _picked_in_ed, sample_ch=ch))
        ico_row.add_suffix(pick_ico_btn)
        g_rf.add(ico_row)

        rx_row = Adw.EntryRow(title="RX Frequency (MHz)", text=f"{ch.rx_hz / 1e6:.5f}")
        g_rf.add(rx_row)

        dup_i, off_m = _duplex_of(ch)
        dup_row = Adw.ComboRow(title="Duplex", model=Gtk.StringList.new(list(_DUPLEX_CHOICES)), selected=dup_i)
        g_rf.add(dup_row)

        off_row = Adw.EntryRow(title="Offset / Split TX (MHz)", text=f"{off_m:.4f}" if dup_i in (1, 2, 3) else "0.0000")
        g_rf.add(off_row)

        mname = ID_TO_MODE.get(ch.modulation, "FM")
        mode_row = Adw.ComboRow(title="Modulation", model=Gtk.StringList.new(list(ALL_MODES)), selected=(ALL_MODES.index(mname) if mname in ALL_MODES else 0))
        g_rf.add(mode_row)

        bw_i = min(range(len(_BW_CHOICES)), key=lambda i: abs(_BW_CHOICES[i][1] - ch.bandwidth_hz))
        bw_row = Adw.ComboRow(title="IF Bandwidth", model=Gtk.StringList.new([b[0] for b in _BW_CHOICES]), selected=bw_i)
        g_rf.add(bw_row)

        pwr_i = min(range(len(_POWER_CHOICES)), key=lambda i: abs(_POWER_CHOICES[i][1] - ch.power_mw))
        pwr_row = Adw.ComboRow(title="TX Power", model=Gtk.StringList.new([p[0] for p in _POWER_CHOICES]), selected=pwr_i)
        g_rf.add(pwr_row)

        step_i = min(range(len(_STEP_CHOICES)), key=lambda i: abs(_STEP_CHOICES[i][1] - ch.step_hz))
        step_row = Adw.ComboRow(title="Tuning Step", model=Gtk.StringList.new([s[0] for s in _STEP_CHOICES]), selected=step_i)
        g_rf.add(step_row)
        page.add(g_rf)

        # Tones & Signaling
        g_tone = Adw.PreferencesGroup(title="Tones, Audio &amp; DSP")
        tx_tone_row = Adw.EntryRow(title="TX Tone (e.g. 88.5, D023N, D023I)", text=format_tone_string(ch.tx_subaudible))
        rx_tone_row = Adw.EntryRow(title="RX Tone (blank = carrier squelch)", text=format_tone_string(ch.rx_subaudible))
        g_tone.add(tx_tone_row)
        g_tone.add(rx_tone_row)

        sc_sel = 0 if ch.scram_mode == 0 else max(1, min(len(SCRAMBLER_CHOICES) - 1, ch.scram_param + 1))
        scram_row = Adw.ComboRow(title="Scrambler", model=Gtk.StringList.new(list(SCRAMBLER_CHOICES)), selected=sc_sel)
        comp_row = Adw.ComboRow(title="Compander", model=Gtk.StringList.new(list(COMPANDER_CHOICES)), selected=max(0, min(len(COMPANDER_CHOICES) - 1, ch.compand)))
        roger_row = Adw.ComboRow(title="Roger Beep", model=Gtk.StringList.new(list(ROGER_CHANNEL_CHOICES)), selected=max(0, min(len(ROGER_CHANNEL_CHOICES) - 1, ch.roger)))
        ste_row = Adw.ComboRow(title="Squelch Tail Elimination", model=Gtk.StringList.new(list(STE_CHOICES)), selected=max(0, min(len(STE_CHOICES) - 1, ch.ste)))
        for r in (scram_row, comp_row, roger_row, ste_row):
            g_tone.add(r)
        page.add(g_tone)

        # Flags & Zones
        g_fl = Adw.PreferencesGroup(title="Flags &amp; Zones")
        zones_txt = ",".join(str(z + 1) for z in range(16) if ch.zone_mask & (1 << z)) or "1"
        zone_row = Adw.EntryRow(title="Zones (1–16, comma separated)", text=zones_txt)
        g_fl.add(zone_row)
        flag_rows: list[tuple[int, Any]] = []
        for bit, title in (
            (FLAG_FAVORITE, "Favorite ★"),
            (FLAG_SCAN_SKIP, "Scan Skip"),
            (FLAG_TX_INHIBIT, "TX Lock (RX Only)"),
            (FLAG_BUSY_LOCKOUT, "Busy Channel Lockout (BCLO)"),
            (FLAG_REVERSE, "Reverse Repeater"),
            (FLAG_TALKAROUND, "Talkaround"),
        ):
            sw = Adw.SwitchRow(title=title, active=bool(ch.flags & bit))
            g_fl.add(sw)
            flag_rows.append((bit, sw))
        page.add(g_fl)

        def _apply(_b: Any) -> None:
            self._push_undo()
            ch.name = name_row.get_text().strip()[:16]
            try:
                val = float(rx_row.get_text().strip().replace(",", "."))
                hz = int(round(val * 1_000_000)) if val < 10_000 else int(round(val))
                if 18_000_000 <= hz <= 1_300_000_000:
                    ch.rx_hz = hz
            except ValueError:
                pass
            try:
                om = float(off_row.get_text().strip().replace(",", ".") or "0")
            except ValueError:
                om = 0.0
            _apply_duplex(ch, int(dup_row.get_selected()), om)
            ch.modulation = MODE_TO_ID.get(ALL_MODES[int(mode_row.get_selected())], 0)
            ch.bandwidth_hz = _BW_CHOICES[int(bw_row.get_selected())][1]
            if ch.bandwidth_hz >= 20_000:
                ch.flags |= FLAG_WIDE_FILTER
            else:
                ch.flags &= ~FLAG_WIDE_FILTER
            ch.power_mw = _POWER_CHOICES[int(pwr_row.get_selected())][1]
            ch.step_hz = _STEP_CHOICES[int(step_row.get_selected())][1]
            ch.tx_subaudible = parse_tone_string(tx_tone_row.get_text())
            ch.rx_subaudible = parse_tone_string(rx_tone_row.get_text())
            si = int(scram_row.get_selected())
            ch.scram_mode = 1 if si > 0 else 0
            ch.scram_param = max(0, si - 1) if si > 0 else 0
            ch.compand = int(comp_row.get_selected())
            ch.roger = int(roger_row.get_selected())
            ch.ste = int(ste_row.get_selected())
            zmask = 0
            for tok in zone_row.get_text().replace(";", ",").split(","):
                tok = tok.strip()
                if tok.isdigit() and 1 <= int(tok) <= 16:
                    zmask |= 1 << (int(tok) - 1)
            ch.zone_mask = zmask or 1
            for bit, sw in flag_rows:
                if sw.get_active():
                    ch.flags |= bit
                else:
                    ch.flags &= ~bit
            ch.user_tag = encode_channel_icon(cur_ico_ref[0], favorite=bool(ch.flags & FLAG_FAVORITE))
            self._mark_dirty(True)
            self._refresh_channel_store(select_phys=idx)
            dlg.close()

        save_btn.connect("clicked", _apply)
        tb.set_content(page)
        dlg.set_child(tb)
        dlg.present(self._root_widget.get_root())

    def _open_rename_list_item(self, bank_idx: int, item_idx: int) -> None:
        if self._root_widget is None:
            return
        import gi

        gi.require_version("Adw", "1")
        gi.require_version("Gtk", "4.0")
        from gi.repository import Adw, Gtk

        if bank_idx == 1 and 0 <= item_idx < len(self._zones):
            cur = self._zones[item_idx].name
            max_len = 16
            title = f"Rename Zone #{item_idx + 1}"
        elif bank_idx == 5 and 0 <= item_idx < len(self._fm_presets):
            cur = self._fm_presets[item_idx].name
            max_len = 8
            title = f"Rename FM Preset #{item_idx + 1}"
        else:
            return
        dlg = Adw.AlertDialog(heading=title, body="Enter new name:")
        ent = Gtk.Entry(text=cur, max_length=max_len)
        dlg.set_extra_child(ent)
        dlg.add_response("cancel", "Cancel")
        dlg.add_response("ok", "Rename")
        dlg.set_response_appearance("ok", Adw.ResponseAppearance.SUGGESTED)
        dlg.set_default_response("ok")
        dlg.set_close_response("cancel")

        def _resp(_d: Any, r: str) -> None:
            if r != "ok":
                return
            nm = ent.get_text().strip()[:max_len]
            if not nm:
                return
            if bank_idx == 1:
                self._zones[item_idx].name = nm
                self._zones_dirty = True
                self._raw_bytes = encode_zones_table(self._zones)
                self._parsed = parse_binary_table(self._raw_bytes, b"ZONE", 32)
            elif bank_idx == 5:
                self._fm_presets[item_idx].name = nm
                self._fm_dirty = True
                self._raw_bytes = encode_fm_table(self._fm_presets)
                self._parsed = parse_binary_table(self._raw_bytes, b"FMBC", 16)
            self._render_records()
            self._sync_toolbar_state()

        dlg.connect("response", _resp)
        dlg.present(self._root_widget.get_root())

    def _tune_selected_channel(self) -> None:
        idx = self._selected_channel_index()
        if idx is None or not (0 <= idx < len(self._channels)) or self._ctx is None:
            return
        ch = self._channels[idx]
        if ch.rx_hz <= 0:
            return
        mod_name = ID_TO_MODE.get(ch.modulation, "FM")
        try:
            self._ctx.tune(ch.rx_hz, mod_name)
            self._ctx.toast(f"Tuned to {ch.name or f'CH-{idx + 1}'} ({ch.rx_hz / 1e6:.4f} MHz {mod_name})")
        except Exception as exc:
            self._ctx.toast(f"Tune failed: {exc}")

    def _apply_preset(self, preset_id: str, *, replace: bool) -> None:
        items = build_preset_channels(preset_id)
        if not items:
            return
        if replace:
            self._channels = items
        else:
            self._channels.extend(items)
        self._cur_table_idx = 0
        self._mark_dirty(True)
        self._refresh_channel_store()
        if self._ctx:
            verb = "Loaded" if replace else "Appended"
            self._ctx.toast(f"{verb} {len(items)} preset channels")

    # ------------------------------------------------------------------ Pluggable Import / Export
    def _rebuild_io_menu(self) -> None:
        if self._io_menu is None or self._io_actions is None or self._ctx is None:
            return
        from gi.repository import Gio

        self._io_menu.remove_all()
        reg = self._ctx.memory_formats
        imp_sec = Gio.Menu()
        exp_sec = Gio.Menu()

        for fmt in reg.importers():
            act_id = f"imp_{fmt.id.replace(':', '_').replace('-', '_')}"
            act = Gio.SimpleAction.new(act_id, None)
            act.connect("activate", lambda _a, _p, f=fmt: self._import_format_dialog(f))
            self._io_actions.add_action(act)
            imp_sec.append(f"Import {fmt.name}…", f"memio.{act_id}")

        for fmt in reg.exporters():
            act_id = f"exp_{fmt.id.replace(':', '_').replace('-', '_')}"
            act = Gio.SimpleAction.new(act_id, None)
            act.connect("activate", lambda _a, _p, f=fmt: self._export_format_dialog(f))
            self._io_actions.add_action(act)
            exp_sec.append(f"Export {fmt.name}…", f"memio.{act_id}")

        self._io_menu.append_section("Import", imp_sec)
        self._io_menu.append_section("Export", exp_sec)

    def _import_format_dialog(self, fmt: MemoryFormatSpec) -> None:
        if self._root_widget is None or fmt.importer is None:
            return
        from gi.repository import Gio, GLib, Gtk

        dlg = Gtk.FileDialog(title=f"Import {fmt.name}")
        flt = Gtk.FileFilter()
        flt.set_name(fmt.name)
        for ext in fmt.extensions:
            flt.add_pattern(f"*{ext}")
        store = Gio.ListStore.new(Gtk.FileFilter)
        store.append(flt)
        dlg.set_filters(store)

        def _done(d: Any, res: Any) -> None:
            try:
                fpath = d.open_finish(res).get_path()
            except GLib.Error:
                return
            if not fpath:
                return
            try:
                imported = fmt.importer(Path(fpath).read_bytes())  # type: ignore[misc]
                if not imported:
                    if self._ctx:
                        self._ctx.toast("No valid channels found in file")
                    return
                self._channels = list(imported)
                self._cur_table_idx = 0
                self._mark_dirty(True)
                self._refresh_channel_store()
                if self._ctx:
                    self._ctx.toast(f"Imported {len(imported)} channels from {Path(fpath).name}")
            except Exception as exc:
                if self._ctx:
                    self._ctx.toast(f"Import failed: {exc}")

        dlg.open(self._root_widget.get_root(), None, _done)

    def _export_format_dialog(self, fmt: MemoryFormatSpec) -> None:
        if self._root_widget is None or fmt.exporter is None:
            return
        from gi.repository import GLib, Gtk

        if not self._is_channels_bank():
            self._export_other_bank_csv()
            return
        ext = fmt.extensions[0] if fmt.extensions else ".bin"
        dlg = Gtk.FileDialog(title=f"Export {fmt.name}")
        dlg.set_initial_name(f"channels{ext}")

        def _done(d: Any, res: Any) -> None:
            try:
                dest = d.save_finish(res).get_path()
            except GLib.Error:
                return
            if not dest:
                return
            try:
                for i, ch in enumerate(self._channels):
                    ch.location = i
                blob = fmt.exporter(self._channels)  # type: ignore[misc]
                Path(dest).write_bytes(blob)
                if self._ctx:
                    self._ctx.toast(f"Exported {len(self._channels)} channels to {Path(dest).name}")
            except Exception as exc:
                if self._ctx:
                    self._ctx.toast(f"Export failed: {exc}")

        dlg.save(self._root_widget.get_root(), None, _done)

    def _export_other_bank_csv(self) -> None:
        if not self._parsed or self._root_widget is None:
            return
        from gi.repository import GLib, Gtk

        path = RADIO_TABLES[self._cur_table_idx][0]
        stem = Path(path).stem
        dlg = Gtk.FileDialog(title=f"Export {stem}.csv")
        dlg.set_initial_name(f"{stem}.csv")
        csv_text = table_to_csv(self._parsed, self._raw_bytes)

        def _done(d: Any, res: Any) -> None:
            try:
                dest = d.save_finish(res).get_path()
                if dest:
                    Path(dest).write_text(csv_text, encoding="utf-8")
                    if self._ctx:
                        self._ctx.toast(f"Exported {Path(dest).name}")
            except GLib.Error:
                pass

        dlg.save(self._root_widget.get_root(), None, _done)

    # ------------------------------------------------------------------ Other Banks List Rendering
    def _on_search_changed(self, _entry: Any) -> None:
        from gi.repository import GLib

        if self._search_debounce_id:
            GLib.source_remove(self._search_debounce_id)
        self._search_debounce_id = GLib.timeout_add(
            100,
            lambda: (
                setattr(self, "_search_debounce_id", 0),
                self._refresh_channel_store()
                if self._is_channels_bank()
                else (self._refresh_bp_store() if self._is_bandplans_bank() else self._render_records()),
                False,
            )[2],
        )

    def _tune_memory_dict(self, rec: dict[str, Any]) -> None:
        if self._ctx is None:
            return
        hz = int(rec.get("rx_hz") or 0)
        if hz <= 0:
            return
        mod_name = rec.get("mod_name")
        try:
            self._ctx.tune(hz, mod_name if mod_name in rigwire.MOD_BY_NAME else None)
            self._ctx.toast(f"Tuned to {rec['name']} ({hz / 1e6:.4f} MHz)")
        except Exception as exc:
            self._ctx.toast(f"Tune failed: {exc}")

    def _render_records(self) -> None:
        if self._list_box is None or self._stack is None or self._parsed is None:
            return
        import gi

        gi.require_version("Adw", "1")
        gi.require_version("Gtk", "4.0")
        from gi.repository import Adw, GLib, Gtk

        c = self._list_box.get_first_child()
        while c is not None:
            n = c.get_next_sibling()
            self._list_box.remove(c)
            c = n

        q = self._search_entry.get_text().strip().lower() if self._search_entry is not None else ""
        recs = [
            r for r in self._parsed["records"]
            if not q or q in r["name"].lower() or q in r.get("detail", "").lower() or q in str(r["index"] + 1)
        ]
        if not recs:
            label = RADIO_TABLES[self._cur_table_idx][3]
            self._empty.set_title("No Matching Entries" if q else f"No {label}")
            self._empty.set_description(f'Nothing matches "{q}".' if q else f"No saved {label.lower()} yet.")
            self._stack.set_visible_child_name("empty")
            return

        self._stack.set_visible_child_name("list")
        for rec in recs:
            idx_r = int(rec["index"])
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(rec["name"]),
                subtitle=GLib.markup_escape_text(rec.get("detail", "")),
                activatable=True,
            )

            # Live GNOME HIG / .icn icon prefix per bank
            if self._is_zones_bank() and idx_r < len(self._zones):
                z = self._zones[idx_r]
                zref = decode_zone_icon(z.icon_id)
                if zref.kind == "auto":
                    ico_child: Any = Gtk.Image(icon_name="folder-symbolic", pixel_size=18)
                else:
                    ico_child = make_mono_icon_widget(resolve_bitmap_for_ref(zref), size=18)
                ico_btn = Gtk.Button(child=ico_child, valign=Gtk.Align.CENTER, tooltip_text=f"Change zone icon ({zref.label()})")
                ico_btn.add_css_class("flat")
                ico_btn.add_css_class("icon-cell-btn")
                ico_btn.connect("clicked", lambda _b, i=idx_r, zn=z.name, cr=zref: self._open_icon_picker(f"Icon for {zn}", cr, lambda r, zi=i: self._set_zone_icon(zi, r)))
                row.add_prefix(ico_btn)
                ch_in_zone = sum(1 for c in self._channels if c.zone_mask & (1 << idx_r))
                pill = Gtk.Label(label=f"{ch_in_zone} ch", valign=Gtk.Align.CENTER)
                pill.add_css_class("device-badge")
                row.add_suffix(pill)
                open_b = Gtk.Button(icon_name="go-next-symbolic", valign=Gtk.Align.CENTER, tooltip_text=f"Filter Channels to {z.name}")
                open_b.add_css_class("flat")
                open_b.connect("clicked", lambda _b, z1=idx_r + 1: self._open_zone_in_channels(z1))
                row.add_suffix(open_b)
                row.connect("activated", lambda _r, z1=idx_r + 1: self._open_zone_in_channels(z1))
            elif self._cur_table_idx == 2:  # Contacts / Groups
                gref = self._group_icons.get(idx_r)
                if gref is not None and gref.kind != "auto":
                    g_child: Any = make_mono_icon_widget(resolve_bitmap_for_ref(gref), size=18)
                else:
                    kind_i = rec["raw"][12] if len(rec["raw"]) > 12 else 0
                    g_child = Gtk.Image(icon_name=CONTACT_KIND_ICONS[kind_i % len(CONTACT_KIND_ICONS)], pixel_size=18)
                g_btn = Gtk.Button(child=g_child, valign=Gtk.Align.CENTER, tooltip_text="Change group/contact icon")
                g_btn.add_css_class("flat")
                g_btn.add_css_class("icon-cell-btn")
                g_btn.connect("clicked", lambda _b, i=idx_r, nm=rec["name"], cr=(gref or MemoryIconRef()): self._open_icon_picker(f"Icon for {nm}", cr, lambda r, gi=i: (self._group_icons.__setitem__(gi, r), self._render_records())))
                row.add_prefix(g_btn)
                row.connect("activated", lambda _r, d=rec["raw"], t=rec["name"]: self._show_hex(d, t))
            else:
                bank_ico = BANK_SYMBOLIC_ICONS[self._cur_table_idx][1] if self._cur_table_idx < len(BANK_SYMBOLIC_ICONS) else "view-list-symbolic"
                row.add_prefix(Gtk.Image(icon_name=bank_ico, pixel_size=18, valign=Gtk.Align.CENTER))
                num_lbl = Gtk.Label(label=f"{idx_r + 1:03d}", valign=Gtk.Align.CENTER)
                num_lbl.add_css_class("caption")
                num_lbl.add_css_class("dim-label")
                num_lbl.add_css_class("numeric")
                row.add_prefix(num_lbl)

            if rec.get("rx_hz"):
                if self._is_hits_bank():
                    save_b = Gtk.Button(label="Save to Ch", valign=Gtk.Align.CENTER, tooltip_text="Add hit to Channels")
                    save_b.add_css_class("flat")
                    save_b.connect("clicked", lambda _b, r=rec: self._save_hit_to_channels(r))
                    row.add_suffix(save_b)
                tune_b = Gtk.Button(label="Tune", valign=Gtk.Align.CENTER, tooltip_text=f"Tune to {rec['name']}")
                tune_b.add_css_class("flat")
                tune_b.connect("clicked", lambda _b, r=rec: self._tune_memory_dict(r))
                row.add_suffix(tune_b)
                row.connect("activated", lambda _r, r=rec: self._tune_memory_dict(r))
            elif not self._is_zones_bank() and self._cur_table_idx != 2:
                row.connect("activated", lambda _r, d=rec["raw"], t=rec["name"]: self._show_hex(d, t))

            hex_b = Gtk.Button(icon_name="farad-hex-symbolic", valign=Gtk.Align.CENTER, tooltip_text="Inspect raw bytes")
            hex_b.add_css_class("flat")
            hex_b.connect("clicked", lambda _b, d=rec["raw"], t=rec["name"]: self._show_hex(d, t))
            row.add_suffix(hex_b)

            # Right-click context menu on every list row (Zones, Contacts/Groups, Hits, FM Presets)
            click_r = Gtk.GestureClick(button=3)

            def _on_row_rclick(_g: Any, _n: int, rx: float, ry: float, r_w: Any = row, r_d: dict[str, Any] = rec) -> None:
                from gi.repository import Gio

                ag = Gio.SimpleActionGroup()
                menu = Gio.Menu()
                sec1 = Gio.Menu()
                idx_rc = int(r_d["index"])

                def _add(aid: str, lbl: str, fn: Any, target_sec: Any) -> None:
                    a = Gio.SimpleAction.new(aid, None)
                    a.connect("activate", lambda _a, _p, f=fn: f())
                    ag.add_action(a)
                    target_sec.append(lbl, f"rowctx.{aid}")

                if r_d.get("rx_hz"):
                    _add("tune", "Tune Radio Here", lambda: self._tune_memory_dict(r_d), sec1)
                if self._is_hits_bank() and r_d.get("rx_hz"):
                    _add("save_ch", "Save Hit to Channels", lambda: self._save_hit_to_channels(r_d), sec1)
                if self._is_zones_bank() and idx_rc < len(self._zones):
                    _add("filter_z", "Filter Channels by Zone", lambda: self._open_zone_in_channels(idx_rc + 1), sec1)
                    _add("ico_z", "Change Zone Icon…", lambda: self._open_icon_picker(f"Icon for {self._zones[idx_rc].name}", decode_zone_icon(self._zones[idx_rc].icon_id), lambda r: self._set_zone_icon(idx_rc, r)), sec1)
                    _add("rename", "Rename Zone…", lambda: self._open_rename_list_item(1, idx_rc), sec1)
                    _add("del", "Delete Zone", lambda: self._delete_zone(idx_rc), sec1)
                elif self._cur_table_idx == 2:
                    _add("ico_g", "Change Group / Contact Icon…", lambda: self._open_icon_picker(f"Icon for {r_d['name']}", self._group_icons.get(idx_rc, MemoryIconRef()), lambda r: (self._group_icons.__setitem__(idx_rc, r), self._render_records())), sec1)
                elif self._is_fm_bank():
                    _add("rename", "Rename Preset…", lambda: self._open_rename_list_item(5, idx_rc), sec1)
                    _add("del", "Delete FM Preset", lambda: self._delete_fm(idx_rc), sec1)
                _add("hex", "Inspect Raw Hex", lambda: self._show_hex(r_d["raw"], r_d["name"]), sec1)
                menu.append_section(None, sec1)
                self._popup_context_menu(r_w, rx, ry, menu, "rowctx", ag)

            click_r.connect("pressed", _on_row_rclick)
            row.add_controller(click_r)
            self._list_box.append(row)

    def _delete_zone(self, idx: int) -> None:
        if 0 <= idx < len(self._zones):
            self._zones.pop(idx)
            self._zones_dirty = True
            self._raw_bytes = encode_zones_table(self._zones)
            self._parsed = parse_binary_table(self._raw_bytes, b"ZONE", 32)
            self._render_records()
            self._sync_toolbar_state()

    def _delete_fm(self, idx: int) -> None:
        if 0 <= idx < len(self._fm_presets):
            self._fm_presets.pop(idx)
            self._fm_dirty = True
            self._raw_bytes = encode_fm_table(self._fm_presets)
            self._parsed = parse_binary_table(self._raw_bytes, b"FMBC", 16)
            self._render_records()
            self._sync_toolbar_state()

    def _show_hex(self, data: bytes, title: str) -> None:
        if self._root_widget is None:
            return
        if not data and self._is_channels_bank() and self._channels:
            data = encode_channels_table(self._channels)
        if not data:
            return
        from ...ui.widgets.hex_view import show_hex_viewer_dialog

        show_hex_viewer_dialog(self._root_widget.get_root(), data, title)

    # ------------------------------------------------------------------ Build Gtk.ColumnView Spreadsheet
    def _build_channel_column_view(self, cols_menu: Any, col_actions: Any) -> Any:
        import gi

        gi.require_version("Gtk", "4.0")
        from gi.repository import Gio, GLib, Gtk

        RowCls = _get_channel_row_cls()
        self._list_store = Gio.ListStore.new(RowCls)
        self._selection = Gtk.SingleSelection.new(self._list_store)
        cv = Gtk.ColumnView(
            model=self._selection,
            show_row_separators=True,
            show_column_separators=True,
        )
        cv.add_css_class("data-table")
        cv.add_css_class("memories-table")

        def _add_col(
            cid: str,
            title: str,
            setup_fn: Any,
            bind_fn: Any,
            *,
            width: int = -1,
            visible: bool = True,
            expand: bool = False,
        ) -> None:
            fac = Gtk.SignalListItemFactory()
            fac.connect("setup", setup_fn)
            fac.connect("bind", bind_fn)
            col = Gtk.ColumnViewColumn(title=title, factory=fac, resizable=True, visible=visible, expand=expand)
            if width > 0:
                col.set_fixed_width(width)
            cv.append_column(col)

            act = Gio.SimpleAction.new_stateful(f"col_{cid}", None, GLib.Variant.new_boolean(visible))

            def _toggle(a: Any, _p: Any, c: Any = col) -> None:
                nv = not a.get_state().get_boolean()
                a.set_state(GLib.Variant.new_boolean(nv))
                c.set_visible(nv)

            act.connect("activate", _toggle)
            col_actions.add_action(act)
            cols_menu.append(title, f"memcols.col_{cid}")

        # 1. #
        _add_col(
            "idx", "#",
            lambda _f, li: li.set_child(Gtk.Label(xalign=1.0, margin_end=6)),
            lambda _f, li: li.get_child().set_text(str(li.get_item().index + 1)),
            width=46,
        )

        # 1b. Live .icn / Built-in Channel Icon (clickable -> Visual Icon Picker!)
        def _setup_ico(_f: Any, li: Any) -> None:
            btn = Gtk.Button(halign=Gtk.Align.CENTER, valign=Gtk.Align.CENTER)
            btn.add_css_class("flat")
            btn.add_css_class("icon-cell-btn")
            li.set_child(btn)

        def _bind_ico(_f: Any, li: Any) -> None:
            btn = li.get_child()
            item = li.get_item()
            ch = item.entry
            phys = int(item.index)
            if getattr(btn, "_sig", 0):
                btn.disconnect(btn._sig)
            ref = decode_channel_icon(ch.user_tag)
            bmp = resolve_bitmap_for_ref(ref, ch)
            btn.set_child(make_mono_icon_widget(bmp, size=18))
            btn.set_tooltip_text(f"Icon: {ref.label()} (click to change)")
            btn._sig = btn.connect(
                "clicked",
                lambda _b, i=phys, c=ch, r=ref: self._open_icon_picker(
                    f"Icon for {c.name or f'CH-{i + 1}'}",
                    r,
                    lambda picked, idx_p=i: self._set_channel_icon(idx_p, picked),
                    sample_ch=c,
                ),
            )

        _add_col("icon", "Icon", _setup_ico, _bind_ico, width=48)

        # 2. Name
        def _bind_name(_f: Any, li: Any) -> None:
            e = li.get_child()
            ch = li.get_item().entry
            if getattr(e, "_sig", 0):
                e.disconnect(e._sig)
            e.set_text(ch.name)

            def _chg(w: Any) -> None:
                ch.name = w.get_text()[:16]
                self._mark_dirty(True)

            e._sig = e.connect("changed", _chg)

        _add_col(
            "name", "Name",
            lambda _f, li: li.set_child(Gtk.Entry(has_frame=False, max_length=16, hexpand=True, width_chars=14)),
            _bind_name,
            width=165,
            expand=True,
        )

        # 3. RX Frequency (MHz)
        def _bind_freq(_f: Any, li: Any) -> None:
            e = li.get_child()
            ch = li.get_item().entry
            if getattr(e, "_sig", 0):
                e.disconnect(e._sig)
            e.set_text(f"{ch.rx_hz / 1e6:.5f}" if ch.rx_hz else "")

            def _commit(w: Any) -> None:
                try:
                    val = float(w.get_text().strip().replace(",", "."))
                    hz = int(round(val * 1_000_000)) if val < 10_000 else int(round(val))
                    if 18_000_000 <= hz <= 1_300_000_000 and hz != ch.rx_hz:
                        dup_i, off_m = _duplex_of(ch)
                        ch.rx_hz = hz
                        _apply_duplex(ch, dup_i, off_m)
                        self._mark_dirty(True)
                except ValueError:
                    pass

            e._sig = e.connect("changed", _commit)

        _add_col(
            "freq", "Frequency (MHz)",
            lambda _f, li: li.set_child(Gtk.Entry(has_frame=False, xalign=1.0, max_length=12, width_chars=11)),
            _bind_freq,
            width=132,
        )

        # 4. Duplex
        def _bind_dup(_f: Any, li: Any) -> None:
            dd = li.get_child()
            ch = li.get_item().entry
            if getattr(dd, "_sig", 0):
                dd.disconnect(dd._sig)
            dup_i, off_m = _duplex_of(ch)
            dd.set_selected(dup_i)

            def _chg(w: Any, _p: Any) -> None:
                _apply_duplex(ch, int(w.get_selected()), off_m)
                self._mark_dirty(True)

            dd._sig = dd.connect("notify::selected", _chg)

        _add_col(
            "duplex", "Duplex",
            lambda _f, li: li.set_child(Gtk.DropDown.new_from_strings(list(_DUPLEX_CHOICES))),
            _bind_dup,
            width=106,
        )

        # 5. Offset / TX
        def _bind_off(_f: Any, li: Any) -> None:
            e = li.get_child()
            ch = li.get_item().entry
            if getattr(e, "_sig", 0):
                e.disconnect(e._sig)
            dup_i, off_m = _duplex_of(ch)
            e.set_text(f"{off_m:.4f}" if dup_i in (1, 2, 3) and off_m > 0 else "")

            def _chg(w: Any) -> None:
                try:
                    val = float(w.get_text().strip().replace(",", ".") or "0")
                    cur_dup, _ = _duplex_of(ch)
                    if cur_dup == 0 and val > 0:
                        cur_dup = 1
                    _apply_duplex(ch, cur_dup, val)
                    self._mark_dirty(True)
                except ValueError:
                    pass

            e._sig = e.connect("changed", _chg)

        _add_col(
            "offset", "Offset / TX",
            lambda _f, li: li.set_child(Gtk.Entry(has_frame=False, xalign=1.0, max_length=11, width_chars=9)),
            _bind_off,
            width=116,
        )

        # 6. Mode (all 11 Farad firmware modes!)
        def _bind_mode(_f: Any, li: Any) -> None:
            dd = li.get_child()
            ch = li.get_item().entry
            if getattr(dd, "_sig", 0):
                dd.disconnect(dd._sig)
            mname = ID_TO_MODE.get(ch.modulation, "FM")
            dd.set_selected(ALL_MODES.index(mname) if mname in ALL_MODES else 0)

            def _chg(w: Any, _p: Any) -> None:
                sel = ALL_MODES[int(w.get_selected())]
                ch.modulation = MODE_TO_ID.get(sel, 0)
                self._mark_dirty(True)

            dd._sig = dd.connect("notify::selected", _chg)

        _add_col(
            "mode", "Mode",
            lambda _f, li: li.set_child(Gtk.DropDown.new_from_strings(list(ALL_MODES))),
            _bind_mode,
            width=92,
        )

        # 7. Granular Bandwidth (all 13 bench-calibrated BK4829 IF/AF filter steps)
        def _bind_bw(_f: Any, li: Any) -> None:
            dd = li.get_child()
            ch = li.get_item().entry
            if getattr(dd, "_sig", 0):
                dd.disconnect(dd._sig)
            best = min(range(len(_BW_CHOICES)), key=lambda i: abs(_BW_CHOICES[i][1] - ch.bandwidth_hz))
            dd.set_selected(best)

            def _chg(w: Any, _p: Any) -> None:
                hz = _BW_CHOICES[int(w.get_selected())][1]
                ch.bandwidth_hz = hz
                if hz >= 20_000:
                    ch.flags |= FLAG_WIDE_FILTER
                else:
                    ch.flags &= ~FLAG_WIDE_FILTER
                self._mark_dirty(True)

            dd._sig = dd.connect("notify::selected", _chg)

        _add_col(
            "bw", "Bandwidth",
            lambda _f, li: li.set_child(Gtk.DropDown.new_from_strings([b[0] for b in _BW_CHOICES])),
            _bind_bw,
            width=124,
        )

        # 8. Power
        def _bind_pwr(_f: Any, li: Any) -> None:
            dd = li.get_child()
            ch = li.get_item().entry
            if getattr(dd, "_sig", 0):
                dd.disconnect(dd._sig)
            best = min(range(len(_POWER_CHOICES)), key=lambda i: abs(_POWER_CHOICES[i][1] - ch.power_mw))
            dd.set_selected(best)

            def _chg(w: Any, _p: Any) -> None:
                ch.power_mw = _POWER_CHOICES[int(w.get_selected())][1]
                self._mark_dirty(True)

            dd._sig = dd.connect("notify::selected", _chg)

        _add_col(
            "power", "Power",
            lambda _f, li: li.set_child(Gtk.DropDown.new_from_strings([p[0] for p in _POWER_CHOICES])),
            _bind_pwr,
            width=96,
        )

        # 9. TX Tone
        def _bind_tx_tone(_f: Any, li: Any) -> None:
            e = li.get_child()
            ch = li.get_item().entry
            if getattr(e, "_sig", 0):
                e.disconnect(e._sig)
            e.set_text(format_tone_string(ch.tx_subaudible))

            def _chg(w: Any) -> None:
                ch.tx_subaudible = parse_tone_string(w.get_text())
                self._mark_dirty(True)

            e._sig = e.connect("changed", _chg)

        _add_col(
            "tx_tone", "TX Tone",
            lambda _f, li: li.set_child(Gtk.Entry(has_frame=False, placeholder_text="None", max_length=8, width_chars=7)),
            _bind_tx_tone,
            width=98,
        )

        # 10. RX Tone (toggleable in Columns menu)
        def _bind_rx_tone(_f: Any, li: Any) -> None:
            e = li.get_child()
            ch = li.get_item().entry
            if getattr(e, "_sig", 0):
                e.disconnect(e._sig)
            e.set_text(format_tone_string(ch.rx_subaudible))

            def _chg(w: Any) -> None:
                ch.rx_subaudible = parse_tone_string(w.get_text())
                self._mark_dirty(True)

            e._sig = e.connect("changed", _chg)

        _add_col(
            "rx_tone", "RX Tone",
            lambda _f, li: li.set_child(Gtk.Entry(has_frame=False, placeholder_text="None", max_length=8, width_chars=7)),
            _bind_rx_tone,
            width=98,
            visible=False,
        )

        # 11. Step (toggleable)
        def _bind_step(_f: Any, li: Any) -> None:
            dd = li.get_child()
            ch = li.get_item().entry
            if getattr(dd, "_sig", 0):
                dd.disconnect(dd._sig)
            best = min(range(len(_STEP_CHOICES)), key=lambda i: abs(_STEP_CHOICES[i][1] - ch.step_hz))
            dd.set_selected(best)

            def _chg(w: Any, _p: Any) -> None:
                ch.step_hz = _STEP_CHOICES[int(w.get_selected())][1]
                self._mark_dirty(True)

            dd._sig = dd.connect("notify::selected", _chg)

        _add_col(
            "step", "Step",
            lambda _f, li: li.set_child(Gtk.DropDown.new_from_strings([s[0] for s in _STEP_CHOICES])),
            _bind_step,
            width=104,
            visible=False,
        )

        # 12. Scan Skip
        def _bind_skip(_f: Any, li: Any) -> None:
            cb = li.get_child()
            ch = li.get_item().entry
            if getattr(cb, "_sig", 0):
                cb.disconnect(cb._sig)
            cb.set_active(bool(ch.flags & FLAG_SCAN_SKIP))

            def _chg(w: Any) -> None:
                if w.get_active():
                    ch.flags |= FLAG_SCAN_SKIP
                else:
                    ch.flags &= ~FLAG_SCAN_SKIP
                self._mark_dirty(True)

            cb._sig = cb.connect("toggled", _chg)

        _add_col(
            "skip", "Skip",
            lambda _f, li: li.set_child(Gtk.CheckButton(halign=Gtk.Align.CENTER)),
            _bind_skip,
            width=60,
            visible=False,
        )

        # 13. Scrambler (Off / 2600..3500 Hz)
        def _bind_scram(_f: Any, li: Any) -> None:
            dd = li.get_child()
            ch = li.get_item().entry
            if getattr(dd, "_sig", 0):
                dd.disconnect(dd._sig)
            sel = 0 if ch.scram_mode == 0 else max(1, min(len(SCRAMBLER_CHOICES) - 1, ch.scram_param + 1))
            dd.set_selected(sel)

            def _chg(w: Any, _p: Any) -> None:
                idx = int(w.get_selected())
                if idx == 0:
                    ch.scram_mode = 0
                    ch.scram_param = 0
                else:
                    ch.scram_mode = 1
                    ch.scram_param = idx - 1
                self._mark_dirty(True)

            dd._sig = dd.connect("notify::selected", _chg)

        _add_col(
            "scrambler", "Scrambler",
            lambda _f, li: li.set_child(Gtk.DropDown.new_from_strings(list(SCRAMBLER_CHOICES))),
            _bind_scram,
            width=118,
            visible=False,
        )

        # 14. Compander
        def _bind_comp(_f: Any, li: Any) -> None:
            dd = li.get_child()
            ch = li.get_item().entry
            if getattr(dd, "_sig", 0):
                dd.disconnect(dd._sig)
            dd.set_selected(max(0, min(len(COMPANDER_CHOICES) - 1, ch.compand)))
            dd._sig = dd.connect("notify::selected", lambda w, _p: (setattr(ch, "compand", int(w.get_selected())), self._mark_dirty(True)))

        _add_col(
            "compander", "Compander",
            lambda _f, li: li.set_child(Gtk.DropDown.new_from_strings(list(COMPANDER_CHOICES))),
            _bind_comp,
            width=114,
            visible=False,
        )

        # 15. Per-channel Roger Beep override
        def _bind_roger(_f: Any, li: Any) -> None:
            dd = li.get_child()
            ch = li.get_item().entry
            if getattr(dd, "_sig", 0):
                dd.disconnect(dd._sig)
            dd.set_selected(max(0, min(len(ROGER_CHANNEL_CHOICES) - 1, ch.roger)))
            dd._sig = dd.connect("notify::selected", lambda w, _p: (setattr(ch, "roger", int(w.get_selected())), self._mark_dirty(True)))

        _add_col(
            "roger", "Roger",
            lambda _f, li: li.set_child(Gtk.DropDown.new_from_strings(list(ROGER_CHANNEL_CHOICES))),
            _bind_roger,
            width=114,
            visible=False,
        )

        # 16. Squelch Tail Elimination (STE)
        def _bind_ste(_f: Any, li: Any) -> None:
            dd = li.get_child()
            ch = li.get_item().entry
            if getattr(dd, "_sig", 0):
                dd.disconnect(dd._sig)
            dd.set_selected(max(0, min(len(STE_CHOICES) - 1, ch.ste)))
            dd._sig = dd.connect("notify::selected", lambda w, _p: (setattr(ch, "ste", int(w.get_selected())), self._mark_dirty(True)))

        _add_col(
            "ste", "STE",
            lambda _f, li: li.set_child(Gtk.DropDown.new_from_strings(list(STE_CHOICES))),
            _bind_ste,
            width=96,
            visible=False,
        )

        # 17. Zone Bitmask (1..16 comma list or hex)
        def _bind_zone(_f: Any, li: Any) -> None:
            e = li.get_child()
            ch = li.get_item().entry
            if getattr(e, "_sig", 0):
                e.disconnect(e._sig)
            zones = [str(z + 1) for z in range(16) if ch.zone_mask & (1 << z)]
            e.set_text(",".join(zones) if zones else "1")

            def _chg(w: Any) -> None:
                mask = 0
                for tok in w.get_text().replace(";", ",").split(","):
                    tok = tok.strip()
                    if tok.isdigit():
                        n = int(tok)
                        if 1 <= n <= 16:
                            mask |= 1 << (n - 1)
                if mask:
                    ch.zone_mask = mask
                    self._mark_dirty(True)

            e._sig = e.connect("changed", _chg)

        _add_col(
            "zone", "Zone",
            lambda _f, li: li.set_child(Gtk.Entry(has_frame=False, placeholder_text="1", max_length=12, width_chars=6)),
            _bind_zone,
            width=86,
            visible=False,
        )

        # 18. Per-channel Flag checkboxes (Favorite, BCLO, TX Lock, Reverse)
        for cid, title, bit in (
            ("fav", "Fav ★", FLAG_FAVORITE),
            ("bclo", "BCLO", FLAG_BUSY_LOCKOUT),
            ("txlock", "TX Lock", FLAG_TX_INHIBIT),
            ("rev", "Rev", FLAG_REVERSE),
        ):
            def _make_flag_binder(flag_bit: int):
                def _b(_f: Any, li: Any) -> None:
                    cb = li.get_child()
                    ch = li.get_item().entry
                    if getattr(cb, "_sig", 0):
                        cb.disconnect(cb._sig)
                    cb.set_active(bool(ch.flags & flag_bit))

                    def _tog(w: Any) -> None:
                        if w.get_active():
                            ch.flags |= flag_bit
                        else:
                            ch.flags &= ~flag_bit
                        self._mark_dirty(True)

                    cb._sig = cb.connect("toggled", _tog)
                return _b

            _add_col(
                cid, title,
                lambda _f, li: li.set_child(Gtk.CheckButton(halign=Gtk.Align.CENTER)),
                _make_flag_binder(bit),
                width=68,
                visible=False,
            )

        # Double-click row opens full Channel Details editor
        cv.connect("activate", lambda _cv, pos: self._open_channel_editor(self._visible_indices[pos]) if pos < len(self._visible_indices) else None)

        # Full Right-Click Context Menu on Channels Spreadsheet
        rclick = Gtk.GestureClick(button=3)

        def _on_ch_rclick(_g: Any, _n: int, rx: float, ry: float) -> None:
            idx = self._selected_channel_index()
            if idx is None or not (0 <= idx < len(self._channels)):
                if not self._channels:
                    return
                idx = self._visible_indices[0] if self._visible_indices else 0
            ch = self._channels[idx]
            ag = Gio.SimpleActionGroup()
            menu = Gio.Menu()

            def _add(sec: Any, aid: str, lbl: str, fn: Any, enabled: bool = True) -> None:
                a = Gio.SimpleAction.new(aid, None)
                a.set_enabled(enabled)
                a.connect("activate", lambda _a, _p, f=fn: f())
                ag.add_action(a)
                sec.append(lbl, f"chctx.{aid}")

            lk = self._ctx.link if self._ctx else None
            online = bool(lk and lk.connected and lk.link_mode == "rigwire")

            s_main = Gio.Menu()
            _add(s_main, "tune", "Tune Radio to Channel", lambda: self._tune_selected_channel(), online)
            _add(s_main, "edit", "Edit Channel Details…", lambda: self._open_channel_editor(idx))
            _add(s_main, "icon", "Change Icon (.icn / Kit)…", lambda: self._open_icon_picker(f"Icon for {ch.name or f'CH-{idx + 1}'}", decode_channel_icon(ch.user_tag), lambda r: self._set_channel_icon(idx, r), sample_ch=ch))
            menu.append_section(None, s_main)

            s_move = Gio.Menu()
            _add(s_move, "mv_up", "Move Up", lambda: self._move_selected(-1, idx), idx > 0)
            _add(s_move, "mv_dn", "Move Down", lambda: self._move_selected(1, idx), idx + 1 < len(self._channels))
            _add(s_move, "mv_top", "Move to Top", lambda: self._move_to_slot(idx, 0), idx > 0)
            _add(s_move, "mv_bot", "Move to Bottom", lambda: self._move_to_slot(idx, len(self._channels) - 1), idx + 1 < len(self._channels))
            _add(s_move, "mv_slot", "Move to Slot #…", lambda: self._open_move_to_slot_dialog(idx), len(self._channels) > 1)
            menu.append_submenu("Move", s_move)

            s_edit = Gio.Menu()
            _add(s_edit, "ins_above", "Insert Channel Above", lambda: self._add_channel(idx))
            _add(s_edit, "ins_below", "Insert Channel Below", lambda: self._add_channel(idx + 1))
            _add(s_edit, "dup", "Duplicate Channel", lambda: self._duplicate_selected(idx))
            _add(s_edit, "copy", "Copy Channel", lambda: self._copy_selected_channel(idx))
            _add(s_edit, "paste", "Paste Channel Below", lambda: self._paste_channel(idx), bool(self._clipboard_channel))
            menu.append_section(None, s_edit)

            s_fl = Gio.Menu()
            _add(s_fl, "fav", "Remove Favorite" if (ch.flags & FLAG_FAVORITE) else "Mark Favorite ★", lambda: self._toggle_channel_flag(idx, FLAG_FAVORITE, "Favorite"))
            _add(s_fl, "skip", "Clear Scan Skip" if (ch.flags & FLAG_SCAN_SKIP) else "Set Scan Skip", lambda: self._toggle_channel_flag(idx, FLAG_SCAN_SKIP, "Scan Skip"))
            _add(s_fl, "txlock", "Allow TX" if (ch.flags & FLAG_TX_INHIBIT) else "Lock TX (RX Only)", lambda: self._toggle_channel_flag(idx, FLAG_TX_INHIBIT, "TX Lock"))
            menu.append_section(None, s_fl)

            s_end = Gio.Menu()
            _add(s_end, "hex", "Inspect Raw 64 B Hex", lambda: self._show_hex(ch.to_bytes(), ch.name or f"CH-{idx + 1}"))
            _add(s_end, "del", "Delete Channel", lambda: self._delete_selected(idx))
            menu.append_section(None, s_end)

            self._popup_context_menu(cv, rx, ry, menu, "chctx", ag)

        rclick.connect("pressed", _on_ch_rclick)
        cv.add_controller(rclick)

        return cv

    def _build_bandplan_column_view(self) -> Any:
        import gi

        gi.require_version("Gtk", "4.0")
        from gi.repository import Gio, Gtk

        RowCls = _get_bp_row_cls()
        self._bp_store = Gio.ListStore.new(RowCls)
        self._bp_selection = Gtk.SingleSelection.new(self._bp_store)
        cv = Gtk.ColumnView(
            model=self._bp_selection,
            show_row_separators=True,
            show_column_separators=True,
        )
        cv.add_css_class("data-table")
        cv.add_css_class("memories-table")

        def _col(title: str, setup_fn: Any, bind_fn: Any, width: int = -1, expand: bool = False) -> None:
            fac = Gtk.SignalListItemFactory()
            fac.connect("setup", setup_fn)
            fac.connect("bind", bind_fn)
            c = Gtk.ColumnViewColumn(title=title, factory=fac, resizable=True, expand=expand)
            if width > 0:
                c.set_fixed_width(width)
            cv.append_column(c)

        def _bind_name(_f: Any, li: Any) -> None:
            e, bp = li.get_child(), li.get_item().entry
            if getattr(e, "_sig", 0):
                e.disconnect(e._sig)
            e.set_text(bp.name)
            e._sig = e.connect("changed", lambda w: (setattr(bp, "name", w.get_text()[:8]), self._mark_dirty(True)))

        _col("Band", lambda _f, li: li.set_child(Gtk.Entry(has_frame=False, max_length=8, width_chars=9)), _bind_name, 118, expand=True)

        def _bind_mhz(attr: str):
            def _b(_f: Any, li: Any) -> None:
                e, bp = li.get_child(), li.get_item().entry
                if getattr(e, "_sig", 0):
                    e.disconnect(e._sig)
                e.set_text(f"{getattr(bp, attr) / 1e6:.4f}")

                def _chg(w: Any) -> None:
                    try:
                        hz = int(round(float(w.get_text().strip().replace(",", ".")) * 1_000_000))
                        if 1_000_000 <= hz <= 1_500_000_000:
                            setattr(bp, attr, hz)
                            self._mark_dirty(True)
                    except ValueError:
                        pass

                e._sig = e.connect("changed", _chg)

            return _b

        _col("Start MHz", lambda _f, li: li.set_child(Gtk.Entry(has_frame=False, xalign=1.0, max_length=10, width_chars=9)), _bind_mhz("start_hz"), 118)
        _col("End MHz", lambda _f, li: li.set_child(Gtk.Entry(has_frame=False, xalign=1.0, max_length=10, width_chars=9)), _bind_mhz("end_hz"), 118)

        def _bind_mode(_f: Any, li: Any) -> None:
            dd, bp = li.get_child(), li.get_item().entry
            if getattr(dd, "_sig", 0):
                dd.disconnect(dd._sig)
            mname = ID_TO_MODE.get(bp.modulation, "FM")
            dd.set_selected(ALL_MODES.index(mname) if mname in ALL_MODES else 0)
            dd._sig = dd.connect(
                "notify::selected",
                lambda w, _p: (setattr(bp, "modulation", MODE_TO_ID.get(ALL_MODES[int(w.get_selected())], 0)), self._mark_dirty(True)),
            )

        _col("Mode", lambda _f, li: li.set_child(Gtk.DropDown.new_from_strings(list(ALL_MODES))), _bind_mode, 92)

        def _bind_tx(_f: Any, li: Any) -> None:
            cb, bp = li.get_child(), li.get_item().entry
            if getattr(cb, "_sig", 0):
                cb.disconnect(cb._sig)
            cb.set_active(bp.tx_allowed)

            def _tog(w: Any) -> None:
                if w.get_active():
                    bp.flags |= BP_FLAG_TX_ALLOWED
                    if bp.max_power_mw == 0:
                        bp.max_power_mw = 5000
                else:
                    bp.flags &= ~BP_FLAG_TX_ALLOWED
                    bp.max_power_mw = 0
                self._mark_dirty(True)

            cb._sig = cb.connect("toggled", _tog)

        _col("TX", lambda _f, li: li.set_child(Gtk.CheckButton(halign=Gtk.Align.CENTER)), _bind_tx, 58)

        def _bind_pwr(_f: Any, li: Any) -> None:
            dd, bp = li.get_child(), li.get_item().entry
            if getattr(dd, "_sig", 0):
                dd.disconnect(dd._sig)
            best = min(range(len(_POWER_CHOICES)), key=lambda i: abs(_POWER_CHOICES[i][1] - (bp.max_power_mw or 5000)))
            dd.set_selected(best)
            dd._sig = dd.connect(
                "notify::selected",
                lambda w, _p: (setattr(bp, "max_power_mw", _POWER_CHOICES[int(w.get_selected())][1]), self._mark_dirty(True)),
            )

        _col("Max Power", lambda _f, li: li.set_child(Gtk.DropDown.new_from_strings([p[0] for p in _POWER_CHOICES])), _bind_pwr, 104)

        def _bind_step(_f: Any, li: Any) -> None:
            dd, bp = li.get_child(), li.get_item().entry
            if getattr(dd, "_sig", 0):
                dd.disconnect(dd._sig)
            best = min(range(len(_STEP_CHOICES)), key=lambda i: abs(_STEP_CHOICES[i][1] - bp.step_hz))
            dd.set_selected(best)
            dd._sig = dd.connect(
                "notify::selected",
                lambda w, _p: (setattr(bp, "step_hz", _STEP_CHOICES[int(w.get_selected())][1]), self._mark_dirty(True)),
            )

        _col("Step", lambda _f, li: li.set_child(Gtk.DropDown.new_from_strings([s[0] for s in _STEP_CHOICES])), _bind_step, 104)

        # Right-click context menu on Band Plans spreadsheet
        bp_rc = Gtk.GestureClick(button=3)

        def _on_bp_rclick(_g: Any, _n: int, rx: float, ry: float) -> None:
            item = self._bp_selection.get_selected_item() if self._bp_selection is not None else None
            if item is None or not (0 <= item.index < len(self._bandplans)):
                return
            idx = int(item.index)
            ag = Gio.SimpleActionGroup()
            menu = Gio.Menu()
            sec = Gio.Menu()

            def _add(aid: str, lbl: str, fn: Any, enabled: bool = True) -> None:
                a = Gio.SimpleAction.new(aid, None)
                a.set_enabled(enabled)
                a.connect("activate", lambda _a, _p, f=fn: f())
                ag.add_action(a)
                sec.append(lbl, f"bpctx.{aid}")

            def _mv(d: int) -> None:
                dst = max(0, min(len(self._bandplans) - 1, idx + d))
                if dst != idx:
                    self._bandplans.insert(dst, self._bandplans.pop(idx))
                    self._bp_dirty = True
                    self._refresh_bp_store()
                    if self._bp_selection is not None:
                        self._bp_selection.set_selected(dst)

            def _dup() -> None:
                bp = self._bandplans[idx]
                self._bandplans.insert(idx + 1, BandPlanEntry.from_bytes(bp.to_bytes()))
                self._bp_dirty = True
                self._refresh_bp_store()

            _add("up", "Move Up", lambda: _mv(-1), idx > 0)
            _add("dn", "Move Down", lambda: _mv(1), idx + 1 < len(self._bandplans))
            _add("dup", "Duplicate Band", _dup)
            _add("del", "Delete Band", lambda: self._delete_selected())
            menu.append_section(None, sec)
            self._popup_context_menu(cv, rx, ry, menu, "bpctx", ag)

        bp_rc.connect("pressed", _on_bp_rclick)
        cv.add_controller(bp_rc)
        return cv

    # ------------------------------------------------------------------ Page Assembly
    def _build_page(self) -> Any:
        import gi

        gi.require_version("Gtk", "4.0")
        gi.require_version("Adw", "1")
        from gi.repository import Adw, Gio, Gtk

        view = Adw.ToolbarView()
        self._root_widget = view

        top_wrap = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        bar.add_css_class("toolbar")

        # Native GNOME HIG Segmented Bank Switcher with symbolic icons
        bank_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        bank_box.add_css_class("linked")
        bank_box.add_css_class("bank-switcher")
        self._bank_btns = []
        first_bank: Any = None
        for b_idx, (b_lbl, b_ico) in enumerate(BANK_SYMBOLIC_ICONS):
            inner = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=5)
            inner.append(Gtk.Image(icon_name=b_ico, pixel_size=15))
            inner.append(Gtk.Label(label=b_lbl))
            btn = Gtk.ToggleButton(child=inner, active=(b_idx == 0), tooltip_text=RADIO_TABLES[b_idx][3])
            if first_bank is None:
                first_bank = btn
            else:
                btn.set_group(first_bank)
            btn.connect("toggled", lambda b, i=b_idx: self._switch_bank(i) if b.get_active() else None)
            bank_box.append(btn)
            self._bank_btns.append(btn)
        bar.append(bank_box)

        rw_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        rw_box.add_css_class("linked")
        self._read_btn = Gtk.Button(label="Read", tooltip_text="Read memories from radio")
        self._read_btn.connect("clicked", lambda _b: self._load_selected())
        self._write_btn = Gtk.Button(label="Write", tooltip_text="Write changes to radio")
        self._write_btn.connect("clicked", lambda _b: self._write_current_bank())
        rw_box.append(self._read_btn)
        rw_box.append(self._write_btn)
        bar.append(rw_box)

        # ── Primary Toolbar (clean, zero-cropping at all widths) ──
        self._add_btn = Gtk.Button(icon_name="list-add-symbolic", tooltip_text="Add Channel / Entry")
        self._add_btn.add_css_class("flat")
        self._add_btn.connect("clicked", lambda _b: self._add_current_item())
        bar.append(self._add_btn)

        bar.append(Gtk.Box(hexpand=True))

        # Presets Menu (Append / Replace — includes LPD433, PMR446, AU UHF CB, MURS, 132-ch Starter)
        preset_actions = Gio.SimpleActionGroup()
        preset_menu = Gio.Menu()
        app_sec = Gio.Menu()
        rep_sec = Gio.Menu()
        for pid, pname, _pdesc in MEMORY_PRESETS:
            a_app = Gio.SimpleAction.new(f"app_{pid}", None)
            a_app.connect("activate", lambda _a, _p, k=pid: self._apply_preset(k, replace=False))
            preset_actions.add_action(a_app)
            app_sec.append(pname, f"mempre.app_{pid}")

            a_rep = Gio.SimpleAction.new(f"rep_{pid}", None)
            a_rep.connect("activate", lambda _a, _p, k=pid: self._apply_preset(k, replace=True))
            preset_actions.add_action(a_rep)
            rep_sec.append(pname, f"mempre.rep_{pid}")
        preset_menu.append_section("Append Preset", app_sec)
        preset_menu.append_section("Replace with Preset", rep_sec)
        view.insert_action_group("mempre", preset_actions)
        self._presets_btn = Gtk.MenuButton(label="Presets", tooltip_text="Load regional & service channel presets (PMR446, LPD433, FRS, Amateur, Starter)", menu_model=preset_menu)
        self._presets_btn.add_css_class("flat")
        bar.append(self._presets_btn)

        # ITU Regional Band Plan Presets Menu (shown when Band Plans bank is active)
        bp_actions = Gio.SimpleActionGroup()
        bp_menu = Gio.Menu()
        for bpid, bpname, _bpdesc in BANDPLAN_PRESETS:
            act = Gio.SimpleAction.new(f"bp_{bpid}", None)
            act.connect("activate", lambda _a, _p, k=bpid: self._apply_bandplan_preset(k))
            bp_actions.add_action(act)
            bp_menu.append(bpname, f"membp.bp_{bpid}")
        view.insert_action_group("membp", bp_actions)
        self._bp_presets_btn = Gtk.MenuButton(label="Region Presets", tooltip_text="Load ITU regional band plans", menu_model=bp_menu, visible=False)
        self._bp_presets_btn.add_css_class("flat")
        bar.append(self._bp_presets_btn)

        # Pluggable Import / Export Menu
        self._io_actions = Gio.SimpleActionGroup()
        self._io_menu = Gio.Menu()
        view.insert_action_group("memio", self._io_actions)
        self._rebuild_io_menu()
        self._io_btn = Gtk.MenuButton(icon_name="document-open-symbolic", tooltip_text="Import / Export (CHIRP CSV, Quansheng EEPROM, Farad Codeplug)", menu_model=self._io_menu)
        self._io_btn.add_css_class("flat")
        bar.append(self._io_btn)

        # Column visibility menu
        cols_menu = Gio.Menu()
        col_actions = Gio.SimpleActionGroup()
        view.insert_action_group("memcols", col_actions)
        self._cols_btn = Gtk.MenuButton(icon_name="view-more-symbolic", tooltip_text="Visible Columns", menu_model=cols_menu)
        self._cols_btn.add_css_class("flat")
        bar.append(self._cols_btn)

        srch_t = Gtk.ToggleButton(icon_name="system-search-symbolic", tooltip_text="Search & Filter (Ctrl+F)")
        srch_t.add_css_class("flat")
        bar.append(srch_t)

        self._hex_btn = Gtk.Button(icon_name="farad-hex-symbolic", tooltip_text="Inspect raw bytes", sensitive=False)
        self._hex_btn.add_css_class("flat")
        self._hex_btn.connect("clicked", lambda _b: self._show_hex(self._raw_bytes, Path(RADIO_TABLES[self._cur_table_idx][0]).name))
        bar.append(self._hex_btn)

        top_wrap.append(bar)

        # ── Secondary Sheet Filter & Action Sub-Bar (Channels only, zero toolbar crowding) ──
        subbar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        subbar.add_css_class("mem-subbar")
        self._subbar = subbar

        flt_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=3)
        first_flt: Any = None
        for fid, flbl in (
            ("all", "All"),
            ("fav", "★ Favs"),
            ("rpt", "Repeaters"),
            ("vhf", "VHF"),
            ("uhf", "UHF"),
            ("air", "Air"),
        ):
            tb = Gtk.ToggleButton(label=flbl, active=(fid == "all"))
            if first_flt is None:
                first_flt = tb
            else:
                tb.set_group(first_flt)
            tb.add_css_class("flat")
            tb.add_css_class("mem-filter-pill")
            tb.connect("toggled", lambda b, k=fid: (setattr(self, "_filter_mode", k), self._refresh_channel_store()) if b.get_active() else None)
            flt_box.append(tb)
        subbar.append(flt_box)

        self._zone_dd = Gtk.DropDown.new_from_strings(["All Zones"] + [f"Zone {i}" for i in range(1, 17)])
        self._zone_dd.set_tooltip_text("Filter by Zone")
        self._zone_dd.connect("notify::selected", lambda d, _p: (setattr(self, "_zone_filter", int(d.get_selected())), self._refresh_channel_store()))
        subbar.append(self._zone_dd)

        subbar.append(Gtk.Box(hexpand=True))

        edit_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=2)
        self._dup_btn = Gtk.Button(icon_name="edit-copy-symbolic", tooltip_text="Duplicate Channel (Ctrl+D)")
        self._dup_btn.add_css_class("flat")
        self._dup_btn.connect("clicked", lambda _b: self._duplicate_selected())
        self._del_btn = Gtk.Button(icon_name="user-trash-symbolic", tooltip_text="Delete Selected (Del)")
        self._del_btn.add_css_class("flat")
        self._del_btn.connect("clicked", lambda _b: self._delete_selected())
        self._move_up_btn = Gtk.Button(icon_name="go-up-symbolic", tooltip_text="Move Up (Alt+↑)")
        self._move_up_btn.add_css_class("flat")
        self._move_up_btn.connect("clicked", lambda _b: self._move_selected(-1))
        self._move_dn_btn = Gtk.Button(icon_name="go-down-symbolic", tooltip_text="Move Down (Alt+↓)")
        self._move_dn_btn.add_css_class("flat")
        self._move_dn_btn.connect("clicked", lambda _b: self._move_selected(1))

        sort_actions = Gio.SimpleActionGroup()
        sort_menu = Gio.Menu()
        for skey, slbl in (
            ("freq", "Sort by Frequency"),
            ("name", "Sort by Name"),
            ("zone", "Sort by Zone"),
            ("mode", "Sort by Mode"),
            ("bw", "Sort by Bandwidth"),
        ):
            sa = Gio.SimpleAction.new(f"sort_{skey}", None)
            sa.connect("activate", lambda _a, _p, k=skey: self._sort_channels(k))
            sort_actions.add_action(sa)
            sort_menu.append(slbl, f"memsort.sort_{skey}")
        view.insert_action_group("memsort", sort_actions)
        self._sort_btn = Gtk.MenuButton(icon_name="view-sort-ascending-symbolic", tooltip_text="Sort Channels", menu_model=sort_menu)
        self._sort_btn.add_css_class("flat")

        # Batch Operations Menu (acts on currently visible/filtered channels)
        batch_actions = Gio.SimpleActionGroup()
        batch_menu = Gio.Menu()
        b_pwr = Gio.Menu()
        for plbl, pmw in (("Set Power: 0.5 W", 500), ("Set Power: 2 W", 2000), ("Set Power: 5 W", 5000)):
            aid = f"pwr_{pmw}"
            a = Gio.SimpleAction.new(aid, None)
            a.connect("activate", lambda _a, _p, w=pmw: self._batch_apply(power_mw=w))
            batch_actions.add_action(a)
            b_pwr.append(plbl, f"membatch.{aid}")
        batch_menu.append_section("Visible Channels — Power", b_pwr)

        b_rf = Gio.Menu()
        for aid, lbl, kw in (
            ("bw_125", "Set Bandwidth: 12.5 kHz (Narrow)", {"bandwidth_hz": 12_500}),
            ("bw_250", "Set Bandwidth: 25 kHz (Wide)", {"bandwidth_hz": 25_000}),
            ("mod_fm", "Set Mode: FM", {"modulation": 0}),
            ("mod_am", "Set Mode: AM", {"modulation": 1}),
            ("skip_on", "Set Scan Skip ON", {"set_flag": FLAG_SCAN_SKIP}),
            ("skip_off", "Set Scan Skip OFF", {"clear_flag": FLAG_SCAN_SKIP}),
            ("tx_lock", "Lock TX (RX Only)", {"set_flag": FLAG_TX_INHIBIT}),
            ("tx_unlock", "Allow TX", {"clear_flag": FLAG_TX_INHIBIT}),
        ):
            a = Gio.SimpleAction.new(aid, None)
            a.connect("activate", lambda _a, _p, k=kw: self._batch_apply(**k))
            batch_actions.add_action(a)
            b_rf.append(lbl, f"membatch.{aid}")
        batch_menu.append_section("Visible Channels — RF & Flags", b_rf)

        b_clean = Gio.Menu()
        a_bico = Gio.SimpleAction.new("batch_icon", None)
        a_bico.connect("activate", lambda _a, _p: self._open_icon_picker("Set Icon for Visible Channels", MemoryIconRef(), self._batch_set_icon))
        batch_actions.add_action(a_bico)
        b_clean.append("Set Icon for Visible Channels…", "membatch.batch_icon")
        a_dedup = Gio.SimpleAction.new("dedup", None)
        a_dedup.connect("activate", lambda _a, _p: self._deduplicate_channels())
        batch_actions.add_action(a_dedup)
        b_clean.append("Remove Duplicate Channels", "membatch.dedup")
        a_clr = Gio.SimpleAction.new("clear_all", None)
        a_clr.connect("activate", lambda _a, _p: self._clear_all_channels())
        batch_actions.add_action(a_clr)
        b_clean.append("Clear All Channels", "membatch.clear_all")
        batch_menu.append_section("Cleanup", b_clean)
        view.insert_action_group("membatch", batch_actions)
        self._batch_btn = Gtk.MenuButton(label="Batch", tooltip_text="Batch-edit visible channels or deduplicate", menu_model=batch_menu)
        self._batch_btn.add_css_class("flat")

        self._tune_btn = Gtk.Button(icon_name="radio-symbolic", tooltip_text="Tune Radio to Selected Channel")
        self._tune_btn.add_css_class("flat")
        self._tune_btn.connect("clicked", lambda _b: self._tune_selected_channel())

        self._undo_btn = Gtk.Button(icon_name="edit-undo-symbolic", tooltip_text="Undo (Ctrl+Z)", sensitive=False)
        self._undo_btn.add_css_class("flat")
        self._undo_btn.connect("clicked", lambda _b: self._undo())

        for b in (self._move_up_btn, self._move_dn_btn, self._dup_btn, self._del_btn, self._sort_btn, self._batch_btn, self._tune_btn, self._undo_btn):
            edit_box.append(b)
        subbar.append(edit_box)
        top_wrap.append(subbar)

        self._search_entry = Gtk.SearchEntry(placeholder_text="Search by name, frequency, or mode…", hexpand=True)
        self._search_entry.connect("search-changed", self._on_search_changed)
        sbar = Gtk.SearchBar(child=self._search_entry, show_close_button=True)
        sbar.connect_entry(self._search_entry)
        srch_t.bind_property("active", sbar, "search-mode-enabled", 2)
        self._search_bar = sbar
        top_wrap.append(sbar)
        top_wrap.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))
        view.add_top_bar(top_wrap)

        # Keyboard shortcuts for sheet-like workflow
        key_ctl = Gtk.EventControllerKey()

        def _on_key(_c: Any, keyval: int, _keycode: int, state: Any) -> bool:
            from gi.repository import Gdk

            ctrl = bool(state & Gdk.ModifierType.CONTROL_MASK)
            alt = bool(state & Gdk.ModifierType.ALT_MASK)
            if ctrl and keyval in (Gdk.KEY_f, Gdk.KEY_F):
                srch_t.set_active(True)
                self._search_entry.grab_focus()
                return True
            if ctrl and keyval in (Gdk.KEY_s, Gdk.KEY_S):
                self._write_current_bank()
                return True
            if not self._is_channels_bank():
                return False
            if ctrl and keyval in (Gdk.KEY_z, Gdk.KEY_Z):
                self._undo()
                return True
            if ctrl and keyval in (Gdk.KEY_d, Gdk.KEY_D):
                self._duplicate_selected()
                return True
            if alt and keyval == Gdk.KEY_Up:
                self._move_selected(-1)
                return True
            if alt and keyval == Gdk.KEY_Down:
                self._move_selected(1)
                return True
            # Don't steal Delete/Ctrl+C/Ctrl+V when user is typing inside an Entry cell
            focus_w = view.get_root().get_focus() if view.get_root() else None
            in_text = isinstance(focus_w, (Gtk.Text, Gtk.Entry, Gtk.SearchEntry))
            if not in_text:
                if ctrl and keyval in (Gdk.KEY_c, Gdk.KEY_C):
                    self._copy_selected_channel()
                    return True
                if ctrl and keyval in (Gdk.KEY_v, Gdk.KEY_V):
                    self._paste_channel()
                    return True
                if keyval == Gdk.KEY_Delete:
                    self._delete_selected()
                    return True
            return False

        key_ctl.connect("key-pressed", _on_key)
        view.add_controller(key_ctl)

        self._stack = Gtk.Stack(
            vexpand=True,
            hexpand=True,
            transition_type=Gtk.StackTransitionType.CROSSFADE,
            transition_duration=140,
        )

        # Page 1: Spreadsheet-grade Gtk.ColumnView Channel Sheet (explicit H+V scrolling, zero clipping)
        ch_scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
        ch_scroll.set_policy(Gtk.PolicyType.AUTOMATIC, Gtk.PolicyType.AUTOMATIC)
        self._col_view = self._build_channel_column_view(cols_menu, col_actions)
        ch_scroll.set_child(self._col_view)
        self._stack.add_named(ch_scroll, "channels")

        # Page 1b: Editable Band Plans Spreadsheet
        bp_scroll = Gtk.ScrolledWindow(vexpand=True, hexpand=True)
        bp_scroll.set_policy(Gtk.PolicyType.AUTOMATIC, Gtk.PolicyType.AUTOMATIC)
        self._bp_col_view = self._build_bandplan_column_view()
        bp_scroll.set_child(self._bp_col_view)
        self._stack.add_named(bp_scroll, "bandplans")

        # Page 2: Clean Adwaita list for Zones / Contacts / Band Plans / Hits / FM
        scroll = Gtk.ScrolledWindow(vexpand=True)
        scroll.set_policy(Gtk.PolicyType.NEVER, Gtk.PolicyType.AUTOMATIC)
        self._list_box = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE, valign=Gtk.Align.START)
        self._list_box.add_css_class("boxed-list")
        clamp = Adw.Clamp(maximum_size=640, margin_top=12, margin_bottom=14, margin_start=12, margin_end=12, child=self._list_box)
        scroll.set_child(clamp)
        self._stack.add_named(scroll, "list")

        # Page 3: Empty / Offline State
        self._empty = Adw.StatusPage(
            icon_name="view-list-symbolic",
            title="No Channels",
            description="Click Read to load from radio, Add to create a channel, or use Presets / Import.",
        )
        self._empty.add_css_class("compact")
        self._stack.add_named(self._empty, "empty")
        self._stack.set_visible_child_name("empty")
        view.set_content(self._stack)

        bot_wrap = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        bot_wrap.append(Gtk.Separator(orientation=Gtk.Orientation.HORIZONTAL))
        foot = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8, margin_top=5, margin_bottom=5, margin_start=12, margin_end=12)
        self._meta_lbl = Gtk.Label(label="0 channels · Offline editor", xalign=0, hexpand=True, ellipsize=3)
        self._meta_lbl.add_css_class("caption")
        self._meta_lbl.add_css_class("dim-label")
        foot.append(self._meta_lbl)
        bot_wrap.append(foot)
        view.add_bottom_bar(bot_wrap)

        self._sync_toolbar_state()
        view.connect("map", lambda _w: self._load_selected())
        return view
