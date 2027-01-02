"""Radio Control View: clean GNOME HIG transceiver workbench with live VFO A/B, S-Meter & PTT."""

from __future__ import annotations

import threading
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, GLib, Gtk  # noqa: E402

import rigwire

from ...device.memories import ID_TO_MODE, VFO_PATHS, VfoSnapshot, decode_vfo_snapshot
from ..runtime import DockRuntime
from ...core.i18n import tr

MODULATIONS: tuple[str, ...] = tuple(rigwire.MOD_NAMES[k] for k in sorted(rigwire.MOD_NAMES))
STEP_OPTIONS_HZ: tuple[tuple[str, int], ...] = (
    ("2.5 kHz", 2_500),
    ("5 kHz", 5_000),
    ("6.25 kHz", 6_250),
    ("12.5 kHz", 12_500),
    ("25 kHz", 25_000),
    ("100 kHz", 100_000),
    ("1 MHz", 1_000_000),
)
BAND_PRESETS: tuple[tuple[str, int, str], ...] = (
    ("2m Calling (EU)", 145_500_000, "FM"),
    ("2m Calling (US)", 146_520_000, "FM"),
    ("ISS Voice", 145_800_000, "FM"),
    ("LPD433 Ch 1", 433_075_000, "FM"),
    ("PMR446 Ch 1", 446_006_250, "FM"),
    ("70cm Calling", 433_500_000, "FM"),
    ("NOAA Weather", 162_550_000, "FM"),
    ("Airband Guard", 121_500_000, "AM"),
    ("CB Channel 19", 27_185_000, "AM"),
)


def parse_freq_mhz_to_hz(text: str) -> int | None:
    """Parse a user frequency string in MHz (e.g. '145.500', '446.00625') into Hz."""
    s = text.strip().replace(",", ".").replace(" ", "")
    if not s:
        return None
    try:
        val = float(s)
    except ValueError:
        return None
    hz = int(round(val * 1_000_000)) if val < 10_000 else int(round(val))
    if 18_000_000 <= hz <= 1_300_000_000:
        return hz
    return None


def fmt_freq_mhz(hz: int) -> str:
    return f"{hz / 1_000_000.0:.5f} MHz"


class RadioView:
    """Clean, uncluttered GNOME HIG transceiver workbench."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        *,
        on_toast: Callable[..., None],
        on_open_tab: Callable[[str], None],
    ) -> None:
        self.win = win
        self.runtime = runtime
        self._on_toast = on_toast
        self._on_open_tab = on_open_tab
        self._updating = False
        self._step_hz = 12_500

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self.refresh(force=True))

        runtime.events.subscribe("link.connected", lambda _e: self.refresh(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self.refresh(), main_thread=True)
        runtime.events.subscribe("link.telemetry", lambda _e: self.refresh(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self.refresh(), main_thread=True)
        self.refresh(force=True)

    def _build(self) -> Gtk.Stack:
        self.stack = Gtk.Stack(
            transition_type=Gtk.StackTransitionType.CROSSFADE,
            transition_duration=160,
        )

        offline = Adw.StatusPage(
            icon_name="radio-symbolic",
            title=tr("No Radio Connected"),
            description=tr("Connect a radio or start the emulator for live frequency control."),
        )
        offline.add_css_class("compact")
        self.stack.add_named(offline, "offline")

        page = Adw.PreferencesPage()

        # --- Hero Transceiver Card ---
        hero_grp = Adw.PreferencesGroup()
        card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
        card.add_css_class("card")
        card.add_css_class("vfo-hero")

        # Top row: VFO A/B toggle on left, Mode pill + Presets on right
        top = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        vfo_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        vfo_box.add_css_class("linked")
        self.vfo_a_btn = Gtk.ToggleButton(label="VFO A", active=True)
        self.vfo_b_btn = Gtk.ToggleButton(label="VFO B", group=self.vfo_a_btn)
        self.vfo_c_btn = Gtk.ToggleButton(label=tr("VFO C"), group=self.vfo_a_btn)
        self.vfo_a_btn.connect("toggled", lambda b: self._on_vfo_btn(0) if b.get_active() and not self._updating else None)
        self.vfo_b_btn.connect("toggled", lambda b: self._on_vfo_btn(1) if b.get_active() and not self._updating else None)
        self.vfo_c_btn.connect("toggled", lambda b: self._on_vfo_btn(2) if b.get_active() and not self._updating else None)
        vfo_box.append(self.vfo_a_btn)
        vfo_box.append(self.vfo_b_btn)
        vfo_box.append(self.vfo_c_btn)
        top.append(vfo_box)

        top.append(Gtk.Box(hexpand=True))

        self.tx_pill = Gtk.Label(label="TX", valign=Gtk.Align.CENTER, visible=False)
        self.tx_pill.add_css_class("vfo-tx-pill")
        top.append(self.tx_pill)

        self.mod_pill = Gtk.Label(label="FM", valign=Gtk.Align.CENTER)
        self.mod_pill.add_css_class("vfo-mod-pill")
        top.append(self.mod_pill)

        presets_btn = Gtk.MenuButton(label=tr("Presets"), tooltip_text=tr("Common band presets"))
        presets_btn.add_css_class("flat")
        presets_btn.set_popover(self._build_presets_popover())
        top.append(presets_btn)
        card.append(top)

        # Centerpiece Frequency Display (scroll-wheel tunable)
        freq_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=2, halign=Gtk.Align.CENTER, valign=Gtk.Align.BASELINE)
        self.freq_main_lbl = Gtk.Label(label="145.500", valign=Gtk.Align.BASELINE)
        self.freq_main_lbl.add_css_class("vfo-freq-main")
        self.freq_sub_lbl = Gtk.Label(label="00", valign=Gtk.Align.BASELINE)
        self.freq_sub_lbl.add_css_class("vfo-freq-sub")
        unit_lbl = Gtk.Label(label=" MHz", valign=Gtk.Align.BASELINE)
        unit_lbl.add_css_class("vfo-freq-unit")
        freq_box.append(self.freq_main_lbl)
        freq_box.append(self.freq_sub_lbl)
        freq_box.append(unit_lbl)

        freq_frame = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, hexpand=True)
        freq_frame.add_css_class("vfo-freq-display")
        freq_frame.set_tooltip_text("Scroll wheel to tune by the selected step")
        freq_frame.append(freq_box)
        scroll_ctl = Gtk.EventControllerScroll.new(Gtk.EventControllerScrollFlags.VERTICAL | Gtk.EventControllerScrollFlags.DISCRETE)
        scroll_ctl.connect("scroll", self._on_freq_scroll)
        freq_frame.add_controller(scroll_ctl)
        card.append(freq_frame)

        # S-Meter bar
        s_row = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        self.s_lbl = Gtk.Label(label=tr("S0 · −127 dBm"), xalign=0)
        self.s_lbl.add_css_class("caption")
        self.s_lbl.add_css_class("dim-label")
        self.s_lbl.add_css_class("numeric")
        self.s_bar = Gtk.LevelBar(min_value=0.0, max_value=100.0, hexpand=True, valign=Gtk.Align.CENTER)
        self.s_bar.add_css_class("stat-bar")
        self.s_bar.add_offset_value("low", 25.0)
        self.s_bar.add_offset_value("high", 65.0)
        self.s_bar.add_offset_value("full", 90.0)
        s_row.append(self.s_lbl)
        s_row.append(self.s_bar)
        card.append(s_row)

        # Bottom Controls: Step Tuning + Pill Transmit Button
        ctrl = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8)
        step_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0)
        step_box.add_css_class("linked")
        dn_b = Gtk.Button(icon_name="list-remove-symbolic", tooltip_text=tr("Tune Down"))
        dn_b.connect("clicked", lambda _b: self._nudge(-1))
        self.step_dd = Gtk.DropDown.new_from_strings([lbl for lbl, _ in STEP_OPTIONS_HZ])
        self.step_dd.set_selected(3)  # 12.5 kHz
        self.step_dd.set_tooltip_text("Tuning step")
        self.step_dd.connect("notify::selected", lambda d, _p: setattr(self, "_step_hz", STEP_OPTIONS_HZ[d.get_selected()][1]))
        up_b = Gtk.Button(icon_name="list-add-symbolic", tooltip_text=tr("Tune Up"))
        up_b.connect("clicked", lambda _b: self._nudge(1))
        step_box.append(dn_b)
        step_box.append(self.step_dd)
        step_box.append(up_b)

        ptt_inner = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6)
        ptt_inner.append(Gtk.Image(icon_name="audio-input-microphone-symbolic"))
        self.ptt_lbl = Gtk.Label(label=tr("Transmit"))
        ptt_inner.append(self.ptt_lbl)
        self.ptt_btn = Gtk.ToggleButton(child=ptt_inner)
        self.ptt_btn.add_css_class("pill")
        self.ptt_btn.add_css_class("destructive-action")
        self.ptt_btn.connect("toggled", self._on_ptt_toggled)

        ctrl.append(step_box)
        ctrl.append(Gtk.Box(hexpand=True))
        ctrl.append(self.ptt_btn)
        card.append(ctrl)

        hero_grp.add(card)
        page.add(hero_grp)

        # --- Tuning & Demodulation ---
        tune_grp = Adw.PreferencesGroup(title=tr("Tuning"))

        self.freq_entry = Adw.EntryRow(title=tr("Frequency (MHz)"), show_apply_button=True)
        self.freq_entry.connect("apply", lambda _r: self._apply_freq_entry())
        self.freq_entry.connect("entry-activated", lambda _r: self._apply_freq_entry())
        tune_grp.add(self.freq_entry)

        self.mod_row = Adw.ComboRow(title=tr("Modulation"), model=Gtk.StringList.new(list(MODULATIONS)))
        self.mod_row.connect("notify::selected", self._on_mod_selected)
        tune_grp.add(self.mod_row)

        self.sql_row = Adw.SpinRow.new_with_range(0, 9, 1)
        self.sql_row.set_title("Squelch")
        self.sql_row.set_subtitle("0 = open, 9 = tight")
        self.sql_row.connect("notify::value", self._on_sql_changed)
        tune_grp.add(self.sql_row)
        page.add(tune_grp)

        # --- Fine Tuning (collapsed by default for FM cleanliness) ---
        fine_grp = Adw.PreferencesGroup()
        self.fine_exp = Adw.ExpanderRow(title=tr("Fine Tuning"), subtitle=tr("RIT and SSB BFO offset"))
        self.fine_row = Adw.SpinRow.new_with_range(-5000, 5000, 10)
        self.fine_row.set_title("Offset (10 Hz)")
        self.fine_row.connect("notify::value", self._on_fine_changed)
        self.fine_exp.add_row(self.fine_row)
        fine_grp.add(self.fine_exp)
        page.add(fine_grp)

        # --- Saved VFO A/B/C Snapshots (`/user/vfo_{a,b,c}.vfo`) ---
        snap_grp = Adw.PreferencesGroup(title=tr("Saved VFO Slots"), description=tr("Persisted VFO A, B, and C state from KernFS"))
        ref_vfo_btn = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Read VFO A/B/C from Radio"))
        ref_vfo_btn.add_css_class("flat")
        ref_vfo_btn.connect("clicked", lambda _b: self._refresh_vfo_snapshots())
        snap_grp.set_header_suffix(ref_vfo_btn)
        self._vfo_snap_rows: list[Adw.ActionRow] = []
        self._vfo_snaps: list[VfoSnapshot | None] = [None, None, None]
        for idx, lbl in enumerate(("VFO A", "VFO B", "VFO C")):
            row = Adw.ActionRow(title=lbl, subtitle=tr("Click refresh to read snapshot"))
            tune_b = Gtk.Button(label=tr("Activate"), valign=Gtk.Align.CENTER)
            tune_b.add_css_class("flat")
            tune_b.connect("clicked", lambda _b, s=idx: self._activate_vfo_snapshot(s))
            row.add_suffix(tune_b)
            snap_grp.add(row)
            self._vfo_snap_rows.append(row)
        page.add(snap_grp)

        self.stack.add_named(page, "online")
        return self.stack

    def _on_freq_scroll(self, _ctl: Any, _dx: float, dy: float) -> bool:
        if dy < 0:
            self._nudge(1)
            return True
        if dy > 0:
            self._nudge(-1)
            return True
        return False

    def _build_presets_popover(self) -> Gtk.Popover:
        pop = Gtk.Popover()
        lb = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        lb.add_css_class("navigation-sidebar")
        for label, hz, mod in BAND_PRESETS:
            box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=12, margin_start=6, margin_end=6, margin_top=3, margin_bottom=3)
            box.append(Gtk.Label(label=label, xalign=0, hexpand=True))
            sub = Gtk.Label(label=f"{hz / 1_000_000.0:.4f} {mod}", xalign=1)
            sub.add_css_class("caption")
            sub.add_css_class("dim-label")
            sub.add_css_class("numeric")
            box.append(sub)
            row = Gtk.ListBoxRow(child=box)
            row._preset = (hz, mod)  # type: ignore[attr-defined]
            lb.append(row)
        lb.connect("row-activated", lambda _lb, r: (pop.popdown(), self._tune_preset(r._preset[0], r._preset[1])))
        pop.set_child(lb)
        return pop

    def refresh(self, *, force: bool = False) -> None:
        if not force and not self.widget.get_mapped():
            return
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        self.stack.set_visible_child_name("online" if online else "offline")
        if not online:
            return
        rs = lk.radio_state or {}
        hz = int(rs.get("rx_freq_hz") or 145_500_000)
        mod = str(rs.get("mod_name") or "FM").upper()
        sql = int(rs.get("squelch") or 0)
        rssi = int(rs.get("rssi_dbm") if rs.get("rssi_dbm") is not None else -127)
        active_vfo = int(rs.get("active_vfo") or 0)
        fine = int(rs.get("fine_offset_dhz") or 0)

        self._updating = True
        try:
            full_s = f"{hz / 1_000_000.0:.5f}"
            self.freq_main_lbl.set_text(full_s[:-2])
            self.freq_sub_lbl.set_text(full_s[-2:])
            self.mod_pill.set_text(mod)
            if not self.freq_entry.has_focus():
                self.freq_entry.set_text(full_s)
            if mod in MODULATIONS:
                self.mod_row.set_selected(MODULATIONS.index(mod))
            self.sql_row.set_value(max(0, min(9, sql)))
            self.fine_row.set_value(max(-5000, min(5000, fine)))
            self.vfo_a_btn.set_active(active_vfo == 0)
            self.vfo_b_btn.set_active(active_vfo == 1)
            self.vfo_c_btn.set_active(active_vfo == 2)

            pct = max(0.0, min(100.0, (rssi + 130.0) * 1.1))
            s_unit = f"S9+{rssi + 73}" if rssi >= -70 else f"S{max(0, min(9, int(round(9 + (rssi + 73) / 6.0))))}"
            self.s_lbl.set_text(f"{s_unit} · {rssi} dBm")
            self.s_bar.set_value(pct)

            tx_ok = self.runtime.security.allow_usb_tx
            self.ptt_btn.set_sensitive(tx_ok)
            self.ptt_btn.set_tooltip_text(
                "Hold or toggle transmit (PTT)" if tx_ok else "Enable 'Allow USB TX' on Home to transmit"
            )
        finally:
            self._updating = False

    def _on_vfo_btn(self, idx: int) -> None:
        self.runtime.link.set_vfo(idx)

    def _refresh_vfo_snapshots(self) -> None:
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            return

        def _w() -> None:
            be = lk.fs_backend
            snaps: list[VfoSnapshot | None] = [None, None, None]
            if be is not None:
                for i, path in enumerate(VFO_PATHS):
                    try:
                        raw = be.read_bytes(path)
                        if raw:
                            snaps[i] = decode_vfo_snapshot(raw)
                    except Exception:
                        snaps[i] = None

            def _apply() -> bool:
                self._vfo_snaps = snaps
                for i, snap in enumerate(snaps):
                    row = self._vfo_snap_rows[i]
                    if snap is None:
                        row.set_subtitle("Not yet saved on radio")
                    else:
                        ch = snap.channel
                        mod = ID_TO_MODE.get(ch.modulation, "FM")
                        mode_s = f"MEM #{snap.mem_idx + 1}" if snap.op_mode else "VFO"
                        bw_s = f"{ch.bandwidth_hz / 1000.0:g} kHz"
                        extra = f" · Scram {2600 + ch.scram_param * 100} Hz" if ch.scram_mode else ""
                        row.set_subtitle(f"{mode_s} · {ch.rx_hz / 1e6:.5f} MHz · {mod} · {bw_s}{extra}")
                return False

            GLib.idle_add(_apply)

        threading.Thread(target=_w, daemon=True, name="farad-dock-vfo-snaps").start()

    def _activate_vfo_snapshot(self, idx: int) -> None:
        self.runtime.link.set_vfo(idx)
        snap = self._vfo_snaps[idx]
        if snap is not None and snap.channel.rx_hz > 0:
            self.runtime.link.set_frequency_hz(snap.channel.rx_hz)
            mod = ID_TO_MODE.get(snap.channel.modulation, "FM")
            try:
                self.runtime.link.set_modulation(mod)
            except Exception:
                pass
            self._on_toast(f"Activated VFO {'ABC'[idx]} ({fmt_freq_mhz(snap.channel.rx_hz)} {mod})")

    def _nudge(self, direction: int) -> None:
        cur = int((self.runtime.link.radio_state or {}).get("rx_freq_hz") or 145_500_000)
        self.runtime.link.set_frequency_hz(cur + direction * self._step_hz)

    def _apply_freq_entry(self) -> None:
        hz = parse_freq_mhz_to_hz(self.freq_entry.get_text())
        if hz is None:
            self._on_toast("Enter a frequency between 18 and 1300 MHz")
            return
        self.runtime.link.set_frequency_hz(hz)
        self._on_toast(f"Tuned to {fmt_freq_mhz(hz)}")

    def _on_mod_selected(self, row: Adw.ComboRow, _p: Any) -> None:
        if self._updating:
            return
        mod = MODULATIONS[row.get_selected()]
        try:
            self.runtime.link.set_modulation(mod)
        except Exception as exc:
            self._on_toast(str(exc))

    def _on_sql_changed(self, row: Adw.SpinRow, _p: Any) -> None:
        if not self._updating:
            self.runtime.link.set_squelch(int(row.get_value()))

    def _on_fine_changed(self, row: Adw.SpinRow, _p: Any) -> None:
        if not self._updating:
            self.runtime.link.set_fine_offset_dhz(int(row.get_value()))

    def _tune_preset(self, hz: int, mod: str) -> None:
        self.runtime.link.set_frequency_hz(hz)
        try:
            self.runtime.link.set_modulation(mod)
        except Exception as exc:
            self._on_toast(str(exc))
            return
        self._on_toast(f"Tuned {fmt_freq_mhz(hz)} ({mod})")

    def _on_ptt_toggled(self, btn: Gtk.ToggleButton) -> None:
        if self._updating:
            return
        want = btn.get_active()
        try:
            self.runtime.link.set_ptt(want)
            self.tx_pill.set_visible(want)
            self.ptt_lbl.set_text("Transmitting" if want else "Transmit")
            self._on_toast("Transmitting" if want else "Receive")
        except PermissionError as exc:
            self._on_toast(str(exc))
            self._updating = True
            btn.set_active(False)
            self.tx_pill.set_visible(False)
            self.ptt_lbl.set_text("Transmit")
            self._updating = False
