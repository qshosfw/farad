"""Live zero-flicker GTK4/Adwaita widget-tree retranslator for Farad Dock.

Walks any GTK4 widget hierarchy and updates visible text properties (labels, titles,
subtitles, descriptions, tooltips, placeholders, banner button labels) in place when
the user switches interface language, preserving scroll position and live state.
"""

from __future__ import annotations

from typing import Any

from ...core.i18n import _reverse_catalog, tr


def _update_prop(widget: Any, getter: str, setter: str, prev_lang: str) -> None:
    get_fn = getattr(widget, getter, None)
    set_fn = getattr(widget, setter, None)
    if not callable(get_fn) or not callable(set_fn):
        return
    try:
        cur = get_fn()
    except Exception:
        return
    if not isinstance(cur, str) or not cur:
        return
    cache: dict[str, str] = getattr(widget, "_farad_tr_keys", None)
    if cache is None:
        cache = {}
        try:
            setattr(widget, "_farad_tr_keys", cache)
        except Exception:
            cache = {}
    if getter in cache:
        nxt = tr(cache[getter])
    else:
        key = cur if prev_lang == "en" else _reverse_catalog(prev_lang).get(cur, cur)
        cache[getter] = key
        nxt = tr(key)
    if nxt != cur:
        try:
            set_fn(nxt)
        except Exception:
            pass


def retranslate_widget_tree(root: Any, prev_lang: str) -> None:
    """Recursively retranslate visible GTK4/Adwaita text properties under `root`."""
    if root is None:
        return
    stack: list[Any] = [root]
    seen: set[int] = set()

    while stack:
        w = stack.pop()
        wid = id(w)
        if wid in seen:
            continue
        seen.add(wid)

        _update_prop(w, "get_label", "set_label", prev_lang)
        _update_prop(w, "get_title", "set_title", prev_lang)
        _update_prop(w, "get_subtitle", "set_subtitle", prev_lang)
        _update_prop(w, "get_description", "set_description", prev_lang)
        _update_prop(w, "get_tooltip_text", "set_tooltip_text", prev_lang)
        _update_prop(w, "get_placeholder_text", "set_placeholder_text", prev_lang)
        _update_prop(w, "get_button_label", "set_button_label", prev_lang)

        # Traverse standard GTK4 child chain
        get_first = getattr(w, "get_first_child", None)
        if callable(get_first):
            try:
                child = get_first()
                while child is not None:
                    stack.append(child)
                    child = child.get_next_sibling()
            except Exception:
                pass

        # Traverse Adw.TabView pages (including non-active tabs!)
        get_n_pages = getattr(w, "get_n_pages", None)
        get_nth_page = getattr(w, "get_nth_page", None)
        if callable(get_n_pages) and callable(get_nth_page):
            try:
                for i in range(int(get_n_pages())):
                    page = get_nth_page(i)
                    if page is not None:
                        p_child = getattr(page, "get_child", lambda: None)()
                        if p_child is not None:
                            stack.append(p_child)
            except Exception:
                pass

        # Traverse attached popovers on Gtk.MenuButton
        get_pop = getattr(w, "get_popover", None)
        if callable(get_pop):
            try:
                pop = get_pop()
                if pop is not None:
                    stack.append(pop)
            except Exception:
                pass
