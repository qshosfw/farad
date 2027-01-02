"""Canonical binary schema & zero-copy codec for Farad OS's 6 `/pref/*.cfg` domains.

Matches `src/firmware/src/config/{display,audio,keys,system,battery,apps}.rs` byte-for-byte.
Pure Python with zero GTK dependencies so CLI, tests, LanguagesView, and RadioSettingsView share one source of truth.
"""

from __future__ import annotations

import dataclasses
from pathlib import Path
import struct
import tomllib
from typing import Any


def _load_battery_pack_choices() -> tuple[str, ...]:
    """Load real OEM battery pack labels from `assets/hardware/batteries.toml` (ordered by ID)."""
    fallback = (
        "BPK5 (1600 mAh)",
        "BPK5-2200 (2200 mAh)",
        "BPK5-3500 (3500 mAh)",
        "BP01400 (1400 mAh)",
        "BPK1-2500 (2500 mAh)",
        "EXT-PSU (External)",
        "BP1826SA (2600 mAh)",
        "BP6828SF (2500 mAh)",
        "BPK11-3000 (3000 mAh)",
    )
    try:
        toml_path = Path(__file__).resolve().parents[4] / "assets" / "hardware" / "batteries.toml"
        if not toml_path.is_file():
            return fallback
        doc = tomllib.loads(toml_path.read_text(encoding="utf-8"))
        by_id: dict[int, str] = {}
        for pk in doc.get("pack", []):
            pid = int(pk["id"])
            model = str(pk.get("model", f"Pack {pid}"))
            cap = int(pk.get("capacity_mah", 0))
            by_id[pid] = f"{cap} mAh · {model}" if cap > 0 else f"External · {model}"
        if not by_id:
            return fallback
        return tuple(by_id.get(i, f"Pack {i}") for i in range(max(by_id) + 1))
    except Exception:
        return fallback


BATTERY_PACK_CHOICES: tuple[str, ...] = _load_battery_pack_choices()

# Canonical SystemConfig (domain 3) language field offsets
SYS_DOMAIN_IDX = 3
SYS_OFF_LANG_ACTIVE = 5
SYS_OFF_LANG_PATH = 44
SYS_LEN_LANG_PATH = 32


@dataclasses.dataclass(frozen=True)
class FieldSpec:
    """Declarative field mapping inside one CRC32-protected `/pref/*.cfg` domain struct."""

    key: str
    offset: int
    kind: str  # "choice" | "switch" | "spin" | "str" | "u32" | "i16" | "u16"
    title: str
    subtitle: str = ""
    choices: tuple[str, ...] = ()
    lo: int = 0
    hi: int = 255
    step: int = 1
    length: int = 1
    section: str = ""
    advanced: bool = False


@dataclasses.dataclass(frozen=True)
class DomainSpec:
    index: int
    id: str
    title: str
    icon: str
    path: str
    fields: tuple[FieldSpec, ...]


CONFIG_DOMAINS: tuple[DomainSpec, ...] = (
    DomainSpec(
        0, "display", "Display", "video-display-symbolic", "/pref/display.cfg",
        (
            FieldSpec("backlight_mode", 1, "choice", "Backlight Timeout", choices=("Off", "5 s", "10 s", "30 s", "1 min", "Always On"), section="Screen & Backlight"),
            FieldSpec("backlight_max", 2, "spin", "Active Brightness", lo=1, hi=10, section="Screen & Backlight"),
            FieldSpec("backlight_min", 3, "spin", "Dim Brightness", lo=0, hi=10, section="Screen & Backlight"),
            FieldSpec("contrast", 4, "spin", "Contrast", "Display contrast percentage", lo=0, hi=100, step=5, section="Screen & Backlight"),
            FieldSpec("inverted", 5, "switch", "Invert Display", "Swap light and dark pixels", section="Screen & Backlight"),
            FieldSpec("backlight_color", 12, "choice", "Backlight Color", "Supported on RGB backlight models", choices=("Amber", "Ice Cyan", "Emerald", "Cobalt", "Night Red", "Daylight", "Violet", "Custom"), section="Screen & Backlight"),
            FieldSpec("ui_animations", 10, "choice", "Interface Animations", choices=("Off", "Fast", "Normal", "Smooth"), section="Appearance & Motion"),
            FieldSpec("shading_mode", 9, "choice", "Shading", choices=("Grayscale", "Dither", "Monochrome"), section="Appearance & Motion"),
            FieldSpec("refresh_rate", 11, "choice", "Refresh Rate", choices=("Quiet (20 Hz)", "Standard (55 Hz)", "Turbo (66 Hz)", "Ultra (83 Hz)"), section="Appearance & Motion"),
            FieldSpec("boot_splash_mode", 7, "switch", "Startup Graphic", "Show boot logo when powering on", section="Startup"),
            FieldSpec("boot_splash_anim", 6, "choice", "Startup Animation", choices=("None", "Dither Fill", "Dissolve", "Curtain Wipe", "Center Reveal", "Slide Up"), section="Startup"),
            FieldSpec("boot_splash_duration", 8, "choice", "Startup Duration", choices=("Skip", "0.5 s", "1.0 s", "2.0 s", "3.0 s"), section="Startup"),
        ),
    ),
    DomainSpec(
        1, "audio", "Audio", "audio-speakers-symbolic", "/pref/audio.cfg",
        (
            FieldSpec("volume", 1, "spin", "Speaker Volume", lo=0, hi=10, section="Volume & Alerts"),
            FieldSpec("mic_gain", 3, "spin", "Microphone Gain", "Input sensitivity in dB", lo=0, hi=31, section="Volume & Alerts"),
            FieldSpec("key_beep", 2, "choice", "Keypad Tone", choices=("Off", "Tone", "Click", "Double", "Warning", "Scroll", "Custom"), section="Volume & Alerts"),
            FieldSpec("beep_gain", 6, "spin", "Tone Volume", lo=0, hi=10, section="Volume & Alerts"),
            FieldSpec("roger_beep", 4, "switch", "Roger Beep", "Play tone at end of transmission", section="Volume & Alerts"),
            FieldSpec("roger_monitor", 16, "switch", "Hear Own Roger", "Play roger tone locally through speaker after unkeying", section="Volume & Alerts"),
            FieldSpec("voice_prompt", 5, "switch", "Voice Prompts", section="Volume & Alerts"),
            FieldSpec("boot_jingle", 7, "choice", "Power-On Chime", choices=("Off", "Chime", "Classic", "Chirp", "Retro"), section="Volume & Alerts"),
            FieldSpec("audio_profile", 8, "choice", "Equalizer", choices=("Flat", "Clean", "Mid", "Boost", "Max", "Custom"), section="Signal Processing"),
            FieldSpec("compander", 9, "choice", "Compander", choices=("Off", "RX & TX", "RX Only", "TX Only"), section="Signal Processing"),
            FieldSpec("af_filter", 10, "choice", "Audio Filter", choices=("Standard", "Flat Data", "Bright"), section="Signal Processing"),
            FieldSpec("squelch_tail", 11, "choice", "Squelch Tail Elimination", choices=("Off", "55 Hz", "120°", "180°"), section="Signal Processing"),
            FieldSpec("eq_rx_lo", 12, "spin", "Custom RX 300 Hz EQ", "0–8 (−4 to +4 dB, 4 = flat)", lo=0, hi=8, section="Signal Processing", advanced=True),
            FieldSpec("eq_rx_hi", 13, "spin", "Custom RX 3 kHz EQ", "0–8 (−4 to +4 dB, 4 = flat)", lo=0, hi=8, section="Signal Processing", advanced=True),
            FieldSpec("eq_tx_lo", 14, "spin", "Custom TX 300 Hz EQ", "0–8 (−4 to +4 dB, 4 = flat)", lo=0, hi=8, section="Signal Processing", advanced=True),
            FieldSpec("eq_tx_hi", 15, "spin", "Custom TX 3 kHz EQ", "0–8 (−4 to +4 dB, 4 = flat)", lo=0, hi=8, section="Signal Processing", advanced=True),
            FieldSpec("roger_path", 20, "str", "Roger Tone File", "KernFS path to .ton file", length=32, section="Volume & Alerts", advanced=True),
            FieldSpec("jingle_path", 52, "str", "Boot Jingle File", "KernFS path to .ton file", length=32, section="Volume & Alerts", advanced=True),
        ),
    ),
    DomainSpec(
        2, "keys", "Keypad", "input-keyboard-symbolic", "/pref/keys.cfg",
        (
            FieldSpec("nav_layout", 1, "choice", "Key Layout", choices=("UV-K1", "UV-K5"), section="Controls"),
            FieldSpec("ptt_mode", 7, "choice", "PTT Behavior", choices=("Hold to Talk", "Toggle Latch", "Double-Press Latch"), section="Controls"),
            FieldSpec("auto_lock", 2, "choice", "Auto-Lock", choices=("Off", "15 s", "30 s", "1 min", "2 min"), section="Controls"),
            FieldSpec("f_key_timeout", 3, "choice", "Function Key Timeout", choices=("Toggle", "1 s", "2 s", "3 s", "5 s"), section="Controls"),
            FieldSpec("f_drawer", 8, "switch", "Shortcut Hints", "Show function-key overlay when active", section="Controls"),
            FieldSpec("fast_scroll", 4, "switch", "Fast Scroll", "Accelerate scrolling while holding Up or Down", section="Navigation Feel"),
            FieldSpec("hold_delay", 5, "choice", "Long-Press Delay", choices=("250 ms", "350 ms", "500 ms", "750 ms"), section="Navigation Feel"),
            FieldSpec("repeat_rate", 6, "choice", "Key Repeat Speed", choices=("Turbo (30 ms)", "Fast (50 ms)", "Normal (80 ms)", "Slow (120 ms)"), section="Navigation Feel"),
        ),
    ),
    DomainSpec(
        3, "system", "System", "preferences-system-symbolic", "/pref/system.cfg",
        (
            FieldSpec("owner", 12, "str", "Callsign", "Up to 12 characters", length=12, section="Identity & Time"),
            FieldSpec("tag", 24, "str", "Device Tag", "Up to 8 characters", length=8, section="Identity & Time"),
            FieldSpec("custom_model", 32, "str", "Model Name", "Custom label shown on screen", length=12, section="Identity & Time"),
            FieldSpec("radio_id", 8, "u32", "Radio ID", "Numeric operator or DMR ID", lo=0, hi=16_777_215, section="Identity & Time"),
            FieldSpec("tz_quarter", 7, "spin", "Time Zone", "Local UTC offset", lo=0, hi=104, section="Identity & Time"),
            FieldSpec("tx_lock", 4, "switch", "Transmit Lock", "Disable all radio transmission (receive-only)", section="Safety & Hardware"),
            FieldSpec("cpu_clock", 3, "choice", "Processor Clock", choices=("16 MHz", "24 MHz", "32 MHz", "48 MHz", "72 MHz"), section="Safety & Hardware", advanced=True),
            FieldSpec("uart_baud", 2, "choice", "Serial Baud Rate", choices=("115,200", "38,400", "230,400", "460,800", "921,600", "1.5 Mbps"), section="Safety & Hardware", advanced=True),
        ),
    ),
    DomainSpec(
        4, "battery", "Power", "battery-good-symbolic", "/pref/battery.cfg",
        (
            FieldSpec("battery_type", 1, "choice", "Battery Pack", choices=BATTERY_PACK_CHOICES, section="Power Management"),
            FieldSpec("power_profile", 3, "choice", "Power Mode", choices=("Power Saver", "Balanced", "Performance"), section="Power Management"),
            FieldSpec("auto_power_off_min", 4, "choice", "Auto Power Off", choices=("Off", "15 min", "30 min", "1 hour"), section="Power Management"),
            FieldSpec("charging_detect", 5, "switch", "Charge Detection", "Detect USB-C or cradle charging", section="Power Management"),
            FieldSpec("calib_tweak_mv", 6, "i16", "Voltage Trim (mV)", lo=-500, hi=500, step=10, section="Calibration", advanced=True),
            FieldSpec("low_bat_warn_mv", 8, "u16", "Low Battery Warning (mV)", lo=5500, hi=8400, step=50, section="Calibration", advanced=True),
            FieldSpec("low_bat_shut_mv", 10, "u16", "Shutdown Cutoff (mV)", lo=5000, hi=8000, step=50, section="Calibration", advanced=True),
        ),
    ),
    DomainSpec(
        5, "apps", "Launcher", "view-app-grid-symbolic", "/pref/apps.cfg",
        (
            FieldSpec("launcher_style", 1, "choice", "Home Style", choices=("Icon Grid", "List"), section="Home Screen"),
            FieldSpec("startup_app", 4, "choice", "Open on Startup", choices=("Home", "Radio", "Custom App"), section="Home Screen"),
            FieldSpec("show_numbers", 2, "switch", "Shortcut Numbers", "Show 1–6 keypad badges on tiles", section="Home Screen"),
            FieldSpec("show_labels", 3, "switch", "App Names", "Show labels beneath launcher icons", section="Home Screen"),
            FieldSpec("pager_policy", 6, "choice", "Memory Paging", choices=("Balanced", "Fast (1 KB Window)", "Max Concurrent"), section="Runtime", advanced=True),
            FieldSpec("swap_policy", 7, "choice", "Suspend Swap", choices=("Off", "Compressed SRAM", "Flash Suspend"), section="Runtime", advanced=True),
            FieldSpec("daemon_budget_ms", 12, "spin", "Background Tick Budget (ms)", lo=2, hi=16, section="Runtime", advanced=True),
            FieldSpec("hook_budget_ms", 13, "spin", "UI Hook Budget (ms)", lo=2, hi=32, section="Runtime", advanced=True),
            FieldSpec("max_strikes", 14, "spin", "Crash Quarantine Limit", lo=0, hi=3, section="Runtime", advanced=True),
            FieldSpec("zone_b_cache_kb", 15, "spin", "Page Cache Limit (KB)", lo=1, hi=4, section="Runtime", advanced=True),
        ),
    ),
)


def read_field_from_bytes(buf: bytes, f: FieldSpec) -> Any:
    """Decode one FieldSpec value from raw `/pref/*.cfg` struct bytes."""
    if f.kind in ("choice", "switch", "spin"):
        return buf[f.offset] if f.offset < len(buf) else 0
    if f.kind == "u32":
        return struct.unpack_from("<I", buf, f.offset)[0] if f.offset + 4 <= len(buf) else 0
    if f.kind == "i16":
        return struct.unpack_from("<h", buf, f.offset)[0] if f.offset + 2 <= len(buf) else 0
    if f.kind == "u16":
        return struct.unpack_from("<H", buf, f.offset)[0] if f.offset + 2 <= len(buf) else 0
    if f.kind == "str":
        raw = buf[f.offset : f.offset + f.length]
        return raw.split(b"\x00", 1)[0].decode("ascii", errors="ignore").rstrip(" ")
    return 0


def write_field_to_bytes(buf: bytearray, f: FieldSpec, value: Any) -> None:
    """Encode one FieldSpec value in-place into mutable `/pref/*.cfg` struct bytes."""
    if f.kind in ("choice", "switch", "spin"):
        if f.offset < len(buf):
            buf[f.offset] = max(0, min(255, int(value)))
    elif f.kind == "u32":
        if f.offset + 4 <= len(buf):
            struct.pack_into("<I", buf, f.offset, max(0, int(value)))
    elif f.kind == "i16":
        if f.offset + 2 <= len(buf):
            struct.pack_into("<h", buf, f.offset, max(-32768, min(32767, int(value))))
    elif f.kind == "u16":
        if f.offset + 2 <= len(buf):
            struct.pack_into("<H", buf, f.offset, max(0, min(65535, int(value))))
    elif f.kind == "str":
        if f.offset + f.length <= len(buf):
            enc = str(value).encode("ascii", errors="ignore")[: f.length]
            buf[f.offset : f.offset + f.length] = enc.ljust(f.length, b"\x00")


def read_system_lang_path(raw_sys: bytes) -> str:
    """Extract the active `/user/lang/<code>.lng` path from raw `SystemConfig` bytes (empty if English)."""
    if len(raw_sys) < SYS_OFF_LANG_PATH + SYS_LEN_LANG_PATH or raw_sys[SYS_OFF_LANG_ACTIVE] == 0:
        return ""
    return (
        raw_sys[SYS_OFF_LANG_PATH : SYS_OFF_LANG_PATH + SYS_LEN_LANG_PATH]
        .split(b"\x00", 1)[0]
        .decode("ascii", errors="ignore")
    )


def patch_system_lang(raw_sys: bytes, *, active: bool, lang_path: str = "") -> bytes:
    """Return updated `SystemConfig` bytes with `lang_active` and `lang_path` patched."""
    buf = bytearray(raw_sys)
    if len(buf) < SYS_OFF_LANG_PATH + SYS_LEN_LANG_PATH:
        return bytes(buf)
    buf[SYS_OFF_LANG_ACTIVE] = 1 if active else 0
    if active and lang_path:
        enc = lang_path.encode("ascii", errors="ignore")[: SYS_LEN_LANG_PATH - 1].ljust(SYS_LEN_LANG_PATH, b"\x00")
    else:
        enc = bytes(SYS_LEN_LANG_PATH)
    buf[SYS_OFF_LANG_PATH : SYS_OFF_LANG_PATH + SYS_LEN_LANG_PATH] = enc
    return bytes(buf)
