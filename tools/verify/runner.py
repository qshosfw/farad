#!/usr/bin/env python3
"""Unified, parallel verification runner for Farad / Lattice Initiative (`./farad verify`)."""

from __future__ import annotations

import concurrent.futures
import json
import sys
import time
import xml.etree.ElementTree as ET
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
from verify import FAIL, PASS, SKIP, WARN, SuiteResult  # noqa: E402
from verify.suites import FAST_SUITES, FULL_SUITES, SUITES, suite_map  # noqa: E402


def _fmt_status(status: str) -> str:
    if status == PASS:
        return cli_ui.green(f"{status:<4}")
    if status == WARN:
        return cli_ui.yellow(f"{status:<4}")
    if status == SKIP:
        return cli_ui.gray(f"{status:<4}")
    return cli_ui.red(f"{status:<4}")


def _write_junit_xml(path: Path, results: list[SuiteResult], total_s: float) -> None:
    active = [r for r in results if r.status != SKIP]
    failures = sum(1 for r in active if r.status == FAIL)
    skipped = sum(1 for r in results if r.status == SKIP)
    suite_el = ET.Element(
        "testsuite",
        name="farad-verify",
        tests=str(len(results)),
        failures=str(failures),
        skipped=str(skipped),
        time=f"{total_s:.3f}",
    )
    for r in results:
        tc = ET.SubElement(suite_el, "testcase", classname="farad.verify", name=r.name, time=f"{r.duration_s:.3f}")
        if r.status == SKIP:
            ET.SubElement(tc, "skipped", message=r.summary)
        elif r.status == FAIL:
            fail_el = ET.SubElement(tc, "failure", message=r.summary)
            fail_el.text = (r.output or "\n".join(r.details))[-8000:]
    path.parent.mkdir(parents=True, exist_ok=True)
    ET.ElementTree(suite_el).write(path, encoding="utf-8", xml_declaration=True)


def _format_markdown(results: list[SuiteResult], total_s: float) -> str:
    icon = {PASS: "PASS", WARN: "WARN", SKIP: "SKIP", FAIL: "FAIL"}
    lines = [
        "### Farad Automated Verification Summary",
        "",
        "| Suite | Status | Summary | Time |",
        "|:---|:---|:---|---:|",
    ]
    for r in results:
        t = f"{r.duration_s:.2f}s" if r.status != SKIP else "—"
        lines.append(f"| `{r.name}` | **{icon[r.status]}** | {r.summary} | {t} |")
    lines.append("")
    lines.append(f"Total time: `{total_s:.2f}s`")
    return "\n".join(lines)


def _print_help() -> int:
    cli_ui.header(
        "Farad Automated Verification Suite",
        "Lattice Initiative · firmware, silicon twin, RigWire, packages, Dock, SIL & fuzzing",
    )
    print(f"\n  {cli_ui.bold('Usage:')}  ./farad verify [options]\n")
    cli_ui.section("Presets & Options")
    for flag, desc in (
        ("--fast", f"Sub-5s developer inner loop ({','.join(FAST_SUITES)})"),
        ("--full", "Full pre-PR gate (all suites except heavy fuzzing)"),
        ("--all", "Run every suite including high-volume adversarial fuzzing"),
        ("--suite A,B", "Run only the specified comma-separated suites"),
        ("--list", f"List all {len(SUITES)} verification suites and exit"),
        ("--build", "Force a fresh Cortex-M0+ release build before budget/stack check"),
        ("--serial", "Run suites sequentially instead of in parallel"),
        ("--fail-fast", "Stop immediately after the first failing suite (implies --serial)"),
        ("--junit FILE", "Write standard JUnit XML report for CI/CD dashboards"),
        ("--markdown", "Emit GitHub Actions Markdown summary table to stdout"),
        ("--json", "Emit machine-readable JSON report to stdout"),
        ("-v, --verbose", "Print captured logs for all suites (failures always show logs)"),
    ):
        print(f"    {cli_ui.cyan(f'{flag:<14}')}  {desc}")
    cli_ui.section(f"Suites ({len(SUITES)})")
    for spec in SUITES:
        tag = "default" if spec.default else "opt-in"
        print(f"    {cli_ui.cyan(f'{spec.name:<10}')}  [{tag:<7}]  {spec.description}")
    print("")
    return cli_ui.EXIT_OK


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    if "-h" in args or "--help" in args:
        return _print_help()

    if "--list" in args:
        cli_ui.header(f"Available Verification Suites ({len(SUITES)})")
        cli_ui.table(
            ("Suite", "Mode", "Description"),
            ((s.name, "default" if s.default else "opt-in", s.description) for s in SUITES),
        )
        return cli_ui.EXIT_OK

    as_json = "--json" in args
    as_md = "--markdown" in args
    verbose = "-v" in args or "--verbose" in args
    fail_fast = "--fail-fast" in args
    serial = "--serial" in args or fail_fast
    run_all = "--all" in args
    run_full = "--full" in args
    run_fast = "--fast" in args
    force_build = "--build" in args

    selected_names: list[str] | None = None
    junit_path: Path | None = None
    i = 0
    while i < len(args):
        a = args[i]
        if a == "--suite" and i + 1 < len(args):
            items = [x.strip() for x in args[i + 1].split(",") if x.strip()]
            selected_names = (selected_names or []) + items
            i += 2
            continue
        if a.startswith("--suite="):
            items = [x.strip() for x in a.split("=", 1)[1].split(",") if x.strip()]
            selected_names = (selected_names or []) + items
        elif a == "--junit" and i + 1 < len(args):
            junit_path = Path(args[i + 1])
            i += 2
            continue
        elif a.startswith("--junit="):
            junit_path = Path(a.split("=", 1)[1])
        i += 1

    smap = suite_map()
    if selected_names is not None:
        unknown = [n for n in selected_names if n not in smap]
        if unknown:
            cli_ui.err(f"Unknown suite(s): {', '.join(unknown)}. Run './farad verify --list'.")
            return cli_ui.EXIT_USAGE
        to_run = [smap[n] for n in selected_names]
    elif run_all:
        to_run = list(SUITES)
    elif run_full:
        to_run = [smap[n] for n in FULL_SUITES]
    elif run_fast:
        to_run = [smap[n] for n in FAST_SUITES]
    else:
        to_run = [s for s in SUITES if s.default]

    quiet_ui = as_json or as_md
    t_start = time.monotonic()
    results: list[SuiteResult] = []
    if serial or len(to_run) <= 1:
        for spec in to_run:
            with cli_ui.LiveStep("TEST", f"Running suite '{spec.name}'", quiet=quiet_ui) as live:
                res = spec.runner(build=force_build)
                live.finish(res.status != FAIL, f"{spec.name}: {res.summary}")
            results.append(res)
            if fail_fast and res.status == FAIL:
                break
    else:
        order = {spec.name: idx for idx, spec in enumerate(to_run)}
        completed: dict[str, SuiteResult] = {}
        with cli_ui.LiveStep("TEST", f"Running {len(to_run)} verification suites in parallel", quiet=quiet_ui) as live:
            with concurrent.futures.ThreadPoolExecutor(max_workers=min(4, len(to_run))) as pool:
                futs = {pool.submit(spec.runner, build=force_build): spec.name for spec in to_run}
                for fut in concurrent.futures.as_completed(futs):
                    res = fut.result()
                    completed[res.name] = res
                    live.update(f"{len(completed)}/{len(to_run)} done · {res.name} ({res.status})")
            n_fail = sum(1 for r in completed.values() if r.status == FAIL)
            live.finish(n_fail == 0, f"{len(to_run)} suites finished ({len(to_run) - n_fail} ok, {n_fail} failed)")
        results = [completed[spec.name] for spec in sorted(to_run, key=lambda s: order[s.name])]

    # Include skipped opt-in suites in summary table when running default gate
    if selected_names is None and not run_all and not run_full and not run_fast:
        ran = {r.name for r in results}
        for spec in SUITES:
            if spec.name not in ran:
                results.append(
                    SuiteResult(
                        name=spec.name,
                        status=SKIP,
                        summary=f"opt-in (--full, --all, or --suite {spec.name})",
                    )
                )

    total_s = time.monotonic() - t_start
    failed = [r for r in results if r.status == FAIL]
    passed = [r for r in results if r.status == PASS]
    warned = [r for r in results if r.status == WARN]
    active = [r for r in results if r.status != SKIP]

    if junit_path is not None:
        _write_junit_xml(junit_path, results, total_s)

    if as_json:
        payload = {
            "ok": len(failed) == 0,
            "duration_s": round(total_s, 3),
            "passed": len(passed),
            "warned": len(warned),
            "failed": len(failed),
            "suites": [r.to_dict() for r in results],
        }
        print(json.dumps(payload, indent=2))
        return cli_ui.EXIT_OK if not failed else cli_ui.EXIT_ERR

    if as_md:
        print(_format_markdown(results, total_s))
        return cli_ui.EXIT_OK if not failed else cli_ui.EXIT_ERR

    cli_ui.header("Farad Automated Verification Suite", "Zero-Heap Portable Microkernel · Multi-Target Verification")
    cli_ui.table(
        ("Suite", "Status", "Summary", "Time"),
        (
            (
                r.name,
                _fmt_status(r.status),
                r.summary,
                f"{r.duration_s:5.2f}s" if r.status != SKIP else "   —  ",
            )
            for r in results
        ),
    )

    for r in results:
        if r.status == FAIL or (r.status == WARN and r.details) or (verbose and r.output):
            cli_ui.section(f"{r.name} ({r.status})")
            for d in r.details:
                print(f"    {d}")
            if (r.status == FAIL or verbose) and r.output:
                tail = "\n".join(r.output.splitlines()[-40:])
                print(tail)

    print("")
    if failed:
        cli_ui.err(
            f"{len(failed)}/{len(active)} suite(s) failed in {total_s:.2f}s "
            f"({len(passed)} passed, {len(warned)} warn)."
        )
        return cli_ui.EXIT_ERR
    if warned:
        cli_ui.warn(
            f"{len(passed)}/{len(active)} passed with {len(warned)} warning(s) in {total_s:.2f}s."
        )
        return cli_ui.EXIT_OK
    cli_ui.ok(f"{len(passed)}/{len(active)} suites passed in {total_s:.2f}s.")
    return cli_ui.EXIT_OK


if __name__ == "__main__":
    cli_ui.run_main(main)
