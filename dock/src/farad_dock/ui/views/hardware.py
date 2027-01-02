"""Hardware View: SWD debug probes, USB power control & raw UART/module pins (works offline)."""

from __future__ import annotations

import threading
from pathlib import Path
from typing import Any, Callable

import gi

gi.require_version("Gtk", "4.0")
gi.require_version("Gdk", "4.0")
gi.require_version("Adw", "1")
from gi.repository import Adw, Gdk, GLib, Gtk  # noqa: E402

from ...device.hardware import (
    SWD_TARGETS,
    RawSerialSession,
    SwdProbe,
    UsbPowerDevice,
    available_hw_tools,
    cycle_usb_authorized,
    discover_swd_probes,
    discover_usb_power_devices,
    parse_raw_tx_input,
    run_swd_action,
    set_usb_power_control,
    uhubctl_power,
)
from ...device.usb import probe_bootloader_beacon
from ..runtime import DockRuntime
from ..widgets.hex_view import show_hex_viewer_dialog
from ..widgets.util import wrap_actions
from ...core.i18n import tr


class HardwareView:
    """Offline-capable Hardware tab: SWD probe, USB power & raw UART/module control."""

    def __init__(
        self,
        win: Adw.ApplicationWindow,
        runtime: DockRuntime,
        *,
        on_toast: Callable[[str], None],
        on_confirm: Callable[[str, str, str, Callable[[], None]], None],
    ) -> None:
        self.win = win
        self.runtime = runtime
        self._on_toast = on_toast
        self._on_confirm = on_confirm

        self._probes: list[SwdProbe] = []
        self._usb_devs: list[UsbPowerDevice] = []
        self._probe_rows: list[Gtk.Widget] = []
        self._usb_rows: list[Gtk.Widget] = []
        self._swd_busy = False
        self._updating_uart = False

        self._raw_uart = RawSerialSession(
            on_rx=lambda data: GLib.idle_add(self._append_uart_rx, data),
            on_error=lambda err: GLib.idle_add(self._on_uart_error, err),
        )

        self.widget = self._build()
        self.widget.connect("map", lambda _w: self.refresh_devices())
        runtime.events.subscribe("ports.changed", lambda _e: self.refresh_devices(), main_thread=True)
        self.refresh_devices()

    def _build(self) -> Gtk.Box:
        root = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=0)
        page = Adw.PreferencesPage()

        # === 1. SWD DEBUG PROBE ===
        self.grp_swd = Adw.PreferencesGroup(
            title=tr("SWD Debug Probe"),
            description=tr("Debug and flash via CMSIS-DAP, ST-Link, or J-Link"),
        )
        rescan_swd = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Rescan SWD Probes"))
        rescan_swd.add_css_class("flat")
        rescan_swd.connect("clicked", lambda _b: self.refresh_devices())
        self.grp_swd.set_header_suffix(rescan_swd)

        # Probe status sits at the top of the group where engineers check first
        self.swd_status_row = Adw.ActionRow(title=tr("No SWD Probe Detected"))
        self.swd_status_icon = Gtk.Image(icon_name="network-wired-symbolic")
        self.swd_status_row.add_prefix(self.swd_status_icon)
        self.grp_swd.add(self.swd_status_row)

        self.swd_target_row = Adw.ComboRow(title=tr("Target MCU"))
        self._target_keys = list(SWD_TARGETS.keys())
        self.swd_target_row.set_model(Gtk.StringList.new([SWD_TARGETS[k]["label"] for k in self._target_keys]))
        self.swd_target_row.connect("notify::selected", lambda _r, _p: self._sync_swd_pinout())
        self.grp_swd.add(self.swd_target_row)

        self.swd_pinout_row = Adw.ActionRow(
            title=tr("SWD Pinout"),
            subtitle=tr("PA13 SWDIO · PA14 SWCLK · GND · 3V3"),
        )
        copy_ocd = Gtk.Button(icon_name="edit-copy-symbolic", valign=Gtk.Align.CENTER, tooltip_text=tr("Copy OpenOCD command"))
        copy_ocd.add_css_class("flat")
        copy_ocd.connect("clicked", lambda _b: self._copy_openocd_cmd())
        self.swd_pinout_row.add_suffix(copy_ocd)
        self.grp_swd.add(self.swd_pinout_row)

        self.swd_ctrl_row = Adw.ActionRow(title=tr("Target Control"), subtitle=tr("Probe, reset, halt, or resume CPU"))
        swd_btns = wrap_actions()
        self._swd_action_btns: list[Gtk.Button] = []
        for act, lbl in (("probe", "Probe"), ("reset", "Reset"), ("halt", "Halt"), ("resume", "Resume")):
            b = Gtk.Button(label=lbl)
            b.connect("clicked", lambda _b, a=act: self._run_swd(a))
            swd_btns.append(b)
            self._swd_action_btns.append(b)
        self.swd_ctrl_row.add_suffix(swd_btns)
        self.grp_swd.add(self.swd_ctrl_row)

        self.swd_mem_row = Adw.ActionRow(title=tr("Memory &amp; Flashing"), subtitle=tr("Flash or dump memory directly over SWD"))
        mem_btns = wrap_actions()
        b_flash = Gtk.Button(label=tr("Flash…"))
        b_flash.connect("clicked", lambda _b: self._pick_swd_flash())
        b_dump_f = Gtk.Button(label=tr("Dump Flash"))
        b_dump_f.connect("clicked", lambda _b: self._run_swd("dump_flash"))
        b_dump_s = Gtk.Button(label=tr("Dump SRAM"))
        b_dump_s.connect("clicked", lambda _b: self._run_swd("dump_sram"))
        for b in (b_flash, b_dump_f, b_dump_s):
            mem_btns.append(b)
            self._swd_action_btns.append(b)
        self.swd_mem_row.add_suffix(mem_btns)
        self.grp_swd.add(self.swd_mem_row)

        self.swd_log_exp = Adw.ExpanderRow(title=tr("SWD Output"), subtitle=tr("Ready"))
        clr_swd = Gtk.Button(icon_name="edit-clear-all-symbolic", valign=Gtk.Align.CENTER, tooltip_text=tr("Clear SWD output"))
        clr_swd.add_css_class("flat")
        clr_swd.connect("clicked", lambda _b: (self.swd_log_buf.set_text(""), self.swd_log_exp.set_subtitle("Ready")))
        self.swd_log_exp.add_suffix(clr_swd)
        self.swd_log_buf = Gtk.TextBuffer()
        tv = Gtk.TextView(
            buffer=self.swd_log_buf,
            editable=False,
            monospace=True,
            wrap_mode=Gtk.WrapMode.WORD_CHAR,
            top_margin=8,
            bottom_margin=8,
            left_margin=10,
            right_margin=10,
        )
        tv.set_size_request(-1, 120)
        sw = Gtk.ScrolledWindow(child=tv, min_content_height=110)
        self.swd_log_exp.add_row(sw)
        self.grp_swd.add(self.swd_log_exp)
        page.add(self.grp_swd)

        # === 2. CONNECTED USB POWER & PORTS ===
        self.grp_power = Adw.PreferencesGroup(
            title=tr("Power &amp; USB"),
            description=tr("USB power policy, interface reset &amp; hub VBUS"),
        )
        self.uhub_row = Adw.ActionRow(title=tr("USB Hub VBUS Power"), subtitle=tr("Requires uhubctl"), visible=False)
        ub = wrap_actions()
        for act, lbl in (("on", "On"), ("off", "Off"), ("cycle", "Power Cycle")):
            b = Gtk.Button(label=lbl)
            b.connect("clicked", lambda _b, a=act: self._run_uhubctl(a))
            ub.append(b)
        self.uhub_row.add_suffix(ub)
        self.grp_power.add(self.uhub_row)
        page.add(self.grp_power)

        # === 3. RAW UART / PHYSICAL PINS & MODULES (NO RIGWIRE) ===
        grp_raw = Adw.PreferencesGroup(
            title=tr("Raw Serial &amp; Pins"),
            description=tr("Direct UART, DTR/RTS lines &amp; bootloader probe"),
        )
        self.uart_port_row = Adw.ComboRow(title=tr("Serial Port"))
        self.uart_port_row.set_model(Gtk.StringList.new(["None"]))
        self.grp_raw_ports: list[str] = []

        self.uart_baud_row = Adw.ComboRow(title=tr("Baudrate"))
        self._bauds = [38400, 115200, 57600, 19200, 9600, 921600]
        self.uart_baud_row.set_model(Gtk.StringList.new([str(b) for b in self._bauds]))

        self.uart_eol_row = Adw.ComboRow(title=tr("Line Ending"))
        self._eols = ["", "\r\n", "\n"]
        self.uart_eol_row.set_model(Gtk.StringList.new(["None", "CRLF (\\r\\n)", "LF (\\n)"]))

        self.uart_probe_bl_btn = Gtk.Button(label=tr("Check Bootloader"), valign=Gtk.Align.CENTER, tooltip_text=tr("Check for bootloader on this port"))
        self.uart_probe_bl_btn.connect("clicked", lambda _b: self._probe_raw_bl())
        self.uart_port_row.add_suffix(self.uart_probe_bl_btn)

        self.uart_open_btn = Gtk.Button(label=tr("Open Raw"), valign=Gtk.Align.CENTER)
        self.uart_open_btn.connect("clicked", lambda _b: self._toggle_raw_uart())
        self.uart_port_row.add_suffix(self.uart_open_btn)
        grp_raw.add(self.uart_port_row)
        grp_raw.add(self.uart_baud_row)
        grp_raw.add(self.uart_eol_row)

        self.sw_dtr = Adw.SwitchRow(title=tr("DTR Line"), subtitle=tr("Physical Data Terminal Ready pin (often Reset / Power)"))
        self.sw_dtr.connect("notify::active", lambda w, _p: None if self._updating_uart else self._set_line("dtr", w.get_active()))
        grp_raw.add(self.sw_dtr)

        self.sw_rts = Adw.SwitchRow(title=tr("RTS Line"), subtitle=tr("Physical Request To Send pin (often BOOT0 / PTT)"))
        self.sw_rts.connect("notify::active", lambda w, _p: None if self._updating_uart else self._set_line("rts", w.get_active()))
        grp_raw.add(self.sw_rts)

        pulse_row = Adw.ActionRow(title=tr("Hardware Signals"), subtitle=tr("Pulse physical lines or send UART break"))
        pbox = wrap_actions()
        self._uart_ctrl_btns: list[Gtk.Button] = []
        for lbl, fn in (
            ("Pulse DTR", lambda: self._pulse("dtr")),
            ("Pulse RTS", lambda: self._pulse("rts")),
            ("UART Break", lambda: self._break()),
        ):
            b = Gtk.Button(label=lbl)
            b.connect("clicked", lambda _b, f=fn: f())
            pbox.append(b)
            self._uart_ctrl_btns.append(b)
        pulse_row.add_suffix(pbox)
        grp_raw.add(pulse_row)

        self.raw_tx_row = Adw.EntryRow(title=tr("Send Raw (ASCII or 'hex: aa bb cc')"), show_apply_button=True)
        self.raw_tx_row.connect("apply", self._on_raw_tx)
        self.raw_tx_row.connect("entry-activated", self._on_raw_tx)
        grp_raw.add(self.raw_tx_row)

        self.uart_rx_exp = Adw.ExpanderRow(title=tr("Raw RX Monitor"), subtitle=tr("Closed"))
        self.uart_hex_chk = Gtk.ToggleButton(label=tr("Hex"), active=True, valign=Gtk.Align.CENTER, tooltip_text=tr("Show hex bytes alongside ASCII"))
        clr_rx = Gtk.Button(icon_name="edit-clear-all-symbolic", valign=Gtk.Align.CENTER, tooltip_text=tr("Clear RX log"))
        clr_rx.add_css_class("flat")
        clr_rx.connect("clicked", lambda _b: self.uart_rx_buf.set_text(""))
        self.uart_rx_exp.add_suffix(self.uart_hex_chk)
        self.uart_rx_exp.add_suffix(clr_rx)
        self.uart_rx_buf = Gtk.TextBuffer()
        rtv = Gtk.TextView(
            buffer=self.uart_rx_buf,
            editable=False,
            monospace=True,
            wrap_mode=Gtk.WrapMode.WORD_CHAR,
            top_margin=8,
            bottom_margin=8,
            left_margin=10,
            right_margin=10,
        )
        rtv.set_size_request(-1, 110)
        rsw = Gtk.ScrolledWindow(child=rtv, min_content_height=100)
        self.uart_rx_exp.add_row(rsw)
        grp_raw.add(self.uart_rx_exp)

        page.add(grp_raw)

        # === 4. EMULATOR DSP, MODELS & VIRTUAL AIRWAVES ===
        self.grp_emu = Adw.PreferencesGroup(
            title=tr("Emulator DSP &amp; Virtual Air"),
            description=tr("Hardware model, sampling level, simulated RF traffic &amp; baseband injection"),
        )
        emu_refresh = Gtk.Button(icon_name="view-refresh-symbolic", tooltip_text=tr("Refresh DSP & coprocessor stats"))
        emu_refresh.add_css_class("flat")
        emu_refresh.connect("clicked", lambda _b: self._refresh_emu_dsp())
        self.grp_emu.set_header_suffix(emu_refresh)

        self._emu_models = [("uv-k1", "UV-K1"), ("uv-k5v3", "UV-K5v3"), ("uv-k10pro", "UV-K10 Pro")]
        self.emu_model_row = Adw.ComboRow(title=tr("Hardware Model"), model=Gtk.StringList.new([lbl for _, lbl in self._emu_models]))
        self.emu_model_row.connect("notify::selected", lambda _r, _p: self._on_emu_model_changed())
        self.grp_emu.add(self.emu_model_row)

        self._emu_levels = [("fast", "Fast (Registers)"), ("functional", "Functional (RF Air)"), ("sampled", "Sampled (DSP Audio)"), ("silicon", "Silicon (ADC/DAC DMA)")]
        self.emu_level_row = Adw.ComboRow(title=tr("Simulation Level"), model=Gtk.StringList.new([lbl for _, lbl in self._emu_levels]))
        self.emu_level_row.set_selected(1)
        self.emu_level_row.connect("notify::selected", lambda _r, _p: self._on_emu_level_changed())
        self.grp_emu.add(self.emu_level_row)

        self._emu_traffic = [("off", "Off"), ("default", "Default Mix"), ("repeater", "Repeater"), ("aprs", "APRS / FSK"), ("cw", "CW Beacons"), ("pileup", "Contest Pileup")]
        self.emu_traffic_row = Adw.ComboRow(title=tr("Simulated Traffic"), model=Gtk.StringList.new([lbl for _, lbl in self._emu_traffic]))
        self.emu_traffic_row.connect("notify::selected", lambda _r, _p: self._on_emu_traffic_changed())
        self.grp_emu.add(self.emu_traffic_row)

        inj_row = Adw.ActionRow(title=tr("Airwave Injection"), subtitle=tr("Transmit synthetic CW, AFSK, or DTMF into RX DSP"))
        ibox = wrap_actions()
        for lbl, fn in (
            ("CW CQ", lambda: self._emu_inject("cw")),
            ("AFSK APRS", lambda: self._emu_inject("afsk")),
            ("DTMF 73#", lambda: self._emu_inject("dtmf")),
        ):
            b = Gtk.Button(label=lbl)
            b.connect("clicked", lambda _b, f=fn: f())
            ibox.append(b)
        inj_row.add_suffix(ibox)
        self.grp_emu.add(inj_row)

        self.emu_stats_row = Adw.ActionRow(title=tr("DSP &amp; Coprocessors"), subtitle=tr("Connect to farad-emu for live telemetry"))
        self.grp_emu.add(self.emu_stats_row)
        self._syncing_emu = False
        page.add(self.grp_emu)

        root.append(page)
        self._sync_uart_controls()
        return root

    def _on_emu_model_changed(self) -> None:
        if self._syncing_emu or not self.runtime.link.emu_ctl_port:
            return
        key, lbl = self._emu_models[int(self.emu_model_row.get_selected())]
        res = self.runtime.link.emu_set_model(key)
        self._on_toast(f"Model → {lbl}" if res and res.get("ok") else "Emulator model switch failed")
        self._refresh_emu_dsp()

    def _on_emu_level_changed(self) -> None:
        if self._syncing_emu or not self.runtime.link.emu_ctl_port:
            return
        key, lbl = self._emu_levels[int(self.emu_level_row.get_selected())]
        res = self.runtime.link.emu_set_sim_level(key)
        self._on_toast(f"Sim level → {lbl}" if res and res.get("ok") else "Emulator sim level failed")
        self._refresh_emu_dsp()

    def _on_emu_traffic_changed(self) -> None:
        if self._syncing_emu or not self.runtime.link.emu_ctl_port:
            return
        key, lbl = self._emu_traffic[int(self.emu_traffic_row.get_selected())]
        res = self.runtime.link.emu_set_traffic(key)
        self._on_toast(f"Traffic → {lbl}" if res and res.get("ok") else "Emulator traffic switch failed")
        self._refresh_emu_dsp()

    def _emu_inject(self, kind: str) -> None:
        link = self.runtime.link
        if not link.emu_ctl_port:
            self._on_toast("Connect to a farad-emu instance first")
            return
        if kind == "cw":
            res = link.emu_tx_cw("CQ DE K1EMU", wpm=18, tone_hz=700)
            msg = "Injected CW CQ (18 WPM @ 700 Hz)"
        elif kind == "afsk":
            res = link.emu_tx_afsk("K1EMU>APRS:Farad Dock!", baud=1200)
            msg = "Injected Bell 202 AFSK packet"
        else:
            res = link.emu_tx_dtmf("73#")
            msg = "Injected DTMF 73#"
        self._on_toast(msg if res and res.get("ok") else "Injection failed")
        self._refresh_emu_dsp()

    def _refresh_emu_dsp(self) -> None:
        has_emu = bool(self.runtime.link.emu_ctl_port)
        self.grp_emu.set_sensitive(has_emu)
        if not has_emu:
            self.emu_stats_row.set_subtitle("Connect to farad-emu for live telemetry")
            return
        st = self.runtime.link.emu_audio_stats()
        if not st or not st.get("ok"):
            self.emu_stats_row.set_subtitle("Audio stats unavailable")
            return
        self._syncing_emu = True
        try:
            cur_model = str(st.get("model", "")).lower().replace("-", "").replace("_", "")
            for idx, (key, _lbl) in enumerate(self._emu_models):
                if key.replace("-", "") == cur_model:
                    self.emu_model_row.set_selected(idx)
                    break
            cur_level = str(st.get("sim_level", "")).lower()
            for idx, (key, _lbl) in enumerate(self._emu_levels):
                if key == cur_level:
                    self.emu_level_row.set_selected(idx)
                    break
            cur_traffic = str(st.get("traffic", "")).lower()
            for idx, (key, _lbl) in enumerate(self._emu_traffic):
                if key == cur_traffic:
                    self.emu_traffic_row.set_selected(idx)
                    break
        finally:
            self._syncing_emu = False
        si = st.get("si4732", {})
        bl = st.get("ble", {})
        g = st.get("gnss", {})
        sub = (
            f"{st.get('model')} · {st.get('sim_level')} · {st.get('active_source')} · "
            f"{st.get('rx_rms_dbfs', -96):.1f} dBFS · "
            f"Si4732 {si.get('mode', 'OFF')} · BLE {'ON' if bl.get('powered') else 'OFF'} · "
            f"GNSS {g.get('sats', 0)}s"
        )
        self.emu_stats_row.set_subtitle(GLib.markup_escape_text(sub))

    def refresh_devices(self) -> None:
        tools = available_hw_tools()
        self._probes = discover_swd_probes()
        self._usb_devs = discover_usb_power_devices()

        # Update top SWD Probe status row (and list any extra probes if multiple attached)
        for w in self._probe_rows:
            self.grp_swd.remove(w)
        self._probe_rows.clear()

        if not self._probes:
            self.swd_status_row.set_title("No SWD Probe Detected")
            self.swd_status_row.set_subtitle(
                "Connect CMSIS-DAP, ST-Link, or J-Link" + (" · openocd ready" if tools["openocd"] else " · install openocd")
            )
            self.swd_status_icon.set_from_icon_name("network-wired-symbolic")
            self.swd_status_icon.remove_css_class("success")
            self.swd_status_row.set_sensitive(False)
        else:
            p0 = self._probes[0]
            sub0 = f"{p0.vid}:{p0.pid} · {p0.driver}" + (f" · S/N {p0.serial}" if p0.serial else "")
            self.swd_status_row.set_title(GLib.markup_escape_text(p0.name))
            self.swd_status_row.set_subtitle(GLib.markup_escape_text(sub0))
            self.swd_status_icon.set_from_icon_name("object-select-symbolic")
            self.swd_status_icon.add_css_class("success")
            self.swd_status_row.set_sensitive(True)
            for p in self._probes[1:]:
                sub = f"{p.vid}:{p.pid} · {p.driver}" + (f" · S/N {p.serial}" if p.serial else "")
                row = Adw.ActionRow(title=GLib.markup_escape_text(p.name), subtitle=GLib.markup_escape_text(sub))
                row.add_prefix(Gtk.Image(icon_name="object-select-symbolic"))
                self.grp_swd.add(row)
                self._probe_rows.append(row)

        self._sync_swd_pinout()
        can_swd = bool(self._probes and tools["openocd"] and not self._swd_busy)
        for b in self._swd_action_btns:
            b.set_sensitive(can_swd)
        self.swd_target_row.set_sensitive(not self._swd_busy)

        # Rebuild USB Power rows
        self.uhub_row.set_visible(bool(tools["uhubctl"]))
        for w in self._usb_rows:
            self.grp_power.remove(w)
        self._usb_rows.clear()

        if not self._usb_devs:
            row = Adw.ActionRow(title=tr("No USB Radio / Module Connected"), subtitle=tr("Plug in a radio, SWD probe, or USB-UART adapter"))
            row.set_sensitive(False)
            self.grp_power.add(row)
            self._usb_rows.append(row)
        else:
            for d in self._usb_devs:
                parts = [f"{d.vid}:{d.pid}", d.bus_port]
                if d.chip_name and d.chip_name.lower() not in d.name.lower():
                    parts.append(d.chip_name)
                if d.max_power_ma:
                    parts.append(f"{d.max_power_ma} mA")
                parts.append(f"power:{d.power_control}/{d.runtime_status}")
                if d.tty_dev:
                    parts.append(d.tty_dev)
                row = Adw.ActionRow(
                    title=GLib.markup_escape_text(d.name),
                    subtitle=GLib.markup_escape_text(" · ".join(parts)),
                )
                btns = wrap_actions()
                next_mode = "auto" if d.power_control == "on" else "on"
                pm_btn = Gtk.Button(label="Keep On" if next_mode == "on" else "Auto Suspend")
                pm_btn.connect("clicked", lambda _b, sp=d.sysfs_path, m=next_mode: self._set_usb_power(sp, m))
                rst_btn = Gtk.Button(label=tr("USB Reset"))
                rst_btn.connect("clicked", lambda _b, sp=d.sysfs_path, nm=d.name: self._reset_usb_dev(sp, nm))
                btns.append(pm_btn)
                btns.append(rst_btn)
                row.add_suffix(btns)
                self.grp_power.add(row)
                self._usb_rows.append(row)

        # Refresh raw serial port list with chip labels (CH340, CP2102, FT232, etc.)
        chip_by_tty = {d.tty_dev: (d.chip_name or d.name) for d in self._usb_devs if d.tty_dev}
        ports = [p.device for p in self.runtime.port_monitor.ports]
        port_labels = [f"{p} · {chip_by_tty[p]}" if p in chip_by_tty else p for p in ports]
        self.grp_raw_ports = ports
        self.uart_port_row.set_model(Gtk.StringList.new(port_labels or ["No serial port"]))
        self.uart_open_btn.set_sensitive(bool(ports) or self._raw_uart.is_open)
        self.uart_probe_bl_btn.set_sensitive(bool(ports) and not self._raw_uart.is_open)
        self._refresh_emu_dsp()

    def _selected_target(self) -> str:
        idx = int(self.swd_target_row.get_selected())
        if 0 <= idx < len(self._target_keys):
            return self._target_keys[idx]
        return "py32f071"

    def _sync_swd_pinout(self) -> None:
        tkey = self._selected_target()
        pinout = (
            "PA13 SWDIO · PA14 SWCLK · GND · 3V3"
            if "py32" in tkey.lower()
            else "SWDIO · SWCLK · NRST · GND · 3V3"
        )
        self.swd_pinout_row.set_subtitle(pinout)

    def _copy_openocd_cmd(self) -> None:
        tkey = self._selected_target()
        info = SWD_TARGETS.get(tkey, {})
        iface = self._probes[0].driver if self._probes else "cmsis-dap"
        target_cfg = info.get("openocd_target", "target/swj-dp.tcl")
        cmd = f"openocd -f interface/{iface}.cfg -c 'transport select swd' -f {target_cfg}"
        Gdk.Display.get_default().get_clipboard().set(cmd)
        self._on_toast("Copied OpenOCD command")

    def _run_swd(self, action: str, fw_path: Path | None = None) -> None:
        if not self._probes or self._swd_busy:
            return
        probe = self._probes[0]
        target = self._selected_target()
        self._swd_busy = True
        self.swd_log_exp.set_subtitle(f"Running {action}…")
        self.refresh_devices()

        def _w() -> None:
            ok, out, blob = run_swd_action(probe, target, action, fw_path=fw_path)

            def _done() -> bool:
                self._swd_busy = False
                self.swd_log_buf.set_text(out or ("OK" if ok else "Failed"))
                self.swd_log_exp.set_subtitle("OK" if ok else "Failed")
                self.swd_log_exp.set_expanded(True)
                self._on_toast(f"SWD {action}: {'OK' if ok else 'failed'}")
                if ok and blob is not None:
                    label = "flash_swd.bin" if action == "dump_flash" else "sram_swd.bin"
                    show_hex_viewer_dialog(self.win, blob, label)
                self.refresh_devices()
                return False

            GLib.idle_add(_done)

        threading.Thread(target=_w, daemon=True).start()

    def _pick_swd_flash(self) -> None:
        dlg = Gtk.FileDialog(title=tr("Select Firmware (.bin or .xfw) to Flash via SWD"))

        def _picked(d: Any, res: Any) -> None:
            try:
                fpath = d.open_finish(res).get_path()
            except GLib.Error:
                return
            if fpath:
                p = Path(fpath)
                self._on_confirm(
                    f"SWD Flash {p.name}?",
                    "Writes directly to 0x08000000 via the connected SWD debug probe.",
                    "Flash via SWD",
                    lambda: self._run_swd("flash_bin", fw_path=p),
                )

        dlg.open(self.win, None, _picked)

    def _set_usb_power(self, sysfs_path: str, mode: str) -> None:
        ok, msg = set_usb_power_control(sysfs_path, mode)
        self._on_toast(msg)
        if ok:
            self.refresh_devices()

    def _reset_usb_dev(self, sysfs_path: str, name: str) -> None:
        def _w() -> None:
            _ok, msg = cycle_usb_authorized(sysfs_path)
            GLib.idle_add(self._on_toast, f"{name}: {msg}")
            GLib.idle_add(self.refresh_devices)

        threading.Thread(target=_w, daemon=True).start()

    def _run_uhubctl(self, action: str) -> None:
        def _w() -> None:
            _ok, msg = uhubctl_power(action)
            first = next((ln for ln in msg.splitlines() if ln.strip()), msg)
            GLib.idle_add(self._on_toast, first)
            GLib.idle_add(self.refresh_devices)

        threading.Thread(target=_w, daemon=True).start()

    def _sync_uart_controls(self) -> None:
        is_open = self._raw_uart.is_open
        self.uart_open_btn.set_label("Close" if is_open else "Open Raw")
        self.uart_port_row.set_sensitive(not is_open)
        self.uart_baud_row.set_sensitive(not is_open)
        self.sw_dtr.set_sensitive(is_open)
        self.sw_rts.set_sensitive(is_open)
        self.raw_tx_row.set_sensitive(is_open)
        for b in self._uart_ctrl_btns:
            b.set_sensitive(is_open)
        self.uart_rx_exp.set_subtitle(f"Open · {self._raw_uart.port} @ {self._raw_uart.baudrate}" if is_open else "Closed")

    def _toggle_raw_uart(self) -> None:
        if self._raw_uart.is_open:
            self._raw_uart.close()
            self._sync_uart_controls()
            return
        idx = int(self.uart_port_row.get_selected())
        if not (0 <= idx < len(self.grp_raw_ports)):
            self._on_toast("No serial port selected")
            return
        port = self.grp_raw_ports[idx]
        if self.runtime.link.connected and self.runtime.link.port == port:
            self._on_toast("Disconnect active Dock link on that port first, or pick another port")
            return
        b_idx = int(self.uart_baud_row.get_selected())
        baud = self._bauds[b_idx] if 0 <= b_idx < len(self._bauds) else 115200
        try:
            self._raw_uart.open(port, baudrate=baud, dtr=self.sw_dtr.get_active(), rts=self.sw_rts.get_active())
            self.uart_rx_buf.set_text("")
            self.uart_rx_exp.set_expanded(True)
        except Exception as exc:
            self._on_toast(f"Serial open failed: {exc}")
        self._sync_uart_controls()

    def _set_line(self, line: str, state: bool) -> None:
        try:
            if line == "dtr":
                self._raw_uart.set_dtr(state)
            else:
                self._raw_uart.set_rts(state)
        except Exception as exc:
            self._on_toast(str(exc))

    def _pulse(self, line: str) -> None:
        def _w() -> None:
            try:
                self._raw_uart.pulse_line(line, active_high=True, duration_s=0.08)
                GLib.idle_add(self._on_toast, f"Pulsed {line.upper()} (80 ms)")
            except Exception as exc:
                GLib.idle_add(self._on_toast, str(exc))

        threading.Thread(target=_w, daemon=True).start()

    def _break(self) -> None:
        try:
            self._raw_uart.send_break(0.25)
            self._on_toast("Sent UART BREAK")
        except Exception as exc:
            self._on_toast(str(exc))

    def _probe_raw_bl(self) -> None:
        idx = int(self.uart_port_row.get_selected())
        if not (0 <= idx < len(self.grp_raw_ports)):
            return
        port = self.grp_raw_ports[idx]
        self._on_toast(f"Checking {port} for bootloader…")

        def _w() -> None:
            res = probe_bootloader_beacon(port, duration_s=1.2)
            if res:
                msg = f"Bootloader {res['version']} · UID {res['uid'][:8]}"
            else:
                msg = f"No bootloader beacon on {port}"
            GLib.idle_add(self._on_toast, msg)

        threading.Thread(target=_w, daemon=True).start()

    def _on_raw_tx(self, _w: Any) -> None:
        txt = self.raw_tx_row.get_text()
        if not txt.strip():
            return
        try:
            payload = parse_raw_tx_input(txt)
            if not txt.strip().lower().startswith("hex:"):
                e_idx = int(self.uart_eol_row.get_selected())
                if 0 <= e_idx < len(self._eols):
                    payload += self._eols[e_idx].encode("ascii")
            self._raw_uart.write(payload)
            self.raw_tx_row.set_text("")
        except Exception as exc:
            self._on_toast(f"TX error: {exc}")

    def _append_uart_rx(self, data: bytes) -> bool:
        asc_s = "".join(chr(b) if 32 <= b < 127 or b in (10, 13) else "." for b in data)
        if self.uart_hex_chk.get_active():
            line = f"{data.hex(' ')}  | {asc_s.rstrip()}\n"
        else:
            line = asc_s
        end_it = self.uart_rx_buf.get_end_iter()
        self.uart_rx_buf.insert(end_it, line)
        return False

    def shutdown(self) -> None:
        self._raw_uart.close()

    def _on_uart_error(self, err: str) -> bool:
        self._raw_uart.close()
        self._sync_uart_controls()
        self._on_toast(f"Serial error: {err}")
        return False
