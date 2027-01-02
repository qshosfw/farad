"""Comprehensive, modular verification suites for Farad (`./farad verify`).

Covers every layer of the platform:
  • arch     — Chip isolation, zero-heap, P0 retirement, TX-gate, board.toml, ABI sync, rustfmt
  • unit     — Workspace host unit & SIL RF safety tests (all Rust crates)
  • emu      — In-house ARMv6-M + PY32F071 silicon-twin emulator tests
  • wire     — RigWire v2, .xfw crypto/anti-brick, KernFS WebDAV, CPX v1.0 & flashcore C99
  • cli      — Developer CLI self-check (py_compile, doctor, boards, provision, completions)
  • specs    — Lattice Initiative open-spec conformance (Groups 50-54)
  • dock     — Farad Dock headless suite (45+ tests; skips cleanly if GTK4/Cairo absent)
  • budget   — Release build check, Flash/SRAM & nested-IRQ static stack margin
  • packages — All KRX packages build, PIC, CRC-32, stack-ceiling, hooks & zero-heap invariants
  • krx      — KRX container validation, seal verification, ISA checks & package audit
  • matrix   — Multi-target firmware matrix build across all buildable board.toml platforms
  • sil      — End-to-end Software-in-the-Loop emulator boot, recovery, RigWire & sideload
  • sdk      — Cross-language RigWire & KRX SDKs (Python, C89/C99/C++98, JS, Zig, Luau)
  • fuzz     — High-volume adversarial fuzzing (calib, scan/watch/birdie, RigWire, KernFS)
"""

from __future__ import annotations

import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from . import FAIL, PASS, SKIP, WARN, SuiteResult, SuiteSpec

REPO_ROOT = Path(__file__).resolve().parent.parent.parent
TOOLS_DIR = REPO_ROOT / "tools"
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
import stackcheck  # noqa: E402
import toolchain  # noqa: E402

_TEST_RESULT_RE = re.compile(
    r"test result: (\w+)\.\s+(\d+) passed;\s+(\d+) failed;\s+(\d+) ignored;"
)
_FAILED_TEST_RE = re.compile(r"^test (\S+) \.\.\. FAILED$", re.MULTILINE)
_UNITTEST_RE = re.compile(r"Ran (\d+) tests? in ([0-9.]+)s")


def _run(cmd: list[str], timeout: int = 300, extra_env: dict[str, str] | None = None) -> tuple[int, str]:
    proc = subprocess.run(
        cmd,
        cwd=str(REPO_ROOT),
        env=toolchain.build_env(extra_env),
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    combined = (proc.stdout or "") + ("\n" + proc.stderr if proc.stderr else "")
    return proc.returncode, combined.strip()


def _parse_cargo_tests(output: str) -> tuple[int, int, int, int, list[str]]:
    passed = failed = ignored = suites = 0
    for m in _TEST_RESULT_RE.finditer(output):
        suites += 1
        passed += int(m.group(2))
        failed += int(m.group(3))
        ignored += int(m.group(4))
    failed_names = _FAILED_TEST_RE.findall(output)
    return passed, failed, ignored, suites, failed_names


def _run_checks(
    name: str,
    checks: list[tuple[str, list[str]]],
    timeout: int = 120,
    ok_summary: str | None = None,
) -> SuiteResult:
    t0 = time.monotonic()
    passed: list[str] = []
    failed: list[str] = []
    logs: list[str] = []
    for label, cmd in checks:
        rc, out = _run(cmd, timeout=timeout)
        if rc == 0:
            passed.append(label)
        else:
            failed.append(label)
            logs.append(f"[{label}]\n{out}")
    dt = time.monotonic() - t0
    if failed:
        return SuiteResult(
            name=name,
            status=FAIL,
            summary=f"failed: {', '.join(failed)} ({len(passed)} passed)",
            duration_s=dt,
            metrics={"passed": passed, "failed": failed},
            details=failed,
            output="\n\n".join(logs),
        )
    return SuiteResult(
        name=name,
        status=PASS,
        summary=ok_summary or f"{' · '.join(passed)} passed",
        duration_s=dt,
        metrics={"passed": passed},
    )


def suite_arch(**_opts: object) -> SuiteResult:
    return _run_checks(
        "arch",
        [
            ("invariants", [sys.executable, str(TOOLS_DIR / "check_firmware_invariants.py")]),
            ("arch_check", [sys.executable, str(TOOLS_DIR / "arch_check.py")]),
            ("boards", [sys.executable, str(TOOLS_DIR / "check_boards.py")]),
            ("abi", [sys.executable, str(TOOLS_DIR / "farad_cli.py"), "abi", "--check"]),
            ("fmt", ["cargo", "fmt", "--all", "--", "--check"]),
        ],
        timeout=300,
        ok_summary="invariants · arch_check · board.toml · ABI synced · rustfmt clean",
    )


def suite_unit(**opts: object) -> SuiteResult:
    t0 = time.monotonic()
    target = toolchain.host_rust_target()
    extra = list(opts.get("extra_args") or [])
    # Bare-metal `#![no_std]` firmware tests share global hardware/UI singletons (modal, picker, key_sink);
    # serialize test threads deterministically so host unit runs never race in CI.
    rc, out = _run(
        ["cargo", "test", "--target", target, "--workspace", *extra],
        extra_env={"RUST_TEST_THREADS": "1"},
    )
    dt = time.monotonic() - t0
    passed, failed, ignored, suites, failed_names = _parse_cargo_tests(out)
    metrics = {"passed": passed, "failed": failed, "ignored": ignored, "binaries": suites}
    if rc != 0 or failed > 0:
        return SuiteResult(
            name="unit",
            status=FAIL,
            summary=f"{passed} passed · {failed} failed ({suites} crates)",
            duration_s=dt,
            metrics=metrics,
            details=failed_names[:10],
            output=out,
        )
    ign_txt = f" · {ignored} ignored" if ignored else ""
    return SuiteResult(
        name="unit",
        status=PASS,
        summary=f"{passed} passed{ign_txt} ({suites} test bins)",
        duration_s=dt,
        metrics=metrics,
        output=out,
    )


def suite_emu(**_opts: object) -> SuiteResult:
    t0 = time.monotonic()
    manifest = REPO_ROOT / "emu" / "Cargo.toml"
    if not manifest.exists():
        return SuiteResult(name="emu", status=SKIP, summary="emu/Cargo.toml not found")
    target = toolchain.host_rust_target()
    rc, out = _run(["cargo", "test", "--manifest-path", str(manifest), "--target", target])
    passed, failed, ignored, suites, failed_names = _parse_cargo_tests(out)
    metrics = {"passed": passed, "failed": failed, "ignored": ignored}
    if rc != 0 or failed > 0:
        dt = time.monotonic() - t0
        return SuiteResult(
            name="emu",
            status=FAIL,
            summary=f"{passed} passed · {failed} failed (farad emu)",
            duration_s=dt,
            metrics=metrics,
            details=failed_names[:10],
            output=out,
        )
    rc_clip, out_clip = _run(
        [
            "cargo", "clippy", "--manifest-path", str(manifest),
            "--target", target, "--all-targets", "--", "-D", "warnings",
        ]
    )
    dt = time.monotonic() - t0
    if rc_clip != 0:
        return SuiteResult(
            name="emu",
            status=FAIL,
            summary="farad emu clippy failed (-D warnings)",
            duration_s=dt,
            metrics=metrics,
            output=out_clip,
        )
    return SuiteResult(
        name="emu",
        status=PASS,
        summary=f"{passed} silicon twin tests + clippy passed",
        duration_s=dt,
        metrics=metrics,
        output=out,
    )


def suite_wire(**_opts: object) -> SuiteResult:
    t0 = time.monotonic()
    checks: list[tuple[str, list[str]]] = [
        ("rigwire", [sys.executable, str(TOOLS_DIR / "rigwire.py"), "test"]),
        ("xfw", [sys.executable, str(TOOLS_DIR / "xfw.py"), "selftest"]),
        ("webdav", [sys.executable, str(TOOLS_DIR / "kernfs_mount.py"), "--selftest"]),
        ("cpx", [sys.executable, str(TOOLS_DIR / "cpx.py"), "--self-test"]),
    ]
    failed: list[str] = []
    passed: list[str] = []
    logs: list[str] = []

    for label, cmd in checks:
        rc, out = _run(cmd, timeout=120)
        if rc == 0:
            passed.append(label)
        else:
            failed.append(label)
            logs.append(f"[{label}]\n{out}")

    # Also verify sdk/flashcore C99 suite if gcc is installed
    fc_c = REPO_ROOT / "sdk" / "flashcore" / "flashcore.c"
    fc_t = REPO_ROOT / "sdk" / "flashcore" / "test_flashcore.c"
    if fc_c.is_file() and fc_t.is_file() and shutil.which("gcc"):
        fd, bin_tmp = tempfile.mkstemp(prefix="farad-flashcore-")
        os.close(fd)
        try:
            rc_cc, out_cc = _run(["gcc", "-std=c99", "-Wall", "-Wextra", "-Werror", str(fc_c), str(fc_t), "-o", bin_tmp])
            if rc_cc != 0:
                failed.append("flashcore-c99")
                logs.append(f"[flashcore-c99 build]\n{out_cc}")
            else:
                rc_run, out_run = _run([bin_tmp])
                if rc_run == 0:
                    passed.append("flashcore-c99")
                else:
                    failed.append("flashcore-c99")
                    logs.append(f"[flashcore-c99 run]\n{out_run}")
        finally:
            Path(bin_tmp).unlink(missing_ok=True)

    dt = time.monotonic() - t0
    if failed:
        return SuiteResult(
            name="wire",
            status=FAIL,
            summary=f"failed: {', '.join(failed)} ({len(passed)} passed)",
            duration_s=dt,
            metrics={"passed": passed, "failed": failed},
            details=failed,
            output="\n\n".join(logs),
        )
    return SuiteResult(
        name="wire",
        status=PASS,
        summary=f"{' · '.join(passed)} passed",
        duration_s=dt,
        metrics={"passed": passed},
    )


def suite_cli(**_opts: object) -> SuiteResult:
    py_files = [str(p) for p in sorted(TOOLS_DIR.glob("*.py"))] + [str(p) for p in sorted((TOOLS_DIR / "verify").glob("*.py"))]
    checks: list[tuple[str, list[str]]] = [
        ("py_compile", [sys.executable, "-m", "py_compile", *py_files]),
        ("doctor", [sys.executable, str(TOOLS_DIR / "farad_cli.py"), "doctor", "--json"]),
        ("boards", [sys.executable, str(TOOLS_DIR / "farad_cli.py"), "boards", "--json"]),
        ("provision", [sys.executable, str(TOOLS_DIR / "farad_cli.py"), "provision", "--list-bundles", "--json"]),
        ("completions", [sys.executable, str(TOOLS_DIR / "farad_cli.py"), "completions", "bash"]),
        ("fwmap", [sys.executable, str(TOOLS_DIR / "farad_cli.py"), "map", "--help"]),
        ("media", [sys.executable, str(TOOLS_DIR / "farad_cli.py"), "media", "list", "--json"]),
        ("invariants-unit", [sys.executable, "-m", "unittest", str(TOOLS_DIR / "verify" / "test_invariants.py"), str(TOOLS_DIR / "verify" / "test_live_audit.py")]),
    ]
    res = _run_checks(
        "cli",
        checks,
        timeout=60,
        ok_summary=f"{len(py_files)} tools compiled · doctor · boards · provision · completions OK",
    )
    res.metrics["tool_count"] = len(py_files)
    return res


def suite_dock(**_opts: object) -> SuiteResult:
    t0 = time.monotonic()
    if not (REPO_ROOT / "dock" / "tests").is_dir():
        return SuiteResult(name="dock", status=SKIP, summary="dock/tests not found")
    # Check if cairo/PIL are importable (required for headless Dock selftest)
    rc_chk, _ = _run([sys.executable, "-c", "import cairo, PIL"])
    if rc_chk != 0:
        return SuiteResult(name="dock", status=SKIP, summary="python3-cairo / Pillow not installed")
    rc, out = _run([sys.executable, str(TOOLS_DIR / "farad_cli.py"), "dock", "--selftest"], timeout=120)
    dt = time.monotonic() - t0
    m = _UNITTEST_RE.search(out)
    n_tests = int(m.group(1)) if m else 0
    if rc != 0:
        return SuiteResult(
            name="dock",
            status=FAIL,
            summary=f"Dock headless selftest failed ({n_tests} tests run)",
            duration_s=dt,
            metrics={"tests": n_tests},
            output=out,
        )
    return SuiteResult(
        name="dock",
        status=PASS,
        summary=f"{n_tests} Farad Dock headless tests passed",
        duration_s=dt,
        metrics={"tests": n_tests},
        output=out,
    )


def suite_budget(**opts: object) -> SuiteResult:
    t0 = time.monotonic()
    force_build = bool(opts.get("build", False))
    elf_path = REPO_ROOT / "target" / "thumbv6m-none-eabi" / "release" / "firmware"
    logs: list[str] = []

    if force_build or not elf_path.exists():
        rc, out = _run([sys.executable, str(TOOLS_DIR / "builder.py")])
        if rc != 0:
            return SuiteResult(
                name="budget",
                status=FAIL,
                summary="release firmware build failed",
                duration_s=time.monotonic() - t0,
                output=out,
            )
    else:
        rc, out = _run([sys.executable, str(TOOLS_DIR / "builder.py"), "--check"])
        if rc != 0:
            return SuiteResult(
                name="budget",
                status=FAIL,
                summary="firmware release check failed",
                duration_s=time.monotonic() - t0,
                output=out,
            )

    try:
        st = stackcheck.analyze_elf(str(elf_path))
    except Exception as exc:
        return SuiteResult(
            name="budget",
            status=FAIL,
            summary=f"stackcheck error: {exc}",
            duration_s=time.monotonic() - t0,
            output="\n".join(logs),
        )

    dt = time.monotonic() - t0
    free = int(st["free"])
    worst = int(st["worst"])
    room = int(st["stack_room"])
    sram_used = int(st["sram_used"])
    summary = f"SRAM {sram_used} B · Stack {worst}/{room} B ({free:+d} B)"
    status = PASS if free >= 128 else (WARN if free >= 0 else FAIL)
    details = []
    if free < 128:
        details.append(f"main={st['main_depth']} B, deepest_irq={st['irq_max']} B ({st['deepest_irq']})")
        for sz, nm in st["top_main"][:4]:
            details.append(f"  {sz:4d} B  {nm}")
    return SuiteResult(
        name="budget",
        status=status,
        summary=summary,
        duration_s=dt,
        metrics=st,
        details=details,
        output="\n".join(logs),
    )


def suite_packages(**_opts: object) -> SuiteResult:
    t0 = time.monotonic()
    script = TOOLS_DIR / "test_packages.py"
    if not script.is_file():
        return SuiteResult(name="packages", status=SKIP, summary="test_packages.py not found")
    if not shutil.which("arm-none-eabi-gcc"):
        return SuiteResult(name="packages", status=SKIP, summary="arm-none-eabi-gcc not installed")
    rc, out = _run([sys.executable, str(script)], timeout=300)
    dt = time.monotonic() - t0
    if rc != 0:
        return SuiteResult(
            name="packages",
            status=FAIL,
            summary="KRX package build/invariant suite failed",
            duration_s=dt,
            output=out,
        )
    last_ok = next((ln for ln in reversed(out.splitlines()) if ln.startswith("OK:")), "All KRX packages verified")
    return SuiteResult(
        name="packages",
        status=PASS,
        summary=last_ok.removeprefix("OK: "),
        duration_s=dt,
        output=out,
    )


def suite_matrix(**_opts: object) -> SuiteResult:
    t0 = time.monotonic()
    rc, out = _run([sys.executable, str(TOOLS_DIR / "builder.py"), "--target", "all", "--size"], timeout=300)
    dt = time.monotonic() - t0
    if rc != 0:
        return SuiteResult(
            name="matrix",
            status=FAIL,
            summary="multi-target matrix build failed",
            duration_s=dt,
            output=out,
        )
    return SuiteResult(
        name="matrix",
        status=PASS,
        summary="all buildable board.toml targets compiled within Flash/SRAM budgets",
        duration_s=dt,
        output=out,
    )


def suite_sil(**_opts: object) -> SuiteResult:
    t0 = time.monotonic()
    scripts = [
        ("wire-emu", TOOLS_DIR / "test_wire_emu.py"),
        ("boot-e2e", TOOLS_DIR / "test_emulator.py"),
        ("home-shell", TOOLS_DIR / "test_home_shell_emu.py"),
        ("vfo-settings", TOOLS_DIR / "test_vfo_settings_e2e.py"),
    ]
    failed: list[str] = []
    passed: list[str] = []
    logs: list[str] = []
    for label, sc in scripts:
        if not sc.is_file():
            continue
        rc, out = _run([sys.executable, str(sc)], timeout=180)
        if rc == 0:
            passed.append(label)
        else:
            failed.append(label)
            logs.append(f"[{label}]\n{out}")
    dt = time.monotonic() - t0
    if not passed and not failed:
        return SuiteResult(name="sil", status=SKIP, summary="no SIL emulator scripts found")
    if failed:
        return SuiteResult(
            name="sil",
            status=FAIL,
            summary=f"SIL failed: {', '.join(failed)} ({len(passed)} passed)",
            duration_s=dt,
            details=failed,
            output="\n\n".join(logs),
        )
    return SuiteResult(
        name="sil",
        status=PASS,
        summary=f"SIL emulator suite passed ({' · '.join(passed)})",
        duration_s=dt,
        metrics={"passed": passed},
    )


def suite_fuzz(**opts: object) -> SuiteResult:
    t0 = time.monotonic()
    target = toolchain.host_rust_target()
    scale = str(opts.get("fuzz_scale") or os.environ.get("KERN_FUZZ_SCALE") or "25")
    rc, out = _run(
        [
            "cargo", "test", "--release", "--target", target,
            "-p", "calib", "-p", "kernel", "-p", "kernfs", "fuzz_",
        ],
        timeout=300,
        extra_env={"KERN_FUZZ_SCALE": scale},
    )
    dt = time.monotonic() - t0
    passed, failed, ignored, suites, failed_names = _parse_cargo_tests(out)
    metrics = {"passed": passed, "failed": failed, "scale": int(scale), "binaries": suites}
    if rc != 0 or failed > 0 or passed == 0:
        return SuiteResult(
            name="fuzz",
            status=FAIL,
            summary=f"{passed} passed · {failed} failed (scale={scale}x)",
            duration_s=dt,
            metrics=metrics,
            details=failed_names[:10],
            output=out,
        )
    return SuiteResult(
        name="fuzz",
        status=PASS,
        summary=f"{passed} adversarial fuzz harnesses passed ({scale}x release)",
        duration_s=dt,
        metrics=metrics,
        output=out,
    )


def suite_specs(**_opts: object) -> SuiteResult:
    t0 = time.monotonic()
    script = REPO_ROOT / "specs" / "impl" / "run_lattice_checks.py"
    if not script.exists():
        return SuiteResult(name="specs", status=SKIP, summary="specs/impl/run_lattice_checks.py not found")
    rc, out = _run([sys.executable, str(script)])
    dt = time.monotonic() - t0
    if rc != 0:
        return SuiteResult(
            name="specs",
            status=FAIL,
            summary="Lattice Initiative spec & conformance checks failed",
            duration_s=dt,
            output=out,
        )
    return SuiteResult(
        name="specs",
        status=PASS,
        summary="Lattice Groups 50-54 passed (NOR, BOOT, RigWire, BRD1, 17-dump TRIM)",
        duration_s=dt,
        output=out,
    )


def suite_krx(**_opts: object) -> SuiteResult:
    return _run_checks(
        "krx",
        [
            ("container", [sys.executable, "-m", "unittest", str(TOOLS_DIR / "verify" / "test_krx.py")]),
            ("audit", [sys.executable, str(TOOLS_DIR / "audit_krx.py"), "--all"]),
        ],
        timeout=120,
    )


def suite_sdk(**_opts: object) -> SuiteResult:
    checks: list[tuple[str, list[str]]] = [
        ("rigwire-sdk", [sys.executable, str(TOOLS_DIR / "test_rigwire_sdk.py")]),
        ("luau-sdk", [sys.executable, "-m", "unittest", str(TOOLS_DIR / "verify" / "test_luau.py")]),
    ]
    return _run_checks(
        "sdk",
        checks,
        timeout=120,
        ok_summary="RigWire v2, KRX (C/Zig/Luau), Open Standards & CPX SDKs verified",
    )


from verify.live_audit import suite_live_audit  # noqa: E402

SUITES: tuple[SuiteSpec, ...] = (
    SuiteSpec("arch", "Chip isolation, zero-heap, board.toml, ABI sync & rustfmt", True, suite_arch),
    SuiteSpec("live-audit", "Live-bug net: audio IRQ, dither/draw, icon density, KRX2 bins & home latency", True, suite_live_audit),
    SuiteSpec("unit", "Workspace host unit & SIL RF safety tests (all Rust crates)", True, suite_unit),
    SuiteSpec("emu", "Emulator ARMv6-M + PY32F071 silicon twin tests", True, suite_emu),
    SuiteSpec("wire", "RigWire v2, .xfw crypto, KernFS WebDAV, CPX v1.0 & flashcore C99", True, suite_wire),
    SuiteSpec("cli", "Developer CLI self-check (py_compile, doctor, boards, provision, completions)", True, suite_cli),
    SuiteSpec("krx", "KRX container validation, seal verification, ISA checks & package audit", True, suite_krx),
    SuiteSpec("specs", "Lattice Initiative open-spec conformance (NOR, BOOT, RigWire, BRD1, TRIM)", True, suite_specs),
    SuiteSpec("dock", "Farad Dock headless suite (45+ UI/codec/bridge/profile tests)", True, suite_dock),
    SuiteSpec("budget", "Release build check, SRAM & nested-IRQ static stack margin", True, suite_budget),
    SuiteSpec("packages", "All KRX packages build, PIC, CRC-32, stack-ceiling & hook invariants", False, suite_packages),
    SuiteSpec("matrix", "Multi-target firmware matrix build (all buildable board.toml targets)", False, suite_matrix),
    SuiteSpec("sil", "End-to-end SIL emulator boot, recovery, RigWire CH_DATA & sideload", False, suite_sil),
    SuiteSpec("sdk", "Cross-language RigWire v2 & KRX SDKs (Py, C89/99, C++98, JS, Zig, Luau)", False, suite_sdk),
    SuiteSpec("fuzz", "High-volume adversarial fuzzing (calib, scan/watch/birdie, RigWire, KernFS)", False, suite_fuzz),
)

FAST_SUITES: tuple[str, ...] = ("arch", "live-audit", "unit", "emu", "wire", "cli", "krx", "specs")
FULL_SUITES: tuple[str, ...] = tuple(s.name for s in SUITES if s.name != "fuzz")


def suite_map() -> dict[str, SuiteSpec]:
    return {s.name: s for s in SUITES}
