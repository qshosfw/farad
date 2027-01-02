#!/usr/bin/env python3
"""
Unified cross-platform developer CLI for Farad (`./farad` on Linux/macOS, `farad.cmd` on Windows).
"""

from __future__ import annotations

import difflib
import json
import os
import platform
import shutil
import subprocess
import sys
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
REPO_ROOT = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import boards  # noqa: E402
import cli_ui  # noqa: E402
import toolchain  # noqa: E402

CLI_VERSION = "2.2.0"

COMMAND_GROUPS: list[tuple[str, list[tuple[str, str]]]] = [
    (
        "Firmware & Build",
        [
            ("build", "Build firmware + stack & invariant checks (--profile release|fast|dev, --target <board>|all)"),
            ("check", "Fast type and syntax check without emitting binary"),
            ("watch", "Live watch mode — auto-check or --fast rebuild on save"),
            ("status", "Instant zero-compile health snapshot: Flash/SRAM/Stack, invariants & ports (--json)"),
            ("boards", "List or validate declarative hardware platforms (--check, --json)"),
            ("size", "Display Flash, SRAM & static stack budget breakdown"),
            ("info", "Display target MCU, device, and active feature gates"),
            ("flash", "Build and flash firmware to radio via bootloader"),
            ("clean", "Clean target build directory and firmware outputs"),
            ("distclean", "Deep clean target/, package build caches & dock/build"),
        ],
    ),
    (
        "Quality & Analysis",
        [
            ("preflight", "Fast parallel pre-commit gate: check, invariants, boards, ABI, RigWire, stack & arena (--deep, --json)"),
            ("verify", "Run parallel modular verification suite (--all, --suite, --json)"),
            ("test", "Run native host unit tests across the workspace"),
            ("clippy", "Run Clippy static analysis on firmware or --host workspace"),
            ("stack", "Cortex-M0+ demangled stack analyzer (--top N, --func SUBSTR, --summary, --json)"),
            ("perf", "Silicon-twin 8-stage vaccine: CPU %, LCD churn, nav, VFO RF, Dock live-update & flash (--quick, --stage, --json)"),
            ("diag", "Fault, arena headroom & live-radio diagnostics (+0x1A00, --arena, --map, --live)"),
            ("map", "Deep firmware call-graph, IRQ re-entrancy & module map (alias: graph)"),
            ("invariants", "Check architectural, chip-isolation, TX-gate & ELF invariants"),
            ("arch", "Run full architectural safety gates (P1 nesting, schema parity, exit-flush, arena & invariants)"),
            ("audit", "Run KRX zero-trust package security & capability auditor"),
            ("fmt", "Format all Rust code in the workspace (alias: format)"),
            ("lint", "Run static architectural linter (tools/archlint.py)"),
            ("bloat", "Run ELF symbol, section, and rodata bloat analyzer"),
            ("disasm", "Disassemble compiled Cortex-M0+ release firmware"),
        ],
    ),
    (
        "Device & Radio Tools",
        [
            ("dock", "Launch graphical hardware companion (live LCD, keypad, mount)"),
            ("tui", "Interactive zero-dependency terminal TUI (live screen, keys, themes, --snapshot)"),
            ("wire", "RigWire serial host tool & console (alias: monitor)"),
            ("setup", "One-command radio setup: provision bundle + icon theme + RTC sync (--dry-run)"),
            ("provision", "Provision .pkg/.mod bundles & icon themes (--bundle, --icons, --icons-only)"),
            ("mount", "Mount radio KernFS over RigWire via cross-platform WebDAV"),
            ("ports", "List connected USB & serial radio ports (alias: devices)"),
            ("emu", "In-house Rust hardware emulator (RigWire TCP, Dock, agent CLI & tests)"),
        ],
    ),
    (
        "Packages, Assets & Diagnostics",
        [
            ("pkg", "Build, watch, or list KRX packages in parallel (all|core|sys|usb|apps)"),
            ("abi", "Regenerate or verify sdk/c/krx_ops.h from src/abi"),
            ("xfw", "Pack, inspect, verify, sign, trust, or extract .xfw release containers"),
            ("release", "Build, sign, verify, and publish multi-target release bundles"),
            ("upgrade", "Safe 2-phase radio upgrade & signed update checker (.xfw, alias: update)"),
            ("media", "Compile, preview & verify .icn/.fnt/.lng packs in parallel (all|list|inspect)"),
            ("cpx", "Convert, validate, and diff universal CPX v1.0 codeplugs"),
            ("doctor", "Check cross-platform toolchain, LLVM tools, boards & USB health"),
            ("completions", "Generate shell completions (bash, zsh, fish)"),
        ],
    ),
]


def _run_py(script: str, args: list[str], extra_env: dict[str, str] | None = None) -> int:
    env = cli_ui.cargo_env(extra_env)
    return subprocess.call([sys.executable, str(TOOLS_DIR / script), *args], cwd=str(REPO_ROOT), env=env)


def _run_exec(cmd: list[str], extra_env: dict[str, str] | None = None) -> int:
    env = toolchain.build_env(extra_env)
    return subprocess.call(cmd, cwd=str(REPO_ROOT), env=env)


def _print_help() -> int:
    cli_ui.header(f"Farad Developer CLI v{CLI_VERSION}", "Lattice Initiative · firmware, RigWire, KernFS & Dock toolchain")
    print(f"\n  {cli_ui.bold('Usage:')}  ./farad <command> [options]   {cli_ui.gray('(or farad.cmd on Windows)')}")
    for group, items in COMMAND_GROUPS:
        cli_ui.section(group)
        for cmd, desc in items:
            print(f"    {cli_ui.cyan(f'{cmd:<12}')}  {desc}")
    cli_ui.section("Global Flags & Builder Options")
    for flag, desc in (
        ("-h, --help", "Show this help message (or `<cmd> --help` for subcommand help)"),
        ("-V, --version", "Show CLI version"),
        ("--no-color", "Disable ANSI colors (also respects NO_COLOR=1)"),
        ("--target, -t", "Override device target (any src/board/*/board.toml slug/alias, or 'all')"),
        ("--profile", "Cargo profile ('release', 'fast', 'dev') or --fast / --dev"),
        ("--preset", "Build preset ('full', 'lean', 'security')"),
        ("--reproducible", "Pin SOURCE_DATE_EPOCH to HEAD commit for deterministic builds"),
        ("--no-stack", "Skip static Cortex-M0+ nested-IRQ stack check during build"),
        ("--no-invariants", "Skip check_firmware_invariants.py during build"),
        ("--port, -p", "Serial device port (e.g. /dev/ttyACM0, COM3, /dev/cu.usbmodem*)"),
        ("--json FILE", "Export structured Flash/SRAM/Stack telemetry to JSON"),
    ):
        print(f"    {cli_ui.gray(f'{flag:<14}')}  {desc}")
    print("")
    return cli_ui.EXIT_OK


def _run_boards(args: list[str]) -> int:
    if "-h" in args or "--help" in args:
        print("Usage: ./farad boards [--check] [--json]\n\nList or validate all declarative src/board/*/board.toml platforms.")
        return cli_ui.EXIT_OK
    if "--check" in args:
        return _run_py("check_boards.py", [])

    all_boards = boards.discover_boards(REPO_ROOT)
    if "--json" in args:
        print(json.dumps([b.to_dict() for b in all_boards], indent=2))
        return cli_ui.EXIT_OK

    cli_ui.header(
        f"Farad Hardware Platforms ({len(all_boards)})",
        "Declarative 3-tier registry: src/mcu/*/platform.toml + src/board/*/board.toml",
    )
    cli_ui.table(
        ("Target", "Tier", "Form", "MCU", "Display", "Flash / RAM", "RF Chain", "Status"),
        (
            (
                cli_ui.cyan(b.display),
                b.tier,
                b.form_factor,
                f"{b.mcu.split('.')[-1]} ({b.isa})",
                f"{b.display_width}x{b.display_height} {b.display_format}",
                f"{b.flash_budget // 1024}K / {b.ram_budget // 1024}K",
                ", ".join(c.split(".")[-1] for c in b.rf_chips) or "—",
                cli_ui.green(b.evidence_build) if b.buildable else cli_ui.yellow(b.evidence_build),
            )
            for b in all_boards
        ),
        right_align=(5,),
    )
    return cli_ui.EXIT_OK


def _run_completions(args: list[str]) -> int:
    if not args or args[0] in ("-h", "--help"):
        print("Usage: ./farad completions <bash|zsh|fish>\n\nPrint shell completion script to stdout.")
        return cli_ui.EXIT_OK
    shell = args[0].lower()
    cmds = [c for _, grp in COMMAND_GROUPS for c, _ in grp]
    cmd_str = " ".join(cmds)
    targets = " ".join([b.display for b in boards.buildable_boards(REPO_ROOT)] + ["all"])

    if shell == "bash":
        print(f"""_farad_complete() {{
    local cur prev cmd
    COMPREPLY=()
    cur="${{COMP_WORDS[COMP_CWORD]}}"
    prev="${{COMP_WORDS[COMP_CWORD-1]}}"
    cmd="${{COMP_WORDS[1]}}"
    if [[ ${{COMP_CWORD}} -eq 1 ]]; then
        COMPREPLY=( $(compgen -W "{cmd_str}" -- "${{cur}}") )
        return 0
    fi
    case "${{prev}}" in
        --target|-t) COMPREPLY=( $(compgen -W "{targets}" -- "${{cur}}") ); return 0 ;;
        --profile)   COMPREPLY=( $(compgen -W "release fast dev" -- "${{cur}}") ); return 0 ;;
        --preset)    COMPREPLY=( $(compgen -W "full lean security" -- "${{cur}}") ); return 0 ;;
        --bundle)    COMPREPLY=( $(compgen -W "core sys radio usb examples all" -- "${{cur}}") ); return 0 ;;
        --icons)     COMPREPLY=( $(compgen -W "classic bold minimal retro none" -- "${{cur}}") ); return 0 ;;
        --suite)     COMPREPLY=( $(compgen -W "arch unit emu wire cli specs dock budget packages matrix sil sdk fuzz" -- "${{cur}}") ); return 0 ;;
    esac
    if [[ ${{COMP_CWORD}} -eq 2 ]]; then
        case "${{cmd}}" in
            wire|monitor) COMPREPLY=( $(compgen -W "shell hello ping info status radio ptt screen key modal ls stat push pull rm sideload peek poke inspect watch dump diag sync reboot test" -- "${{cur}}") ); return 0 ;;
            map|graph)    COMPREPLY=( $(compgen -W "overview tree callers paths irqs modules export snapshot diff" -- "${{cur}}") ); return 0 ;;
            bloat)        COMPREPLY=( $(compgen -W "tasks audit phases stack fields dups outline mono calls vtables consts strings crates suggest rodata pools syscalls find modules baseline diff" -- "${{cur}}") ); return 0 ;;
            xfw)          COMPREPLY=( $(compgen -W "pack inspect verify sign extract keygen upgrade check-update selftest" -- "${{cur}}") ); return 0 ;;
            media)        COMPREPLY=( $(compgen -W "all build list inspect pack-icons export-sys-icons build-tiny5 pack-bdf pack-lang check-lang" -- "${{cur}}") ); return 0 ;;
            pkg|packages) COMPREPLY=( $(compgen -W "all core sys usb apps examples --list --watch --force --clean --json" -- "${{cur}}") ); return 0 ;;
            stack)        COMPREPLY=( $(compgen -W "--top --func --summary --verbose --max-pct --json" -- "${{cur}}") ); return 0 ;;
            perf|profile|bench) COMPREPLY=( $(compgen -W "--quick --stage --list-stages --no-cache --save-baseline --json" -- "${{cur}}") ); return 0 ;;
            diag|fault)   COMPREPLY=( $(compgen -W "--arena --summary --map --live --elf --json" -- "${{cur}}") ); return 0 ;;
            status|health) COMPREPLY=( $(compgen -W "--json" -- "${{cur}}") ); return 0 ;;
            preflight|ci) COMPREPLY=( $(compgen -W "--deep --quick --no-stack --json" -- "${{cur}}") ); return 0 ;;
            tui)          COMPREPLY=( $(compgen -W "--port --baud --snapshot --json" -- "${{cur}}") ); return 0 ;;
            setup)        COMPREPLY=( $(compgen -W "--port --bundle --icons --build --dry-run --json" -- "${{cur}}") ); return 0 ;;
            provision)    COMPREPLY=( $(compgen -W "--port --bundle --icons --icons-only --build --force --dry-run --json" -- "${{cur}}") ); return 0 ;;
            completions)  COMPREPLY=( $(compgen -W "bash zsh fish" -- "${{cur}}") ); return 0 ;;
        esac
    fi
}}
complete -F _farad_complete farad ./farad""")
        return cli_ui.EXIT_OK
    if shell == "zsh":
        pairs = "\n        ".join(f"'{c}:{d.replace(chr(39), '')}'" for _, grp in COMMAND_GROUPS for c, d in grp)
        print(f"""#compdef farad ./farad
_farad() {{
    local -a commands
    commands=(
        {pairs}
    )
    _arguments '1: :->cmd' '*::arg:->args'
    case $state in
        cmd) _describe 'farad command' commands ;;
    esac
}}
compdef _farad farad ./farad""")
        return cli_ui.EXIT_OK
    if shell == "fish":
        lines = [
            f"complete -c farad -n '__fish_use_subcommand' -a '{c}' -d '{d.replace(chr(39), '')}'"
            for _, grp in COMMAND_GROUPS
            for c, d in grp
        ]
        print("\n".join(lines))
        return cli_ui.EXIT_OK
    cli_ui.err(f"Unsupported shell '{shell}' (choose: bash, zsh, fish).")
    return cli_ui.EXIT_USAGE


def _run_clippy(args: list[str]) -> int:
    if "-h" in args or "--help" in args:
        print("Usage: ./farad clippy [--host] [cargo clippy args...]\n\nRun Clippy on Cortex-M0+ firmware (default) or host workspace (--host).")
        return cli_ui.EXIT_OK
    if "--host" in args:
        rest = [a for a in args if a != "--host"]
        target = toolchain.host_rust_target()
        return _run_exec(["cargo", "clippy", "--target", target, "--workspace", "--all-targets", *rest, "--", "-D", "warnings"])
    return _run_exec([
        "cargo", "clippy", "--release", "-p", "firmware",
        "--target", "thumbv6m-none-eabi",
        "-Zbuild-std=core,compiler_builtins",
        "-Zbuild-std-features=optimize_for_size",
        *args,
        "--", "-D", "warnings",
    ])


def _run_ports(args: list[str]) -> int:
    as_json = "--json" in args
    show_all = "--all" in args or "-a" in args
    if "-h" in args or "--help" in args:
        print("Usage: ./farad ports [--all] [--json]\n\nList connected USB and serial radio ports across Linux, macOS, and Windows.")
        return cli_ui.EXIT_OK
    try:
        from serial.tools import list_ports  # type: ignore[import-not-found]
    except ImportError:
        cli_ui.err("pyserial is not installed (run: pip install pyserial)")
        return cli_ui.EXIT_ERR

    rows = []
    for p in sorted(list_ports.comports(), key=lambda x: x.device):
        is_usb = p.vid is not None or cli_ui.is_usb_serial_device(p.device)
        if not show_all and not is_usb:
            continue
        vid_pid = f"{p.vid:04x}:{p.pid:04x}" if (p.vid is not None and p.pid is not None) else "—"
        if vid_pid == "36b7:ffff":
            mode = "RigWire CDC"
        elif vid_pid == "36b7:0001":
            mode = "Bootloader"
        elif cli_ui.is_usb_serial_device(p.device):
            mode = "USB Serial"
        else:
            mode = "Serial"
        desc = p.product or p.description or "—"
        rows.append({"device": p.device, "vid_pid": vid_pid, "mode": mode, "description": desc})

    if as_json:
        print(json.dumps(rows, indent=2))
        return cli_ui.EXIT_OK

    cli_ui.header("Connected Radio & Serial Ports", f"Host: {platform.system()} ({platform.machine()})")
    if not rows:
        cli_ui.info("No serial or USB radio ports detected.")
        return cli_ui.EXIT_OK
    cli_ui.table(
        ("Device", "VID:PID", "Mode", "Description"),
        ((r["device"], r["vid_pid"], r["mode"], r["description"]) for r in rows),
    )
    return cli_ui.EXIT_OK


def _check_cmd_ver(cmd: list[str]) -> tuple[bool, str]:
    try:
        res = subprocess.run(cmd, capture_output=True, text=True, env=cli_ui.cargo_env(), timeout=5)
        if res.returncode == 0:
            first = (res.stdout or res.stderr).strip().splitlines()[0] if (res.stdout or res.stderr).strip() else "ok"
            return True, first
        return False, f"exit {res.returncode}"
    except FileNotFoundError:
        return False, "not found"
    except Exception as exc:
        return False, str(exc)


def _run_doctor(args: list[str]) -> int:
    as_json = "--json" in args
    if "-h" in args or "--help" in args:
        print("Usage: ./farad doctor [--json]\n\nVerify Rust, LLVM sysroot tools, ARM GCC, Python, boards, GTK4/Dock & OS mount health.")
        return cli_ui.EXIT_OK

    checks: list[dict[str, object]] = []

    def add(name: str, ok: bool, detail: str, required: bool = True) -> None:
        checks.append({"check": name, "ok": ok, "required": required, "detail": detail})

    py_ok = sys.version_info >= (3, 11)
    add("Python >= 3.11", py_ok, f"{platform.python_version()} ({sys.executable})")

    ok_rc, rc_ver = _check_cmd_ver(["rustc", "--version"])
    add("Rust compiler", ok_rc, rc_ver)

    ok_cg, cg_ver = _check_cmd_ver(["cargo", "--version"])
    add("Cargo", ok_cg, cg_ver)

    targets_proc = subprocess.run(
        ["rustup", "target", "list", "--installed"], capture_output=True, text=True, env=cli_ui.cargo_env()
    ) if shutil.which("rustup") else None
    installed_targets = targets_proc.stdout.splitlines() if (targets_proc and targets_proc.returncode == 0) else []
    has_m0 = "thumbv6m-none-eabi" in installed_targets
    add("Cortex-M0+ target", has_m0, "thumbv6m-none-eabi installed" if has_m0 else "run: rustup target add thumbv6m-none-eabi")

    llvm_sz = toolchain.find_llvm_tool("llvm-size")
    llvm_oc = toolchain.find_llvm_tool("llvm-objcopy")
    has_llvm = bool(llvm_sz and llvm_oc)
    add(
        "LLVM binutils",
        has_llvm,
        "rustup llvm-tools-preview ready (fast direct ELF size/objcopy)" if has_llvm else "run: rustup component add llvm-tools-preview",
    )

    ok_clippy, clippy_ver = _check_cmd_ver(["cargo", "clippy", "--version"])
    add("Clippy", ok_clippy, clippy_ver if ok_clippy else "run: rustup component add clippy", required=False)

    sccache_path = shutil.which("sccache")
    add("sccache (build cache)", bool(sccache_path), sccache_path or "optional — install sccache for instant cross-branch caching", required=False)

    ok_gcc, gcc_ver = _check_cmd_ver(["arm-none-eabi-gcc", "--version"])
    add("ARM GCC (KRX pkgs)", ok_gcc, gcc_ver, required=False)

    # Validate declarative board.toml descriptors
    import check_boards  # noqa: E402
    b_errs = check_boards.check_all_boards()
    b_count = len(boards.discover_boards(REPO_ROOT))
    add("Board descriptors", len(b_errs) == 0, f"{b_count} board.toml validated" if not b_errs else f"{len(b_errs)} error(s) — run ./farad boards --check")

    try:
        import serial  # type: ignore[import-not-found]
        add("pyserial", True, getattr(serial, "__version__", "installed"), required=False)
    except ImportError:
        add("pyserial", False, "not installed (pip install pyserial)", required=False)

    try:
        import gi  # type: ignore[import-not-found]
        gi.require_version("Gtk", "4.0")
        gi.require_version("Adw", "1")
        from gi.repository import Adw, Gtk  # noqa: F401
        add("GTK4 + Libadwaita", True, f"GTK {Gtk.get_major_version()}.{Gtk.get_minor_version()} / Adw {Adw.get_major_version()}.{Adw.get_minor_version()}", required=False)
    except Exception:
        add("GTK4 + Libadwaita", False, "unavailable (optional, needed for ./farad dock GUI)", required=False)

    sys_name = platform.system()
    if sys_name == "Linux":
        mtool = shutil.which("gio")
        add("OS Mount (GIO)", bool(mtool), mtool or "install gvfs / glib2", required=False)
    elif sys_name == "Darwin":
        mtool = shutil.which("mount_webdav")
        add("OS Mount (WebDAV)", bool(mtool), mtool or "mount_webdav missing", required=False)
    elif sys_name == "Windows":
        mtool = shutil.which("net")
        add("OS Mount (net use)", bool(mtool), mtool or "net.exe missing", required=False)

    if as_json:
        print(json.dumps({"host": platform.platform(), "checks": checks}, indent=2))
        return cli_ui.EXIT_OK if all(c["ok"] or not c["required"] for c in checks) else cli_ui.EXIT_ERR

    cli_ui.header("Farad Toolchain Doctor", f"{platform.system()} {platform.release()} ({platform.machine()})")

    def _badge_status(ok: bool, req: bool) -> str:
        if ok:
            return cli_ui.green("OK")
        return cli_ui.red("FAIL") if req else cli_ui.yellow("OPT")

    cli_ui.table(
        ("Component", "Status", "Details"),
        ((c["check"], _badge_status(bool(c["ok"]), bool(c["required"])), c["detail"]) for c in checks),
    )
    missing_req = [c for c in checks if c["required"] and not c["ok"]]
    if missing_req:
        cli_ui.err(f"{len(missing_req)} required prerequisite(s) missing.")
        return cli_ui.EXIT_ERR
    cli_ui.ok("All required toolchain prerequisites are ready.")
    return cli_ui.EXIT_OK


def _run_status(args: list[str]) -> int:
    """Instant (<0.4s) zero-compile workspace & ELF health snapshot for humans and agents."""
    if "-h" in args or "--help" in args:
        print("Usage: ./farad status [--json]\n\nInstant zero-compile snapshot: git state, latest ELF Flash/SRAM/Stack, invariants & connected radios.")
        return cli_ui.EXIT_OK
    as_json = "--json" in args
    import time
    import tomllib
    from concurrent.futures import ThreadPoolExecutor
    import stackcheck

    t0 = time.monotonic()
    cfg_path = REPO_ROOT / "farad.toml"
    cfg: dict[str, object] = {}
    if cfg_path.is_file():
        try:
            cfg = tomllib.loads(cfg_path.read_text(encoding="utf-8"))
        except Exception:
            cfg = {}
    proj = cfg.get("project", {}) if isinstance(cfg.get("project"), dict) else {}
    tgt = cfg.get("target", {}) if isinstance(cfg.get("target"), dict) else {}
    import boards as _boards
    _def_board = _boards.default_board(REPO_ROOT)
    device = str(tgt.get("device") or (_def_board.display if _def_board else "unknown"))
    flash_budget = int(proj.get("flash_budget", _def_board.flash_budget if _def_board else 120_320))
    ram_budget = int(proj.get("ram_budget", _def_board.ram_budget if _def_board else 16_384))
    elf_str = stackcheck.find_latest_elf()
    elf_path = Path(elf_str) if elf_str else None

    def _git_info() -> dict[str, object]:
        try:
            branch = subprocess.check_output(["git", "rev-parse", "--abbrev-ref", "HEAD"], cwd=str(REPO_ROOT), text=True, stderr=subprocess.DEVNULL).strip()
            sha = subprocess.check_output(["git", "rev-parse", "--short=7", "HEAD"], cwd=str(REPO_ROOT), text=True, stderr=subprocess.DEVNULL).strip()
            st_out = subprocess.check_output(["git", "status", "--porcelain"], cwd=str(REPO_ROOT), text=True, stderr=subprocess.DEVNULL)
            dirty = len([ln for ln in st_out.splitlines() if ln.strip()])
            return {"branch": branch, "sha": sha, "dirty_files": dirty}
        except Exception:
            return {"branch": "?", "sha": "?", "dirty_files": 0}

    def _inv_check() -> tuple[bool, str]:
        p = subprocess.run(
            [sys.executable, str(TOOLS_DIR / "check_firmware_invariants.py")],
            cwd=str(REPO_ROOT), env=cli_ui.cargo_env(), capture_output=True, text=True,
        )
        lines = [ln.strip() for ln in (p.stdout + "\n" + p.stderr).splitlines() if ln.strip()]
        return p.returncode == 0, (lines[-1] if lines else ("OK" if p.returncode == 0 else "FAIL"))

    def _ports_list() -> list[str]:
        try:
            from serial.tools import list_ports  # type: ignore[import-not-found]
            return [p.device for p in sorted(list_ports.comports(), key=lambda x: x.device) if p.vid is not None or cli_ui.is_usb_serial_device(p.device)]
        except Exception:
            return []

    with ThreadPoolExecutor(max_workers=4) as pool:
        f_git = pool.submit(_git_info)
        f_inv = pool.submit(_inv_check)
        f_ports = pool.submit(_ports_list)
        f_sec = pool.submit(toolchain.measure_elf_sections, elf_path) if elf_path else None
        f_stk = pool.submit(stackcheck.analyze_elf, str(elf_path)) if elf_path else None

        git = f_git.result()
        inv_ok, inv_msg = f_inv.result()
        ports = f_ports.result()
        secs = f_sec.result() if f_sec else {}
        stk = None
        if f_stk:
            try:
                stk = f_stk.result()
                stk.pop("_funcs", None)
            except Exception:
                stk = None

    flash_used = (secs.get(".vector_table", 192) + secs.get(".text", 0) + secs.get(".rodata", 0) + secs.get(".data", 0)) if secs else None
    ram_used = (secs.get(".data", 0) + secs.get(".bss", 0) + secs.get(".uninit", 0)) if secs else None
    dt = round(time.monotonic() - t0, 3)

    report = {
        "target": device,
        "git": git,
        "elf": str(elf_path) if elf_path else None,
        "flash": {"used": flash_used, "budget": flash_budget, "free": (flash_budget - flash_used) if flash_used is not None else None},
        "sram": {"used": ram_used, "budget": ram_budget, "free": (ram_budget - ram_used) if ram_used is not None else None},
        "stack": {k: stk[k] for k in ("worst", "stack_room", "free", "pct", "main_depth", "deepest_irq", "irq_max")} if stk else None,
        "invariants": {"ok": inv_ok, "summary": inv_msg},
        "ports": ports,
        "duration_s": dt,
    }
    if as_json:
        print(json.dumps(report, indent=2))
        return cli_ui.EXIT_OK

    cli_ui.header("Farad Workspace Status", f"{git['branch']}@{git['sha']} ({git['dirty_files']} modified) · {dt:.2f}s")
    cli_ui.kv("Target", f"{cli_ui.cyan(device)} (farad.toml)")
    cli_ui.kv("Invariants", cli_ui.green("OK") if inv_ok else cli_ui.red(f"FAIL: {inv_msg}"))
    cli_ui.kv("Radios", ", ".join(ports) if ports else cli_ui.gray("none connected"))
    if flash_used is not None and ram_used is not None:
        cli_ui.section(f"Latest ELF ({elf_path})")
        print(cli_ui.memory_bar("FLASH", flash_used, flash_budget))
        print(cli_ui.memory_bar("SRAM", ram_used, ram_budget))
        if stk is not None:
            print(cli_ui.memory_bar("STACK", stk["worst"], stk["stack_room"]))
            print(cli_ui.gray(f"  Main {stk['main_depth']:,} B + IRQ {stk['irq_max']:,} B ({stk['deepest_irq']}) · Free {stk['free']:+d} B"))
    else:
        cli_ui.info("No release ELF built yet (run `./farad build`).")
    print("")
    return cli_ui.EXIT_OK


def _run_preflight(args: list[str]) -> int:
    """Fast parallel pre-commit gate: check, invariants, boards, ABI, RigWire & stack (+ optional --deep silicon-twin perf vaccine)."""
    if "-h" in args or "--help" in args:
        print(
            "Usage: ./farad preflight [--deep] [--quick] [--no-stack] [--json]\n\n"
            "Run fast parallel pre-commit checks: cargo check, invariants, boards, ABI sync, RigWire tests & static stack.\n"
            "Pass --deep to also run the 9-stage silicon-twin vaccine suite (./farad perf) before flashing.\n"
            "Combine --deep --quick for a fast pre-flash silicon-twin check."
        )
        return cli_ui.EXIT_OK
    as_json = "--json" in args
    skip_stack = "--no-stack" in args
    deep = "--deep" in args
    quick = "--quick" in args
    import time
    from concurrent.futures import ThreadPoolExecutor
    import stackcheck

    t0 = time.monotonic()
    jobs: list[tuple[str, list[str], bool]] = [
        ("check", [sys.executable, str(TOOLS_DIR / "builder.py"), "--check", "--deny-warnings", "--quiet"], True),
        ("invariants", [sys.executable, str(TOOLS_DIR / "check_firmware_invariants.py")], True),
        ("arch", [sys.executable, str(TOOLS_DIR / "arch_check.py")], True),
        ("boards", [sys.executable, str(TOOLS_DIR / "check_boards.py")], True),
        ("abi", [sys.executable, str(TOOLS_DIR / "farad_cli.py"), "abi", "--check"], True),
        ("rigwire", [sys.executable, str(TOOLS_DIR / "rigwire.py"), "test"], True),
        ("arena", [sys.executable, str(TOOLS_DIR / "diag_fault.py"), "--arena", "--summary"], True),
    ]
    elf_str = stackcheck.find_latest_elf()
    if not skip_stack and elf_str:
        jobs.append(("stack", [sys.executable, str(TOOLS_DIR / "stackcheck.py"), "--summary", elf_str], True))

    def _exec(item: tuple[str, list[str], bool]) -> dict[str, object]:
        name, cmd, req = item
        ts = time.monotonic()
        p = subprocess.run(cmd, cwd=str(REPO_ROOT), env=cli_ui.cargo_env(), capture_output=True, text=True)
        dt = round(time.monotonic() - ts, 2)
        out = (p.stdout or "") + ("\n" + p.stderr if p.stderr else "")
        lines = [ln.strip() for ln in out.splitlines() if ln.strip()]
        summary = lines[-1] if lines else ("OK" if p.returncode == 0 else f"exit {p.returncode}")
        return {"name": name, "ok": p.returncode == 0, "required": req, "duration_s": dt, "summary": summary[:90], "output": out.strip()}

    with ThreadPoolExecutor(max_workers=len(jobs)) as pool:
        results = list(pool.map(_exec, jobs))

    if deep and not any(r["required"] and not r["ok"] for r in results):
        perf_cmd = [sys.executable, str(TOOLS_DIR / "perf_bench.py")]
        if quick:
            perf_cmd.append("--quick")
        if as_json:
            perf_cmd.append("--json")
        ts = time.monotonic()
        if as_json:
            p = subprocess.run(perf_cmd, cwd=str(REPO_ROOT), env=cli_ui.cargo_env(), capture_output=True, text=True)
            dt = round(time.monotonic() - ts, 2)
            out = (p.stdout or "") + ("\n" + p.stderr if p.stderr else "")
            summary = "silicon-twin vaccine passed" if p.returncode == 0 else f"vaccine failed (exit {p.returncode})"
            results.append({"name": "perf", "ok": p.returncode == 0, "required": True, "duration_s": dt, "summary": summary, "output": out.strip()})
        else:
            p = subprocess.run(perf_cmd, cwd=str(REPO_ROOT), env=cli_ui.cargo_env())
            dt = round(time.monotonic() - ts, 2)
            summary = "silicon-twin vaccine passed" if p.returncode == 0 else f"vaccine failed (exit {p.returncode})"
            results.append({"name": "perf", "ok": p.returncode == 0, "required": True, "duration_s": dt, "summary": summary, "output": ""})

    total_s = round(time.monotonic() - t0, 2)
    failed = [r for r in results if r["required"] and not r["ok"]]

    if as_json:
        print(json.dumps({"ok": len(failed) == 0, "duration_s": total_s, "checks": [{k: v for k, v in r.items() if k != "output"} for r in results]}, indent=2))
        return cli_ui.EXIT_ERR if failed else cli_ui.EXIT_OK

    cli_ui.header("Farad Parallel Preflight Gate", f"{len(results)} checks in {total_s:.2f}s")
    cli_ui.table(
        ("Gate", "Status", "Time", "Summary"),
        (
            (r["name"], cli_ui.green("PASS") if r["ok"] else cli_ui.red("FAIL"), f"{r['duration_s']:.2f}s", r["summary"])
            for r in results
        ),
        right_align=(2,),
    )
    print("")
    if failed:
        for r in failed:
            out = str(r.get("output") or "").strip()
            if out:
                tail = "\n".join(out.splitlines()[-15:])
                cli_ui.section(f"Failure output: {r['name']}")
                print(tail)
                print("")
        cli_ui.err(f"Preflight failed ({len(failed)}/{len(results)} gate(s)): {', '.join(str(r['name']) for r in failed)}")
        return cli_ui.EXIT_ERR
    cli_ui.ok(f"All {len(results)} preflight gates passed in {total_s:.2f}s.")
    return cli_ui.EXIT_OK


def main(argv: list[str] | None = None) -> int:
    args = list(sys.argv[1:] if argv is None else argv)
    if "--no-color" in args:
        os.environ["NO_COLOR"] = "1"
        args = [a for a in args if a != "--no-color"]
    if not args:
        return _run_py("builder.py", [])

    cmd, rest = args[0], args[1:]

    if cmd in ("help", "--help", "-h"):
        return _print_help()
    if cmd in ("--version", "-V", "version"):
        print(f"farad {CLI_VERSION}")
        return cli_ui.EXIT_OK

    if cmd == "build":
        return _run_py("builder.py", rest)
    if cmd == "check":
        return _run_py("builder.py", ["--check", *rest])
    if cmd == "watch":
        has_mode = any(f in rest for f in ("--fast", "--dev", "--profile", "--check"))
        extra = [] if has_mode else ["--check"]
        return _run_py("builder.py", ["--watch", *extra, *rest])
    if cmd in ("dry-run", "info"):
        return _run_py("builder.py", ["--dry-run", *rest])
    if cmd == "flash":
        want_prov = False
        prov_bundle = "core"
        prov_extra: list[str] = []
        flash_args: list[str] = []
        i = 0
        while i < len(rest):
            a = rest[i]
            if a == "--provision":
                want_prov = True
                if i + 1 < len(rest) and rest[i + 1] in ("core", "sys", "radio", "usb", "all"):
                    prov_bundle = rest[i + 1]
                    i += 2
                    continue
                i += 1
                continue
            if a.startswith("--provision="):
                want_prov = True
                prov_bundle = a.split("=", 1)[1] or "core"
                i += 1
                continue
            if a == "--build-pkgs":
                prov_extra.append("--build")
                i += 1
                continue
            flash_args.append(a)
            i += 1
        rc = _run_py("builder.py", ["--flash", *flash_args])
        if rc != 0 or not want_prov:
            return rc
        import time as _time
        if "--dry-run" not in flash_args:
            _time.sleep(1.5)
        return _run_py("provision.py", ["--bundle", prov_bundle, *prov_extra])
    if cmd == "size":
        return _run_py("builder.py", ["--size", *rest])
    if cmd in ("status", "health"):
        return _run_status(rest)
    if cmd in ("preflight", "ci"):
        return _run_preflight(rest)
    if cmd == "boards":
        return _run_boards(rest)
    if cmd == "completions":
        return _run_completions(rest)
    if cmd == "clippy":
        return _run_clippy(rest)
    if cmd in ("pkg", "packages"):
        return _run_py("pkg.py", rest)
    if cmd == "bloat":
        return _run_py("bloat.py", rest)
    if cmd == "lint":
        return _run_py("archlint.py", rest)
    if cmd in ("wire", "monitor"):
        return _run_py("rigwire.py", rest)
    if cmd == "tui":
        return _run_py("tui.py", rest)
    if cmd == "setup":
        if "-h" in rest or "--help" in rest:
            print("Usage: ./farad setup [--port PORT] [--bundle core|sys|all] [--icons classic|bold|minimal|retro] [--build] [--dry-run] [--json]\n\nOne-command radio onboarding: provisions packages + icon theme over RigWire and syncs RTC.")
            return cli_ui.EXIT_OK
        has_bundle = any(a == "--bundle" or a.startswith("--bundle=") for a in rest)
        prov_args = rest if has_bundle else ["--bundle", "core", *rest]
        rc = _run_py("provision.py", prov_args)
        if rc != 0 or "--dry-run" in rest:
            return rc
        # Sync RTC clock over RigWire after provisioning
        port_args: list[str] = []
        for idx, a in enumerate(rest):
            if a in ("-p", "--port") and idx + 1 < len(rest):
                port_args = ["-p", rest[idx + 1]]
                break
            if a.startswith("--port="):
                port_args = [a]
                break
        return _run_py("rigwire.py", [*port_args, "sync"])
    if cmd == "provision":
        return _run_py("provision.py", rest)
    if cmd == "media":
        return _run_py("pack_media.py", rest)
    if cmd == "xfw":
        return _run_py("xfw.py", rest)
    if cmd == "release":
        return _run_py("release.py", rest)
    if cmd in ("upgrade", "update"):
        if rest and rest[0] in ("--check", "check"):
            return _run_py("xfw.py", ["check-update", *rest[1:]])
        if rest and rest[0] in ("--pkgs", "pkgs", "packages"):
            sub_args = rest[1:]
            has_bundle = any(a == "--bundle" or a.startswith("--bundle=") for a in sub_args)
            if not has_bundle and not any(not a.startswith("-") for a in sub_args):
                sub_args = ["--bundle", "all", *sub_args]
            return _run_py("provision.py", ["--build", *sub_args])
        return _run_py("xfw.py", ["upgrade", *rest])
    if cmd == "mount":
        return _run_py("kernfs_mount.py", rest)
    if cmd in ("ports", "devices"):
        return _run_ports(rest)
    if cmd == "doctor":
        return _run_doctor(rest)
    if cmd == "emu":
        return _run_py("emu.py", rest)
    if cmd == "dock":
        dock_src = str(REPO_ROOT / "dock" / "src")
        cur_pp = os.environ.get("PYTHONPATH", "")
        pp_parts = [dock_src, str(TOOLS_DIR)] + ([cur_pp] if cur_pp else [])
        env = cli_ui.cargo_env({"PYTHONPATH": os.pathsep.join(pp_parts)})
        try:
            return subprocess.call([sys.executable, "-m", "farad_dock", *rest], cwd=str(REPO_ROOT), env=env)
        except KeyboardInterrupt:
            return 0
    if cmd == "verify":
        return _run_py("verify/runner.py", rest)
    if cmd == "stack":
        return _run_py("stackcheck.py", rest)
    if cmd in ("perf", "profile", "bench"):
        import perf_bench
        return perf_bench.main(rest)
    if cmd in ("diag", "fault"):
        import diag_fault
        return diag_fault.main(rest)
    if cmd in ("map", "graph"):
        return _run_py("fwmap.py", rest)
    if cmd == "invariants":
        return _run_py("check_firmware_invariants.py", rest)
    if cmd == "arch":
        return _run_py("arch_check.py", rest)
    if cmd == "audit":
        return _run_py("audit_krx.py", rest)
    if cmd == "cpx":
        return _run_py("cpx.py", rest)
    if cmd == "test":
        if not rest or all(a in ("-v", "--verbose", "--json") for a in rest):
            return _run_py("verify/runner.py", ["--suite", "unit", *rest])
        target = toolchain.host_rust_target()
        return _run_exec(["cargo", "test", "--target", target, "--workspace", *rest])
    if cmd == "abi":
        target = toolchain.host_rust_target()
        return _run_exec([
            "cargo", "run", "--quiet", "--profile", "host", "--target", target,
            "-p", "abi", "--features", "describe", "--bin", "abigen", "--",
            str(REPO_ROOT / "sdk" / "c" / "krx_ops.h"), *rest,
        ])
    if cmd in ("fmt", "format"):
        return _run_exec(["cargo", "fmt", "--all", *rest])
    if cmd == "disasm":
        elf = REPO_ROOT / "target" / "thumbv6m-none-eabi" / "release" / "firmware"
        objdump = toolchain.find_llvm_tool("llvm-objdump", ("arm-none-eabi-objdump",))
        if objdump and elf.is_file():
            return _run_exec([objdump, "-d", "--no-show-raw-insn", str(elf), *rest])
        return _run_exec(["cargo", "objdump", "--release", "-p", "firmware", "--", "-d", "--no-show-raw-insn", *rest])
    if cmd in ("clean", "distclean"):
        rc = _run_exec(["cargo", "clean"])
        for fname in ("firmware.bin", "firmware_packed.bin", "farad.xfw", "farad.elf"):
            p = REPO_ROOT / "target" / fname
            if p.exists():
                p.unlink(missing_ok=True)
        dist_dir = REPO_ROOT / "target" / "dist"
        if dist_dir.is_dir():
            shutil.rmtree(dist_dir, ignore_errors=True)
        if cmd == "distclean":
            for d in (REPO_ROOT / "dock" / "build", REPO_ROOT / "dock" / "dist"):
                if d.is_dir():
                    shutil.rmtree(d, ignore_errors=True)
            for bdir in (REPO_ROOT / "packages").rglob("build"):
                if bdir.is_dir():
                    shutil.rmtree(bdir, ignore_errors=True)
        if rc == 0:
            cli_ui.ok("Deep clean complete." if cmd == "distclean" else "Clean complete.")
        return rc

    # Backward-compatible default: forward flags directly to builder.py
    if cmd.startswith("-"):
        return _run_py("builder.py", args)

    known = [c for _, grp in COMMAND_GROUPS for c, _ in grp] + ["format", "devices", "monitor", "packages", "health", "ci", "update", "fault", "profile", "bench", "help", "version"]
    matches = difflib.get_close_matches(cmd, known, n=2, cutoff=0.6)
    hint = f" Did you mean: {', '.join(matches)}?" if matches else " Run './farad help' to list commands."
    cli_ui.err(f"Unknown command '{cmd}'.{hint}")
    return cli_ui.EXIT_USAGE


if __name__ == "__main__":
    cli_ui.run_main(main)
