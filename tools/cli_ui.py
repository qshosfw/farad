#!/usr/bin/env python3
"""
Shared cross-platform CLI foundation for Farad developer tools.

Adheres to clig.dev, no-color.org, and POSIX/GNU CLI conventions:
  • Zero third-party dependencies (pure Python 3.11+ stdlib).
  • Respects NO_COLOR, FORCE_COLOR / CLICOLOR_FORCE, TERM=dumb, and TTY detection.
  • Enables Windows 10/11 VT100 ANSI sequences & safe UTF-8 console output automatically.
  • Routes diagnostics/warnings/errors to stderr and structured data to stdout.
  • Provides clean exit codes (0 OK, 1 error, 2 usage, 130 SIGINT).
"""

from __future__ import annotations

import ctypes
import os
import platform
import re
import shutil
import sys
import threading
import time
from pathlib import Path
from typing import Callable, Iterable, Sequence, TextIO

_ANSI_RE = re.compile(r"\x1b\[[0-9;]*m")


def strip_ansi(text: str) -> str:
    return _ANSI_RE.sub("", text)


def visible_len(text: str) -> int:
    return len(_ANSI_RE.sub("", text))

EXIT_OK = 0
EXIT_ERR = 1
EXIT_USAGE = 2
EXIT_SIGINT = 130

_INITIALIZED = False


def init_console() -> None:
    """Enable Windows VT100 ANSI support and safe UTF-8 stdio without crashing on legacy codepages."""
    global _INITIALIZED
    if _INITIALIZED:
        return
    _INITIALIZED = True

    if os.name == "nt":
        try:
            k32 = ctypes.windll.kernel32  # type: ignore[attr-defined]
            for handle_id in (-11, -12):  # STD_OUTPUT_HANDLE, STD_ERROR_HANDLE
                h = k32.GetStdHandle(handle_id)
                mode = ctypes.c_uint32()
                if k32.GetConsoleMode(h, ctypes.byref(mode)):
                    k32.SetConsoleMode(h, mode.value | 0x0004)  # ENABLE_VIRTUAL_TERMINAL_PROCESSING
        except Exception:
            pass

    for stream in (sys.stdout, sys.stderr):
        try:
            if hasattr(stream, "reconfigure"):
                enc = getattr(stream, "encoding", "") or ""
                if enc.lower().replace("-", "") != "utf8":
                    stream.reconfigure(encoding="utf-8", errors="replace")
        except Exception:
            pass


def supports_unicode(stream: TextIO | None = None) -> bool:
    s = stream or sys.stdout
    enc = (getattr(s, "encoding", None) or "utf-8").lower().replace("-", "")
    return enc in ("utf8", "utf16", "utf32")


def use_color(stream: TextIO | None = None) -> bool:
    """Honors NO_COLOR (no-color.org), FORCE_COLOR, TERM=dumb, and stream TTY state."""
    if os.environ.get("NO_COLOR") is not None and os.environ.get("NO_COLOR") != "":
        return False
    if os.environ.get("FORCE_COLOR") or os.environ.get("CLICOLOR_FORCE"):
        return True
    if os.environ.get("TERM", "").lower() == "dumb":
        return False
    s = stream or sys.stdout
    try:
        return bool(s.isatty())
    except Exception:
        return False


def term_width(default: int = 80) -> int:
    try:
        return max(56, min(110, shutil.get_terminal_size((default, 24)).columns))
    except Exception:
        return default


# Dynamic ANSI code accessors
class _Ansi:
    RESET   = "\033[0m"
    BOLD    = "\033[1m"
    DIM     = "\033[2m"
    INVERT  = "\033[7m"
    RED     = "\033[31m"
    GREEN   = "\033[32m"
    YELLOW  = "\033[33m"
    BLUE    = "\033[34m"
    MAGENTA = "\033[35m"
    CYAN    = "\033[36m"
    WHITE   = "\033[37m"
    GRAY    = "\033[90m"


def style(text: str, *codes: str, stream: TextIO | None = None) -> str:
    if not codes or not use_color(stream):
        return text
    return f"{''.join(codes)}{text}{_Ansi.RESET}"


def bold(text: str, stream: TextIO | None = None) -> str: return style(text, _Ansi.BOLD, stream=stream)
def dim(text: str, stream: TextIO | None = None) -> str: return style(text, _Ansi.DIM, stream=stream)
def cyan(text: str, stream: TextIO | None = None) -> str: return style(text, _Ansi.CYAN, stream=stream)
def green(text: str, stream: TextIO | None = None) -> str: return style(text, _Ansi.GREEN, stream=stream)
def yellow(text: str, stream: TextIO | None = None) -> str: return style(text, _Ansi.YELLOW, stream=stream)
def red(text: str, stream: TextIO | None = None) -> str: return style(text, _Ansi.RED, stream=stream)
def blue(text: str, stream: TextIO | None = None) -> str: return style(text, _Ansi.BLUE, stream=stream)
def magenta(text: str, stream: TextIO | None = None) -> str: return style(text, _Ansi.MAGENTA, stream=stream)
def gray(text: str, stream: TextIO | None = None) -> str: return style(text, _Ansi.GRAY, stream=stream)


def ansi_map(stream: TextIO | None = None) -> dict[str, str]:
    """Return a dict of ANSI codes (empty strings when color is disabled)."""
    on = use_color(stream)
    return {
        "RESET": _Ansi.RESET if on else "",
        "BOLD": _Ansi.BOLD if on else "",
        "DIM": _Ansi.DIM if on else "",
        "INVERT": _Ansi.INVERT if on else "",
        "RED": _Ansi.RED if on else "",
        "GREEN": _Ansi.GREEN if on else "",
        "YELLOW": _Ansi.YELLOW if on else "",
        "BLUE": _Ansi.BLUE if on else "",
        "MAGENTA": _Ansi.MAGENTA if on else "",
        "CYAN": _Ansi.CYAN if on else "",
        "WHITE": _Ansi.WHITE if on else "",
        "GRAY": _Ansi.GRAY if on else "",
    }


def header(title: str, subtitle: str | None = None, *, stream: TextIO | None = None) -> None:
    init_console()
    out = stream or sys.stdout
    uni = supports_unicode(out)
    bolt = "⚡ " if uni else ">> "
    rule_ch = "─" if uni else "-"
    width = min(72, term_width() - 4)
    print(f"\n  {style(bolt + title, _Ansi.BOLD, _Ansi.CYAN, stream=out)}", file=out)
    if subtitle:
        print(f"  {style(subtitle, _Ansi.GRAY, stream=out)}", file=out)
    print(f"  {style(rule_ch * width, _Ansi.GRAY, stream=out)}", file=out)


def section(title: str, *, stream: TextIO | None = None) -> None:
    out = stream or sys.stdout
    print(f"\n  {style(title, _Ansi.BOLD, _Ansi.WHITE, stream=out)}", file=out)


def _badge(label: str, color: str, stream: TextIO) -> str:
    return style(f" {label:^5} ", color, _Ansi.INVERT, stream=stream)


def ok(msg: str, *, stream: TextIO | None = None) -> None:
    out = stream or sys.stdout
    print(f" {_badge('OK', _Ansi.GREEN, out)} {msg}", file=out)


def info(msg: str, *, stream: TextIO | None = None) -> None:
    out = stream or sys.stdout
    print(f" {_badge('INFO', _Ansi.BLUE, out)} {msg}", file=out)


def step(tag: str, msg: str, *, stream: TextIO | None = None) -> None:
    out = stream or sys.stdout
    print(f" {_badge(tag[:5].upper(), _Ansi.CYAN, out)} {msg}", file=out)


def warn(msg: str, *, stream: TextIO | None = None) -> None:
    out = stream or sys.stderr
    print(f" {_badge('WARN', _Ansi.YELLOW, out)} {msg}", file=out)


def err(msg: str, *, stream: TextIO | None = None) -> None:
    out = stream or sys.stderr
    print(f" {_badge('FAIL', _Ansi.RED, out)} {msg}", file=out)


def kv(label: str, value: str, *, width: int = 16, stream: TextIO | None = None) -> None:
    out = stream or sys.stdout
    print(f"  {style(f'{label:<{width}}', _Ansi.GRAY, stream=out)} {value}", file=out)


def _pad(text: str, width: int, right: bool = False) -> str:
    pad = max(0, width - visible_len(text))
    return (" " * pad + text) if right else (text + " " * pad)


def table(
    headers: Sequence[str],
    rows: Iterable[Sequence[object]],
    *,
    right_align: Sequence[int] = (),
    indent: str = "  ",
    stream: TextIO | None = None,
) -> None:
    out = stream or sys.stdout
    mat = [[str(c) for c in r] for r in rows]
    widths = [visible_len(h) for h in headers]
    for r in mat:
        for i, cell in enumerate(r):
            if i < len(widths):
                widths[i] = max(widths[i], visible_len(cell))
    ra = set(right_align)
    uni = supports_unicode(out)

    hdr_cells = [
        _pad(h, widths[i], i in ra)
        for i, h in enumerate(headers)
    ]
    print(indent + style("  ".join(hdr_cells), _Ansi.BOLD, _Ansi.CYAN, stream=out), file=out)
    sep = ("─" if uni else "-") * (sum(widths) + 2 * (len(widths) - 1))
    print(indent + style(sep, _Ansi.GRAY, stream=out), file=out)
    for r in mat:
        cells = [
            _pad(r[i], widths[i], i in ra)
            for i in range(len(headers))
        ]
        print(indent + "  ".join(cells), file=out)


def delta_bytes(delta: int | None, *, stream: TextIO | None = None) -> str:
    """Format a signed byte delta with semantic color (negative=green saving, positive=red growth)."""
    if delta is None or delta == 0:
        return ""
    if delta < 0:
        return style(f" ({delta:+,} B)", _Ansi.GREEN, _Ansi.BOLD, stream=stream)
    return style(f" ({delta:+,} B)", _Ansi.RED, _Ansi.BOLD, stream=stream)


def memory_bar(
    label: str,
    used: int,
    total: int,
    *,
    width: int = 30,
    delta: int | None = None,
    stream: TextIO | None = None,
) -> str:
    """Render a crisp single-line memory gauge with utilization color and optional build delta."""
    out = stream or sys.stdout
    pct = (used / total) * 100.0 if total > 0 else 0.0
    filled = max(0, min(width, int(round(width * (pct / 100.0)))))
    empty = width - filled
    col = _Ansi.GREEN
    if pct > 75.0:
        col = _Ansi.YELLOW
    if pct > 90.0:
        col = _Ansi.RED
    uni = supports_unicode(out)
    bar = ("█" * filled + "░" * empty) if uni else ("#" * filled + "." * empty)
    remaining = total - used
    rem_txt = f"{remaining:,} B free" if remaining >= 0 else style(f"{-remaining:,} B OVER", _Ansi.RED, _Ansi.BOLD, stream=out)
    d_txt = delta_bytes(delta, stream=out)
    return (
        f"  {style(f'{label:<6}', _Ansi.BOLD, stream=out)} "
        f"{style(f'[{bar}]', col, stream=out)} "
        f"{style(f'{pct:5.1f}%', _Ansi.BOLD, stream=out)}  "
        f"{used:,} / {total:,} B {style(f'({rem_txt})', _Ansi.GRAY, stream=out)}{d_txt}"
    )


def timing_strip(stages: Sequence[tuple[str, float]], *, stream: TextIO | None = None) -> str:
    """Format a compact pipeline timing breakdown line."""
    out = stream or sys.stdout
    sep = " · " if supports_unicode(out) else " | "
    parts = [f"{style(k, _Ansi.GRAY, stream=out)} {style(f'{v:.2f}s', _Ansi.WHITE, stream=out)}" for k, v in stages]
    return "  " + sep.join(parts)


class LiveStep:
    """Threaded Braille spinner with live status updates & elapsed timer on TTY.

    Gracefully degrades to clean static lines when stdout is piped, in CI, or NO_COLOR=1.
    """

    _FRAMES_UNI = ("⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏")
    _FRAMES_ASCII = ("|", "/", "-", "\\")

    def __init__(self, tag: str, message: str, *, stream: TextIO | None = None, quiet: bool = False) -> None:
        self.tag = tag[:5].upper()
        self._message = message
        self._detail = ""
        self._out = stream or sys.stdout
        self._quiet = quiet
        self._tty = (not quiet) and use_color(self._out) and bool(getattr(self._out, "isatty", lambda: False)())
        self._stop = threading.Event()
        self._lock = threading.Lock()
        self._thread: threading.Thread | None = None
        self._t0 = 0.0
        self._done_state: tuple[str, str] | None = None

    def __enter__(self) -> "LiveStep":
        self._t0 = time.monotonic()
        if self._quiet:
            return self
        if self._tty:
            self._thread = threading.Thread(target=self._spin_loop, daemon=True)
            self._thread.start()
        else:
            step(self.tag, self._message, stream=self._out)
        return self

    def update(self, detail: str) -> None:
        with self._lock:
            self._detail = detail

    def finish(self, ok_status: bool = True, message: str | None = None) -> float:
        elapsed = time.monotonic() - self._t0
        self._done_state = ("OK" if ok_status else "FAIL", message or self._message)
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=0.5)
            self._thread = None
        if not self._quiet:
            if self._tty:
                self._out.write("\r\033[2K")
            icon = "✓" if (ok_status and supports_unicode(self._out)) else ("✗" if supports_unicode(self._out) else ("+" if ok_status else "!"))
            col = _Ansi.GREEN if ok_status else _Ansi.RED
            badge = _badge(self.tag, _Ansi.CYAN if ok_status else _Ansi.RED, self._out)
            msg = message or self._message
            dur = style(f"({elapsed:.2f}s)", _Ansi.GRAY, stream=self._out)
            print(f" {badge} {style(icon, col, _Ansi.BOLD, stream=self._out)} {msg} {dur}", file=self._out)
            self._out.flush()
        return elapsed

    def _spin_loop(self) -> None:
        frames = self._FRAMES_UNI if supports_unicode(self._out) else self._FRAMES_ASCII
        idx = 0
        max_w = max(56, term_width() - 2)
        while not self._stop.is_set():
            elapsed = time.monotonic() - self._t0
            with self._lock:
                msg = self._message
                det = self._detail
            frame = style(frames[idx % len(frames)], _Ansi.CYAN, _Ansi.BOLD, stream=self._out)
            badge = _badge(self.tag, _Ansi.BLUE, self._out)
            tail = f" · {det}" if det else ""
            raw_line = f" {badge} {frame} {msg}{tail} ({elapsed:.1f}s)"
            if visible_len(raw_line) > max_w:
                trim = max(8, max_w - visible_len(f" {badge} {frame} {msg} ({elapsed:.1f}s)") - 6)
                tail = f" · {det[:trim]}…" if (det and trim > 4) else ""
            line = f"\r\033[2K {badge} {frame} {msg}{style(tail, _Ansi.GRAY, stream=self._out)} {style(f'({elapsed:.1f}s)', _Ansi.GRAY, stream=self._out)}"
            try:
                self._out.write(line)
                self._out.flush()
            except Exception:
                break
            idx += 1
            self._stop.wait(0.08)

    def __exit__(self, exc_type, exc, tb) -> None:
        if self._done_state is None:
            self.finish(ok_status=(exc_type is None))


def progress_bar(
    current: int,
    total: int,
    *,
    width: int = 28,
    stats: str | None = None,
    stream: TextIO | None = None,
) -> str:
    out = stream or sys.stdout
    pct = (current / total) * 100.0 if total > 0 else 0.0
    val = max(0.0, min(100.0, pct))
    filled = int(width * val / 100.0)
    empty = width - filled
    uni = supports_unicode(out)
    bar = ("█" * filled + "░" * empty) if uni else ("#" * filled + "." * empty)
    col = _Ansi.GREEN if val > 60.0 else _Ansi.CYAN
    st = style(f" ({stats})", _Ansi.GRAY, stream=out) if stats else ""
    cnt = style(f" ({current}/{total})", _Ansi.GRAY, stream=out)
    return f"{style(f'[{bar}]', col, stream=out)} {style(f'{val:5.1f}%', _Ansi.BOLD, stream=out)}{st}{cnt}"


def cargo_env(extra: dict[str, str] | None = None) -> dict[str, str]:
    """Return a cross-platform subprocess environment with ~/.cargo/bin on PATH using os.pathsep."""
    env = os.environ.copy()
    cargo_bin = str(Path.home() / ".cargo" / "bin")
    cur_path = env.get("PATH", "")
    if cargo_bin not in cur_path.split(os.pathsep):
        env["PATH"] = f"{cargo_bin}{os.pathsep}{cur_path}" if cur_path else cargo_bin
    if extra:
        env.update(extra)
    return env


def is_usb_serial_device(device: str) -> bool:
    """Cross-platform check for common USB serial device names on Linux, macOS, and Windows."""
    low = device.lower()
    sys_name = platform.system()
    if sys_name == "Windows":
        return low.startswith("com")
    if sys_name == "Darwin":
        return "usbmodem" in low or "usbserial" in low or "slab_usbtouart" in low
    return "ttyacm" in low or "ttyusb" in low


def run_main(fn: Callable[[], int]) -> None:
    """Run a CLI main() with cross-platform console init and clean SIGINT/BrokenPipe exit codes."""
    init_console()
    try:
        code = fn()
        sys.exit(int(code) if isinstance(code, int) else EXIT_OK)
    except KeyboardInterrupt:
        print("", file=sys.stderr)
        warn("Interrupted by user (Ctrl+C)")
        sys.exit(EXIT_SIGINT)
    except BrokenPipeError:
        try:
            sys.stdout.close()
        except Exception:
            pass
        sys.exit(EXIT_OK)
