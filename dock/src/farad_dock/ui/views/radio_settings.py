"""Radio Settings View: GNOME Settings-style configuration for the connected radio."""

from __future__ import annotations

import threading
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, GLib, Gtk  # noqa: E402

from ...device.radio_config import (
    CONFIG_DOMAINS,
    SYS_DOMAIN_IDX,
    DomainSpec,
    FieldSpec,
    read_field_from_bytes,
    read_system_lang_path,
    write_field_to_bytes,
)
from ..runtime import DockRuntime
from ...core.i18n import tr

# Standard UTC offsets encoded as quarter-hours + 48 (48 == UTC+00:00)
_TZ_OPTIONS: tuple[tuple[int, str], ...] = (
    (0, "UTC−12:00"),
    (4, "UTC−11:00"),
    (8, "UTC−10:00"),
    (12, "UTC−09:00"),
    (16, "UTC−08:00 (Pacific)"),
    (20, "UTC−07:00 (Mountain)"),
    (24, "UTC−06:00 (Central)"),
    (28, "UTC−05:00 (Eastern)"),
    (32, "UTC−04:00 (Atlantic)"),
    (34, "UTC−03:30 (Newfoundland)"),
    (36, "UTC−03:00"),
    (40, "UTC−02:00"),
    (44, "UTC−01:00"),
    (48, "UTC+00:00 (UTC / London)"),
    (52, "UTC+01:00 (Central Europe)"),
    (56, "UTC+02:00 (Eastern Europe)"),
    (60, "UTC+03:00"),
    (62, "UTC+03:30"),
    (64, "UTC+04:00"),
    (68, "UTC+05:00"),
    (70, "UTC+05:30 (India)"),
    (71, "UTC+05:45 (Nepal)"),
    (72, "UTC+06:00"),
    (76, "UTC+07:00"),
    (80, "UTC+08:00 (China / Perth)"),
    (84, "UTC+09:00 (Japan / Korea)"),
    (86, "UTC+09:30 (Adelaide)"),
    (88, "UTC+10:00 (Sydney)"),
    (92, "UTC+11:00"),
    (96, "UTC+12:00 (New Zealand)"),
    (100, "UTC+13:00"),
    (104, "UTC+14:00"),
)
_TZ_VALUES: tuple[int, ...] = tuple(q for q, _ in _TZ_OPTIONS)
_TZ_LABELS: tuple[str, ...] = tuple(lbl for _, lbl in _TZ_OPTIONS)


def _nearest_tz_index(q: int) -> int:
    best_i = 0
    best_d = 999
    for i, val in enumerate(_TZ_VALUES):
        d = abs(val - q)
        if d < best_d:
            best_d = d
            best_i = i
    return best_i


class RadioSettingsView:
    """Native GNOME Settings-style editor for the connected radio."""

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

        self._raw_domains: dict[int, bytearray] = {}
        self._widgets: dict[tuple[int, str], tuple[FieldSpec, Any]] = {}
        self._updating = False
        self._dirty = True

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self._on_mapped())
        runtime.events.subscribe("link.connected", lambda _e: self._on_link_change(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self._on_link_change(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self._sync_sensitivity(), main_thread=True)

    def _build(self) -> Gtk.Stack:
        self.stack = Gtk.Stack(
            transition_type=Gtk.StackTransitionType.CROSSFADE,
            transition_duration=160,
        )

        offline = Adw.StatusPage(
            icon_name="preferences-system-symbolic",
            title=tr("No Radio Connected"),
            description=tr("Connect a radio to view and adjust its settings."),
        )
        offline.add_css_class("compact")
        self.stack.add_named(offline, "offline")

        split = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0, hexpand=True, vexpand=True)

        # Clean GNOME Settings sidebar
        side_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        side_box.set_size_request(164, -1)

        nav = Gtk.ListBox(selection_mode=Gtk.SelectionMode.SINGLE, vexpand=True)
        nav.add_css_class("navigation-sidebar")

        self.pages_stack = Gtk.Stack(
            hexpand=True,
            vexpand=True,
            transition_type=Gtk.StackTransitionType.CROSSFADE,
            transition_duration=120,
        )
        first_row: Gtk.ListBoxRow | None = None

        for dom in CONFIG_DOMAINS:
            page = Adw.PreferencesPage()

            # Group regular fields by logical section; tuck advanced knobs in a clean collapsible row
            sections: list[tuple[str, list[FieldSpec]]] = []
            sec_map: dict[str, list[FieldSpec]] = {}
            adv_fields: list[FieldSpec] = []
            for f in dom.fields:
                if f.advanced:
                    adv_fields.append(f)
                    continue
                sec = f.section or dom.title
                if sec not in sec_map:
                    sec_map[sec] = []
                    sections.append((sec, sec_map[sec]))
                sec_map[sec].append(f)

            for idx, (sec_title, fields) in enumerate(sections):
                grp = Adw.PreferencesGroup(title=GLib.markup_escape_text(sec_title))
                if idx == 0:
                    ref_btn = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Reload from Radio"))
                    ref_btn.add_css_class("flat")
                    ref_btn.connect("clicked", lambda _b: self.reload_all())
                    grp.set_header_suffix(ref_btn)
                for f in fields:
                    row = self._make_field_row(dom, f)
                    grp.add(row)
                    self._widgets[(dom.index, f.key)] = (f, row)
                if dom.id == "system" and idx == 0:
                    self._lang_link_row = Adw.ActionRow(
                        title=tr("Language"),
                        subtitle="English",
                        activatable=True,
                    )
                    self._lang_link_row.add_suffix(Gtk.Image(icon_name="go-next-symbolic"))
                    self._lang_link_row.connect("activated", lambda _r: self._on_open_tab("languages"))
                    grp.add(self._lang_link_row)

                    rtc_row = Adw.ActionRow(
                        title=tr("Synchronize Clock"),
                        subtitle=tr("Match the radio clock to this computer"),
                    )
                    rtc_btn = Gtk.Button(label=tr("Sync Now"), valign=Gtk.Align.CENTER)
                    rtc_btn.connect("clicked", lambda _b: self._sync_clock())
                    rtc_row.add_suffix(rtc_btn)
                    grp.add(rtc_row)
                elif dom.id == "display" and sec_title == "Startup":
                    sp_row = Adw.ActionRow(
                        title=tr("Boot Splash Studio"),
                        subtitle=tr("Draw, import, or choose startup graphics"),
                        activatable=True,
                    )
                    sp_row.add_suffix(Gtk.Image(icon_name="go-next-symbolic"))
                    sp_row.connect("activated", lambda _r: self._on_open_tab("plugin:farad.boot-media:studio"))
                    grp.add(sp_row)
                elif dom.id == "audio" and sec_title == "Volume & Alerts":
                    aud_row = Adw.ActionRow(
                        title=tr("Custom Jingles &amp; Roger Tones"),
                        subtitle=tr("Compose and install custom melodies"),
                        activatable=True,
                    )
                    aud_row.add_suffix(Gtk.Image(icon_name="go-next-symbolic"))
                    aud_row.connect("activated", lambda _r: self._on_open_tab("plugin:farad.boot-media:studio"))
                    grp.add(aud_row)
                page.add(grp)

            if adv_fields:
                adv_grp = Adw.PreferencesGroup()
                adv_exp = Adw.ExpanderRow(
                    title=tr("Advanced"),
                    subtitle=f"{len(adv_fields)} hardware and tuning options",
                )
                for f in adv_fields:
                    row = self._make_field_row(dom, f)
                    adv_exp.add_row(row)
                    self._widgets[(dom.index, f.key)] = (f, row)
                adv_grp.add(adv_exp)
                page.add(adv_grp)

            self.pages_stack.add_named(page, dom.id)

            nrow = Gtk.ListBoxRow()
            nrow._dom_id = dom.id  # type: ignore[attr-defined]
            nbox = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10, margin_top=3, margin_bottom=3)
            nbox.append(Gtk.Image.new_from_icon_name(dom.icon))
            nbox.append(Gtk.Label(label=dom.title, xalign=0, ellipsize=3))
            nrow.set_child(nbox)
            nav.append(nrow)
            if first_row is None:
                first_row = nrow

        nav.connect("row-selected", lambda _lb, r: self.pages_stack.set_visible_child_name(r._dom_id) if r is not None else None)
        if first_row is not None:
            nav.select_row(first_row)

        side_box.append(nav)
        split.append(side_box)
        split.append(Gtk.Separator(orientation=Gtk.Orientation.VERTICAL))
        split.append(self.pages_stack)
        self.stack.add_named(split, "online")
        self.stack.set_visible_child_name("offline")
        return self.stack

    def _sync_clock(self) -> None:
        def _w() -> None:
            try:
                self.runtime.link.sync_clock()
                self.runtime.link.notify_status("Clock Sync", "RTC updated", timeout_ms=1400, chime=True)
                GLib.idle_add(self._on_toast, "Radio clock synchronized")
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Clock sync failed: {exc}")

        threading.Thread(target=_w, daemon=True, name="farad-dock-rtc").start()

    def _make_field_row(self, dom: DomainSpec, f: FieldSpec) -> Gtk.Widget:
        if f.key == "tz_quarter":
            row = Adw.ComboRow(
                title=GLib.markup_escape_text(f.title),
                subtitle=GLib.markup_escape_text(f.subtitle),
                model=Gtk.StringList.new(list(_TZ_LABELS)),
            )
            row.connect(
                "notify::selected",
                lambda w, _p, d=dom, fs=f: self._on_field_edited(d, fs, _TZ_VALUES[int(w.get_selected())]),
            )
            return row
        if f.kind == "switch":
            row = Adw.SwitchRow(
                title=GLib.markup_escape_text(f.title),
                subtitle=GLib.markup_escape_text(f.subtitle),
            )
            row.connect("notify::active", lambda w, _p, d=dom, fs=f: self._on_field_edited(d, fs, int(w.get_active())))
            return row
        if f.kind == "choice":
            row = Adw.ComboRow(
                title=GLib.markup_escape_text(f.title),
                subtitle=GLib.markup_escape_text(f.subtitle),
                model=Gtk.StringList.new(list(f.choices)),
            )
            row.connect("notify::selected", lambda w, _p, d=dom, fs=f: self._on_field_edited(d, fs, int(w.get_selected())))
            return row
        if f.kind in ("spin", "u32", "i16", "u16"):
            row = Adw.SpinRow.new_with_range(f.lo, f.hi, f.step)
            row.set_title(GLib.markup_escape_text(f.title))
            if f.subtitle:
                row.set_subtitle(GLib.markup_escape_text(f.subtitle))
            row.connect("notify::value", lambda w, _p, d=dom, fs=f: self._on_field_edited(d, fs, int(w.get_value())))
            return row
        row = Adw.EntryRow(title=GLib.markup_escape_text(f.title), show_apply_button=True)
        row.set_max_length(f.length)
        row.connect("apply", lambda w, d=dom, fs=f: self._on_field_edited(d, fs, w.get_text()))
        row.connect("entry-activated", lambda w, d=dom, fs=f: self._on_field_edited(d, fs, w.get_text()))
        return row

    def _on_mapped(self) -> None:
        if self._dirty:
            self.reload_all()

    def _on_link_change(self) -> None:
        self._dirty = True
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        self.stack.set_visible_child_name("online" if online else "offline")
        if online and self.widget.get_mapped():
            self.reload_all()

    def _sync_sensitivity(self) -> None:
        editable = not self.runtime.security.policy.read_only
        for _f, w in self._widgets.values():
            w.set_sensitive(editable)

    def reload_all(self) -> None:
        self._dirty = False
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        self.stack.set_visible_child_name("online" if online else "offline")
        if not online:
            return

        def _worker() -> None:
            loaded: dict[int, bytearray] = {}
            for dom in CONFIG_DOMAINS:
                try:
                    loaded[dom.index] = bytearray(lk.get_config_domain(dom.index))
                except Exception:
                    pass
            GLib.idle_add(self._apply_loaded, loaded)

        threading.Thread(target=_worker, daemon=True, name="farad-dock-cfg-read").start()

    def _apply_loaded(self, loaded: dict[int, bytearray]) -> bool:
        self._raw_domains = loaded
        self._updating = True
        try:
            for dom in CONFIG_DOMAINS:
                raw = loaded.get(dom.index)
                if not raw:
                    continue
                if dom.index == SYS_DOMAIN_IDX and hasattr(self, "_lang_link_row"):
                    lpath = read_system_lang_path(bytes(raw))
                    self._lang_link_row.set_subtitle(
                        GLib.markup_escape_text(lpath.rsplit("/", 1)[-1].removesuffix(".lng").upper() if lpath else "English")
                    )
                for f in dom.fields:
                    val = read_field_from_bytes(raw, f)
                    _fs, w = self._widgets[(dom.index, f.key)]
                    if f.key == "tz_quarter":
                        w.set_selected(_nearest_tz_index(int(val)))
                    elif f.kind == "switch":
                        w.set_active(bool(val))
                    elif f.kind == "choice":
                        w.set_selected(max(0, min(len(f.choices) - 1, int(val))))
                    elif f.kind in ("spin", "u32", "i16", "u16"):
                        w.set_value(max(f.lo, min(f.hi, int(val))))
                    elif f.kind == "str":
                        w.set_text(str(val))
        finally:
            self._updating = False
        self._sync_sensitivity()
        return False

    def _on_field_edited(self, dom: DomainSpec, f: FieldSpec, value: Any) -> None:
        if self._updating:
            return
        raw = self._raw_domains.get(dom.index)
        if raw is None:
            return
        if self.runtime.security.policy.read_only:
            self._on_toast("Safe Mode blocks changing radio settings")
            return
        write_field_to_bytes(raw, f, value)
        payload = bytes(raw)

        def _worker() -> None:
            try:
                self.runtime.link.set_config_domain(dom.index, payload, label=f.title)
                GLib.idle_add(self._on_toast, f"Saved {f.title}")
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Could not save {f.title}: {exc}")

        threading.Thread(target=_worker, daemon=True, name="farad-dock-cfg-write").start()
