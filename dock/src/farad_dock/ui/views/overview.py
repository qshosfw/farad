"""Home View (pinned tab): connection screen, tool tab launcher, device health, identity & security."""

from __future__ import annotations

import time
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, GLib, Gtk  # noqa: E402

from ...core.i18n import tr
from ...device.hardware import discover_swd_probes
from ...device.link import REBOOT_BOOTLOADER, REBOOT_FIRMWARE, REBOOT_RECOVERY
from ...render.handset.catalog import radio_model
from ...system.icons import make_radio_image
from ..runtime import DockRuntime
from ..widgets.util import battery_icon_name, clear_container, fmt_duration, set_pill, wrap_actions


class OverviewView:
    """Pinned Home tab: device status, tool tab launcher, identity, security & power."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        *,
        on_toast: Callable[[str], None],
        on_open_tab: Callable[[str], None],
        on_confirm_reboot: Callable[[int], None],
        on_open_setup: Callable[[Any], None] | None = None,
        on_open_updates: Callable[[], None] | None = None,
    ) -> None:
        self.win = win
        self.runtime = runtime
        self._on_toast = on_toast
        self._on_open_tab = on_open_tab
        self._on_confirm_reboot = on_confirm_reboot
        self._on_open_setup = on_open_setup
        self._on_open_updates = on_open_updates
        self._pending_probe: Any = None
        self._updates_count: int = 0
        self._apps_update_badge: Gtk.Label | None = None
        self._updating = False

        self.widget = self._build()

        runtime.events.subscribe("ports.changed", lambda _e: self.rebuild_port_list(), main_thread=True)
        runtime.events.subscribe("emulators.changed", lambda _e: self.rebuild_port_list(), main_thread=True)
        runtime.events.subscribe("link.connecting", self._on_connecting, main_thread=True)
        runtime.events.subscribe("link.error", lambda _e: self._reset_emu_button(), main_thread=True)
        runtime.events.subscribe("link.connected", lambda _e: self.refresh(), main_thread=True)
        runtime.events.subscribe("link.disconnected", lambda _e: self.refresh(), main_thread=True)
        runtime.events.subscribe("link.telemetry", lambda _e: self.refresh_telemetry(), main_thread=True)
        runtime.events.subscribe("security.changed", lambda _e: self.refresh_security(), main_thread=True)

        self.rebuild_port_list()
        self.rebuild_tools()
        self.refresh()

    def _build(self) -> Gtk.Box:
        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        self.setup_banner = Adw.Banner(
            title=tr("New radio detected — ready to set up Farad OS"),
            button_label=tr("Set Up Radio…"),
            revealed=False,
        )
        self.setup_banner.connect(
            "button-clicked",
            lambda _b: self._on_open_setup(self._pending_probe) if self._on_open_setup else None,
        )
        root.append(self.setup_banner)

        self.updates_banner = Adw.Banner(
            title="",
            button_label=tr("Review Updates"),
            revealed=False,
        )
        self.updates_banner.connect(
            "button-clicked",
            lambda _b: self._on_open_updates() if self._on_open_updates else self._on_open_tab("apps"),
        )
        root.append(self.updates_banner)

        self.stack = Gtk.Stack(
            vexpand=True,
            transition_type=Gtk.StackTransitionType.CROSSFADE,
            transition_duration=180,
        )
        root.append(self.stack)

        # --- Offline Connect Screen ---
        offline = Adw.StatusPage(
            icon_name="org.farad.Dock",
            title=tr("Connect a Radio"),
            description=tr("Plug in via USB-C or start the hardware emulator."),
        )
        offline.add_css_class("compact")
        off_box = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=14)
        self.usb_list = Gtk.ListBox(selection_mode=Gtk.SelectionMode.NONE)
        self.usb_list.add_css_class("boxed-list")
        off_box.append(self.usb_list)

        btns = wrap_actions(align=0.5)
        btns.set_halign(Gtk.Align.CENTER)
        self.emu_btn = Gtk.Button(label=tr("Hardware Emulator"))
        self.emu_btn.add_css_class("pill")
        self.emu_btn.add_css_class("suggested-action")
        self.emu_btn.set_tooltip_text("Attach to or auto-start the in-house hardware emulator (tcp://127.0.0.1:4446)")
        self.emu_btn.connect(
            "clicked",
            lambda _b: self.runtime.connect_or_start_emulator_async(
                on_status=lambda m: GLib.idle_add(self._on_toast, m),
            ),
        )
        setup_b = Gtk.Button(label=tr("Set Up New Radio…"))
        setup_b.add_css_class("pill")
        setup_b.set_tooltip_text("Guided step-by-step setup for a brand-new or factory radio")
        setup_b.connect("clicked", lambda _b: self._on_open_setup(None) if self._on_open_setup else None)
        hw_b = Gtk.Button(label=tr("Hardware & SWD"))
        hw_b.add_css_class("pill")
        hw_b.set_tooltip_text("SWD probe, USB power & raw serial control (works offline)")
        hw_b.connect("clicked", lambda _b: self._on_open_tab("hardware"))
        btns.append(self.emu_btn)
        btns.append(setup_b)
        btns.append(hw_b)
        off_box.append(btns)
        offline.set_child(Adw.Clamp(maximum_size=420, child=off_box))
        self.stack.add_named(offline, "offline")

        # --- Online Home Dashboard ---
        page = Adw.PreferencesPage()

        # Compact Device Hero + 4-Tile Metrics
        hero = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=10)
        hero.add_css_class("card")
        hero.add_css_class("device-hero")

        head = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=10)
        self.hero_radio_img = make_radio_image(32, color=True)
        self.hero_emu_emblem = Gtk.Box(valign=Gtk.Align.CENTER, halign=Gtk.Align.CENTER, visible=False)
        self.hero_emu_emblem.add_css_class("hero-emu-emblem")
        self.hero_emu_emblem.append(Gtk.Image(icon_name="computer-symbolic", pixel_size=20))
        head.append(self.hero_radio_img)
        head.append(self.hero_emu_emblem)
        names = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=1, hexpand=True, valign=Gtk.Align.CENTER)
        self.dev_title = Gtk.Label(label=tr("Radio"), xalign=0, ellipsize=3)
        self.dev_title.add_css_class("heading")
        self.dev_sub = Gtk.Label(label="", xalign=0, ellipsize=3)
        self.dev_sub.add_css_class("dim-label")
        self.dev_sub.add_css_class("caption")
        names.append(self.dev_title)
        names.append(self.dev_sub)
        head.append(names)

        self.state_pill = Gtk.Label(label="RigWire", valign=Gtk.Align.CENTER)
        self.state_pill.add_css_class("status-pill")
        head.append(self.state_pill)

        disc = Gtk.Button(icon_name="media-eject-symbolic", valign=Gtk.Align.CENTER, tooltip_text=tr("Disconnect"))
        disc.add_css_class("flat")
        disc.add_css_class("circular")
        disc.connect("clicked", lambda _b: self.runtime.link.disconnect())
        head.append(disc)
        hero.append(head)

        tiles = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=8, homogeneous=True)
        self._tiles: dict[str, tuple[Any, Any]] = {}
        for key, title, icon_name in (
            ("battery", "Battery", "battery-good-symbolic"),
            ("link", "Link", "network-transmit-receive-symbolic"),
            ("uptime", "Uptime", "preferences-system-time-symbolic"),
        ):
            tile = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=2)
            tile.add_css_class("stat-tile")
            cap = Gtk.Box(orientation=Gtk.Orientation.HORIZONTAL, spacing=5)
            ti = Gtk.Image(icon_name=icon_name)
            ti.add_css_class("dim-label")
            cap.append(ti)
            tl = Gtk.Label(label=title, xalign=0)
            tl.add_css_class("caption")
            tl.add_css_class("dim-label")
            cap.append(tl)
            tile.append(cap)
            val = Gtk.Label(label="—", xalign=0, ellipsize=3)
            val.add_css_class("stat-value")
            sub = Gtk.Label(label="", xalign=0, ellipsize=3)
            sub.add_css_class("caption")
            sub.add_css_class("dim-label")
            tile.append(val)
            tile.append(sub)
            if key == "battery":
                self.batt_icon = ti
                self.batt_bar = Gtk.LevelBar(min_value=0.0, max_value=100.0, margin_top=3)
                self.batt_bar.add_css_class("stat-bar")
                self.batt_bar.add_offset_value("low", 20.0)
                self.batt_bar.add_offset_value("high", 50.0)
                self.batt_bar.add_offset_value("full", 85.0)
                tile.append(self.batt_bar)
            tiles.append(tile)
            self._tiles[key] = (val, sub)
        self.dev_tiles = tiles
        hero.append(tiles)
        hero_grp = Adw.PreferencesGroup()
        hero_grp.add(hero)
        page.add(hero_grp)

        # Bootloader contextual group
        self.bl_group = Adw.PreferencesGroup(title=tr("Bootloader Mode"), visible=False)
        self.bl_ver_row = Adw.ActionRow(title=tr("Bootloader Version"), subtitle="—")
        self.bl_ver_row.add_css_class("property")
        self.bl_group.add(self.bl_ver_row)
        bl_flash = Adw.ButtonRow(title=tr("Open Firmware Flasher"), start_icon_name="application-x-firmware-symbolic")
        bl_flash.add_css_class("suggested-action")
        bl_flash.connect("activated", lambda _r: self._on_open_tab("firmware"))
        self.bl_group.add(bl_flash)
        bl_setup = Adw.ButtonRow(title=tr("Guided Radio Setup…"), start_icon_name="starred-symbolic")
        bl_setup.connect("activated", lambda _r: self._on_open_setup(self._pending_probe) if self._on_open_setup else None)
        self.bl_group.add(bl_setup)
        self.bl_hint_row = Adw.ActionRow(title=tr("Exit Bootloader"), subtitle=tr("Power the radio off and on to boot back into firmware."))
        self.bl_group.add(self.bl_hint_row)
        page.add(self.bl_group)

        # Grouped workflow sections on Home (Radio, Software & Files, Maintenance, Utilities)
        self._page_online = page
        self._tool_groups: list[Adw.PreferencesGroup] = []
        self._tools_anchor = Adw.PreferencesGroup(title=tr("Radio"))
        page.add(self._tools_anchor)
        self._tools_more_grp = Adw.PreferencesGroup()
        self._tools_more_exp = Adw.ExpanderRow(
            title=tr("More Tools"),
            subtitle=tr("Maintenance, developer utilities, and integrations"),
        )
        self._tools_more_exp.add_prefix(Gtk.Image(icon_name="view-more-symbolic"))
        self._tools_more_rows: list[Gtk.Widget] = []
        self._tools_more_grp.add(self._tools_more_exp)
        page.add(self._tools_more_grp)
        self._tool_rows: list[Gtk.Widget] = []

        # Collapsible Device Identity (reduces visual clutter on Home)
        self.info_group = Adw.PreferencesGroup()
        self.info_exp = Adw.ExpanderRow(title=tr("Device Identity"), subtitle=tr("Serial, MAC &amp; calibration"))
        self._info_rows: dict[str, Adw.ActionRow] = {}
        for key, title in (
            ("serial", "Serial"),
            ("mac", "MAC"),
            ("calib", "Calibration"),
            ("proto", "Protocol &amp; Clock"),
        ):
            r = Adw.ActionRow(title=title, subtitle="—", subtitle_selectable=True)
            r.add_css_class("property")
            self.info_exp.add_row(r)
            self._info_rows[key] = r
        self.calib_icon = Gtk.Image(icon_name="object-select-symbolic", valign=Gtk.Align.CENTER, visible=False)
        self._info_rows["calib"].add_suffix(self.calib_icon)
        self.info_group.add(self.info_exp)
        page.add(self.info_group)

        # Safety & Power
        self.sec_group = Adw.PreferencesGroup(title=tr("Safety &amp; Power"))
        self.sw_safe = Adw.SwitchRow(
            title=tr("Safe Mode"),
            subtitle=tr("Lock files read-only; block TX, flashing &amp; bootloader"),
            active=self.runtime.security.hardened,
        )
        self.sw_safe.connect("notify::active", lambda w, _p: None if self._updating else self._toggle_hardened(w.get_active()))
        self.sec_group.add(self.sw_safe)

        self.sw_tx = Adw.SwitchRow(title=tr("Allow USB TX"), subtitle=tr("Unlock PTT over USB"))
        self.sw_tx.connect("notify::active", lambda w, _p: None if self._updating else self._toggle_tx(w.get_active()))
        self.sec_group.add(self.sw_tx)

        self.policy_exp = Adw.ExpanderRow(title=tr("Storage Policy"), subtitle=tr("Read &amp; write"))
        self._policy_rows: dict[str, Adw.SwitchRow] = {}
        for attr, title, sub in (
            ("read_only", "Read-Only", "Block writes and deletes"),
            ("validate_formats", "Validate Formats", "Verify tables and app binaries"),
            ("allow_sys_write", "Allow /sys Writes", "Unlock factory calibration"),
            ("allow_system_mod_delete", "Allow Recovery Removal", "Unlock system modules"),
        ):
            r = Adw.SwitchRow(title=title, subtitle=sub, active=getattr(self.runtime.security.policy, attr))
            if attr.startswith("allow_"):
                r.add_css_class("warning-row")
            r.connect("notify::active", lambda w, _p, a=attr: None if self._updating else self._set_policy(a, w.get_active()))
            self.policy_exp.add_row(r)
            self._policy_rows[attr] = r
        self.sec_group.add(self.policy_exp)

        self.power_row = Adw.ActionRow(title=tr("Power"))
        seg = wrap_actions()
        self._reboot_btns: dict[int, Gtk.Button] = {}
        for mode, label in (
            (REBOOT_FIRMWARE, "Restart"),
            (REBOOT_RECOVERY, "Recovery"),
            (REBOOT_BOOTLOADER, "Bootloader"),
        ):
            b = Gtk.Button(label=label)
            b.connect("clicked", lambda _b, m=mode: self._on_confirm_reboot(m))
            seg.append(b)
            self._reboot_btns[mode] = b
        self.power_row.add_suffix(seg)
        self.sec_group.add(self.power_row)
        page.add(self.sec_group)

        self.stack.add_named(page, "online")
        return root

    def show_setup_prompt(self, title: str, probe: Any = None) -> None:
        self._pending_probe = probe
        self.setup_banner.set_title(title)
        self.setup_banner.set_revealed(True)

    def hide_setup_prompt(self) -> None:
        self._pending_probe = None
        self.setup_banner.set_revealed(False)

    def set_updates_badge(self, count: int) -> None:
        self._updates_count = max(0, int(count))
        if self._apps_update_badge is not None:
            self._apps_update_badge.set_visible(self._updates_count > 0)
            self._apps_update_badge.set_text(f"{self._updates_count} update{'s' if self._updates_count != 1 else ''}")
        if self._updates_count > 0 and self.runtime.link.connected:
            self.updates_banner.set_title(
                f"{self._updates_count} app update{'s' if self._updates_count != 1 else ''} ready for your radio"
            )
            self.updates_banner.set_revealed(True)
        else:
            self.updates_banner.set_revealed(False)

    def rebuild_tools(self) -> None:
        for row in self._tool_rows:
            self._tools_anchor.remove(row)
        self._tool_rows.clear()
        for row in self._tools_more_rows:
            self._tools_more_exp.remove(row)
        self._tools_more_rows.clear()
        self._apps_update_badge = None

        primary_ids = {"radio", "plugin:table-inspector:memories", "radio-settings", "apps", "files", "firmware", "backups"}
        for spec in self.runtime.pages.ordered():
            if spec.id == "overview":
                continue
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(tr(spec.title)),
                subtitle=GLib.markup_escape_text(spec.subtitle or ""),
                activatable=True,
            )
            row.add_prefix(Gtk.Image.new_from_icon_name(spec.icon))
            if spec.id == "apps":
                badge = Gtk.Label(
                    label=f"{self._updates_count} update{'s' if self._updates_count != 1 else ''}",
                    valign=Gtk.Align.CENTER,
                    visible=(self._updates_count > 0),
                )
                badge.add_css_class("update-pill")
                row.add_suffix(badge)
                self._apps_update_badge = badge
            row.add_suffix(Gtk.Image.new_from_icon_name("go-next-symbolic"))
            row.connect("activated", lambda _r, pid=spec.id: self._on_open_tab(pid))
            if spec.id in primary_ids:
                self._tools_anchor.add(row)
                self._tool_rows.append(row)
            else:
                self._tools_more_exp.add_row(row)
                self._tools_more_rows.append(row)
        self._tools_more_grp.set_visible(bool(self._tools_more_rows))

    def _toggle_hardened(self, on: bool) -> None:
        self.runtime.set_hardened(on)
        self._on_toast("Safe Mode ON" if on else "Safe Mode OFF")

    def _toggle_tx(self, on: bool) -> None:
        try:
            self.runtime.security.set_tx_armed(on)
        except PermissionError as exc:
            self._on_toast(str(exc))
            self.refresh_security()

    def _set_policy(self, attr: str, val: bool) -> None:
        try:
            self.runtime.security.set_policy_flag(attr, val)
        except PermissionError as exc:
            self._on_toast(str(exc))
            self.refresh_security()

    def rebuild_port_list(self) -> None:
        clear_container(self.usb_list)
        ports = self.runtime.port_monitor.ports
        emus = self.runtime.discover_emulators()
        probes = discover_swd_probes()
        if not ports and not emus and not probes:
            empty = Adw.ActionRow(title=tr("No USB radio, emulator, or SWD probe detected"), subtitle=tr("Plug in via USB-C, start the hardware emulator, or attach an SWD probe"))
            empty.add_prefix(Gtk.Image(icon_name="network-wired-symbolic"))
            empty.set_sensitive(False)
            self.usb_list.append(empty)
            return
        for p in ports:
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(p.pretty_name),
                subtitle=GLib.markup_escape_text(f"{p.device} · {'Bootloader' if p.mode_hint == 'stock_bl' else 'USB Serial'}"),
                activatable=True,
            )
            row.add_prefix(make_radio_image(18) if p.is_quansheng else Gtk.Image(icon_name="network-wired-symbolic"))
            row.add_suffix(Gtk.Image(icon_name="go-next-symbolic"))
            row.connect("activated", lambda _r, po=p: self.runtime.connect_async(po.device, po))
            self.usb_list.append(row)
        for emu in emus:
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(emu.name),
                subtitle=GLib.markup_escape_text(emu.subtitle),
                activatable=True,
            )
            row.add_prefix(Gtk.Image(icon_name="computer-symbolic"))
            badge = Gtk.Label(label=tr("Emulated"), valign=Gtk.Align.CENTER)
            badge.add_css_class("device-badge")
            badge.add_css_class("emu")
            row.add_suffix(badge)
            row.add_suffix(Gtk.Image(icon_name="go-next-symbolic"))
            row.connect("activated", lambda _r, url=emu.wire_url: self.runtime.connect_async(url))
            self.usb_list.append(row)
        for pr in probes:
            row = Adw.ActionRow(
                title=GLib.markup_escape_text(pr.name),
                subtitle=GLib.markup_escape_text(f"SWD Probe ({pr.driver}) · {pr.vid}:{pr.pid}"),
                activatable=True,
            )
            row.add_prefix(Gtk.Image(icon_name="preferences-other-symbolic"))
            row.add_suffix(Gtk.Image(icon_name="go-next-symbolic"))
            row.connect("activated", lambda _r: self._on_open_tab("hardware"))
            self.usb_list.append(row)

    def _on_connecting(self, ev: Any) -> None:
        if ev.payload.get("emulated"):
            self.emu_btn.set_sensitive(False)
            self.emu_btn.set_label("Starting Emulator…")

    def _reset_emu_button(self) -> None:
        self.emu_btn.set_sensitive(True)
        self.emu_btn.set_label("Hardware Emulator")

    def refresh(self) -> None:
        self._reset_emu_button()
        lk = self.runtime.link
        if not lk.connected:
            self.rebuild_port_list()
            self.stack.set_visible_child_name("offline")
            self.refresh_security()
            return
        is_bl = lk.link_mode == "stock_bl"
        self.hero_radio_img.set_visible(not lk.is_emulated)
        self.hero_emu_emblem.set_visible(lk.is_emulated)
        if lk.is_emulated:
            host_port = (lk.port or "").removeprefix("tcp://")
            where = f"Emulated · {host_port}" if host_port else "Emulated"
        else:
            where = lk.port or ""
        if is_bl:
            self.dev_title.set_text(f"Quansheng {radio_model(self.runtime.active_model).label}")
            self.dev_sub.set_text(f"{where} · Bootloader {lk.bootloader_info.get('version', '')}".rstrip())
        else:
            self.dev_title.set_text(lk.volume_name)
            self.dev_sub.set_text(f"{where} · {lk.firmware_name}")
        self.bl_group.set_visible(is_bl)
        self.bl_hint_row.set_visible(is_bl)
        self.bl_ver_row.set_subtitle(str(lk.bootloader_info.get("version", "Unknown")))
        for w in (self.dev_tiles, self._tools_anchor, self._tools_more_grp, self.info_group, self.sec_group):
            w.set_visible(not is_bl)
        if not is_bl:
            self._tools_more_grp.set_visible(bool(self._tools_more_rows))
        self.stack.set_visible_child_name("online")
        self.refresh_security()
        self.refresh_telemetry()

    def refresh_security(self) -> None:
        sec = self.runtime.security
        hard = sec.hardened
        self._updating = True
        self.sw_safe.set_active(hard)
        self.sw_tx.set_active(sec.allow_usb_tx)
        for attr, row in self._policy_rows.items():
            row.set_active(bool(getattr(sec.policy, attr)))
        self._updating = False
        self.sw_tx.set_sensitive(not hard)
        self.sw_tx.set_tooltip_text("Disabled in Safe Mode" if hard else None)
        self.policy_exp.set_tooltip_text("Locked in Safe Mode" if hard else None)
        for row in self._policy_rows.values():
            row.set_sensitive(not hard)
            row.set_tooltip_text("Disabled in Safe Mode" if hard else None)
        bits = ["Read-only" if sec.policy.read_only else "Read &amp; write"]
        if sec.policy.allow_sys_write:
            bits.append("/sys writable")
        if not sec.policy.validate_formats:
            bits.append("no validation")
        self.policy_exp.set_subtitle(" · ".join(bits))
        bl_btn = self._reboot_btns[REBOOT_BOOTLOADER]
        bl_btn.set_sensitive(not hard)
        bl_btn.set_tooltip_text("Disabled in Safe Mode" if hard else "Restart into Bootloader")
        if self.runtime.link.connected:
            self.refresh_telemetry()

    def refresh_telemetry(self) -> None:
        lk = self.runtime.link
        if not lk.connected:
            self.batt_bar.set_value(0.0)
            return
        if lk.link_mode != "rigwire":
            set_pill(self.state_pill, "Bootloader", "dfu")
            return

        t = lk.last_telemetry
        mv, pct = t.get("battery_mv"), t.get("battery_pct")
        bval, bsub = self._tiles["battery"]
        if mv is not None:
            pct_i = int(max(0, min(100, pct or 0)))
            bval.set_text(f"{pct_i}%")
            bsub.set_text(f"{mv / 1000.0:.2f} V")
            self.batt_bar.set_value(float(pct_i))
            self.batt_icon.set_from_icon_name(battery_icon_name(pct))
        else:
            bval.set_text("—")
            bsub.set_text("No reading")

        lval, lsub = self._tiles["link"]
        hz = int(lk.radio_state.get("rx_freq_hz") or 0)
        mod = str(lk.radio_state.get("mod_name") or "").strip()
        if hz > 0:
            lval.set_text(f"{hz / 1e6:.3f} MHz")
            rtt_s = f"{lk.rtt_ms:.1f} ms"
            lsub.set_text(f"{mod} · {rtt_s}" if mod else rtt_s)
        else:
            lval.set_text(f"{lk.fps:.0f} fps")
            lsub.set_text(f"TCP · {lk.rtt_ms:.1f} ms" if lk.is_emulated else f"{lk.rtt_ms:.1f} ms")

        uval, usub = self._tiles["uptime"]
        up_ms = t.get("uptime_ms")
        uval.set_text(fmt_duration(up_ms / 1000.0) if up_ms is not None else fmt_duration(time.monotonic() - lk.connected_at))
        usub.set_text("Power on" if up_ms is not None else "Session")

        if self.runtime.security.hardened:
            set_pill(self.state_pill, "Safe Mode", "hardened")
        elif lk.is_emulated:
            set_pill(self.state_pill, "Emulated · Headless" if lk.headless else "Emulated", "emu")
        elif lk.headless:
            set_pill(self.state_pill, "Headless", "headless")
        elif lk.link_mode == "recovery":
            set_pill(self.state_pill, "Recovery", "warn")
        else:
            set_pill(self.state_pill, lk.firmware_name, "live")

        rows = self._info_rows
        rows["serial"].set_subtitle(str(t.get("serial_str", "—")))
        rows["mac"].set_subtitle(str(t.get("mac_addr", "—")))
        calib = t.get("calib_valid")
        if calib is None:
            rows["calib"].set_subtitle("Unknown")
            self.calib_icon.set_visible(False)
        else:
            rows["calib"].set_subtitle("Signed /sys/calib.dat (valid)" if calib else "Unsigned or missing")
            self.calib_icon.set_visible(True)
            self.calib_icon.set_from_icon_name("object-select-symbolic" if calib else "dialog-warning-symbolic")
            self.calib_icon.set_css_classes(["success"] if calib else ["warning"])
        clk = t.get("sysclk_hz")
        hi = lk.hello_info or {}
        clk_s = f" · {clk / 1e6:.0f} MHz" if clk else ""
        rows["proto"].set_subtitle(f"RigWire{clk_s}")
