"""Apps View: GNOME Software-style radio app manager, decentralized catalogs & RigWire controls."""

from __future__ import annotations

import json
import threading
import time
from pathlib import Path
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gdk, Gio, GLib, Gtk, Pango  # noqa: E402

import kernfs_mount

from ... import REPO_ROOT
from ...device.catalog import (
    BUILTIN_BUNDLES,
    CATEGORIES,
    CATEGORY_ICONS,
    CATEGORY_LABELS,
    BundleSpec,
    CatalogSource,
    classify_catalog_url,
    download_catalog_package,
    export_workspace_catalog,
    load_cached_catalog,
    load_cached_catalog_bundles,
    load_catalog_sources,
    normalize_category,
    resolve_bundle_packages,
    save_catalog_sources,
    sync_catalog_source,
)
from ...device.packages import (
    GROUP_LABELS,
    build_workspace_package,
    discover_workspace_packages,
    inspect_package_path,
)
from ..runtime import DockRuntime
from ..widgets.app_icon import inspect_krx_metadata, make_app_icon_widget
from ..widgets.hex_view import show_hex_viewer_dialog, show_remote_hex_viewer_dialog
from ..widgets.util import fmt_size
from ...core.i18n import tr


def _find_scrolled_window(widget: Gtk.Widget) -> Gtk.ScrolledWindow | None:
    """Locate the internal `Gtk.ScrolledWindow` inside an `Adw.PreferencesPage`."""
    if isinstance(widget, Gtk.ScrolledWindow):
        return widget
    child = widget.get_first_child()
    while child is not None:
        found = _find_scrolled_window(child)
        if found is not None:
            return found
        child = child.get_next_sibling()
    return None


def _preserve_scroll(page: Adw.PreferencesPage, rebuild_fn: Callable[[], None]) -> None:
    """Run `rebuild_fn` while preserving the exact vertical scroll offset of `page`."""
    sw = _find_scrolled_window(page)
    saved = sw.get_vadjustment().get_value() if sw is not None else 0.0
    rebuild_fn()
    if sw is not None and saved > 0.0:
        adj = sw.get_vadjustment()

        def _restore() -> bool:
            upper = max(0.0, adj.get_upper() - adj.get_page_size())
            adj.set_value(min(saved, upper))
            return False

        GLib.idle_add(_restore)


def _clear_listbox(lb: Gtk.ListBox) -> None:
    c = lb.get_first_child()
    while c is not None:
        n = c.get_next_sibling()
        lb.remove(c)
        c = n


def _clear_flowbox(fb: Gtk.FlowBox) -> None:
    c = fb.get_first_child()
    while c is not None:
        n = c.get_next_sibling()
        fb.remove(c)
        c = n


def _fmt_sync_age(ts: int) -> str:
    if ts <= 0:
        return "Never synced"
    delta = max(0, int(time.time()) - ts)
    if delta < 60:
        return "Synced just now"
    if delta < 3600:
        return f"Synced {delta // 60}m ago"
    if delta < 86400:
        return f"Synced {delta // 3600}h ago"
    return f"Synced {delta // 86400}d ago"


class AppsView:
    """Clean, 3-tab GNOME Software-style radio app & updates manager with scroll-preserving updates & RigWire controls."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        *,
        on_toast: Callable[..., None],
        on_confirm: Callable[[str, str, str, Callable[[], None]], None],
        on_progress: Callable[[bool, float, str], None] | None = None,
        on_open_tab: Callable[[str], None] | None = None,
        on_open_firmware: Callable[[Path | None], None] | None = None,
        on_tab_loading: Callable[[bool], None] | None = None,
        on_tab_attention: Callable[[bool], None] | None = None,
        on_updates_changed: Callable[[int], None] | None = None,
    ) -> None:
        self.win = win
        self.runtime = runtime
        self._on_toast = on_toast
        self._on_confirm = on_confirm
        self._on_progress = on_progress
        self._on_open_tab = on_open_tab
        self._on_open_firmware = on_open_firmware
        self._on_tab_loading = on_tab_loading
        self._on_tab_attention = on_tab_attention
        self._on_updates_changed = on_updates_changed

        self.staged: dict[str, Any] | None = None
        self._installed_apps: list[dict[str, Any]] = []
        self._installed_by_name: dict[str, dict[str, Any]] = {}
        self._workspace_pkgs: list[dict[str, Any]] = []
        self._workspace_by_fname: dict[str, dict[str, Any]] = {}
        self._local_fw_builds: list[Path] = []
        self._catalog_sources: list[CatalogSource] = load_catalog_sources()
        self._remote_by_source: dict[str, list[dict[str, Any]]] = {}
        self._remote_bundles_by_source: dict[str, list[BundleSpec]] = {}
        for src in self._catalog_sources:
            self._remote_by_source[src.id] = load_cached_catalog(src)
            self._remote_bundles_by_source[src.id] = load_cached_catalog_bundles(src)
        self._meta_cache: dict[tuple[str, str, int], dict[str, Any]] = {}
        self._lifecycle: dict[str, int] = {"active_app_id": 0, "app_count": 0}
        self._installed_query: str = ""
        self._filter_group: str = "all"
        self._filter_source: str = "all"
        self._filter_query: str = ""
        self._sort_mode: str = "name"
        self._view_mode: str = "grid"
        self._source_choices: list[tuple[str, str]] = []
        self._rebuilding_source_dd: bool = False
        self._dirty: bool = True
        self._refresh_gen: int = 0
        self._busy: bool = False
        self._inst_search_debounce_id: int = 0
        self._cat_search_debounce_id: int = 0
        self._last_updates_count: int = -1
        self._active_dialog: Adw.Dialog | None = None
        self._sources_dialog: Adw.Dialog | None = None
        self._sources_list_box: Gtk.ListBox | None = None

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self._on_mapped())

        runtime.events.subscribe("link.connected", lambda _e: self._on_link_changed(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self._on_link_changed(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self._refresh_all_ui(), main_thread=True)
        runtime.events.subscribe("apps.changed", lambda _e: self._on_apps_changed(), main_thread=True)

        self._scan_workspace()
        self._rebuild_source_dropdown()
        self._refresh_all_ui()

    # ------------------------------------------------------------------ UI Build
    def _build(self) -> Gtk.Box:
        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)

        # Quiet GNOME Software-style ViewSwitcher bar (Installed · Updates · Catalog)
        self.view_stack = Adw.ViewStack(vexpand=True)
        if hasattr(self.view_stack, "set_enable_transitions"):
            self.view_stack.set_enable_transitions(True)
        switcher = Adw.ViewSwitcher(stack=self.view_stack, policy=Adw.ViewSwitcherPolicy.WIDE)
        bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, halign=Gtk.Align.CENTER)
        bar.add_css_class("emu-tab-bar")
        bar.append(switcher)
        root.append(bar)

        self.page_installed = self._build_installed_tab()
        self.page_updates = self._build_updates_tab()
        self.page_catalog = self._build_catalog_tab()
        self.view_stack.add_titled_with_icon(
            self.page_installed, "installed", "Installed", "applications-system-symbolic"
        )
        self.updates_stack_page = self.view_stack.add_titled_with_icon(
            self.page_updates, "updates", "Updates", "software-update-available-symbolic"
        )
        self.view_stack.add_titled_with_icon(
            self.page_catalog, "catalog", "Catalog", "system-software-install-symbolic"
        )
        root.append(self.view_stack)

        # Drag-and-drop .pkg / .mod / krx.toml anywhere on the view opens the Inspector Dialog
        drop = Gtk.DropTarget.new(Gio.File, Gdk.DragAction.COPY)
        drop.connect("enter", lambda *_a: (root.add_css_class("drop-active"), Gdk.DragAction.COPY)[1])
        drop.connect("leave", lambda *_a: root.remove_css_class("drop-active"))
        drop.connect("drop", self._on_drop)
        root.add_controller(drop)
        return root

    def _build_installed_tab(self) -> Adw.PreferencesPage:
        page = Adw.PreferencesPage()

        # ── 1. Live RigWire App Session Controls ──
        self.grp_session = Adw.PreferencesGroup(title=tr("Radio Session"))
        sess_hdr = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        b_pick = Gtk.Button(label=tr("Install File…"), tooltip_text=tr("Install or inspect a local package file"))
        b_pick.connect("clicked", lambda _b: self.open_sideload_picker())
        sess_hdr.append(b_pick)
        self.grp_session.set_header_suffix(sess_hdr)

        self.session_row = Adw.ActionRow(
            title=tr("Offline"),
            subtitle=tr("Connect a radio to manage installed apps"),
        )
        self.session_row.add_prefix(Gtk.Image(icon_name="application-x-executable-symbolic", pixel_size=24))

        ctrl_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        self.btn_update_all = Gtk.Button(label=tr("Update All"), visible=False)
        self.btn_update_all.add_css_class("suggested-action")
        self.btn_update_all.connect("clicked", lambda _b: self._confirm_update_all())
        ctrl_box.append(self.btn_update_all)

        self.btn_go_home = Gtk.Button(
            icon_name="go-home-symbolic",
            tooltip_text=tr("Return radio to Home"),
            sensitive=False,
        )
        self.btn_go_home.add_css_class("flat")
        self.btn_go_home.connect("clicked", lambda _b: self._rigwire_go_home())
        ctrl_box.append(self.btn_go_home)

        self.btn_kill_active = Gtk.Button(
            icon_name="process-stop-symbolic",
            tooltip_text=tr("Close active app on radio"),
            sensitive=False,
        )
        self.btn_kill_active.add_css_class("flat")
        self.btn_kill_active.connect("clicked", lambda _b: self._rigwire_kill_active())
        ctrl_box.append(self.btn_kill_active)

        self.session_row.add_suffix(ctrl_box)
        self.grp_session.add(self.session_row)
        page.add(self.grp_session)

        # ── 2. Installed Packages (/apps) ──
        self.grp_installed = Adw.PreferencesGroup(title=tr("Installed on Radio (/apps)"))
        ref_a = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Refresh installed apps from radio"))
        ref_a.add_css_class("flat")
        ref_a.connect("clicked", lambda _b: self.refresh_apps(force_headers=True))
        self.grp_installed.set_header_suffix(ref_a)

        self.inst_search = Gtk.SearchEntry(placeholder_text=tr("Filter installed apps…"), margin_bottom=8)
        self.inst_search.connect("search-changed", self._on_installed_search_changed)
        self.grp_installed.add(self.inst_search)

        self.apps_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.apps_list.add_css_class("boxed-list")
        self.grp_installed.add(self.apps_list)
        page.add(self.grp_installed)

        return page

    def _build_updates_tab(self) -> Gtk.Stack:
        self.updates_stack = Gtk.Stack(
            transition_type=Gtk.StackTransitionType.CROSSFADE,
            transition_duration=160,
            vhomogeneous=False,
        )

        # Clean "Up to Date" GNOME Software StatusPage
        self.updates_empty = Adw.StatusPage(
            icon_name="object-select-symbolic",
            title=tr("All Apps Are Up to Date"),
            description=tr("Installed radio apps match your catalogs."),
        )
        self.updates_empty.add_css_class("compact")
        self._btn_check_updates = Gtk.Button(label=tr("Check for Updates"), halign=Gtk.Align.CENTER)
        self._btn_check_updates.add_css_class("pill")
        self._btn_check_updates.add_css_class("suggested-action")
        self._btn_check_updates.connect("clicked", lambda _b: self._check_all_updates())
        self.updates_empty.set_child(self._btn_check_updates)
        self.updates_stack.add_named(self.updates_empty, "empty")

        # Main Updates PreferencesPage (Apps only — Firmware lives in the Firmware tab)
        self.updates_page = Adw.PreferencesPage()

        self.grp_app_updates = Adw.PreferencesGroup(title=tr("App Updates"))
        upd_hdr = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        self._btn_updates_refresh = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Check for updates"))
        self._btn_updates_refresh.add_css_class("flat")
        self._btn_updates_refresh.connect("clicked", lambda _b: self._check_all_updates())
        self.btn_updates_tab_all = Gtk.Button(label=tr("Update All"), valign=Gtk.Align.CENTER)
        self.btn_updates_tab_all.add_css_class("suggested-action")
        self.btn_updates_tab_all.connect("clicked", lambda _b: self._confirm_update_all())
        upd_hdr.append(self._btn_updates_refresh)
        upd_hdr.append(self.btn_updates_tab_all)
        self.grp_app_updates.set_header_suffix(upd_hdr)

        self.updates_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.updates_list.add_css_class("boxed-list")
        self.grp_app_updates.add(self.updates_list)
        self.updates_page.add(self.grp_app_updates)

        self.updates_stack.add_named(self.updates_page, "list")
        self.updates_stack.set_visible_child_name("empty")
        return self.updates_stack

    def _open_firmware_upgrade(self, fpath: Path | None) -> None:
        if self._on_open_firmware is not None:
            self._on_open_firmware(fpath)
        elif self._on_open_tab is not None:
            self._on_open_tab("firmware")

    def _set_checking_updates(self, checking: bool) -> None:
        if hasattr(self, "_btn_check_updates"):
            self._btn_check_updates.set_sensitive(not checking)
            self._btn_check_updates.set_label("Checking…" if checking else "Check for Updates")
        if hasattr(self, "_btn_updates_refresh"):
            self._btn_updates_refresh.set_sensitive(not checking)

    def _check_all_updates(self) -> None:
        self._set_checking_updates(True)
        self._scan_workspace()
        enabled = [s for s in self._catalog_sources if s.enabled]

        def _after_apps() -> None:
            if enabled:
                self._sync_sources(enabled, force=True, on_done=self._finish_update_check)
            else:
                self._finish_update_check()

        self.refresh_apps(force_headers=True, on_done=_after_apps)

    def _finish_update_check(self) -> None:
        self._set_checking_updates(False)
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        if not online:
            self._on_toast("Checked local workspace builds (radio offline)")
            return
        n_upd = len(self._outdated_packages())
        if n_upd > 0:
            self._on_toast(f"{n_upd} update(s) ready to install")
        else:
            self._on_toast(f"All {len(self._installed_apps)} app(s) are up to date")

    def open_updates_tab(self) -> None:
        self.view_stack.set_visible_child_name("updates")
        self._render_updates()
        if self.runtime.link.connected and self.runtime.link.link_mode == "rigwire" and self._dirty:
            self.refresh_apps(force_headers=False)

    def _build_catalog_tab(self) -> Adw.PreferencesPage:
        page = Adw.PreferencesPage()

        # ── 1. Curated & Community Bundles ──
        self.bundles_section = Adw.PreferencesGroup(title=tr("Bundles"), visible=False)
        b_hdr = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4, valign=Gtk.Align.CENTER)
        b_bulk = Gtk.Button(
            label=tr("Upload Files…"),
            tooltip_text=tr("Select multiple .pkg or .mod files from disk to upload in one batch"),
        )
        b_bulk.connect("clicked", lambda _b: self.open_bulk_upload_picker())
        b_hdr.append(b_bulk)
        self.bundles_section.set_header_suffix(b_hdr)

        self.bundles_grid = Gtk.FlowBox(
            selection_mode=Gtk.SelectionMode.NONE,
            homogeneous=True,
            max_children_per_line=2,
            min_children_per_line=1,
            column_spacing=10,
            row_spacing=10,
        )
        self.bundles_section.add(self.bundles_grid)
        page.add(self.bundles_section)

        # ── 2. Unified Package Catalog (Workspace + Community Online Catalogs) ──
        self.ws_section = Adw.PreferencesGroup(title=tr("Catalog"))
        ws_hdr = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=4, valign=Gtk.Align.CENTER)
        b_sources = Gtk.Button(
            label=tr("Catalogs…"),
            tooltip_text=tr("Subscribe to online catalogs, GitHub Releases, or import/export catalog.json"),
        )
        b_sources.connect("clicked", lambda _b: self._open_sources_dialog())
        b_side = Gtk.Button(label=tr("Install File…"), tooltip_text=tr("Install a local package file"))
        b_side.connect("clicked", lambda _b: self.open_sideload_picker())
        ref_ws = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Rescan workspace and sync online catalogs"))
        ref_ws.add_css_class("flat")
        ref_ws.connect("clicked", lambda _b: self._refresh_catalogs(force_remote=True))
        ws_hdr.append(b_sources)
        ws_hdr.append(b_side)
        ws_hdr.append(ref_ws)
        self.ws_section.set_header_suffix(ws_hdr)

        # Row 1: Search + Linked Grid/List View Toggle
        top_bar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, margin_bottom=6)
        self.search_entry = Gtk.SearchEntry(placeholder_text=tr("Search apps, authors, tags…"), hexpand=True)
        self.search_entry.connect("search-changed", self._on_search_changed)
        top_bar.append(self.search_entry)

        view_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=0, valign=Gtk.Align.CENTER)
        view_box.add_css_class("linked")
        self.btn_view_grid = Gtk.ToggleButton(
            icon_name="view-grid-symbolic",
            tooltip_text=tr("Grid View"),
            active=(self._view_mode == "grid"),
        )
        self.btn_view_list = Gtk.ToggleButton(
            icon_name="view-list-symbolic",
            tooltip_text=tr("List View"),
            group=self.btn_view_grid,
            active=(self._view_mode == "list"),
        )
        self.btn_view_grid.connect("toggled", self._on_view_mode_toggled)
        view_box.append(self.btn_view_grid)
        view_box.append(self.btn_view_list)
        top_bar.append(view_box)
        self.ws_section.add(top_bar)

        # Row 2: Source, Category & Sort Filters + Package Count
        fbar = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, margin_bottom=10)

        self._source_dd = Gtk.DropDown.new_from_strings(["All Sources", "Workspace"])
        self._source_dd.set_tooltip_text("Filter by catalog source")
        self._source_dd.set_valign(Gtk.Align.CENTER)
        self._source_dd.connect("notify::selected", self._on_source_filter_changed)
        fbar.append(self._source_dd)

        cat_items = list(CATEGORY_LABELS.items())
        cat_dd = Gtk.DropDown.new_from_strings([lbl for _k, lbl in cat_items])
        cat_dd.set_tooltip_text("Filter by category")
        cat_dd.set_valign(Gtk.Align.CENTER)
        cat_dd.connect("notify::selected", lambda d, _p: self._set_group_filter(cat_items[d.get_selected()][0]))
        fbar.append(cat_dd)

        sort_items = (("name", "Sort: Name"), ("updates", "Sort: Updates"), ("size", "Sort: Size"))
        sort_dd = Gtk.DropDown.new_from_strings([lbl for _k, lbl in sort_items])
        sort_dd.set_tooltip_text("Sort packages")
        sort_dd.set_valign(Gtk.Align.CENTER)
        sort_dd.connect("notify::selected", lambda d, _p: self._set_sort_mode(sort_items[d.get_selected()][0]))
        fbar.append(sort_dd)

        self.lbl_catalog_count = Gtk.Label(xalign=1.0, hexpand=True, valign=Gtk.Align.CENTER)
        self.lbl_catalog_count.add_css_class("dim-label")
        self.lbl_catalog_count.add_css_class("caption")
        fbar.append(self.lbl_catalog_count)
        self.ws_section.add(fbar)

        # Stack switching between Grid View (FlowBox cards) and List View (boxed-list)
        self.catalog_stack = Gtk.Stack(
            transition_type=Gtk.StackTransitionType.CROSSFADE,
            transition_duration=120,
            vhomogeneous=False,
        )

        self.ws_grid = Gtk.FlowBox(
            selection_mode=Gtk.SelectionMode.NONE,
            homogeneous=True,
            max_children_per_line=3,
            min_children_per_line=1,
            column_spacing=10,
            row_spacing=10,
        )
        self.catalog_stack.add_named(self.ws_grid, "grid")

        self.ws_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.ws_list.add_css_class("boxed-list")
        self.catalog_stack.add_named(self.ws_list, "list")

        self.catalog_stack.set_visible_child_name(self._view_mode)
        self.ws_section.add(self.catalog_stack)
        page.add(self.ws_section)

        return page

    # ------------------------------------------------------------------ Events & Scanning
    def _on_drop(self, _t: Any, value: Any, _x: float, _y: float) -> bool:
        self.widget.remove_css_class("drop-active")
        if isinstance(value, Gio.File) and value.get_path():
            self.load_package_path(Path(value.get_path()))
            return True
        return False

    def _on_link_changed(self) -> None:
        self._dirty = True
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            self._installed_apps = []
            self._installed_by_name = {}
            self._lifecycle = {"active_app_id": 0, "app_count": 0}
            self._refresh_all_ui()
            return
        if self.widget.get_mapped():
            self.refresh_apps()

    def _on_apps_changed(self) -> None:
        self._dirty = True
        if self.widget.get_mapped():
            self.refresh_apps(force_headers=True)

    def _on_mapped(self) -> None:
        self._scan_workspace()
        if self._dirty:
            self.refresh_apps()

    def _device_cache_key(self) -> str:
        lk = self.runtime.link
        return str(lk.last_telemetry.get("serial_str") or lk.port or lk.volume_name or "radio")

    def _scan_workspace(self) -> None:
        raw_ws = discover_workspace_packages(REPO_ROOT)
        for p in raw_ws:
            p["source_kind"] = "workspace"
            p["source_id"] = "workspace"
            p["source_name"] = "Workspace"
            p["group"] = normalize_category(
                str(p.get("category") or p.get("group") or ""),
                filename=str(p.get("filename") or ""),
                group=str(p.get("group") or ""),
            )
        self._workspace_pkgs = raw_ws
        self._workspace_by_fname = {str(p.get("filename", "")): p for p in self._workspace_pkgs if p.get("filename")}
        _preserve_scroll(self.page_catalog, lambda: (self._render_bundles(), self._render_catalog()))
        self._render_updates()

    def _all_catalog_entries(self) -> list[dict[str, Any]]:
        """Unify local workspace packages and all enabled remote community catalogs."""
        out: list[dict[str, Any]] = list(self._workspace_pkgs)
        for src in self._catalog_sources:
            if not src.enabled:
                continue
            out.extend(self._remote_by_source.get(src.id, []))
        return out

    def _catalog_by_fname(self) -> dict[str, dict[str, Any]]:
        """Map filename -> best available catalog entry (prefers built workspace, then remote)."""
        by_f: dict[str, dict[str, Any]] = {}
        for src in self._catalog_sources:
            if not src.enabled:
                continue
            for p in self._remote_by_source.get(src.id, []):
                fn = str(p.get("filename", ""))
                if fn and fn not in by_f:
                    by_f[fn] = p
        for p in self._workspace_pkgs:
            fn = str(p.get("filename", ""))
            if fn and (p.get("built_exists") or fn not in by_f):
                by_f[fn] = p
        return by_f

    def _rebuild_source_dropdown(self) -> None:
        choices: list[tuple[str, str]] = [("all", "All Sources"), ("workspace", "Workspace")]
        for src in self._catalog_sources:
            if src.enabled:
                choices.append((src.id, src.name))
        self._source_choices = choices
        ids = [c[0] for c in choices]
        if self._filter_source not in ids:
            self._filter_source = "all"
        sel_idx = ids.index(self._filter_source)
        self._rebuilding_source_dd = True
        try:
            self._source_dd.set_model(Gtk.StringList.new([c[1] for c in choices]))
            self._source_dd.set_selected(sel_idx)
        finally:
            self._rebuilding_source_dd = False

    def _on_view_mode_toggled(self, btn: Gtk.ToggleButton) -> None:
        self._view_mode = "grid" if btn.get_active() else "list"
        self.catalog_stack.set_visible_child_name(self._view_mode)
        _preserve_scroll(self.page_catalog, self._render_catalog)

    def _on_source_filter_changed(self, dd: Gtk.DropDown, _pspec: Any) -> None:
        if self._rebuilding_source_dd:
            return
        idx = dd.get_selected()
        if 0 <= idx < len(self._source_choices):
            self._filter_source = self._source_choices[idx][0]
            _preserve_scroll(self.page_catalog, self._render_catalog)

    def _set_sort_mode(self, mode: str) -> None:
        self._sort_mode = mode
        _preserve_scroll(self.page_catalog, self._render_catalog)

    def _on_installed_search_changed(self, entry: Gtk.SearchEntry) -> None:
        self._installed_query = entry.get_text().strip().lower()
        if self._inst_search_debounce_id:
            GLib.source_remove(self._inst_search_debounce_id)
        self._inst_search_debounce_id = GLib.timeout_add(
            120,
            lambda: (setattr(self, "_inst_search_debounce_id", 0), _preserve_scroll(self.page_installed, self._render_apps), False)[2],
        )

    def _on_search_changed(self, entry: Gtk.SearchEntry) -> None:
        self._filter_query = entry.get_text().strip().lower()
        if self._cat_search_debounce_id:
            GLib.source_remove(self._cat_search_debounce_id)
        self._cat_search_debounce_id = GLib.timeout_add(
            120,
            lambda: (setattr(self, "_cat_search_debounce_id", 0), _preserve_scroll(self.page_catalog, self._render_catalog), False)[2],
        )

    def _set_group_filter(self, group: str) -> None:
        self._filter_group = group
        _preserve_scroll(self.page_catalog, lambda: (self._render_bundles(), self._render_catalog()))

    def _outdated_packages(self) -> list[dict[str, Any]]:
        """Return built workspace or enabled remote packages whose version or size differs from radio."""
        out: list[dict[str, Any]] = []
        cat_map = self._catalog_by_fname()
        for fname, inst in self._installed_by_name.items():
            cand = cat_map.get(fname)
            if not cand or not cand.get("built_exists"):
                continue
            cand_sz = int(cand.get("size", 0))
            inst_sz = int(inst.get("size", 0))
            cand_ver = str(cand.get("version", "")).strip()
            inst_ver = str((inst.get("meta") or {}).get("version", "")).strip()
            if (cand_sz > 0 and cand_sz != inst_sz) or (cand_ver and inst_ver and cand_ver != inst_ver):
                out.append(cand)
        return out

    def _refresh_catalogs(self, *, force_remote: bool = False) -> None:
        self._scan_workspace()
        enabled = [s for s in self._catalog_sources if s.enabled]
        if not enabled:
            self._refresh_all_ui()
            return
        self._sync_sources(enabled, force=force_remote)

    def _sync_sources(
        self,
        targets: list[CatalogSource],
        *,
        force: bool = False,
        on_done: Callable[[], None] | None = None,
    ) -> None:
        if not targets or self._busy:
            if on_done is not None:
                on_done()
            return
        self._set_busy(True, f"Syncing {len(targets)} catalog(s)…", 0.2)

        def _w() -> None:
            synced = 0
            errors: list[str] = []
            updated_map: dict[str, tuple[CatalogSource, list[dict[str, Any]]]] = {}
            for src in targets:
                try:
                    upd, entries = sync_catalog_source(src, force=force)
                    updated_map[src.id] = (upd, entries)
                    synced += 1
                except Exception as exc:
                    errors.append(f"{src.name}: {exc}")

            def _done() -> bool:
                for i, s in enumerate(self._catalog_sources):
                    if s.id in updated_map:
                        upd, entries = updated_map[s.id]
                        self._catalog_sources[i] = upd
                        self._remote_by_source[upd.id] = entries
                        self._remote_bundles_by_source[upd.id] = load_cached_catalog_bundles(upd)
                save_catalog_sources(self._catalog_sources)
                self._rebuild_source_dropdown()
                self._set_busy(False)
                if self._sources_list_box is not None:
                    self._render_sources_list()
                if errors:
                    self._on_toast(f"Synced {synced}/{len(targets)} · {errors[0]}")
                elif on_done is None:
                    self._on_toast(f"Synced {synced} catalog(s)")
                if on_done is not None:
                    on_done()
                return False

            GLib.idle_add(_done)

        threading.Thread(target=_w, daemon=True, name="farad-dock-catalog-sync").start()

    def refresh_apps(
        self,
        *,
        force_headers: bool = False,
        on_done: Callable[[], None] | None = None,
    ) -> None:
        lk = self.runtime.link
        self._refresh_gen += 1
        gen = self._refresh_gen
        if not lk.connected or lk.link_mode != "rigwire" or lk.fs_backend is None:
            self._dirty = False
            self._installed_apps = []
            self._installed_by_name = {}
            self._lifecycle = {"active_app_id": 0, "app_count": 0}
            self._refresh_all_ui()
            if on_done is not None:
                on_done()
            return
        self._dirty = False
        be = lk.fs_backend
        dev_key = self._device_cache_key()
        if force_headers:
            for k in [k for k in self._meta_cache if k[0] == dev_key]:
                self._meta_cache.pop(k, None)

        def _w() -> None:
            lc = lk.get_app_lifecycle()
            try:
                entries = be.ls("/apps")
            except Exception:
                entries = []

            files: list[dict[str, Any]] = []
            pending: list[tuple[int, str, str, int]] = []
            for e in entries:
                if e.get("is_dir"):
                    continue
                item = dict(e)
                name = str(e["name"])
                size = int(e.get("size", 0))
                full = f"/apps/{name}"
                ckey = (dev_key, full, size)
                cached = self._meta_cache.get(ckey)
                if cached is not None:
                    item["meta"] = cached
                else:
                    item["meta"] = inspect_krx_metadata(b"", name)
                    if Path(name).suffix.lower() in kernfs_mount.PKG_EXTS and size >= 24:
                        pending.append((len(files), full, name, size))
                files.append(item)

            if not pending:
                def _finish_fast() -> bool:
                    self._set_apps(gen, [dict(x) for x in files], lc)
                    if on_done is not None and gen == self._refresh_gen:
                        on_done()
                    return False

                GLib.idle_add(_finish_fast)
                return

            GLib.idle_add(self._set_apps, gen, [dict(x) for x in files], lc)

            updated = False
            for idx, full, name, size in pending:
                if gen != self._refresh_gen:
                    return
                try:
                    head = be.read_head(full, 1024)
                    meta = inspect_krx_metadata(head, name)
                except Exception:
                    meta = inspect_krx_metadata(b"", name)
                self._meta_cache[(dev_key, full, size)] = meta
                files[idx]["meta"] = meta
                updated = True

            if gen == self._refresh_gen:
                def _finish_headers() -> bool:
                    if updated:
                        self._set_apps(gen, [dict(x) for x in files], lc)
                    if on_done is not None:
                        on_done()
                    return False

                GLib.idle_add(_finish_headers)

        threading.Thread(target=_w, daemon=True, name="farad-dock-apps-refresh").start()

    def _set_apps(self, gen: int, entries: list[dict[str, Any]], lifecycle: dict[str, int]) -> bool:
        if gen != self._refresh_gen:
            return False
        self._installed_apps = [e for e in entries if not e.get("is_dir")]
        self._installed_by_name = {str(e["name"]): e for e in self._installed_apps}
        self._lifecycle = lifecycle
        self._refresh_all_ui()
        return False

    def _refresh_all_ui(self) -> None:
        _preserve_scroll(self.page_installed, lambda: (self._render_session_header(), self._render_apps()))
        _preserve_scroll(self.page_catalog, lambda: (self._render_bundles(), self._render_catalog()))
        self._render_updates()

    def _render_updates(self) -> None:
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        hard = self.runtime.security.hardened
        can_radio = online and not hard
        outdated = self._outdated_packages() if online else []
        n_upd = len(outdated)

        # Native Libadwaita ViewSwitcher badge & attention dot
        if hasattr(self.updates_stack_page, "set_badge_number"):
            self.updates_stack_page.set_badge_number(n_upd)
        if hasattr(self.updates_stack_page, "set_needs_attention"):
            self.updates_stack_page.set_needs_attention(n_upd > 0)
        if n_upd != self._last_updates_count:
            self._last_updates_count = n_upd
            if self._on_updates_changed is not None:
                self._on_updates_changed(n_upd)

        _clear_listbox(self.updates_list)

        if not online:
            self.updates_empty.set_icon_name("network-offline-symbolic")
            self.updates_empty.set_title("No Radio Connected")
            self.updates_empty.set_description("Connect a radio to check for app updates.")
            self.updates_stack.set_visible_child_name("empty")
            return

        if n_upd == 0:
            self.updates_empty.set_icon_name("object-select-symbolic")
            self.updates_empty.set_title("All Apps Are Up to Date")
            self.updates_empty.set_description(
                f"All {len(self._installed_apps)} installed app(s) on {lk.volume_name} are up to date."
            )
            self.updates_stack.set_visible_child_name("empty")
            return

        self.btn_updates_tab_all.set_visible(True)
        self.btn_updates_tab_all.set_label(f"Update All ({n_upd})")
        self.btn_updates_tab_all.set_sensitive(bool(can_radio and not self._busy))

        for pkg in sorted(outdated, key=lambda x: str(x.get("name", "")).lower()):
            fname = str(pkg.get("filename", ""))
            inst = self._installed_by_name.get(fname) or {}
            old_ver = str((inst.get("meta") or {}).get("version", "")).strip()
            new_ver = str(pkg.get("version", "")).strip()
            old_sz = int(inst.get("size", 0))
            new_sz = int(pkg.get("size", 0))
            if old_ver and new_ver and old_ver != new_ver:
                diff_s = f"{old_ver} → {new_ver}"
            else:
                diff_s = f"{fmt_size(old_sz)} → {fmt_size(new_sz)}"
            src_s = str(pkg.get("source_name") or "Workspace")
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(str(pkg.get("name", fname))),
                subtitle=GLib.markup_escape_text(f"{diff_s} · {src_s}"),
                activatable=True,
            )
            row.add_prefix(
                make_app_icon_widget(
                    str(pkg.get("name", fname)),
                    exec_type=str(pkg.get("exec_type", "App")),
                    icon_asset=int(pkg.get("icon_asset", 0) or 0),
                    bitmap=pkg.get("bitmap"),
                    size=28,
                )
            )
            b_upd = Gtk.Button(label=tr("Update"), valign=Gtk.Align.CENTER)
            b_upd.add_css_class("suggested-action")
            b_upd.set_sensitive(bool(can_radio and not self._busy))
            b_upd.connect("clicked", lambda _b, p=pkg: self._install_package(p))
            row.add_suffix(b_upd)
            row.connect("activated", lambda _r, p=pkg: self._open_catalog_inspector(p))
            self.updates_list.append(row)

        self.updates_stack.set_visible_child_name("list")

    # ------------------------------------------------------------------ Rendering (Scroll-Preserving)
    def _render_session_header(self) -> None:
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        hard = self.runtime.security.hardened
        can_radio = online and not hard

        self.btn_go_home.set_sensitive(online and not self._busy)
        self.btn_kill_active.set_sensitive(online and not self._busy)

        if not online:
            self.session_row.set_title("Radio Offline")
            self.session_row.set_subtitle("Connect a radio to manage installed apps")
            self.btn_update_all.set_visible(False)
            return

        total_bytes = sum(int(e.get("size", 0)) for e in self._installed_apps)
        active_id = int(self._lifecycle.get("active_app_id", 0))
        running = "Home Launcher" if active_id == 0 else f"Active App #{active_id}"
        outdated = self._outdated_packages()
        upd_note = f" · {len(outdated)} update(s) ready" if outdated else ""
        self.session_row.set_title(GLib.markup_escape_text(f"{lk.volume_name} · {running}"))
        self.session_row.set_subtitle(
            GLib.markup_escape_text(f"{len(self._installed_apps)} installed ({fmt_size(total_bytes)}){upd_note}")
        )
        self.btn_update_all.set_visible(bool(outdated))
        self.btn_update_all.set_label(f"Update All ({len(outdated)})")
        self.btn_update_all.set_sensitive(bool(can_radio and not self._busy))

    def _render_apps(self) -> None:
        _clear_listbox(self.apps_list)
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            row = Adw.ActionRow(
                title=tr("No Radio Connected"),
                subtitle=tr("Connect a radio to manage installed apps"),
            )
            row.set_sensitive(False)
            self.apps_list.append(row)
            return

        if not self._installed_apps:
            row = Adw.ActionRow(
                title=tr("No Installed Apps"),
                subtitle=tr("Browse the Catalog or click Install File… to add apps"),
            )
            row.set_sensitive(False)
            self.apps_list.append(row)
            return

        hard = self.runtime.security.hardened
        can_radio = not hard and not self._busy
        outdated_names = {str(p.get("filename", "")) for p in self._outdated_packages()}

        shown = 0
        for e in sorted(self._installed_apps, key=lambda x: x["name"].lower()):
            name = str(e["name"])
            size = int(e.get("size", 0))
            full = f"/apps/{name}"
            protected = full in kernfs_mount.PROTECTED_RECOVERY_MODS
            meta = e.get("meta") or inspect_krx_metadata(b"", name)
            disp_name = str(meta.get("name") or Path(name).stem.replace("_", " ").replace("-", " ").title())
            ver = str(meta.get("version") or "")
            exec_type = str(meta.get("exec_type") or "App")
            if self._installed_query:
                hay = f"{disp_name} {name} {exec_type} {meta.get('author', '')}".lower()
                if self._installed_query not in hay:
                    continue

            shown += 1
            has_update = name in outdated_names
            status_tag = "Update available" if has_update else ("System" if protected else exec_type)
            title_s = f"{disp_name} {ver}".strip()
            sub_s = f"{status_tag} · {name} · {fmt_size(size)}"

            row = Adw.ActionRow(
                title=GLib.markup_escape_text(title_s),
                subtitle=GLib.markup_escape_text(sub_s),
                activatable=True,
            )
            row.connect("activated", lambda _r, ent=e: self._open_installed_inspector(ent))
            row.add_prefix(
                make_app_icon_widget(
                    disp_name,
                    exec_type=exec_type,
                    icon_asset=int(meta.get("icon_asset", 0) or 0),
                    bitmap=meta.get("bitmap"),
                    size=28,
                )
            )

            if has_update:
                upd_pkg = self._catalog_by_fname().get(name)
                if upd_pkg is not None:
                    upd_b = Gtk.Button(label=tr("Update"), valign=Gtk.Align.CENTER)
                    upd_b.add_css_class("suggested-action")
                    upd_b.set_sensitive(can_radio)
                    upd_b.connect("clicked", lambda _b, pkg=upd_pkg: self._install_package(pkg))
                    row.add_suffix(upd_b)

            row.add_suffix(Gtk.Image(icon_name="go-next-symbolic", valign=Gtk.Align.CENTER))
            self.apps_list.append(row)

        if shown == 0:
            row = Adw.ActionRow(title=tr("No matching installed apps"), subtitle=tr("Try clearing the search query"))
            row.set_sensitive(False)
            self.apps_list.append(row)

    def _filtered_catalog_entries(self, outdated_names: set[str]) -> list[dict[str, Any]]:
        all_pkgs = self._all_catalog_entries()
        filtered: list[dict[str, Any]] = []
        for p in all_pkgs:
            if self._filter_source != "all" and p.get("source_id") != self._filter_source:
                continue
            if self._filter_group != "all" and p.get("group") != self._filter_group:
                continue
            if self._filter_query:
                tags_s = " ".join(str(t) for t in (p.get("tags") or []))
                hay = (
                    f"{p.get('name', '')} {p.get('pkg_id', '')} {p.get('filename', '')} "
                    f"{p.get('author', '')} {p.get('summary', '')} {p.get('source_name', '')} {tags_s}"
                ).lower()
                if self._filter_query not in hay:
                    continue
            filtered.append(p)

        if self._sort_mode == "size":
            filtered.sort(key=lambda x: (-int(x.get("size", 0)), str(x.get("name", "")).lower()))
        elif self._sort_mode == "updates":
            filtered.sort(
                key=lambda x: (
                    0 if str(x.get("filename", "")) in outdated_names else (1 if str(x.get("filename", "")) in self._installed_by_name else 2),
                    str(x.get("name", "")).lower(),
                )
            )
        else:
            filtered.sort(key=lambda x: str(x.get("name", "")).lower())
        return filtered

    def _make_catalog_action_button(
        self,
        pkg: dict[str, Any],
        *,
        installed: bool,
        needs_update: bool,
        can_radio: bool,
        online: bool,
        hard: bool,
    ) -> Gtk.Button:
        built = bool(pkg.get("built_exists"))
        if built:
            lbl = "Update" if needs_update else ("Reinstall" if installed else "Install")
            act_b = Gtk.Button(label=lbl, valign=Gtk.Align.CENTER)
            if needs_update or not installed:
                act_b.add_css_class("suggested-action")
            else:
                act_b.add_css_class("flat")
            act_b.set_sensitive(bool(can_radio and not self._busy))
            act_b.set_tooltip_text(
                "Disabled in Safe Mode" if hard else ("Connect a RigWire radio first" if not online else None)
            )
            act_b.connect("clicked", lambda _b, p=pkg: self._install_package(p))
        else:
            act_b = Gtk.Button(label=tr("Build"), valign=Gtk.Align.CENTER)
            act_b.set_sensitive(not self._busy)
            act_b.connect("clicked", lambda _b, p=pkg: self._build_and_maybe_install(p, then_install=False))
        return act_b

    def _build_grid_card(
        self,
        pkg: dict[str, Any],
        *,
        installed: bool,
        needs_update: bool,
        can_radio: bool,
        online: bool,
        hard: bool,
    ) -> Gtk.Box:
        card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=8)
        card.add_css_class("card")
        card.add_css_class("interactive-card")
        card.set_margin_top(2)
        card.set_margin_bottom(2)

        inner = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=8,
            margin_top=12,
            margin_bottom=12,
            margin_start=12,
            margin_end=12,
        )

        # Clickable top/middle area opens Package Inspector
        info_area = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        info_area.set_cursor_from_name("pointer")
        click = Gtk.GestureClick()
        click.connect("released", lambda _g, _n, _x, _y, p=pkg: self._open_catalog_inspector(p))
        info_area.add_controller(click)

        head = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        head.append(
            make_app_icon_widget(
                str(pkg["name"]),
                exec_type=str(pkg.get("exec_type", "App")),
                icon_asset=int(pkg.get("icon_asset", 0) or 0),
                bitmap=pkg.get("bitmap"),
                size=36,
            )
        )
        tbox = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2, valign=Gtk.Align.CENTER, hexpand=True)
        lbl_t = Gtk.Label(label=str(pkg["name"]), xalign=0.0, ellipsize=Pango.EllipsizeMode.END)
        lbl_t.add_css_class("heading")
        ver_auth = " · ".join(x for x in (str(pkg.get("version", "")), str(pkg.get("author", ""))) if x)
        lbl_sub = Gtk.Label(label=ver_auth or str(pkg.get("filename", "")), xalign=0.0, ellipsize=Pango.EllipsizeMode.END)
        lbl_sub.add_css_class("dim-label")
        lbl_sub.add_css_class("caption")
        tbox.append(lbl_t)
        tbox.append(lbl_sub)
        head.append(tbox)
        info_area.append(head)

        desc_txt = str(pkg.get("summary") or "").strip()
        if not desc_txt:
            desc_txt = CATEGORY_LABELS.get(str(pkg.get("group", "")), "") or str(pkg.get("profile_label", ""))
        lbl_d = Gtk.Label(label=desc_txt, xalign=0.0, ellipsize=Pango.EllipsizeMode.END)
        lbl_d.add_css_class("dim-label")
        lbl_d.add_css_class("caption")
        info_area.append(lbl_d)
        inner.append(info_area)

        # Footer: size / source / installed status + primary action button
        foot = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        built = bool(pkg.get("built_exists"))
        sz_txt = fmt_size(int(pkg.get("size", 0))) if built and int(pkg.get("size", 0)) > 0 else ("Remote" if built else "Source")
        src_txt = str(pkg.get("source_name") or "Workspace")
        state_txt = "Update" if needs_update else ("Installed" if installed else src_txt)
        lbl_meta = Gtk.Label(label=f"{sz_txt} · {state_txt}", xalign=0.0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        lbl_meta.add_css_class("dim-label")
        lbl_meta.add_css_class("caption")
        foot.append(lbl_meta)
        foot.append(
            self._make_catalog_action_button(
                pkg,
                installed=installed,
                needs_update=needs_update,
                can_radio=can_radio,
                online=online,
                hard=hard,
            )
        )
        inner.append(foot)
        card.append(inner)
        return card

    def _render_catalog(self) -> None:
        _clear_listbox(self.ws_list)
        _clear_flowbox(self.ws_grid)

        lk = self.runtime.link
        hard = self.runtime.security.hardened
        online = lk.connected and lk.link_mode == "rigwire"
        can_radio = online and not hard
        outdated_names = {str(p.get("filename", "")) for p in self._outdated_packages()}
        filtered = self._filtered_catalog_entries(outdated_names)

        self.lbl_catalog_count.set_label(f"{len(filtered)} package{'s' if len(filtered) != 1 else ''}")

        if not filtered:
            empty_title = "No matching packages" if self._all_catalog_entries() else "No packages found"
            empty_sub = (
                "Try clearing the search, source, or category filter"
                if self._all_catalog_entries()
                else "Click Catalogs… to add a community repository or Sideload… to open a .pkg file"
            )
            if self._view_mode == "grid":
                eb = Adw.StatusPage(
                    icon_name="system-software-install-symbolic",
                    title=empty_title,
                    description=empty_sub,
                )
                eb.add_css_class("compact")
                self.ws_grid.insert(eb, -1)
            else:
                empty = Adw.ActionRow(title=empty_title, subtitle=empty_sub)
                empty.set_sensitive(False)
                self.ws_list.append(empty)
            return

        if self._view_mode == "grid":
            for p in filtered:
                fname = str(p.get("filename", ""))
                card = self._build_grid_card(
                    p,
                    installed=(fname in self._installed_by_name),
                    needs_update=(fname in outdated_names),
                    can_radio=can_radio,
                    online=online,
                    hard=hard,
                )
                self.ws_grid.insert(card, -1)
            return

        for p in filtered:
            built = bool(p.get("built_exists"))
            fname = str(p.get("filename", ""))
            installed = fname in self._installed_by_name
            needs_update = fname in outdated_names
            grp_lbl = CATEGORY_LABELS.get(str(p.get("group", "")), "") or GROUP_LABELS.get(str(p.get("group", "")), "")
            src_lbl = str(p.get("source_name") or "") if p.get("source_kind") == "remote" else ""
            sz_txt = fmt_size(int(p.get("size", 0))) if built and int(p.get("size", 0)) > 0 else ("Remote" if built else "Not built")
            state_txt = "Update available" if needs_update else ("Installed" if installed else "")
            sub_parts = [x for x in (grp_lbl, src_lbl, fname, sz_txt, state_txt) if x]

            row = Adw.ActionRow(
                title=GLib.markup_escape_text(f"{p['name']} {p.get('version', '')}".strip()),
                subtitle=GLib.markup_escape_text(" · ".join(sub_parts)),
                activatable=True,
            )
            row.connect("activated", lambda _r, pkg=p: self._open_catalog_inspector(pkg))
            row.add_prefix(
                make_app_icon_widget(
                    str(p["name"]),
                    exec_type=str(p.get("exec_type", "App")),
                    icon_asset=int(p.get("icon_asset", 0) or 0),
                    bitmap=p.get("bitmap"),
                    size=28,
                )
            )
            row.add_suffix(
                self._make_catalog_action_button(
                    p,
                    installed=installed,
                    needs_update=needs_update,
                    can_radio=can_radio,
                    online=online,
                    hard=hard,
                )
            )
            row.add_suffix(Gtk.Image(icon_name="go-next-symbolic", valign=Gtk.Align.CENTER))
            self.ws_list.append(row)

    def _all_bundles(self) -> list[BundleSpec]:
        out: list[BundleSpec] = list(BUILTIN_BUNDLES)
        for src in self._catalog_sources:
            if not src.enabled:
                continue
            out.extend(self._remote_bundles_by_source.get(src.id, []))
        return out

    def _render_bundles(self) -> None:
        _clear_flowbox(self.bundles_grid)
        cat_by_fn = self._catalog_by_fname()
        cat_by_id = {str(p.get("pkg_id", "")): p for p in self._all_catalog_entries() if p.get("pkg_id")}
        outdated_names = {str(p.get("filename", "")) for p in self._outdated_packages()}

        resolved_bundles: list[tuple[BundleSpec, list[dict[str, Any]]]] = []
        for b in self._all_bundles():
            if self._filter_group != "all" and b.category != self._filter_group:
                continue
            if self._filter_source != "all" and b.source_id != self._filter_source:
                continue
            pkgs = resolve_bundle_packages(b, cat_by_fn, cat_by_id)
            if pkgs:
                resolved_bundles.append((b, pkgs))

        self.bundles_section.set_visible(bool(resolved_bundles))
        lk = self.runtime.link
        hard = self.runtime.security.hardened
        online = lk.connected and lk.link_mode == "rigwire"
        can_radio = online and not hard

        for bundle, pkgs in resolved_bundles:
            card = self._build_bundle_card(
                bundle,
                pkgs,
                outdated_names=outdated_names,
                can_radio=can_radio,
                online=online,
                hard=hard,
            )
            self.bundles_grid.insert(card, -1)

    def _build_bundle_card(
        self,
        bundle: BundleSpec,
        pkgs: list[dict[str, Any]],
        *,
        outdated_names: set[str],
        can_radio: bool,
        online: bool,
        hard: bool,
    ) -> Gtk.Box:
        ready = [p for p in pkgs if p.get("built_exists")]
        unbuilt = [p for p in pkgs if not p.get("built_exists") and p.get("pkg_id")]
        installed = [p for p in pkgs if str(p.get("filename", "")) in self._installed_by_name]
        missing_ready = [p for p in ready if str(p.get("filename", "")) not in self._installed_by_name]
        outdated = [p for p in ready if str(p.get("filename", "")) in outdated_names]
        total_sz = sum(int(p.get("size", 0)) for p in ready)

        card = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        card.add_css_class("card")
        card.add_css_class("interactive-card")

        inner = Gtk.Box(
            orientation=Gtk.Orientation.VERTICAL,
            spacing=8,
            margin_top=12,
            margin_bottom=12,
            margin_start=12,
            margin_end=12,
        )

        # Clickable header & description opens full Bundle Inspector dialog
        info_area = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=6)
        info_area.set_cursor_from_name("pointer")
        click = Gtk.GestureClick()
        click.connect("released", lambda _g, _n, _x, _y, b=bundle, ps=pkgs: self._present_bundle_dialog(b, ps))
        info_area.add_controller(click)

        head = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        icon_img = Gtk.Image(icon_name=bundle.icon_name or CATEGORY_ICONS.get(bundle.category, "package-x-generic-symbolic"), pixel_size=28)
        icon_img.add_css_class("accent")
        head.append(icon_img)

        tbox = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2, valign=Gtk.Align.CENTER, hexpand=True)
        lbl_t = Gtk.Label(label=bundle.name, xalign=0.0, ellipsize=Pango.EllipsizeMode.END)
        lbl_t.add_css_class("heading")
        cat_lbl = CATEGORY_LABELS.get(bundle.category, bundle.category.title())
        sub_meta = f"{cat_lbl} · {len(pkgs)} apps" + (f" · {bundle.source_name}" if bundle.source_id != "workspace" else "")
        lbl_sub = Gtk.Label(label=sub_meta, xalign=0.0, ellipsize=Pango.EllipsizeMode.END)
        lbl_sub.add_css_class("dim-label")
        lbl_sub.add_css_class("caption")
        tbox.append(lbl_t)
        tbox.append(lbl_sub)
        head.append(tbox)
        info_area.append(head)

        lbl_d = Gtk.Label(label=bundle.description or ", ".join(p["name"] for p in pkgs[:4]), xalign=0.0, ellipsize=Pango.EllipsizeMode.END)
        lbl_d.add_css_class("dim-label")
        lbl_d.add_css_class("caption")
        info_area.append(lbl_d)
        inner.append(info_area)

        # Footer: live radio status + smart 1-click bulk action
        foot = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        if online:
            stat_parts = [f"{len(installed)}/{len(pkgs)} on radio"]
            if outdated:
                stat_parts.append(f"{len(outdated)} update{'s' if len(outdated) != 1 else ''}")
            elif total_sz > 0:
                stat_parts.append(fmt_size(total_sz))
        else:
            stat_parts = [f"{len(ready)}/{len(pkgs)} ready"]
            if total_sz > 0:
                stat_parts.append(fmt_size(total_sz))
        lbl_st = Gtk.Label(label=" · ".join(stat_parts), xalign=0.0, hexpand=True, ellipsize=Pango.EllipsizeMode.END)
        lbl_st.add_css_class("dim-label")
        lbl_st.add_css_class("caption")
        foot.append(lbl_st)

        if outdated and online:
            btn = Gtk.Button(label=f"Update ({len(outdated)})", valign=Gtk.Align.CENTER)
            btn.add_css_class("suggested-action")
            btn.set_sensitive(bool(can_radio and not self._busy))
            btn.connect("clicked", lambda _b, t=f"{bundle.name} Updates", ps=outdated: self._confirm_install_bundle(t, ps))
        elif missing_ready and online:
            btn = Gtk.Button(label=f"Install ({len(missing_ready)})", valign=Gtk.Align.CENTER)
            btn.add_css_class("suggested-action")
            btn.set_sensitive(bool(can_radio and not self._busy))
            btn.connect("clicked", lambda _b, t=bundle.name, ps=missing_ready: self._confirm_install_bundle(t, ps))
        elif ready:
            btn = Gtk.Button(label="Reinstall" if (online and len(installed) == len(pkgs)) else f"Upload ({len(ready)})", valign=Gtk.Align.CENTER)
            btn.add_css_class("flat" if (online and len(installed) == len(pkgs)) else "suggested-action")
            btn.set_sensitive(bool(can_radio and not self._busy))
            btn.set_tooltip_text(
                "Disabled in Safe Mode" if hard else ("Connect a RigWire radio first" if not online else None)
            )
            btn.connect("clicked", lambda _b, t=bundle.name, ps=ready: self._confirm_install_bundle(t, ps))
        elif unbuilt:
            btn = Gtk.Button(label=f"Build ({len(unbuilt)})", valign=Gtk.Align.CENTER)
            btn.set_sensitive(not self._busy)
            btn.connect("clicked", lambda _b, t=bundle.name, ps=unbuilt: self._build_bundle_missing(t, ps))
        else:
            btn = Gtk.Button(label=tr("Inspect"), valign=Gtk.Align.CENTER)
            btn.add_css_class("flat")
            btn.connect("clicked", lambda _b, b=bundle, ps=pkgs: self._present_bundle_dialog(b, ps))

        foot.append(btn)
        inner.append(foot)
        card.append(inner)
        return card

    def _present_bundle_dialog(self, bundle: BundleSpec, pkgs: list[dict[str, Any]]) -> None:
        if self._active_dialog is not None:
            try:
                self._active_dialog.close()
            except Exception:
                pass

        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        hard = self.runtime.security.hardened
        can_radio = online and not hard
        outdated_names = {str(p.get("filename", "")) for p in self._outdated_packages()}

        ready = [p for p in pkgs if p.get("built_exists")]
        unbuilt = [p for p in pkgs if not p.get("built_exists") and p.get("pkg_id")]
        outdated = [p for p in ready if str(p.get("filename", "")) in outdated_names]
        installed_cnt = sum(1 for p in pkgs if str(p.get("filename", "")) in self._installed_by_name)
        total_sz = sum(int(p.get("size", 0)) for p in ready)

        dlg = Adw.Dialog(title=bundle.name, content_width=520, content_height=560)
        self._active_dialog = dlg
        dlg.connect("closed", lambda _d: setattr(self, "_active_dialog", None))

        tv = Adw.ToolbarView()
        tv.add_top_bar(Adw.HeaderBar())
        page = Adw.PreferencesPage()

        # ── Header & Bulk Controls ──
        grp_head = Adw.PreferencesGroup()
        cat_lbl = CATEGORY_LABELS.get(bundle.category, bundle.category.title())
        sub_s = f"{cat_lbl} · {bundle.author} · {installed_cnt}/{len(pkgs)} on radio · {fmt_size(total_sz)}"
        hrow = Adw.ActionRow(
            title=GLib.markup_escape_text(bundle.name),
            subtitle=GLib.markup_escape_text(sub_s),
        )
        ic = Gtk.Image(icon_name=bundle.icon_name or CATEGORY_ICONS.get(bundle.category, "package-x-generic-symbolic"), pixel_size=36)
        ic.add_css_class("accent")
        hrow.add_prefix(ic)
        grp_head.add(hrow)

        if bundle.description:
            drow = Adw.ActionRow(title=tr("Overview"), subtitle=GLib.markup_escape_text(bundle.description))
            drow.add_css_class("property")
            grp_head.add(drow)

        # Checklist selection tracking
        checks: list[tuple[Gtk.CheckButton, dict[str, Any]]] = []
        btn_upload_sel = Gtk.Button(label=f"Upload Selected ({len(ready)})", valign=Gtk.Align.CENTER)
        btn_upload_sel.add_css_class("suggested-action")

        def _sync_sel_btn(*_a: Any) -> None:
            sel = [p for cb, p in checks if cb.get_active() and p.get("built_exists")]
            btn_upload_sel.set_label(f"Upload Selected ({len(sel)})")
            btn_upload_sel.set_sensitive(bool(can_radio and sel and not self._busy))

        def _do_upload_sel(_b: Gtk.Button) -> None:
            sel = [p for cb, p in checks if cb.get_active() and p.get("built_exists")]
            if sel:
                dlg.close()
                self._confirm_install_bundle(bundle.name, sel)

        btn_upload_sel.connect("clicked", _do_upload_sel)

        act_row = Adw.ActionRow(title=tr("Bulk Actions"))
        act_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
        act_box.append(btn_upload_sel)

        if outdated and online:
            b_upd = Gtk.Button(label=f"Update ({len(outdated)})", valign=Gtk.Align.CENTER)
            b_upd.set_sensitive(bool(can_radio and not self._busy))
            b_upd.connect("clicked", lambda _b: (dlg.close(), self._confirm_install_bundle(f"{bundle.name} Updates", outdated)))
            act_box.append(b_upd)

        if unbuilt:
            b_bld = Gtk.Button(label=f"Build ({len(unbuilt)})", valign=Gtk.Align.CENTER)
            b_bld.set_sensitive(not self._busy)
            b_bld.connect("clicked", lambda _b: (dlg.close(), self._build_bundle_missing(bundle.name, unbuilt)))
            act_box.append(b_bld)

        b_exp = Gtk.Button(icon_name="document-save-symbolic", tooltip_text=tr("Export bundle as JSON"))
        b_exp.add_css_class("flat")
        b_exp.connect("clicked", lambda _b: self._export_single_bundle_dialog(bundle, pkgs))
        act_box.append(b_exp)

        act_row.add_suffix(act_box)
        grp_head.add(act_row)
        page.add(grp_head)

        # ── Included Packages Checklist ──
        grp_pkgs = Adw.PreferencesGroup(title=f"Included Packages ({len(pkgs)})")
        for p in pkgs:
            fname = str(p.get("filename", ""))
            is_inst = fname in self._installed_by_name
            is_out = fname in outdated_names
            is_ready = bool(p.get("built_exists"))
            st_lbl = "Update available" if is_out else ("Installed" if is_inst else ("Ready" if is_ready else "Not built"))
            sz_lbl = fmt_size(int(p.get("size", 0))) if is_ready and int(p.get("size", 0)) > 0 else "Source"
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(f"{p['name']} {p.get('version', '')}".strip()),
                subtitle=GLib.markup_escape_text(f"{st_lbl} · {fname} · {sz_lbl}"),
                activatable=True,
            )
            cb = Gtk.CheckButton(active=is_ready, sensitive=is_ready, valign=Gtk.Align.CENTER)
            cb.connect("toggled", _sync_sel_btn)
            checks.append((cb, p))
            row.add_prefix(cb)
            row.add_prefix(
                make_app_icon_widget(
                    str(p["name"]),
                    exec_type=str(p.get("exec_type", "App")),
                    icon_asset=int(p.get("icon_asset", 0) or 0),
                    bitmap=p.get("bitmap"),
                    size=26,
                )
            )
            row.add_suffix(Gtk.Image(icon_name="go-next-symbolic", valign=Gtk.Align.CENTER))
            row.connect("activated", lambda _r, pkg=p: self._open_catalog_inspector(pkg))
            grp_pkgs.add(row)

        _sync_sel_btn()
        page.add(grp_pkgs)
        tv.set_content(page)
        dlg.set_child(tv)
        dlg.present(self.win)

    def _build_bundle_missing(self, title: str, pkgs: list[dict[str, Any]]) -> None:
        if not pkgs or self._busy:
            return
        self._set_busy(True, f"Building {len(pkgs)} package(s) in {title}…", 0.05)

        def _w() -> None:
            built_ok = 0
            failed: list[str] = []
            total = max(1, len(pkgs))
            for i, p in enumerate(pkgs):
                pid = str(p.get("pkg_id", ""))
                if not pid:
                    continue
                GLib.idle_add(self._update_busy_progress, f"Building {p['name']} ({i + 1}/{total})…", (i + 0.5) / float(total))
                ok, _out = build_workspace_package(pid, REPO_ROOT)
                if ok:
                    built_ok += 1
                else:
                    failed.append(str(p.get("name", pid)))

            def _done() -> bool:
                self._set_busy(False)
                self._scan_workspace()
                if failed:
                    self._on_toast(f"Built {built_ok}/{len(pkgs)} · Failed: {', '.join(failed[:3])}")
                else:
                    self._on_toast(f"Built {built_ok} package(s) for {title}")
                return False

            GLib.idle_add(_done)

        threading.Thread(target=_w, daemon=True, name="farad-dock-bundle-build").start()

    def _export_single_bundle_dialog(self, bundle: BundleSpec, pkgs: list[dict[str, Any]]) -> None:
        dlg = Gtk.FileDialog(title=f"Export {bundle.name} Catalog")
        dlg.set_initial_name(f"{bundle.id}.catalog.json")

        def _done(d: Any, res: Any) -> None:
            try:
                dest = d.save_finish(res).get_path()
            except GLib.Error:
                return
            if not dest:
                return
            try:
                doc = export_workspace_catalog(
                    pkgs,
                    name=bundle.name,
                    description=bundle.description,
                    bundles=[bundle],
                )
                Path(dest).write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")
                self._on_toast(f"Exported {bundle.name} ({len(doc['packages'])} pkgs) to {Path(dest).name}")
            except Exception as exc:
                self._on_toast(f"Export failed: {exc}")

        dlg.save(self.win, None, _done)

    def open_bulk_upload_picker(self) -> None:
        """Select multiple local `.pkg` / `.mod` binaries and bulk-upload them to `/apps`."""
        dlg = Gtk.FileDialog(title=tr("Select Packages to Upload (.pkg, .mod)"))
        flt = Gtk.FileFilter()
        flt.set_name("Farad Packages (*.pkg, *.mod)")
        flt.add_pattern("*.pkg")
        flt.add_pattern("*.mod")
        store = Gio.ListStore.new(Gtk.FileFilter)
        store.append(flt)
        dlg.set_filters(store)

        def _done(d: Any, res: Any) -> None:
            try:
                files = d.open_multiple_finish(res)
            except GLib.Error:
                return
            pkgs: list[dict[str, Any]] = []
            for i in range(files.get_n_items()):
                gfile = files.get_item(i)
                fpath = gfile.get_path() if gfile is not None else None
                if not fpath:
                    continue
                try:
                    pkgs.append(inspect_package_path(Path(fpath)))
                except Exception as exc:
                    self._on_toast(f"Skipped {Path(fpath).name}: {exc}")
            if not pkgs:
                return
            if len(pkgs) == 1:
                self.staged = pkgs[0]
                self._present_inspector_dialog(pkgs[0])
            else:
                self._confirm_install_bundle(f"Bulk Upload ({len(pkgs)} files)", pkgs)

        dlg.open_multiple(self.win, None, _done)

    # ------------------------------------------------------------------ Native Adw.Dialog Manage Catalogs
    def _open_sources_dialog(self) -> None:
        if self._sources_dialog is not None:
            try:
                self._sources_dialog.close()
            except Exception:
                pass

        dlg = Adw.Dialog(title=tr("Community Catalogs"), content_width=520, content_height=540)
        self._sources_dialog = dlg

        def _on_closed(_d: Any) -> None:
            self._sources_dialog = None
            self._sources_list_box = None

        dlg.connect("closed", _on_closed)

        tv = Adw.ToolbarView()
        tv.add_top_bar(Adw.HeaderBar())
        page = Adw.PreferencesPage()

        # ── 1. Add Community Catalog ──
        grp_add = Adw.PreferencesGroup(
            title=tr("Add Catalog"),
            description=tr("Add a catalog JSON URL, GitHub repository (owner/repo), or local file"),
        )
        entry_row = Adw.EntryRow(title=tr("Catalog URL or GitHub owner/repo"))
        btn_add = Gtk.Button(label=tr("Add"), valign=Gtk.Align.CENTER)
        btn_add.add_css_class("suggested-action")
        btn_add.connect("clicked", lambda _b: self._add_catalog_source_from_input(entry_row))
        entry_row.connect("entry-activated", lambda _r: self._add_catalog_source_from_input(entry_row))
        entry_row.add_suffix(btn_add)
        grp_add.add(entry_row)

        imp_row = Adw.ActionRow(
            title=tr("Import Local Catalog…"),
            subtitle=tr("Load a community or offline catalog.json from disk"),
            activatable=True,
        )
        imp_row.add_prefix(Gtk.Image(icon_name="document-open-symbolic", pixel_size=20))
        imp_row.add_suffix(Gtk.Image(icon_name="go-next-symbolic", valign=Gtk.Align.CENTER))
        imp_row.connect("activated", lambda _r: self._import_local_catalog_dialog())
        grp_add.add(imp_row)
        page.add(grp_add)

        # ── 2. Subscribed Sources ──
        grp_src = Adw.PreferencesGroup(title=tr("Subscribed Catalogs"))
        btn_sync_all = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Sync all enabled catalogs"))
        btn_sync_all.add_css_class("flat")
        btn_sync_all.connect("clicked", lambda _b: self._refresh_catalogs(force_remote=True))
        grp_src.set_header_suffix(btn_sync_all)

        self._sources_list_box = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self._sources_list_box.add_css_class("boxed-list")
        grp_src.add(self._sources_list_box)
        self._render_sources_list()
        page.add(grp_src)

        # ── 3. Publish / Share ──
        grp_pub = Adw.PreferencesGroup(title=tr("Publish &amp; Share"))
        exp_row = Adw.ActionRow(
            title=tr("Export Workspace Catalog…"),
            subtitle=tr("Save a catalog JSON file for sharing or hosting"),
        )
        btn_exp = Gtk.Button(label=tr("Export…"), valign=Gtk.Align.CENTER)
        btn_exp.connect("clicked", lambda _b: self._export_workspace_catalog_dialog())
        exp_row.add_suffix(btn_exp)
        grp_pub.add(exp_row)
        page.add(grp_pub)

        tv.set_content(page)
        dlg.set_child(tv)
        dlg.present(self.win)

    def _render_sources_list(self) -> None:
        lb = self._sources_list_box
        if lb is None:
            return
        _clear_listbox(lb)

        ws_row = Adw.ActionRow(
            title=tr("Local Workspace"),
            subtitle=GLib.markup_escape_text(f"{len(self._workspace_pkgs)} built-in packages · Built-in"),
        )
        ws_row.add_prefix(Gtk.Image(icon_name="folder-symbolic", pixel_size=20))
        lb.append(ws_row)

        if not self._catalog_sources:
            hint = Adw.ActionRow(
                title=tr("No community catalogs subscribed"),
                subtitle=tr("Add a catalog.json URL or GitHub owner/repo above to browse community apps"),
            )
            hint.set_sensitive(False)
            lb.append(hint)
            return

        for src in self._catalog_sources:
            meta_txt = f"{src.package_count} pkg · {src.kind.upper()} · {_fmt_sync_age(src.last_synced)}"
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(src.name),
                subtitle=GLib.markup_escape_text(meta_txt),
                tooltip_text=src.url,
            )
            icon_n = "folder-remote-symbolic" if src.kind in ("json", "github") else "text-x-generic-symbolic"
            row.add_prefix(Gtk.Image(icon_name=icon_n, pixel_size=20))

            ctrl = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
            sw = Gtk.Switch(active=src.enabled, valign=Gtk.Align.CENTER)
            sw.connect("notify::active", lambda w, _p, sid=src.id: self._toggle_source(sid, w.get_active()))
            ctrl.append(sw)

            b_sync = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Sync catalog now"))
            b_sync.add_css_class("flat")
            b_sync.connect("clicked", lambda _b, s=src: self._sync_sources([s], force=True))
            ctrl.append(b_sync)

            b_rm = Gtk.Button(icon_name="user-trash-symbolic", tooltip_text=tr("Remove catalog"))
            b_rm.add_css_class("flat")
            b_rm.connect("clicked", lambda _b, sid=src.id: self._remove_source(sid))
            ctrl.append(b_rm)

            row.add_suffix(ctrl)
            lb.append(row)

    def _add_catalog_source_from_input(self, entry_row: Adw.EntryRow) -> None:
        raw = entry_row.get_text().strip()
        try:
            kind, norm_url, def_name = classify_catalog_url(raw)
        except ValueError as exc:
            self._on_toast(str(exc))
            return
        if any(s.kind == kind and s.url == norm_url for s in self._catalog_sources):
            self._on_toast("Catalog is already subscribed")
            return
        src = CatalogSource.from_dict({"name": def_name, "url": norm_url, "kind": kind, "enabled": True})
        # Ensure unique id
        existing_ids = {s.id for s in self._catalog_sources}
        base_id = src.id
        n = 2
        while src.id in existing_ids:
            src.id = f"{base_id}-{n}"
            n += 1
        self._catalog_sources.append(src)
        save_catalog_sources(self._catalog_sources)
        entry_row.set_text("")
        self._rebuild_source_dropdown()
        self._render_sources_list()
        self._sync_sources([src], force=True)

    def _import_local_catalog_dialog(self) -> None:
        dlg = Gtk.FileDialog(title=tr("Import Community Catalog (.json)"))
        flt = Gtk.FileFilter()
        flt.set_name("Farad Catalog JSON (*.json)")
        flt.add_pattern("*.json")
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
                kind, norm_url, def_name = classify_catalog_url(fpath)
            except ValueError as exc:
                self._on_toast(str(exc))
                return
            if any(s.kind == kind and s.url == norm_url for s in self._catalog_sources):
                self._on_toast("Catalog is already subscribed")
                return
            src = CatalogSource.from_dict({"name": def_name, "url": norm_url, "kind": kind, "enabled": True})
            self._catalog_sources.append(src)
            save_catalog_sources(self._catalog_sources)
            self._rebuild_source_dropdown()
            self._render_sources_list()
            self._sync_sources([src], force=True)

        dlg.open(self.win, None, _done)

    def _toggle_source(self, source_id: str, enabled: bool) -> None:
        for s in self._catalog_sources:
            if s.id == source_id:
                s.enabled = enabled
                break
        save_catalog_sources(self._catalog_sources)
        self._rebuild_source_dropdown()
        self._refresh_all_ui()

    def _remove_source(self, source_id: str) -> None:
        self._catalog_sources = [s for s in self._catalog_sources if s.id != source_id]
        self._remote_by_source.pop(source_id, None)
        self._remote_bundles_by_source.pop(source_id, None)
        save_catalog_sources(self._catalog_sources)
        self._rebuild_source_dropdown()
        self._render_sources_list()
        self._refresh_all_ui()
        self._on_toast("Removed catalog source")

    def _export_workspace_catalog_dialog(self) -> None:
        dlg = Gtk.FileDialog(title=tr("Export Farad Catalog JSON"))
        dlg.set_initial_name("catalog.json")

        def _done(d: Any, res: Any) -> None:
            try:
                dest = d.save_finish(res).get_path()
            except GLib.Error:
                return
            if not dest:
                return
            try:
                doc = export_workspace_catalog(self._workspace_pkgs)
                Path(dest).write_text(json.dumps(doc, indent=2) + "\n", encoding="utf-8")
                self._on_toast(f"Exported {len(doc['packages'])} packages to {Path(dest).name}")
            except Exception as exc:
                self._on_toast(f"Export failed: {exc}")

        dlg.save(self.win, None, _done)

    # ------------------------------------------------------------------ Native Adw.Dialog Inspector
    def load_package_path(self, fpath: Path) -> None:
        try:
            info = inspect_package_path(fpath)
        except Exception as exc:
            self._on_toast(f"Cannot read package: {exc}")
            return
        self.staged = info
        self._present_inspector_dialog(info)

    def _open_catalog_inspector(self, pkg: dict[str, Any]) -> None:
        if pkg.get("source_kind") != "remote":
            mpath = pkg.get("manifest_path") or pkg.get("path")
            if mpath and Path(mpath).is_file():
                try:
                    fresh = inspect_package_path(Path(mpath))
                    fresh["group"] = pkg.get("group", "")
                    fresh["pkg_id"] = pkg.get("pkg_id", "")
                    fresh["source_kind"] = "workspace"
                    fresh["source_name"] = "Workspace"
                    pkg = fresh
                except Exception:
                    pkg = dict(pkg)
            else:
                pkg = dict(pkg)
        else:
            pkg = dict(pkg)
        self.staged = pkg
        self._present_inspector_dialog(pkg)

    def _open_installed_inspector(self, entry: dict[str, Any]) -> None:
        name = str(entry["name"])
        full = f"/apps/{name}"
        ws = self._workspace_by_fname.get(name)
        meta = entry.get("meta") or inspect_krx_metadata(b"", name)
        info: dict[str, Any] = dict(ws) if ws else {}
        info.setdefault("name", str(meta.get("name") or Path(name).stem.replace("_", " ").replace("-", " ").title()))
        info.setdefault("version", str(meta.get("version") or ""))
        info.setdefault("author", str(meta.get("author") or ""))
        info.setdefault("exec_type", str(meta.get("exec_type") or "App"))
        info.setdefault("icon_asset", int(meta.get("icon_asset", 0) or 0))
        info.setdefault("bitmap", meta.get("bitmap"))
        info.setdefault("cap_list", list(meta.get("cap_list", [])))
        info.setdefault("profile_label", str(meta.get("profile_label") or ""))
        info["filename"] = name
        info["remote_path"] = full
        info["installed_size"] = int(entry.get("size", 0))
        info["protected"] = full in kernfs_mount.PROTECTED_RECOVERY_MODS
        self.staged = info
        self._present_inspector_dialog(info)

    def _present_inspector_dialog(self, pkg: dict[str, Any]) -> None:
        if self._active_dialog is not None:
            try:
                self._active_dialog.close()
            except Exception:
                pass

        fname = str(pkg.get("filename", ""))
        remote_path = str(pkg.get("remote_path") or (f"/apps/{fname}" if fname else ""))
        installed_entry = self._installed_by_name.get(fname)
        is_installed = installed_entry is not None
        is_remote = pkg.get("source_kind") == "remote"
        built_ok = bool(pkg.get("built_exists"))
        local_bin = bool(pkg.get("built_path") and Path(str(pkg.get("built_path"))).is_file())
        protected = bool(pkg.get("protected")) or (remote_path in kernfs_mount.PROTECTED_RECOVERY_MODS)
        has_manifest = (not is_remote) and bool(pkg.get("pkg_id"))
        stem = Path(fname).stem

        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        hard = self.runtime.security.hardened
        ro = self.runtime.security.policy.read_only
        can_radio = online and not hard

        dlg = Adw.Dialog(title=str(pkg.get("name", "Package")), content_width=460, content_height=540)
        self._active_dialog = dlg
        dlg.connect("closed", lambda _d: setattr(self, "_active_dialog", None))

        tv = Adw.ToolbarView()
        tv.add_top_bar(Adw.HeaderBar())
        page = Adw.PreferencesPage()

        # ── Header & Actions ──
        grp_head = Adw.PreferencesGroup()
        ver = str(pkg.get("version", ""))
        title_s = f"{pkg.get('name', 'App')} {ver}".strip()
        state_s = (
            "Protected system module"
            if protected
            else ("Installed on radio" if is_installed else ("Ready to install" if built_ok else "Source manifest"))
        )
        sub_parts = [x for x in (str(pkg.get("author", "")), state_s) if x]
        hrow = Adw.ActionRow(
            title=GLib.markup_escape_text(title_s),
            subtitle=GLib.markup_escape_text(" · ".join(sub_parts)),
        )
        hrow.add_prefix(
            make_app_icon_widget(
                str(pkg.get("name", "App")),
                exec_type=str(pkg.get("exec_type", "App")),
                icon_asset=int(pkg.get("icon_asset", 0) or 0),
                bitmap=pkg.get("bitmap"),
                size=40,
            )
        )
        grp_head.add(hrow)

        act_row = Adw.ActionRow(title=tr("Package Actions"))
        act_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)

        if built_ok or has_manifest:
            if not built_ok and has_manifest:
                prim = Gtk.Button(label="Build & Install" if can_radio else "Build")
                prim.add_css_class("suggested-action")
                prim.set_sensitive(not self._busy)
                prim.connect(
                    "clicked",
                    lambda _b: (dlg.close(), self._build_and_maybe_install(pkg, then_install=can_radio)),
                )
            else:
                prim = Gtk.Button(label="Update" if is_installed else "Install")
                prim.add_css_class("suggested-action")
                prim.set_sensitive(bool(can_radio and built_ok and not self._busy))
                prim.connect("clicked", lambda _b: (dlg.close(), self._install_package(pkg)))
            act_box.append(prim)

        if has_manifest and built_ok:
            b_reb = Gtk.Button(label=tr("Rebuild"), sensitive=not self._busy)
            b_reb.connect("clicked", lambda _b: (dlg.close(), self._build_and_maybe_install(pkg, then_install=False)))
            act_box.append(b_reb)

        if is_installed and online:
            b_dl = Gtk.Button(icon_name="document-save-symbolic", tooltip_text=tr("Download .pkg from radio"))
            b_dl.add_css_class("flat")
            b_dl.connect("clicked", lambda _b: self._download_radio_app(remote_path, fname))
            act_box.append(b_dl)

        if local_bin or (is_installed and online):
            b_hex = Gtk.Button(icon_name="farad-hex-symbolic", tooltip_text=tr("Inspect Package Hex"))
            b_hex.add_css_class("flat")
            if local_bin:
                b_hex.connect("clicked", lambda _b: self._inspect_pkg_hex(pkg))
            else:
                b_hex.connect("clicked", lambda _b: self._inspect_app_hex(remote_path, fname))
            act_box.append(b_hex)

        if is_installed and not protected and online:
            b_rm = Gtk.Button(icon_name="user-trash-symbolic", tooltip_text=tr("Uninstall from radio"))
            b_rm.add_css_class("destructive-action")
            b_rm.set_sensitive(not ro and not self._busy)
            b_rm.connect(
                "clicked",
                lambda _b: (
                    dlg.close(),
                    self._on_confirm(
                        f"Remove {fname}?",
                        f"{remote_path} will be uninstalled from the radio.",
                        "Remove",
                        lambda: self._remove_app(remote_path),
                    ),
                ),
            )
            act_box.append(b_rm)

        act_row.add_suffix(act_box)
        grp_head.add(act_row)
        page.add(grp_head)

        # ── Metadata & Properties ──
        grp_meta = Adw.PreferencesGroup(title=tr("Package Info"))
        if pkg.get("summary"):
            r_sum = Adw.ActionRow(title=tr("Summary"), subtitle=GLib.markup_escape_text(str(pkg["summary"])))
            r_sum.add_css_class("property")
            grp_meta.add(r_sum)

        meta_parts = [str(pkg.get("exec_type", "App"))]
        if pkg.get("profile_label"):
            meta_parts.append(str(pkg["profile_label"]))
        if built_ok and int(pkg.get("size", 0)) > 0:
            meta_parts.append(fmt_size(int(pkg.get("size", 0))))
            if (not is_remote) and ("crc_ok" in pkg):
                meta_parts.append("Verified" if pkg.get("crc_ok") else "Checksum error")
        elif is_installed:
            meta_parts.append(fmt_size(int(pkg.get("installed_size", 0))))

        info_rows: list[tuple[str, str]] = [
            ("Source", str(pkg.get("source_name") or ("Remote Catalog" if is_remote else "Workspace"))),
            ("Format", " · ".join(meta_parts)),
            ("Radio Path", remote_path or "—"),
        ]
        if pkg.get("targets"):
            info_rows.append(("Targets", ", ".join(str(t) for t in pkg["targets"])))
        if pkg.get("tags"):
            info_rows.append(("Tags", ", ".join(str(t) for t in pkg["tags"])))
        if pkg.get("license"):
            info_rows.append(("License", str(pkg["license"])))
        if pkg.get("sha256"):
            sha = str(pkg["sha256"])
            info_rows.append(("SHA-256", f"{sha[:16]}…{sha[-8:]}" if len(sha) > 28 else sha))
        if pkg.get("homepage"):
            info_rows.append(("Homepage", str(pkg["homepage"])))

        for k_lbl, v_lbl in info_rows:
            r = Adw.ActionRow(title=k_lbl, subtitle=GLib.markup_escape_text(v_lbl), subtitle_selectable=True)
            r.add_css_class("property")
            grp_meta.add(r)

        extra_parts = list(pkg.get("lifecycle", [])) + [f"Action: {a}" for a in pkg.get("actions", [])]
        if extra_parts:
            r_ex = Adw.ActionRow(title=tr("Lifecycle &amp; Actions"), subtitle=GLib.markup_escape_text(" · ".join(extra_parts)))
            r_ex.add_css_class("property")
            grp_meta.add(r_ex)
        page.add(grp_meta)

        # ── Permissions & RigWire Controls ──
        grp_perm = Adw.PreferencesGroup(title=tr("Permissions &amp; Controls"))
        cap_list = list(pkg.get("cap_list", []))
        cap_txt = ", ".join(c["label"] for c in cap_list) if cap_list else "None requested"
        r_caps = Adw.ActionRow(title=tr("Capabilities"), subtitle=GLib.markup_escape_text(cap_txt), subtitle_selectable=True)
        r_caps.add_css_class("property")
        if any(c.get("sensitive") for c in cap_list):
            warn = Gtk.Image(icon_name="dialog-warning-symbolic", tooltip_text=tr("Requests sensitive hardware/storage permissions"))
            warn.add_css_class("warning")
            r_caps.add_suffix(warn)
        grp_perm.add(r_caps)

        if is_installed and online:
            cfg_path = f"/pref/app/{stem}.cfg"
            r_cfg = Adw.ActionRow(
                title=tr("App Data"),
                subtitle=GLib.markup_escape_text(f"Reset stored settings at {cfg_path}"),
            )
            b_clr = Gtk.Button(label=tr("Clear Data"), valign=Gtk.Align.CENTER, sensitive=not ro)
            b_clr.connect("clicked", lambda _b: self._clear_app_data(cfg_path))
            r_cfg.add_suffix(b_clr)
            grp_perm.add(r_cfg)

            r_ctrl = Adw.ActionRow(title=tr("Running App"), subtitle=tr("Return to Home or close active app"))
            c_box = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=6, valign=Gtk.Align.CENTER)
            b_hm = Gtk.Button(label=tr("Home"))
            b_hm.connect("clicked", lambda _b: self._rigwire_go_home())
            b_kl = Gtk.Button(label=tr("Force Close"))
            b_kl.connect("clicked", lambda _b: self._rigwire_kill_active())
            c_box.append(b_hm)
            c_box.append(b_kl)
            r_ctrl.add_suffix(c_box)
            grp_perm.add(r_ctrl)

        page.add(grp_perm)
        tv.set_content(page)
        dlg.set_child(tv)
        dlg.present(self.win)

    # ------------------------------------------------------------------ RigWire Actions
    def _rigwire_go_home(self) -> None:
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            return

        def _w() -> None:
            ok = lk.launch_app_id(0)
            GLib.idle_add(self._on_toast, "Returned radio to Home Launcher" if ok else "Home launch failed")

        threading.Thread(target=_w, daemon=True).start()

    def _rigwire_kill_active(self) -> None:
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            return

        def _w() -> None:
            ok = lk.kill_active_app()
            GLib.idle_add(self._on_toast, "Sent force-close to active app" if ok else "Force-close failed")

        threading.Thread(target=_w, daemon=True).start()

    def _clear_app_data(self, cfg_path: str) -> None:
        be = self.runtime.link.fs_backend
        if be is None:
            return

        def _w() -> None:
            try:
                be.remove(cfg_path)
                GLib.idle_add(self._on_toast, f"Cleared {cfg_path}")
            except Exception:
                GLib.idle_add(self._on_toast, f"No saved config at {cfg_path}")

        threading.Thread(target=_w, daemon=True).start()

    def _download_radio_app(self, remote_path: str, fname: str) -> None:
        be = self.runtime.link.fs_backend
        if be is None:
            return
        dlg = Gtk.FileDialog(title=f"Save {fname}")
        dlg.set_initial_name(fname)

        def _done(d: Any, res: Any) -> None:
            try:
                dest = d.save_finish(res).get_path()
            except GLib.Error:
                return
            if not dest:
                return

            def _w() -> None:
                try:
                    data = be.read_bytes(remote_path)
                    Path(dest).write_bytes(data)
                    GLib.idle_add(self._on_toast, f"Saved {Path(dest).name} ({fmt_size(len(data))})")
                except Exception as exc:
                    GLib.idle_add(self._on_toast, f"Download failed: {exc}")

            threading.Thread(target=_w, daemon=True).start()

        dlg.save(self.win, None, _done)

    def _inspect_pkg_hex(self, pkg: dict[str, Any]) -> None:
        bpath = pkg.get("built_path")
        raw = pkg.get("raw_bytes")
        if raw is None and bpath and Path(bpath).is_file():
            try:
                raw = Path(bpath).read_bytes()
            except OSError as exc:
                self._on_toast(f"Read failed: {exc}")
                return
        if raw:
            show_hex_viewer_dialog(self.win, raw, str(pkg.get("filename", "package.pkg")))

    def _inspect_app_hex(self, remote_path: str, name: str) -> None:
        be = self.runtime.link.fs_backend
        if be is None:
            return
        show_remote_hex_viewer_dialog(self.win, be, remote_path, name)

    def _remove_app(self, remote_path: str) -> None:
        be = self.runtime.link.fs_backend
        if be is None:
            return

        def _w() -> None:
            try:
                clean = self.runtime.security.check_delete(remote_path)
                be.remove(clean)
                GLib.idle_add(self._on_toast, f"Removed {clean}")
                GLib.idle_add(self.refresh_apps)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Remove failed: {exc}")

        threading.Thread(target=_w, daemon=True).start()

    def open_sideload_picker(self) -> None:
        dlg = Gtk.FileDialog(title=tr("Select Package File"))

        def _done(d: Any, res: Any) -> None:
            try:
                fpath = d.open_finish(res).get_path()
            except GLib.Error:
                return
            if fpath:
                self.load_package_path(Path(fpath))

        dlg.open(self.win, None, _done)

    def sideload_path(self, fpath: Path) -> None:
        self.load_package_path(fpath)

    def _update_busy_progress(self, text: str, frac: float) -> bool:
        if self._busy and self._on_progress is not None:
            self._on_progress(True, frac, text)
        return False

    def _set_busy(self, busy: bool, text: str = "", frac: float = 0.0) -> None:
        self._busy = busy
        if self._on_progress is not None:
            self._on_progress(busy, frac, text)
        if self._on_tab_loading is not None:
            self._on_tab_loading(busy)
        self._refresh_all_ui()

    def _build_and_maybe_install(self, pkg: dict[str, Any], *, then_install: bool) -> None:
        pkg_id = str(pkg.get("pkg_id", ""))
        if not pkg_id or self._busy:
            return
        self._set_busy(True, f"Building {pkg['name']}…", 0.25)

        def _w() -> None:
            ok, out = build_workspace_package(pkg_id, REPO_ROOT)

            def _done() -> bool:
                self._set_busy(False)
                self._scan_workspace()
                if not ok:
                    first_err = next((ln for ln in reversed(out.splitlines()) if ln.strip()), "Build failed")
                    self._on_toast(f"Build failed: {first_err}")
                    return False
                self._on_toast(f"Built {pkg['name']}")
                if then_install:
                    refreshed = next((x for x in self._workspace_pkgs if x.get("pkg_id") == pkg_id), pkg)
                    self._install_package(refreshed)
                return False

            GLib.idle_add(_done)

        threading.Thread(target=_w, daemon=True).start()

    def _install_package(self, pkg: dict[str, Any]) -> None:
        try:
            self.runtime.security.check_sideload()
        except PermissionError as exc:
            self._on_toast(str(exc))
            return
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire":
            self._on_toast("Connect a radio first")
            return
        is_remote = pkg.get("source_kind") == "remote" and bool(pkg.get("download_url"))
        bpath_str = str(pkg.get("built_path") or pkg.get("path") or "")
        if not is_remote and not (bpath_str and Path(bpath_str).is_file()):
            self._on_toast("Package binary not found — build it first")
            return
        if self._busy:
            return

        init_msg = f"Downloading {pkg['name']}…" if is_remote else f"Installing {pkg['name']}…"
        self._set_busy(True, init_msg, 0.15)

        def _w() -> None:
            try:
                if is_remote:
                    bpath = download_catalog_package(
                        pkg,
                        progress_cb=lambda f: GLib.idle_add(
                            self._update_busy_progress, f"Downloading {pkg['name']}…", 0.1 + 0.5 * f
                        ),
                    )
                    GLib.idle_add(self._update_busy_progress, f"Installing {pkg['name']}…", 0.7)
                else:
                    bpath = Path(bpath_str)
                if not lk.client:
                    raise RuntimeError("No active RigWire client")
                info = lk.sideload(
                    bpath,
                    verify=True,
                    force=True,
                    notify_progress=True,
                    progress_cb=lambda s, tot, spd: GLib.idle_add(
                        self._update_busy_progress,
                        f"Installing {pkg['name']} · {int(round(100 * s / max(1, tot)))}% · {spd:.1f} KB/s",
                        0.2 + 0.8 * (s / float(max(1, tot))),
                    ),
                )
                msg = f"Installed {pkg['name']} -> {info['remote_path']}"
                GLib.idle_add(self._on_toast, msg)
                GLib.idle_add(lambda: (self.runtime.events.emit("apps.changed", {"path": str(bpath)}, source="apps"), False)[1])
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Install failed: {exc}")
            finally:
                GLib.idle_add(lambda: (self._set_busy(False), self.refresh_apps(), False)[2])

        threading.Thread(target=_w, daemon=True).start()

    def _confirm_update_all(self) -> None:
        pkgs = self._outdated_packages()
        if not pkgs:
            return
        names = ", ".join(p["name"] for p in pkgs)
        self._on_confirm(
            f"Update {len(pkgs)} App(s)?",
            f"Push updated binaries to /apps:\n{names}",
            "Update All",
            lambda: self._install_bundle("Updates", pkgs),
        )

    def _confirm_install_bundle(self, title: str, pkgs: list[dict[str, Any]]) -> None:
        names = ", ".join(p["name"] for p in pkgs)
        self._on_confirm(
            f"Sync {title}?",
            f"Install or update {len(pkgs)} package(s) in /apps:\n{names}",
            "Sync All",
            lambda: self._install_bundle(title, pkgs),
        )

    def _install_bundle(self, title: str, pkgs: list[dict[str, Any]]) -> None:
        try:
            self.runtime.security.check_sideload()
        except PermissionError as exc:
            self._on_toast(str(exc))
            return
        lk = self.runtime.link
        if not lk.connected or lk.link_mode != "rigwire" or self._busy:
            return

        self._set_busy(True, f"Syncing {title}…", 0.05)

        def _w() -> None:
            installed = 0
            total = max(1, len(pkgs))
            # Hold _transfer_active for the ENTIRE multi-app bundle so Dock's background
            # screencap/telemetry poll loop never contends with the radio between apps while
            # Home / daemons reload.
            lk._transfer_active = True
            try:
                for i, pkg in enumerate(pkgs):
                    is_remote = pkg.get("source_kind") == "remote" and bool(pkg.get("download_url"))
                    if is_remote:
                        GLib.idle_add(self._update_busy_progress, f"Downloading {pkg['name']} ({i + 1}/{total})…", (i + 0.25) / float(total))
                        bpath = download_catalog_package(pkg)
                    else:
                        bpath = Path(str(pkg.get("built_path") or ""))
                        if not bpath.is_file():
                            continue
                    frac = (i + 0.6) / float(total)
                    GLib.idle_add(self._update_busy_progress, f"Installing {pkg['name']} ({i + 1}/{total})…", frac)
                    if not lk.client:
                        raise RuntimeError("No active RigWire client")
                    lk.sideload(
                        bpath,
                        verify=True,
                        force=True,
                        notify_progress=True,
                        chime_on_done=(i == total - 1),
                        progress_cb=lambda s, tot, spd, idx=i, nm=pkg["name"]: GLib.idle_add(
                            self._update_busy_progress,
                            f"Syncing {nm} ({idx + 1}/{total}) · {spd:.1f} KB/s",
                            (idx + s / float(max(1, tot))) / float(total),
                        ),
                    )
                    installed += 1
                GLib.idle_add(self._on_toast, f"Synced {installed}/{len(pkgs)} packages ({title})")
                GLib.idle_add(lambda: (self.runtime.events.emit("apps.changed", {"bundle": title}, source="apps"), False)[1])
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Sync failed after {installed}: {exc}")
            finally:
                lk._transfer_active = False
                GLib.idle_add(lambda: (self._set_busy(False), self.refresh_apps(), False)[2])

        threading.Thread(target=_w, daemon=True).start()
