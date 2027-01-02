"""Farad Dock UI Localization (i18n) engine, locale loader & flag metadata.

Supports all 13 Farad OS languages (en, es, fr, de, it, pt, pl, nl, ru, uk, el, ja, zh)
plus 'auto' (follows LC_ALL / LANG / locale.getlocale). Zero external dependencies.
External JSON catalogs live under `farad_dock/locales/<lang>.json` and are lazy-loaded.
"""

from __future__ import annotations

import json
import locale
import os
from pathlib import Path
from typing import Any, Mapping

# (code, native_name, english_name) — 1-to-1 with firmware assets/lang/*.toml + en
SUPPORTED_LANGUAGES: tuple[tuple[str, str, str], ...] = (
    ("auto", "Follow System", "Auto"),
    ("en", "English", "English"),
    ("es", "Español", "Spanish"),
    ("fr", "Français", "French"),
    ("de", "Deutsch", "German"),
    ("it", "Italiano", "Italian"),
    ("pt", "Português", "Portuguese"),
    ("pl", "Polski", "Polish"),
    ("nl", "Nederlands", "Dutch"),
    ("ru", "Русский", "Russian"),
    ("uk", "Українська", "Ukrainian"),
    ("el", "Ελληνικά", "Greek"),
    ("ja", "日本語", "Japanese"),
    ("zh", "简体中文", "Chinese"),
)

LANGUAGE_FLAGS: Mapping[str, str] = {
    "auto": "🌐",
    "en": "🇬🇧",
    "es": "🇪🇸",
    "fr": "🇫🇷",
    "de": "🇩🇪",
    "it": "🇮🇹",
    "pt": "🇵🇹",
    "pl": "🇵🇱",
    "nl": "🇳🇱",
    "ru": "🇷🇺",
    "uk": "🇺🇦",
    "el": "🇬🇷",
    "ja": "🇯🇵",
    "zh": "🇨🇳",
}

_LOCALES_DIR: Path = Path(__file__).resolve().parent.parent / "locales"
_SUPPORTED_CODES: frozenset[str] = frozenset(c for c, _, _ in SUPPORTED_LANGUAGES if c != "auto")
_LANG_META: Mapping[str, tuple[str, str]] = {c: (native, eng) for c, native, eng in SUPPORTED_LANGUAGES}

_CATALOG_CACHE: dict[str, dict[str, str]] = {}
_REVERSE_CACHE: dict[str, dict[str, str]] = {}
_active_lang: str = "en"


def _load_catalog(code: str) -> dict[str, str]:
    if code == "en" or code not in _SUPPORTED_CODES:
        return {}
    cached = _CATALOG_CACHE.get(code)
    if cached is not None:
        return cached
    path = _LOCALES_DIR / f"{code}.json"
    if not path.is_file():
        _CATALOG_CACHE[code] = {}
        return {}
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
        data = {str(k): str(v) for k, v in raw.items()} if isinstance(raw, dict) else {}
    except Exception:
        data = {}
    _CATALOG_CACHE[code] = data
    return data


def _reverse_catalog(code: str) -> dict[str, str]:
    if code == "en" or code not in _SUPPORTED_CODES:
        return {}
    rev = _REVERSE_CACHE.get(code)
    if rev is not None:
        return rev
    cat = _load_catalog(code)
    rev = {v: k for k, v in cat.items() if v}
    _REVERSE_CACHE[code] = rev
    return rev


def detect_system_language() -> str:
    """Resolve the OS locale to a supported 2-letter Farad Dock language code."""
    for env_key in ("LC_ALL", "LC_MESSAGES", "LANG"):
        raw = os.environ.get(env_key, "").strip()
        if raw and raw.lower() not in ("c", "posix"):
            code = raw.split(".", 1)[0].split("_", 1)[0].split("-", 1)[0].lower()
            if code in _SUPPORTED_CODES:
                return code
    try:
        loc = locale.getlocale()[0] or ""
        code = loc.split("_", 1)[0].split("-", 1)[0].lower()
        if code in _SUPPORTED_CODES:
            return code
    except Exception:
        pass
    return "en"


def set_language(code: str | None) -> str:
    """Set the active Dock UI language ('auto' or a supported 2-letter/region code like 'zhCN')."""
    global _active_lang
    c = (code or "auto").strip().lower()
    if c == "auto":
        _active_lang = detect_system_language()
    elif c in _SUPPORTED_CODES:
        _active_lang = c
    elif len(c) >= 2 and c[:2] in _SUPPORTED_CODES:
        _active_lang = c[:2]
    else:
        _active_lang = "en"
    return _active_lang


def current_language() -> str:
    return _active_lang


def available_languages() -> tuple[tuple[str, str, str], ...]:
    return SUPPORTED_LANGUAGES


def language_flag(code: str) -> str:
    """Return the Unicode flag emoji for a Farad language code."""
    c = (code or "en").strip().lower()
    return LANGUAGE_FLAGS.get(c, LANGUAGE_FLAGS.get(c[:2], "🌐"))


def language_label(code: str, *, include_flag: bool = False) -> str:
    """Format a human-readable native label for a language code."""
    c = (code or "auto").strip().lower()
    native, eng = _LANG_META.get(c, (c.upper(), c.upper()))
    if c == "auto":
        text = tr("Follow System")
    elif native != eng:
        text = f"{native} ({eng})"
    else:
        text = native
    return f"{language_flag(c)} {text}" if include_flag else text


def catalog_for(code: str) -> Mapping[str, str]:
    return _load_catalog(code)


def tr(text: str, **kwargs: Any) -> str:
    """Translate a Dock UI string using the active language catalog, falling back to English."""
    out = text if _active_lang == "en" else _load_catalog(_active_lang).get(text, text)
    if kwargs:
        try:
            return out.format(**kwargs)
        except Exception:
            return out
    return out


def trn(singular: str, plural: str, count: int, **kwargs: Any) -> str:
    """Translate a singular/plural UI string with safe `{count}` formatting."""
    base = singular if count == 1 else plural
    return tr(base, count=count, **kwargs)


def retranslate(text: str, from_lang: str) -> str:
    """Map an already-translated string from `from_lang` back to English and into `_active_lang`."""
    if not text or from_lang == _active_lang:
        return text
    key = text if from_lang == "en" else _reverse_catalog(from_lang).get(text, text)
    return tr(key)
