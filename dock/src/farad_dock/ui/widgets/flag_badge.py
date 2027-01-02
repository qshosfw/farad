"""Crisp Cairo-rendered vector flag badges for Farad Dock's GNOME HIG language picker.

Draws rounded 22x15 px vector flags for all 13 Farad firmware languages without relying
on system color emoji fonts.
"""

from __future__ import annotations

import math
from typing import Any

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gtk  # noqa: E402


def _clip_rounded(cr: Any, w: float, h: float, r: float = 3.2) -> None:
    cr.new_sub_path()
    cr.arc(w - r, r, r, -math.pi / 2.0, 0.0)
    cr.arc(w - r, h - r, r, 0.0, math.pi / 2.0)
    cr.arc(r, h - r, r, math.pi / 2.0, math.pi)
    cr.arc(r, r, r, math.pi, 1.5 * math.pi)
    cr.close_path()


def _hstripes(cr: Any, w: float, h: float, colors: tuple[tuple[float, float, float], ...]) -> None:
    sh = h / len(colors)
    for i, rgb in enumerate(colors):
        cr.set_source_rgb(*rgb)
        cr.rectangle(0.0, i * sh, w, sh + 0.5)
        cr.fill()


def _vstripes(cr: Any, w: float, h: float, colors: tuple[tuple[float, float, float], ...]) -> None:
    sw = w / len(colors)
    for i, rgb in enumerate(colors):
        cr.set_source_rgb(*rgb)
        cr.rectangle(i * sw, 0.0, sw + 0.5, h)
        cr.fill()


def draw_flag(cr: Any, code: str, w: float, h: float) -> None:
    """Paint a rounded vector flag for `code` into Cairo context `cr`."""
    c = (code or "auto").strip().lower()
    cr.save()
    _clip_rounded(cr, w, h)
    cr.clip_preserve()

    if c == "en":
        # Union Jack (clean geometric approximation)
        cr.set_source_rgb(0.04, 0.14, 0.45)
        cr.rectangle(0, 0, w, h)
        cr.fill()
        cr.set_source_rgb(1.0, 1.0, 1.0)
        cr.set_line_width(h * 0.24)
        cr.move_to(0, 0); cr.line_to(w, h); cr.stroke()
        cr.move_to(w, 0); cr.line_to(0, h); cr.stroke()
        cr.set_source_rgb(0.80, 0.08, 0.17)
        cr.set_line_width(h * 0.11)
        cr.move_to(0, 0); cr.line_to(w, h); cr.stroke()
        cr.move_to(w, 0); cr.line_to(0, h); cr.stroke()
        cr.set_source_rgb(1.0, 1.0, 1.0)
        cr.rectangle(w * 0.40, 0, w * 0.20, h)
        cr.rectangle(0, h * 0.36, w, h * 0.28)
        cr.fill()
        cr.set_source_rgb(0.80, 0.08, 0.17)
        cr.rectangle(w * 0.44, 0, w * 0.12, h)
        cr.rectangle(0, h * 0.42, w, h * 0.16)
        cr.fill()
    elif c == "es":
        cr.set_source_rgb(0.77, 0.11, 0.15)
        cr.rectangle(0, 0, w, h)
        cr.fill()
        cr.set_source_rgb(0.98, 0.77, 0.09)
        cr.rectangle(0, h * 0.25, w, h * 0.50)
        cr.fill()
    elif c == "fr":
        _vstripes(cr, w, h, ((0.0, 0.15, 0.58), (0.98, 0.98, 0.98), (0.88, 0.16, 0.20)))
    elif c == "de":
        _hstripes(cr, w, h, ((0.10, 0.10, 0.12), (0.82, 0.10, 0.14), (0.99, 0.80, 0.05)))
    elif c == "it":
        _vstripes(cr, w, h, ((0.0, 0.55, 0.27), (0.98, 0.98, 0.98), (0.82, 0.14, 0.20)))
    elif c == "pt":
        cr.set_source_rgb(0.0, 0.40, 0.20)
        cr.rectangle(0, 0, w * 0.40, h)
        cr.fill()
        cr.set_source_rgb(0.84, 0.12, 0.15)
        cr.rectangle(w * 0.40, 0, w * 0.60, h)
        cr.fill()
        cr.set_source_rgb(0.99, 0.82, 0.12)
        cr.arc(w * 0.40, h * 0.50, h * 0.19, 0, 2 * math.pi)
        cr.fill()
    elif c == "pl":
        _hstripes(cr, w, h, ((0.98, 0.98, 0.98), (0.86, 0.08, 0.22)))
    elif c == "nl":
        _hstripes(cr, w, h, ((0.68, 0.11, 0.16), (0.98, 0.98, 0.98), (0.13, 0.27, 0.54)))
    elif c == "ru":
        _hstripes(cr, w, h, ((0.98, 0.98, 0.98), (0.0, 0.22, 0.65), (0.84, 0.17, 0.12)))
    elif c == "uk":
        _hstripes(cr, w, h, ((0.0, 0.36, 0.73), (1.0, 0.84, 0.0)))
    elif c == "el":
        stripe_h = h / 9.0
        for i in range(9):
            cr.set_source_rgb(0.05, 0.37, 0.69) if i % 2 == 0 else cr.set_source_rgb(0.98, 0.98, 0.98)
            cr.rectangle(0, i * stripe_h, w, stripe_h + 0.4)
            cr.fill()
        cw = h * 5.0 / 9.0
        cr.set_source_rgb(0.05, 0.37, 0.69)
        cr.rectangle(0, 0, cw, cw)
        cr.fill()
        cr.set_source_rgb(0.98, 0.98, 0.98)
        cr.rectangle(cw * 0.40, 0, cw * 0.20, cw)
        cr.rectangle(0, cw * 0.40, cw, cw * 0.20)
        cr.fill()
    elif c == "ja":
        cr.set_source_rgb(0.98, 0.98, 0.98)
        cr.rectangle(0, 0, w, h)
        cr.fill()
        cr.set_source_rgb(0.74, 0.0, 0.18)
        cr.arc(w * 0.50, h * 0.50, h * 0.29, 0, 2 * math.pi)
        cr.fill()
    elif c == "zh":
        cr.set_source_rgb(0.87, 0.16, 0.06)
        cr.rectangle(0, 0, w, h)
        cr.fill()
        cr.set_source_rgb(1.0, 0.87, 0.0)
        cr.arc(w * 0.24, h * 0.32, h * 0.14, 0, 2 * math.pi)
        cr.fill()
        for px, py in ((0.41, 0.17), (0.47, 0.28), (0.47, 0.42), (0.41, 0.52)):
            cr.arc(w * px, h * py, h * 0.05, 0, 2 * math.pi)
            cr.fill()
    else:
        # 'auto': clean Adwaita-toned globe badge
        cr.set_source_rgb(0.20, 0.46, 0.78)
        cr.rectangle(0, 0, w, h)
        cr.fill()
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.90)
        cr.set_line_width(1.1)
        cx, cy, r = w * 0.50, h * 0.50, h * 0.34
        cr.arc(cx, cy, r, 0, 2 * math.pi)
        cr.stroke()
        cr.move_to(cx - r, cy); cr.line_to(cx + r, cy); cr.stroke()
        cr.move_to(cx, cy - r); cr.line_to(cx, cy + r); cr.stroke()

    # Subtle 1 px border so light flags remain crisp on both light and dark Adwaita themes
    _clip_rounded(cr, w, h)
    cr.set_source_rgba(0.50, 0.50, 0.50, 0.32)
    cr.set_line_width(1.0)
    cr.stroke()
    cr.restore()


def make_flag_badge(code: str, width: int = 22, height: int = 15) -> Gtk.DrawingArea:
    """Create a Gtk.DrawingArea displaying the rounded vector flag for `code`."""
    da = Gtk.DrawingArea(valign=Gtk.Align.CENTER)
    da.set_content_width(width)
    da.set_content_height(height)
    da.set_draw_func(lambda _a, cr, w, h, c=code: draw_flag(cr, c, float(w), float(h)))
    return da
