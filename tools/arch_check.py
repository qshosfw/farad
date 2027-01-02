#!/usr/bin/env python3
"""Farad Architectural & Package Safety Gate (`tools/arch_check.py`).

Catches systemic runtime/ABI/schema bugs BEFORE build or release:
  1. Nested P1 v2 `call_page`/`call_paged` inside non-root page blocks (1-way cache self-eviction -> BadPtr).
  2. Settings `SPECS` / `CAT_SLICES` / `CHOICE_ITEMS` schema alignment (catches off-by-one rows & blank values).
  3. Unconditional `api.flush()` inside `KRX_OP_EXIT` handlers (catches 150-300 ms exit lag).
  4. Daemon-aware KRX SRAM arena & coexistence budget (`tools/arena_budget.py`).
  5. Firmware architectural invariants (`tools/check_firmware_invariants.py`).
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def check_nested_p1_calls() -> list[str]:
    """Flag nested `call_page`/`call_paged` calls inside P1 v2 page_*.rs blocks."""
    errors: list[str] = []
    # Match calls like `call_page(api, ...)` or `call_paged(api, ...)` inside page_*.rs
    call_re = re.compile(r"\bcall_page(?:d)?\s*\(")
    for toml_path in sorted((ROOT / "packages").glob("*/*/krx.toml")):
        txt = toml_path.read_text(encoding="utf-8", errors="ignore")
        if 'runtime = "paged"' not in txt:
            continue
        pkg_dir = toml_path.parent
        rel_pkg = pkg_dir.relative_to(ROOT / "packages")
        for page_rs in sorted((pkg_dir / "src").glob("page_*.rs")):
            src = page_rs.read_text(encoding="utf-8", errors="ignore")
            for lineno, line in enumerate(src.splitlines(), 1):
                code = line.split("//", 1)[0]
                if call_re.search(code) and "fn call_page" not in code:
                    errors.append(
                        f"nested P1 call in {rel_pkg}/src/{page_rs.name}:{lineno} "
                        f"(use `chain_page` or `queue_blk` to avoid 1-way self-eviction BadPtr)"
                    )
    return errors


def check_settings_schema() -> list[str]:
    """Verify Settings `SPECS`, `CAT_SLICES`, and `CHOICE_ITEMS` stay 100% index-aligned."""
    errors: list[str] = []
    cat_rs = (ROOT / "packages/core/settings/src/page_cat_render.rs").read_text(encoding="utf-8")
    shared_rs = (ROOT / "packages/core/settings/src/shared.rs").read_text(encoding="utf-8")
    choices_rs = (ROOT / "packages/core/settings/src/page_choices.rs").read_text(encoding="utf-8")

    # Parse SPECS items in order
    specs_m = re.search(r"const SPECS:\s*&\[ItemSpec\]\s*=\s*&\[(.*?)\];", cat_rs, re.S)
    if not specs_m:
        return ["settings: could not locate SPECS table in page_cat_render.rs"]
    specs: list[tuple[str, str, str]] = []
    for m in re.finditer(
        r'ItemSpec::(toggle|number|choice|action)\("([^"]+)",\s*([^,)]+)',
        specs_m.group(1),
    ):
        specs.append((m.group(1), m.group(2), m.group(3).strip()))

    # Verify CAT_SLICES bounds
    slices_m = re.search(r"pub const CAT_SLICES:.*?=\s*\[(.*?)\];", shared_rs, re.S)
    if slices_m:
        for idx, m in enumerate(re.finditer(r"\((\d+),\s*(\d+)\)", slices_m.group(1))):
            start, count = int(m.group(1)), int(m.group(2))
            if count > 0 and start + count > len(specs):
                errors.append(
                    f"settings: CAT_SLICES[{idx}]=({start},{count}) exceeds SPECS.len()={len(specs)}"
                )

    # Verify CHOICE_ITEMS indices match SPECS choice items (0..len(specs))
    ch_m = re.search(r"const CHOICE_ITEMS:.*?=\s*\[(.*?)\];", choices_rs, re.S)
    if ch_m:
        for m in re.finditer(r"\((\d+),\s*(prop::[A-Z0-9_]+),\s*([A-Z0-9_]+)\)", ch_m.group(1)):
            idx = int(m.group(1))
            prop_name = m.group(2)
            if idx < len(specs):
                kind, label, spec_prop = specs[idx]
                if kind != "choice" or spec_prop != prop_name:
                    errors.append(
                        f"settings: CHOICE_ITEMS index {idx} expects ({prop_name}) "
                        f"but SPECS[{idx}] is {kind}('{label}', {spec_prop})"
                    )
    return errors


def check_exit_flush_lag() -> list[str]:
    """Ensure core apps guard `api.flush()` inside `KRX_OP_EXIT` with a dirty check."""
    errors: list[str] = []
    for main_rs in sorted((ROOT / "packages/core").glob("*/src/main.rs")):
        src = main_rs.read_text(encoding="utf-8", errors="ignore")
        m = re.search(r"KRX_OP_EXIT\s*=>\s*\{([^}]*)\}", src, re.S)
        if m and "api.flush()" in m.group(1) and "dirty" not in m.group(1):
            rel = main_rs.relative_to(ROOT)
            errors.append(f"unconditional api.flush() in {rel} KRX_OP_EXIT (causes exit lag)")
    return errors


def main() -> int:
    failures: list[str] = []

    p1_errs = check_nested_p1_calls()
    if p1_errs:
        failures.extend(p1_errs)
    else:
        print("  [OK] P1 v2 zero nested call_page audit")

    cfg_errs = check_settings_schema()
    if cfg_errs:
        failures.extend(cfg_errs)
    else:
        print("  [OK] Settings SPECS / CAT_SLICES / CHOICE_ITEMS alignment")

    lag_errs = check_exit_flush_lag()
    if lag_errs:
        failures.extend(lag_errs)
    else:
        print("  [OK] Core app KRX_OP_EXIT zero-lag flush guard")

    for script, label in (
        ("tools/check_firmware_invariants.py", "Firmware invariants"),
        ("tools/arena_budget.py", "KRX Arena & coexistence budget"),
    ):
        r = subprocess.run([sys.executable, str(ROOT / script)], capture_output=True, text=True)
        if r.returncode != 0:
            failures.append(f"{label} failed:\n{r.stdout}\n{r.stderr}")
        else:
            print(f"  [OK] {label}")

    if failures:
        print("\nARCH CHECK FAILED:")
        for f in failures:
            print(f"  FAIL: {f}")
        return 1
    print("\nALL ARCHITECTURAL GATES PASSED.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
