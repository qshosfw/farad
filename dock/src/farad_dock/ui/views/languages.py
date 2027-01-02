"""Languages View: clean GNOME HIG language pack & companion font manager for Farad radios."""

from __future__ import annotations

import tempfile
import threading
from pathlib import Path
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, GLib, Gtk  # noqa: E402

from ...device.lang_packs import (
    FONT_ASSETS_DIR,
    REMOTE_FONT_DIR,
    REMOTE_LANG_DIR,
    compile_toml_to_lng,
    discover_local_fonts,
    discover_local_lang_catalogs,
    required_fonts_for_hint,
)
from ...device.radio_config import SYS_DOMAIN_IDX, patch_system_lang, read_system_lang_path
from ..runtime import DockRuntime
from ..widgets.util import fmt_size
from ...core.i18n import tr


class LanguagesView:
    """Clean GNOME Settings-style manager for on-device languages and companion bitmap fonts."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        *,
        on_toast: Callable[..., None],
        on_edit_file: Callable[[Path], None] | None = None,
        on_progress: Callable[[bool, float, str], None] | None = None,
    ) -> None:
        self.win = win
        self.runtime = runtime
        self._on_toast = on_toast
        self._on_edit_file = on_edit_file
        self._on_progress = on_progress
        self._installed_langs: dict[str, int] = {}
        self._installed_fonts: dict[str, int] = {}
        self._active_lang_path: str = ""
        self._local_langs: list[dict[str, Any]] = []
        self._local_fonts: list[dict[str, Any]] = []
        self._lang_rows: list[Gtk.Widget] = []
        self._font_rows: list[Gtk.Widget] = []
        self._query: str = ""
        self._busy: bool = False
        self._dirty = True

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self._on_mapped())
        runtime.events.subscribe("link.connected", lambda _e: self._on_link_change(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self._on_link_change(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self._sync_ui(), main_thread=True)
        self._reload_local()

    def _build(self) -> Adw.PreferencesPage:
        page = Adw.PreferencesPage()

        # ── 1. Active Radio Language ──
        grp_active = Adw.PreferencesGroup(title=tr("Radio Language"))
        ref_btn = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Refresh from radio"))
        ref_btn.add_css_class("flat")
        ref_btn.connect("clicked", lambda _b: self.refresh())
        grp_active.set_header_suffix(ref_btn)

        self.active_row = Adw.ActionRow(
            title="English",
            subtitle=tr("Built-in default language"),
        )
        self.active_row.add_prefix(Gtk.Image(icon_name="preferences-desktop-locale-symbolic", pixel_size=24))
        self.en_btn = Gtk.Button(label=tr("Use English"), valign=Gtk.Align.CENTER, visible=False)
        self.en_btn.connect("clicked", lambda _b: self._activate_english())
        self.active_row.add_suffix(self.en_btn)
        grp_active.add(self.active_row)
        page.add(grp_active)

        # ── 2. Available Languages ──
        self.langs_grp = Adw.PreferencesGroup(
            title=tr("Available Languages"),
            description=tr("Select a language to install its strings and required fonts onto the radio."),
        )
        self.search_entry = Gtk.SearchEntry(placeholder_text=tr("Filter languages…"), margin_bottom=8)
        self.search_entry.connect("search-changed", self._on_search_changed)
        self.langs_grp.add(self.search_entry)
        page.add(self.langs_grp)

        # ── 3. Companion Bitmap Fonts (collapsed by default — auto-installed with languages) ──
        grp_fonts_wrap = Adw.PreferencesGroup()
        self.fonts_exp = Adw.ExpanderRow(
            title=tr("Bitmap Fonts"),
            subtitle=tr("Installed automatically when needed by a language"),
        )
        self.fonts_exp.add_prefix(Gtk.Image(icon_name="font-x-generic-symbolic"))
        grp_fonts_wrap.add(self.fonts_exp)
        page.add(grp_fonts_wrap)

        return page

    def _on_search_changed(self, entry: Gtk.SearchEntry) -> None:
        self._query = entry.get_text().strip().lower()
        self._sync_ui()

    def _on_mapped(self) -> None:
        if self._dirty:
            self.refresh()

    def _on_link_change(self) -> None:
        self._dirty = True
        if self.widget.get_mapped():
            self.refresh()
        else:
            self._sync_ui()

    def _reload_local(self) -> None:
        self._local_langs = discover_local_lang_catalogs()
        self._local_fonts = discover_local_fonts()
        self._sync_ui()

    def refresh(self) -> None:
        self._dirty = False
        self._local_langs = discover_local_lang_catalogs()
        self._local_fonts = discover_local_fonts()
        lk = self.runtime.link
        if not (lk.connected and lk.link_mode == "rigwire" and lk.fs_backend is not None):
            self._installed_langs.clear()
            self._installed_fonts.clear()
            self._active_lang_path = ""
            self._sync_ui()
            return

        be = lk.fs_backend

        def _worker() -> None:
            langs: dict[str, int] = {}
            fonts: dict[str, int] = {}
            active_path = ""
            for target_dir, dest in ((REMOTE_LANG_DIR, langs), (REMOTE_FONT_DIR, fonts)):
                try:
                    for e in be.ls(target_dir):
                        if not e.get("is_dir"):
                            dest[str(e["name"])] = int(e.get("size", 0))
                except Exception:
                    pass
            try:
                active_path = read_system_lang_path(lk.get_config_domain(SYS_DOMAIN_IDX))
            except Exception:
                pass

            def _apply() -> bool:
                self._installed_langs = langs
                self._installed_fonts = fonts
                self._active_lang_path = active_path
                self._sync_ui()
                return False

            GLib.idle_add(_apply)

        threading.Thread(target=_worker, daemon=True, name="farad-dock-lang-scan").start()

    def _friendly_active_name(self) -> str:
        if not self._active_lang_path:
            return "English"
        stem = Path(self._active_lang_path).stem
        for info in self._local_langs:
            if info["code"] == stem:
                return f"{info['name']} ({stem})"
        return stem

    def _sync_ui(self) -> None:
        lk = self.runtime.link
        online = lk.connected and lk.link_mode == "rigwire"
        writable = online and not self.runtime.security.policy.read_only and not self._busy

        if not online:
            self.active_row.set_title("No Radio Connected")
            self.active_row.set_subtitle(f"{len(self._local_langs)} language packs ready to install")
            self.en_btn.set_visible(False)
        elif self._active_lang_path:
            self.active_row.set_title(GLib.markup_escape_text(self._friendly_active_name()))
            self.active_row.set_subtitle(
                f"{len(self._installed_langs)} installed · {len(self._installed_fonts)} font(s) on radio"
            )
            self.en_btn.set_visible(True)
            self.en_btn.set_sensitive(writable)
        else:
            self.active_row.set_title("English")
            self.active_row.set_subtitle(
                f"Built-in default · {len(self._installed_langs)} additional pack(s) on radio"
            )
            self.en_btn.set_visible(False)

        for r in self._lang_rows:
            self.langs_grp.remove(r)
        self._lang_rows.clear()

        for info in self._local_langs:
            code = info["code"]
            if self._query:
                hay = f"{info['name']} {info['ascii']} {code}".lower()
                if self._query not in hay:
                    continue
            lng_name = f"{code}.lng"
            remote_path = f"{REMOTE_LANG_DIR}/{lng_name}"
            inst_sz = self._installed_langs.get(lng_name)
            is_active = online and self._active_lang_path == remote_path

            sub_parts = [info["ascii"], f"{info['string_count']} strings"]
            if is_active:
                sub_parts.append("Active")
            elif inst_sz is not None:
                sub_parts.append("Installed")

            row = Adw.ActionRow(
                title=GLib.markup_escape_text(f"{info['name']} ({code})"),
                subtitle=GLib.markup_escape_text(" · ".join(sub_parts)),
            )
            if is_active:
                chk = Gtk.Image.new_from_icon_name("object-select-symbolic")
                chk.add_css_class("accent")
                row.add_prefix(chk)

            if self._on_edit_file is not None:
                edit_b = Gtk.Button(icon_name="document-edit-symbolic", valign=Gtk.Align.CENTER, tooltip_text=tr("Edit translation source"))
                edit_b.add_css_class("flat")
                edit_b.connect("clicked", lambda _b, p=info["path"]: self._on_edit_file(p))
                row.add_suffix(edit_b)

            act_b = Gtk.Button(
                label="Reapply" if is_active else ("Activate" if inst_sz is not None else "Install"),
                valign=Gtk.Align.CENTER,
                sensitive=writable,
            )
            if not is_active and writable:
                act_b.add_css_class("suggested-action")
            act_b.connect("clicked", lambda _b, item=info: self._install_and_activate_lang(item))
            row.add_suffix(act_b)

            if inst_sz is not None and writable:
                rm_b = Gtk.Button(icon_name="user-trash-symbolic", valign=Gtk.Align.CENTER, tooltip_text=tr("Remove language pack"))
                rm_b.add_css_class("flat")
                rm_b.connect("clicked", lambda _b, rp=remote_path: self._remove_remote(rp))
                row.add_suffix(rm_b)

            self.langs_grp.add(row)
            self._lang_rows.append(row)

        for r in self._font_rows:
            self.fonts_exp.remove(r)
        self._font_rows.clear()

        inst_font_cnt = sum(1 for f in self._local_fonts if f["name"] in self._installed_fonts)
        self.fonts_exp.set_subtitle(
            f"{inst_font_cnt} of {len(self._local_fonts)} installed · Auto-installed with languages"
        )
        for finfo in self._local_fonts:
            fname = finfo["name"]
            inst_sz = self._installed_fonts.get(fname)
            sub = f"{fmt_size(finfo['size'])}" + (" · Installed" if inst_sz is not None else " · Available")
            row = Adw.ActionRow(title=GLib.markup_escape_text(fname), subtitle=GLib.markup_escape_text(sub))
            btn = Gtk.Button(label="Update" if inst_sz is not None else "Install", valign=Gtk.Align.CENTER, sensitive=writable)
            btn.connect("clicked", lambda _b, item=finfo: self._install_font(item))
            row.add_suffix(btn)
            self.fonts_exp.add_row(row)
            self._font_rows.append(row)

    def _set_busy(self, busy: bool, frac: float = 0.0, text: str = "") -> None:
        self._busy = busy
        if self._on_progress is not None:
            self._on_progress(busy, frac, text)
        self._sync_ui()

    def _install_and_activate_lang(self, item: dict[str, Any]) -> None:
        lk = self.runtime.link
        if not (lk.connected and lk.fs_backend is not None) or self._busy:
            return
        code = item["code"]
        toml_path: Path = item["path"]
        fonts: tuple[str, ...] = item["fonts"]
        remote_path = f"{REMOTE_LANG_DIR}/{code}.lng"
        self._set_busy(True, 0.2, f"Installing {item['name']}…")

        def _worker() -> None:
            try:
                with tempfile.TemporaryDirectory() as td:
                    out_lng = Path(td) / f"{code}.lng"
                    compile_toml_to_lng(toml_path, out_lng, no_bpe=True)
                    data = out_lng.read_bytes()
                for d in ("/user", REMOTE_LANG_DIR, REMOTE_FONT_DIR):
                    try:
                        lk.fs_backend.mkdir(d)
                    except Exception:
                        pass
                if self._on_progress is not None:
                    GLib.idle_add(self._on_progress, True, 0.55, f"Uploading {item['name']}…")
                lk.push_curated(remote_path, data, kind="lang", label=f"{code}.lng")
                for fnt in fonts:
                    if fnt not in self._installed_fonts:
                        local_fnt = FONT_ASSETS_DIR / fnt
                        if local_fnt.is_file():
                            if self._on_progress is not None:
                                GLib.idle_add(self._on_progress, True, 0.8, f"Installing font {fnt}…")
                            lk.push_curated(f"{REMOTE_FONT_DIR}/{fnt}", local_fnt.read_bytes(), kind="font", label=fnt)
                patched = patch_system_lang(lk.get_config_domain(SYS_DOMAIN_IDX), active=True, lang_path=remote_path)
                lk.set_config_domain(SYS_DOMAIN_IDX, patched)
                GLib.idle_add(self._on_toast, f"Switched radio language to {item['name']}")
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Language install failed: {exc}")
            finally:
                GLib.idle_add(lambda: (self._set_busy(False), self.refresh(), False)[2])

        threading.Thread(target=_worker, daemon=True, name="farad-dock-lang-install").start()

    def _install_font(self, item: dict[str, Any]) -> None:
        lk = self.runtime.link
        if not (lk.connected and lk.fs_backend is not None) or self._busy:
            return
        fname = item["name"]
        path: Path = item["path"]
        self._set_busy(True, 0.3, f"Installing {fname}…")

        def _worker() -> None:
            try:
                for d in ("/user", REMOTE_FONT_DIR):
                    try:
                        lk.fs_backend.mkdir(d)
                    except Exception:
                        pass
                data = path.read_bytes()
                lk.push_curated(f"{REMOTE_FONT_DIR}/{fname}", data, kind="font", label=fname)
                GLib.idle_add(self._on_toast, f"Installed {fname}")
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Font upload failed: {exc}")
            finally:
                GLib.idle_add(lambda: (self._set_busy(False), self.refresh(), False)[2])

        threading.Thread(target=_worker, daemon=True, name="farad-dock-font-install").start()

    def _remove_remote(self, remote_path: str) -> None:
        lk = self.runtime.link
        if not (lk.connected and lk.fs_backend is not None):
            return

        def _worker() -> None:
            try:
                lk.fs_backend.remove(remote_path)
                GLib.idle_add(self._on_toast, f"Removed {Path(remote_path).name}")
                GLib.idle_add(self.refresh)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Remove failed: {exc}")

        threading.Thread(target=_worker, daemon=True, name="farad-dock-lang-rm").start()

    def _activate_english(self) -> None:
        lk = self.runtime.link
        if not (lk.connected and lk.fs_backend is not None):
            return

        def _worker() -> None:
            try:
                patched = patch_system_lang(lk.get_config_domain(SYS_DOMAIN_IDX), active=False)
                lk.set_config_domain(SYS_DOMAIN_IDX, patched)
                GLib.idle_add(self._on_toast, "Switched radio language to English")
                GLib.idle_add(self.refresh)
            except Exception as exc:
                GLib.idle_add(self._on_toast, f"Switch to English failed: {exc}")

        threading.Thread(target=_worker, daemon=True, name="farad-dock-lang-en").start()


__all__ = [
    "LanguagesView",
    "compile_toml_to_lng",
    "discover_local_fonts",
    "discover_local_lang_catalogs",
    "required_fonts_for_hint",
]
