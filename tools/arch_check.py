#!/usr/bin/env python3
"""Farad Architectural & Package Safety Gate (`./farad arch` / `tools/arch_check.py`).

Runs all 5 systemic safety gates in parallel with crisp `cli_ui` output:
  1. P1 v2 zero nested `call_page`/`call_paged` audit (prevents 1-way self-eviction BadPtr).
  2. Settings `SPECS` / `CAT_SLICES` / `CHOICE_ITEMS` schema alignment.
  3. Core app `KRX_OP_EXIT` zero-lag dirty-guarded `api.flush()` audit.
  4. Firmware architectural, chip-isolation & zero-heap invariants (`check_firmware_invariants.py`).
  5. Daemon-aware KRX SRAM arena & coexistence budget (`arena_budget.py`).
"""

from __future__ import annotations

import json
import re
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
ROOT = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402


def check_nested_p1_calls() -> tuple[bool, str, list[str]]:
    """Flag nested `call_page`/`call_paged` calls inside P1 v2 page_*.rs blocks."""
    errors: list[str] = []
    call_re = re.compile(r"\bcall_page(?:d)?\s*\(")
    paged_pkgs = 0
    pages_scanned = 0
    for toml_path in sorted((ROOT / "packages").glob("*/*/krx.toml")):
        txt = toml_path.read_text(encoding="utf-8", errors="ignore")
        if 'runtime = "paged"' not in txt:
            continue
        paged_pkgs += 1
        pkg_dir = toml_path.parent
        rel_pkg = pkg_dir.relative_to(ROOT / "packages")
        for page_rs in sorted((pkg_dir / "src").glob("page_*.rs")):
            pages_scanned += 1
            src = page_rs.read_text(encoding="utf-8", errors="ignore")
            for lineno, line in enumerate(src.splitlines(), 1):
                code = line.split("//", 1)[0]
                if call_re.search(code) and "fn call_page" not in code:
                    errors.append(
                        f"nested P1 call in {rel_pkg}/src/{page_rs.name}:{lineno} "
                        f"(use chain_page/queue_blk to prevent 1-way self-eviction)"
                    )
    summary = (
        f"{paged_pkgs} paged pkgs · {pages_scanned} blocks clean"
        if not errors
        else f"{len(errors)} nested P1 call(s)"
    )
    return not errors, summary, errors


def check_settings_schema() -> tuple[bool, str, list[str]]:
    """Verify Settings `SPECS`, `CAT_SLICES`, and `CHOICE_ITEMS` stay 100% index-aligned."""
    errors: list[str] = []
    cat_rs = (ROOT / "packages/core/settings/src/page_cat_render.rs").read_text(encoding="utf-8")
    shared_rs = (ROOT / "packages/core/settings/src/shared.rs").read_text(encoding="utf-8")
    choices_rs = (ROOT / "packages/core/settings/src/page_choices.rs").read_text(encoding="utf-8")

    specs_m = re.search(r"const SPECS:\s*&\[ItemSpec\]\s*=\s*&\[(.*?)\];", cat_rs, re.S)
    if not specs_m:
        return False, "SPECS table missing", ["settings: could not locate SPECS in page_cat_render.rs"]
    specs: list[tuple[str, str, str]] = [
        (m.group(1), m.group(2), m.group(3).strip())
        for m in re.finditer(r'ItemSpec::(toggle|number|choice|action)\("([^"]+)",\s*([^,)]+)', specs_m.group(1))
    ]

    slices_m = re.search(r"pub const CAT_SLICES:.*?=\s*\[(.*?)\];", shared_rs, re.S)
    if slices_m:
        for idx, m in enumerate(re.finditer(r"\((\d+),\s*(\d+)\)", slices_m.group(1))):
            start, count = int(m.group(1)), int(m.group(2))
            if count > 0 and start + count > len(specs):
                errors.append(f"CAT_SLICES[{idx}]=({start},{count}) exceeds SPECS.len()={len(specs)}")

    choices_checked = 0
    ch_m = re.search(r"const CHOICE_ITEMS:.*?=\s*\[(.*?)\];", choices_rs, re.S)
    if ch_m:
        for m in re.finditer(r"\((\d+),\s*(prop::[A-Z0-9_]+),\s*([A-Z0-9_]+)\)", ch_m.group(1)):
            choices_checked += 1
            idx, prop_name = int(m.group(1)), m.group(2)
            if idx < len(specs):
                kind, label, spec_prop = specs[idx]
                if kind != "choice" or spec_prop != prop_name:
                    errors.append(
                        f"CHOICE_ITEMS[{idx}] expects {prop_name} but SPECS[{idx}] is {kind}('{label}', {spec_prop})"
                    )
    summary = (
        f"{len(specs)} SPECS · {choices_checked} choices aligned"
        if not errors
        else f"{len(errors)} schema mismatch(es)"
    )
    return not errors, summary, errors


def check_exit_flush_lag() -> tuple[bool, str, list[str]]:
    """Ensure core apps guard `api.flush()` inside `KRX_OP_EXIT` with a dirty check."""
    errors: list[str] = []
    checked = 0
    for main_rs in sorted((ROOT / "packages/core").glob("*/src/main.rs")):
        checked += 1
        src = main_rs.read_text(encoding="utf-8", errors="ignore")
        m = re.search(r"KRX_OP_EXIT\s*=>\s*\{([^}]*)\}", src, re.S)
        if m and "api.flush()" in m.group(1) and "dirty" not in m.group(1):
            errors.append(f"unconditional api.flush() in {main_rs.relative_to(ROOT)} KRX_OP_EXIT")
    summary = f"{checked} core apps exit-lag free" if not errors else f"{len(errors)} unguarded exit flush(es)"
    return not errors, summary, errors


def _run_script(script: str) -> tuple[bool, str, list[str]]:
    p = subprocess.run([sys.executable, str(ROOT / script)], capture_output=True, text=True)
    out = ((p.stdout or "") + ("\n" + p.stderr if p.stderr else "")).strip()
    lines = [ln.strip() for ln in out.splitlines() if ln.strip()]
    last = lines[-1] if lines else ("OK" if p.returncode == 0 else f"exit {p.returncode}")
    if p.returncode == 0:
        return True, last[:72], []
    return False, last[:72], lines[-12:]


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    if "-h" in args or "--help" in args:
        print("Usage: ./farad arch [--json]\n\nRun parallel Farad architectural, P1 v2, schema, exit-lag, invariant & arena gates.")
        return cli_ui.EXIT_OK
    as_json = "--json" in args
    t0 = time.monotonic()

    tasks = [
        ("p1-nesting", check_nested_p1_calls),
        ("settings-schema", check_settings_schema),
        ("exit-lag", check_exit_flush_lag),
        ("invariants", lambda: _run_script("tools/check_firmware_invariants.py")),
        ("arena-budget", lambda: _run_script("tools/arena_budget.py")),
    ]

    def _run_one(item: tuple[str, object]) -> dict[str, object]:
        name, fn = item
        ts = time.monotonic()
        ok, summary, details = fn()  # type: ignore[operator]
        return {
            "name": name,
            "ok": ok,
            "duration_s": round(time.monotonic() - ts, 3),
            "summary": summary,
            "details": details,
        }

    with ThreadPoolExecutor(max_workers=len(tasks)) as pool:
        results = list(pool.map(_run_one, tasks))

    total_s = round(time.monotonic() - t0, 3)
    failed = [r for r in results if not r["ok"]]

    if as_json:
        print(json.dumps({"ok": not failed, "duration_s": total_s, "gates": results}, indent=2))
        return cli_ui.EXIT_ERR if failed else cli_ui.EXIT_OK

    cli_ui.header("Farad Architectural Safety Gates", f"{len(results)} parallel checks in {total_s:.2f}s")
    cli_ui.table(
        ("Gate", "Status", "Time", "Summary"),
        (
            (
                cli_ui.cyan(str(r["name"])),
                cli_ui.green("PASS") if r["ok"] else cli_ui.red("FAIL"),
                f"{r['duration_s']:.2f}s",
                str(r["summary"]),
            )
            for r in results
        ),
        right_align=(2,),
    )
    print("")
    if failed:
        for r in failed:
            cli_ui.section(f"Failure: {r['name']}")
            for ln in r["details"]:  # type: ignore[attr-defined]
                print(f"  {cli_ui.red('•')} {ln}")
        cli_ui.err(f"Architectural gate failed ({len(failed)}/{len(results)}).")
        return cli_ui.EXIT_ERR
    cli_ui.ok(f"All {len(results)} architectural gates passed in {total_s:.2f}s.")
    return cli_ui.EXIT_OK


if __name__ == "__main__":
    raise SystemExit(main())
