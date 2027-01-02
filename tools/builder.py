#!/usr/bin/env python3
"""
Farad firmware builder, memory analyzer & multi-target build orchestrator.

Features:
  • Declarative platform discovery via `src/board/*/board.toml` (`tools/boards.py`)
  • Profiles: `release` (fat LTO, min Flash), `fast` (thin LTO + incremental), `dev`
  • Live streaming Cargo progress with Braille spinner & elapsed timer
  • Direct rustup sysroot `llvm-size` & `llvm-objcopy` (zero redundant Cargo invocations)
  • Build-over-build Flash/SRAM delta tracking & ceiling ratchet checks
  • Reproducible builds (`--reproducible` / `SOURCE_DATE_EPOCH`)
  • Multi-target matrix builds (`--target all`) & live watch mode (`--watch`)
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import time
import tomllib
from datetime import datetime, timezone
from pathlib import Path
from typing import Any

TOOLS_DIR = Path(__file__).resolve().parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import boards  # noqa: E402
import cli_ui  # noqa: E402
import arena_budget  # noqa: E402
import stackcheck  # noqa: E402
import toolchain  # noqa: E402
from concurrent.futures import ThreadPoolExecutor

cli_ui.init_console()

DEFAULT_FLASH_BUDGET = 120_320  # 117.5 KB (top 512 B reserved for Monotonic Security Vault)
DEFAULT_RAM_BUDGET = 16_384     # 16 KB SRAM

_CARGO_STATUS_RE = re.compile(r"^\s*(Compiling|Checking|Fresh|Blocking|Finished|Updating|Downloading)\s+(.+)$")


def find_root_dir() -> Path:
    current = Path(__file__).resolve().parent
    while current != current.parent:
        if (current / "farad.toml").exists() or (current / "Cargo.toml").exists():
            return current
        current = current.parent
    return Path.cwd()


def git_short_sha(root_dir: Path) -> str:
    try:
        out = subprocess.check_output(
            ["git", "rev-parse", "--short=7", "HEAD"],
            cwd=str(root_dir),
            stderr=subprocess.DEVNULL,
            text=True,
        ).strip()
        return out or "nogit"
    except Exception:
        return "nogit"


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as fp:
        for chunk in iter(lambda: fp.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def load_build_config(config_path: Path) -> dict[str, Any] | None:
    if not config_path.exists():
        return None
    try:
        with config_path.open("rb") as f:
            return tomllib.load(f)
    except Exception as exc:
        cli_ui.warn(f"Failed to parse {config_path}: {exc}")
        return None


def resolve_features(
    cfg: dict[str, Any] | None,
    preset: str | None = None,
    extra_features: list[str] | None = None,
) -> tuple[dict[str, dict[str, bool]], list[str]]:
    feature_categories: dict[str, dict[str, bool]] = {}
    active_features: set[str] = set()

    if preset:
        active_features.add(preset)
        if extra_features:
            for f in extra_features:
                if f.strip():
                    active_features.add(f.strip())
        return feature_categories, sorted(active_features)

    if cfg and "features" in cfg:
        for cat_name, items in cfg["features"].items():
            if isinstance(items, dict):
                feature_categories[cat_name] = {}
                for feat, enabled in items.items():
                    feature_categories[cat_name][feat] = bool(enabled)
                    if enabled:
                        active_features.add(feat)

    if extra_features:
        for f in extra_features:
            f = f.strip()
            if f:
                active_features.add(f)

    return feature_categories, sorted(active_features)


def display_config_summary(
    cfg: dict[str, Any] | None,
    board: boards.BoardProfile | None,
    device_label: str,
    profile_name: str,
    categories: dict[str, dict[str, bool]],
    active_features: list[str],
    *,
    config_label: str,
    reproducible: bool,
    sccache_active: bool,
) -> None:
    proj = cfg.get("project", {}) if cfg else {}
    target_cfg = cfg.get("target", {}) if cfg else {}
    chip = board.mcu if board else proj.get("chip", "PY32F071xB")
    isa = board.isa if board else "armv6m"
    cpu_clock = target_cfg.get("cpu_clock", board.clock_mhz if board else 48)

    meta_tags = [cli_ui.cyan(profile_name)]
    if reproducible:
        meta_tags.append(cli_ui.green("reproducible"))
    if sccache_active:
        meta_tags.append(cli_ui.magenta("sccache"))

    cli_ui.kv("Config", f"{config_label}  [{', '.join(meta_tags)}]")
    cli_ui.kv("Target", f"{cli_ui.cyan(device_label)} ({chip} · {isa}) @ {cli_ui.bold(f'{cpu_clock} MHz')}")
    board_feats = [f for f in active_features if f.startswith("target_") or f in ("gnss", "rgb_backlight")]
    if board_feats:
        cli_ui.kv("Profile", cli_ui.magenta(", ".join(board_feats)))

    if categories:
        print(f"  {cli_ui.bold(f'Features ({len(active_features)}):')}")
        for cat, feats in categories.items():
            on_list = [f for f, en in feats.items() if en]
            off_list = [f for f, en in feats.items() if not en]
            parts = []
            if on_list:
                parts.append(cli_ui.green(",".join(on_list)))
            if off_list:
                parts.append(cli_ui.gray(f"(off: {','.join(off_list)})"))
            print(f"    • {cli_ui.bold(f'{cat:<18}')} {' '.join(parts)}")
    else:
        cli_ui.kv(f"Features ({len(active_features)})", cli_ui.green(", ".join(active_features) or "default"))


def _run_cargo_streaming(
    cmd: list[str],
    *,
    cwd: Path,
    env: dict[str, str],
    tag: str,
    label: str,
    verbose: bool = False,
    quiet: bool = False,
) -> tuple[int, str, float]:
    """Execute Cargo with live crate-level spinner updates and full stderr capture."""
    if verbose:
        cli_ui.info(f"$ {' '.join(cmd)}")
        t0 = time.monotonic()
        proc = subprocess.run(cmd, cwd=str(cwd), env=env, capture_output=False, text=True)
        return proc.returncode, "", time.monotonic() - t0

    captured: list[str] = []
    with cli_ui.LiveStep(tag, label, quiet=quiet) as live:
        proc = subprocess.Popen(
            cmd,
            cwd=str(cwd),
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            text=True,
            bufsize=1,
        )
        assert proc.stdout is not None
        for raw_line in proc.stdout:
            captured.append(raw_line)
            line = raw_line.strip()
            m = _CARGO_STATUS_RE.match(line)
            if m:
                verb, detail = m.group(1), m.group(2)
                if verb in ("Compiling", "Checking"):
                    crate = detail.split()[0]
                    live.update(f"{verb} {crate}")
                elif verb == "Blocking":
                    live.update("Waiting for cargo lock")
        rc = proc.wait()
        output = "".join(captured)
        warns = [ln for ln in output.splitlines() if "warning:" in ln and not ln.strip().startswith("warning: `")]
        if rc == 0:
            w_note = f" ({len(warns)} warning(s))" if warns else " · 0 warnings"
            dt = live.finish(True, f"{label}{w_note}")
        else:
            dt = live.finish(False, f"{label} failed")
    return rc, output, dt


def _prev_snapshot_path(root_dir: Path, slug: str, profile_name: str) -> Path:
    return root_dir / "target" / f".last_build_{slug}_{profile_name}.json"


def _load_prev_snapshot(path: Path) -> dict[str, int]:
    if not path.is_file():
        return {}
    try:
        return json.loads(path.read_text(encoding="utf-8"))
    except Exception:
        return {}


def _save_prev_snapshot(path: Path, flash_used: int, ram_used: int, stack_worst: int | None = None) -> None:
    try:
        path.parent.mkdir(parents=True, exist_ok=True)
        payload: dict[str, int] = {"flash_used": flash_used, "ram_used": ram_used}
        if stack_worst is not None:
            payload["stack_worst"] = stack_worst
        path.write_text(json.dumps(payload) + "\n", encoding="utf-8")
    except Exception:
        pass


def _profile_to_cargo_args(profile_name: str) -> tuple[list[str], str]:
    """Return `(cargo_profile_args, target_subdir)` for `release`, `fast`, or `dev`."""
    if profile_name == "release":
        return ["--release"], "release"
    if profile_name == "fast":
        return ["--profile", "fast"], "fast"
    return [], "debug"


def build_single_target(
    root_dir: Path,
    args: argparse.Namespace,
    cfg: dict[str, Any] | None,
    device_raw: str,
    *,
    is_default_target: bool,
    config_label: str,
) -> dict[str, Any]:
    """Build (or check) a single board target and return structured build telemetry."""
    t_total_start = time.monotonic()
    stages: list[tuple[str, float]] = []

    board = boards.resolve_board(device_raw, root_dir)
    if board is not None and not board.buildable:
        cli_ui.err(f"Target '{board.display}' ({board.id}) is marked '{board.evidence_build}' and not yet buildable.")
        sys.exit(cli_ui.EXIT_ERR)

    display_name = board.display if board else device_raw
    rust_target = board.rust_target if board else "thumbv6m-none-eabi"
    xfw_slug = board.xfw_slug if board else device_raw.lower().replace(" ", "-")
    target_slug = device_raw.lower().replace(" ", "-")

    # Memory budgets: declarative board.toml is canonical; farad.toml overrides only default target if set.
    cfg_flash = cfg.get("project", {}).get("flash_budget") if cfg else None
    if cfg_flash is not None and is_default_target and not args.target:
        flash_budget = int(cfg_flash)
    elif board is not None:
        flash_budget = board.flash_budget
    else:
        flash_budget = DEFAULT_FLASH_BUDGET
    ram_budget = (
        int(cfg.get("project", {}).get("ram_budget", board.ram_budget if board else DEFAULT_RAM_BUDGET))
        if cfg
        else (board.ram_budget if board else DEFAULT_RAM_BUDGET)
    )

    profile_name = "dev" if args.dev else ("fast" if args.fast else args.profile)
    cargo_profile_args, target_subdir = _profile_to_cargo_args(profile_name)

    extra_feats: list[str] = list(board.cargo_features) if board else []
    if args.features:
        extra_feats.extend(args.features.split(","))
    categories, active_features = resolve_features(cfg, preset=args.preset, extra_features=extra_feats or None)

    extra_env: dict[str, str] = {}
    if board is not None:
        extra_env["FARAD_BOARD_FLASH_ORIGIN"] = f"0x{board.flash_origin:08X}"
        extra_env["FARAD_BOARD_FLASH_LEN"] = str(flash_budget)
        extra_env["FARAD_BOARD_RAM_LEN"] = str(ram_budget)
        extra_env["FARAD_BOARD_LABEL"] = f"{board.display} / {board.mcu.split('.')[-1].upper()}"
    if args.reproducible and "SOURCE_DATE_EPOCH" not in os.environ:
        epoch = toolchain.git_commit_epoch(root_dir)
        if epoch is not None:
            extra_env["SOURCE_DATE_EPOCH"] = str(epoch)

    env = toolchain.build_env(extra_env, enable_sccache=not args.no_sccache)
    sccache_active = bool(env.get("RUSTC_WRAPPER"))

    if not args.quiet:
        display_config_summary(
            cfg,
            board,
            display_name,
            profile_name,
            categories,
            active_features,
            config_label=config_label,
            reproducible=args.reproducible or ("SOURCE_DATE_EPOCH" in env),
            sccache_active=sccache_active,
        )

    if args.dry_run:
        cli_ui.info("Dry-run complete. No compilation executed.")
        return {"target": display_name, "dry_run": True}

    if args.clean:
        with cli_ui.LiveStep("CLEAN", "Cleaning Cargo target directory", quiet=args.quiet):
            subprocess.run(["cargo", "clean"], cwd=str(root_dir), env=env, capture_output=True)

    # Step 1: Cargo Check or Build
    cargo_cmd = [
        "cargo",
        "check" if args.check else "build",
        *cargo_profile_args,
        "-p",
        "firmware",
        "--target",
        rust_target,
        "-Zbuild-std=core,compiler_builtins",
        "-Zbuild-std-features=optimize_for_size",
    ]
    if active_features:
        if cfg is not None or args.preset:
            cargo_cmd.extend(["--no-default-features", "--features", ",".join(active_features)])
        else:
            cargo_cmd.extend(["--features", ",".join(active_features)])
    if args.jobs:
        cargo_cmd.extend(["-j", str(args.jobs)])
    if args.timings:
        cargo_cmd.append("--timings")

    action_tag = "CHECK" if args.check else "BUILD"
    action_label = f"{'Checking' if args.check else 'Compiling'} {display_name} ({profile_name})"

    if not args.quiet:
        print("")
    rc, output, compile_s = _run_cargo_streaming(
        cargo_cmd,
        cwd=root_dir,
        env=env,
        tag=action_tag,
        label=action_label,
        verbose=args.verbose,
        quiet=args.quiet,
    )
    stages.append(("compile", compile_s))

    if rc != 0:
        if output:
            print(output, file=sys.stderr)
        sys.exit(cli_ui.EXIT_ERR)

    warnings = [ln for ln in output.splitlines() if "warning:" in ln and not ln.strip().startswith("warning: `")]
    if warnings:
        cli_ui.warn(f"{len(warnings)} compiler warning(s) detected:")
        for w in warnings[:6]:
            print(f"    {cli_ui.yellow('•')} {w}", file=sys.stderr)
        if len(warnings) > 6:
            print(f"    {cli_ui.gray(f'... and {len(warnings) - 6} more')}", file=sys.stderr)
        if args.deny_warnings:
            cli_ui.err("Failing build due to --deny-warnings.")
            sys.exit(cli_ui.EXIT_ERR)

    if args.timings:
        report = root_dir / "target" / "cargo-timings" / "cargo-timing.html"
        if report.is_file():
            cli_ui.info(f"Build timings report: {report}")

    if args.check:
        if not args.quiet:
            print(cli_ui.timing_strip(stages))
        return {"target": display_name, "profile": profile_name, "check": True, "warnings": len(warnings), "compile_s": round(compile_s, 3)}

    # Step 2: Parallel ELF Section, Static Nested-IRQ Stack, and Invariant Analysis
    t_sz = time.monotonic()
    elf_path = root_dir / "target" / rust_target / target_subdir / "firmware"
    run_stack = (not args.no_stack) and rust_target == "thumbv6m-none-eabi" and elf_path.is_file()
    run_invariants = (not args.no_invariants) and (not args.size) and (root_dir / "tools" / "check_firmware_invariants.py").is_file()

    stack_info: dict[str, Any] | None = None
    inv_res: subprocess.CompletedProcess[str] | None = None
    with ThreadPoolExecutor(max_workers=3) as pool:
        f_sec = pool.submit(toolchain.measure_elf_sections, elf_path)
        f_stk = pool.submit(stackcheck.analyze_elf, str(elf_path)) if run_stack else None
        inv_cmd = [
            sys.executable,
            str(root_dir / "tools" / "check_firmware_invariants.py"),
            "--elf",
            str(elf_path),
        ]
        if board is not None and board.flash_limit > 0:
            inv_cmd.extend(["--flash-limit", str(board.flash_limit)])
        f_inv = (
            pool.submit(
                subprocess.run,
                inv_cmd,
                cwd=str(root_dir),
                env=env,
                capture_output=True,
                text=True,
            )
            if run_invariants
            else None
        )
        sections = f_sec.result()
        if f_stk is not None:
            try:
                stack_info = f_stk.result()
                stack_info.pop("_funcs", None)
            except Exception as exc:
                cli_ui.warn(f"Static stack analysis skipped: {exc}")
        if f_inv is not None:
            inv_res = f_inv.result()

    if not sections or ".text" not in sections:
        cli_ui.err("Failed to measure ELF section sizes (ensure `rustup component add llvm-tools-preview`).")
        sys.exit(cli_ui.EXIT_ERR)
    stages.append(("analyze", time.monotonic() - t_sz))

    vec_size = sections.get(".vector_table", 192)
    text_size = sections.get(".text", 0)
    rodata_size = sections.get(".rodata", 0)
    data_size = sections.get(".data", 0)
    bss_size = sections.get(".bss", 0)
    uninit_size = sections.get(".uninit", 0)

    total_flash = vec_size + text_size + rodata_size + data_size
    total_ram = data_size + bss_size + uninit_size

    snap_path = _prev_snapshot_path(root_dir, target_slug, profile_name)
    prev = _load_prev_snapshot(snap_path)
    flash_delta = (total_flash - prev["flash_used"]) if "flash_used" in prev else None
    ram_delta = (total_ram - prev["ram_used"]) if "ram_used" in prev else None
    stack_delta = (
        (stack_info["worst"] - prev["stack_worst"])
        if (stack_info is not None and "stack_worst" in prev)
        else None
    )
    _save_prev_snapshot(snap_path, total_flash, total_ram, stack_info["worst"] if stack_info else None)

    if not args.quiet:
        cli_ui.section("Memory & Stack Budget")
        print(cli_ui.memory_bar("FLASH", total_flash, flash_budget, delta=flash_delta))
        print(cli_ui.memory_bar("SRAM", total_ram, ram_budget, delta=ram_delta))
        if stack_info is not None:
            print(cli_ui.memory_bar("STACK", stack_info["worst"], stack_info["stack_room"], delta=stack_delta))
        print(
            cli_ui.gray(
                f"  Vectors {vec_size:,} B · Text {text_size:,} B · Rodata {rodata_size:,} B  │  "
                f"Data {data_size:,} B · BSS {bss_size:,} B · Uninit {uninit_size:,} B"
            )
        )
        if stack_info is not None:
            print(
                cli_ui.gray(
                    f"  Stack Main {stack_info['main_depth']:,} B + IRQ {stack_info['irq_max']:,} B "
                    f"({stack_info['deepest_irq']}) · Free {stack_info['free']:+d} B"
                )
            )

    telemetry: dict[str, Any] = {
        "target": display_name,
        "chip": board.mcu if board else (cfg.get("project", {}) if cfg else {}).get("chip", "PY32F071xB"),
        "rust_target": rust_target,
        "profile": profile_name,
        "flash_used": total_flash,
        "flash_budget": flash_budget,
        "flash_free": flash_budget - total_flash,
        "flash_pct": round((total_flash / flash_budget) * 100.0, 2) if flash_budget else 0.0,
        "ram_used": total_ram,
        "ram_budget": ram_budget,
        "ram_free": ram_budget - total_ram,
        "ram_pct": round((total_ram / ram_budget) * 100.0, 2) if ram_budget else 0.0,
        "warnings": len(warnings),
        "sections": {
            "vectors": vec_size,
            "text": text_size,
            "rodata": rodata_size,
            "data": data_size,
            "bss": bss_size,
            "uninit": uninit_size,
        },
        "stack": (
            {
                "worst": stack_info["worst"],
                "stack_room": stack_info["stack_room"],
                "free": stack_info["free"],
                "pct": stack_info["pct"],
                "main_depth": stack_info["main_depth"],
                "deepest_irq": stack_info["deepest_irq"],
                "irq_max": stack_info["irq_max"],
            }
            if stack_info is not None
            else None
        ),
    }

    if args.json_out:
        out_path = Path(args.json_out)
        out_path.parent.mkdir(parents=True, exist_ok=True)
        out_path.write_text(json.dumps(telemetry, indent=2) + "\n", encoding="utf-8")

    if total_flash > flash_budget:
        cli_ui.err(f"Flash budget exceeded by {total_flash - flash_budget:,} bytes!")
        sys.exit(cli_ui.EXIT_ERR)

    flash_ceiling = cfg.get("project", {}).get("flash_ceiling") if cfg else None
    if flash_ceiling is not None and is_default_target and not args.target and profile_name == "release":
        delta_ceil = total_flash - int(flash_ceiling)
        if delta_ceil > 0:
            cli_ui.warn(f"Flash is {delta_ceil:,} B above recorded ceiling ({int(flash_ceiling):,} B).")
        elif delta_ceil < 0:
            cli_ui.ok(f"Flash is {-delta_ceil:,} B under ceiling — ratchet flash_ceiling in farad.toml to {total_flash}.")

    if total_ram > ram_budget:
        cli_ui.err(f"SRAM budget exceeded by {total_ram - ram_budget:,} bytes!")
        sys.exit(cli_ui.EXIT_ERR)

    if stack_info is not None:
        if stack_info["free"] < 64:
            kind = "OVERFLOW" if stack_info["free"] < 0 else "CRITICAL LOW MARGIN (< 64 B)"
            msg = (
                f"Static stack {kind}: {stack_info['free']:+d} B free "
                f"(worst {stack_info['worst']:,} B / room {stack_info['stack_room']:,} B; run `./farad stack --top 10`)!"
            )
            if args.allow_stack_overflow or args.size:
                cli_ui.warn(msg)
            else:
                cli_ui.err(msg)
                sys.exit(cli_ui.EXIT_ERR)
        elif stack_info["free"] < 128:
            cli_ui.warn(f"Tight static stack margin: {stack_info['free']:+d} B free ({stack_info['pct']:.1f}% used).")

    arena_res = arena_budget.audit_arena(root_dir)
    if arena_res["count"] > 0:
        if not arena_res["ok"]:
            for ov in arena_res["overflows"]:
                cli_ui.err(f"KRX Arena L7 overflow: {ov}")
            if not args.size:
                sys.exit(cli_ui.EXIT_ERR)
        elif not args.quiet:
            lim = arena_res["limits"]
            cli_ui.ok(
                f"KRX Arena OK ({arena_res['count']} pkgs · TRANSIENT {lim['transient_bytes']:,} B · ZONE_A {lim['zone_a_max_bytes']:,} B)"
            )

    if inv_res is not None and inv_res.returncode != 0:
        cli_ui.err("Firmware architectural/safety invariants failed:")
        print((inv_res.stdout or inv_res.stderr).strip(), file=sys.stderr)
        sys.exit(cli_ui.EXIT_ERR)

    if args.size:
        total_s = time.monotonic() - t_total_start
        telemetry["duration_s"] = round(total_s, 3)
        if not args.quiet:
            print(cli_ui.timing_strip([*stages, ("total", total_s)]))
        return telemetry

    # Step 3: Canonical Artifact Extraction & Packaging
    fw_ver = args.fw_version or (cfg.get("project", {}) if cfg else {}).get("version", "0.1.0")
    git_sha = git_short_sha(root_dir)
    profile_suffix = "" if profile_name == "release" else f"-{profile_name}"
    stem = f"farad-{fw_ver}-{target_slug}-{git_sha}{profile_suffix}"

    dist_dir = root_dir / "target" / "dist"
    dist_dir.mkdir(parents=True, exist_ok=True)
    dist_bin = dist_dir / f"{stem}.bin"
    dist_qs = dist_dir / f"{stem}.qs.bin"
    dist_xfw = dist_dir / f"{stem}.xfw"
    dist_elf = dist_dir / f"{stem}.elf"
    dist_manifest = dist_dir / f"{stem}.manifest.json"
    dist_sums = dist_dir / "SHA256SUMS"

    update_default_aliases = is_default_target and not args.target
    target_bin = root_dir / "target" / "firmware.bin"
    target_packed = root_dir / "target" / "firmware_packed.bin"
    target_xfw = root_dir / "target" / "farad.xfw"
    target_elf = root_dir / "target" / "farad.elf"

    # 3a. Extract raw binary via sysroot llvm-objcopy (~10ms)
    t0 = time.monotonic()
    ok_bin, bin_info = toolchain.extract_binary(elf_path, dist_bin)
    if not ok_bin:
        cli_ui.err(f"Objcopy failed: {bin_info}")
        sys.exit(cli_ui.EXIT_ERR)
    if update_default_aliases:
        shutil.copy2(dist_bin, target_bin)
    stages.append(("bin", time.monotonic() - t0))

    # 3b. Pack Quansheng bootloader XOR image
    t0 = time.monotonic()
    pack_tool = root_dir / "tools" / "pack.py"
    if pack_tool.is_file():
        res_pack = subprocess.run(
            [sys.executable, str(pack_tool), str(dist_bin), str(dist_qs)],
            capture_output=True,
            text=True,
            env=env,
        )
        if res_pack.returncode != 0:
            cli_ui.err(f"Bootloader packing failed: {res_pack.stderr or res_pack.stdout}")
            sys.exit(cli_ui.EXIT_ERR)
        if update_default_aliases:
            shutil.copy2(dist_qs, target_packed)
    stages.append(("pack", time.monotonic() - t0))

    # 3c. Pack & verify MCU-OTA .xfw container
    t0 = time.monotonic()
    xfw_tool = root_dir / "tools" / "xfw.py"
    if xfw_tool.is_file():
        lms_key = args.lms_key or os.environ.get("KERN_LMS_KEY")
        mac_key = args.mac_key or os.environ.get("KERN_MAC_KEY")
        if args.require_signed and not (lms_key or mac_key):
            cli_ui.err("--require-signed set, but no --lms-key / --mac-key / KERN_LMS_KEY / KERN_MAC_KEY provided.")
            sys.exit(cli_ui.EXIT_ERR)
        xfw_argv = [
            "pack", str(dist_xfw),
            "--kind", "firmware", "--mcu-ota",
            "--name", "Farad",
            "--version", str(fw_ver),
            "--sec-cnt", str(args.sec_cnt),
            "--fw", f"{xfw_slug}:{dist_bin}",
        ]
        if lms_key:
            xfw_argv.extend(["--lms-key", lms_key])
        if mac_key:
            xfw_argv.extend(["--mac-key", mac_key])
        if lms_key or mac_key:
            xfw_argv.extend(["--signer", args.signer])

        verify_argv = ["verify", str(dist_xfw)]
        trust_store = root_dir / "keys" / "trusted-keys.json"
        if trust_store.is_file() and (lms_key or mac_key):
            verify_argv.extend(["--trust-store", str(trust_store)])
        if mac_key:
            verify_argv.extend(["--mac-key", mac_key])
        if args.require_signed:
            verify_argv.append("--require-auth")

        import contextlib
        import io
        import xfw as _xfw

        buf = io.StringIO()
        with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(buf):
            rc_xfw = _xfw.main(xfw_argv)
        if rc_xfw != 0:
            cli_ui.err(f"XFW packing failed: {buf.getvalue()}")
            sys.exit(cli_ui.EXIT_ERR)

        buf = io.StringIO()
        with contextlib.redirect_stdout(buf), contextlib.redirect_stderr(buf):
            rc_ver = _xfw.main(verify_argv)
        if rc_ver != 0:
            cli_ui.err(f"XFW verification failed: {buf.getvalue()}")
            sys.exit(cli_ui.EXIT_ERR)
        if update_default_aliases:
            shutil.copy2(dist_xfw, target_xfw)
    stages.append(("xfw", time.monotonic() - t0))

    # 3d. Stage ELF + Build Manifest + SHA256SUMS
    if elf_path.is_file():
        shutil.copy2(elf_path, dist_elf)
        if update_default_aliases:
            shutil.copy2(elf_path, target_elf)

    staged = [p for p in (dist_xfw, dist_qs, dist_bin, dist_elf) if p.exists()]
    artifact_entries = {}
    sum_lines = []
    for p in staged:
        digest = sha256_file(p)
        artifact_entries[p.name] = {"size": p.stat().st_size, "sha256": digest}
        sum_lines.append(f"{digest}  {p.name}")

    built_at = (
        datetime.fromtimestamp(int(env["SOURCE_DATE_EPOCH"]), tz=timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        if "SOURCE_DATE_EPOCH" in env
        else datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    )
    manifest = {
        "schema": "farad-build-manifest/v1",
        "name": (cfg.get("project", {}) if cfg else {}).get("name", "farad"),
        "version": str(fw_ver),
        "target": display_name,
        "target_slug": target_slug,
        "chip": telemetry["chip"],
        "rust_target": rust_target,
        "git_sha": git_sha,
        "profile": profile_name,
        "built_at_utc": built_at,
        "features": active_features,
        "memory": {
            "flash_used": total_flash,
            "flash_budget": flash_budget,
            "ram_used": total_ram,
            "ram_budget": ram_budget,
            "stack": telemetry["stack"],
        },
        "artifacts": artifact_entries,
    }
    dist_manifest.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    dist_sums.write_text("\n".join(sum_lines) + "\n", encoding="utf-8")

    total_s = time.monotonic() - t_total_start
    stages.append(("total", total_s))
    telemetry["duration_s"] = round(total_s, 3)

    if not args.quiet:
        cli_ui.section(f"Artifacts Ready ({stem})")
        rows = []
        if dist_xfw.exists():
            rows.append(("XFW Container", f"target/dist/{dist_xfw.name}", f"{dist_xfw.stat().st_size:,} B", "MCU-OTA verified"))
        if dist_qs.exists():
            rows.append(("Bootloader", f"target/dist/{dist_qs.name}", f"{dist_qs.stat().st_size:,} B", "XOR packed"))
        rows.append(("Raw Binary", f"target/dist/{dist_bin.name}", f"{total_flash:,} B", "flat image"))
        if dist_elf.exists():
            rows.append(("Debug ELF", f"target/dist/{dist_elf.name}", f"{dist_elf.stat().st_size:,} B", "emu / SWD"))
        cli_ui.table(("Artifact", "Path", "Size", "Notes"), rows, right_align=(2,))
        print("")
        print(cli_ui.timing_strip(stages))

    # Step 4: Optional Auto-Flash
    if args.flash:
        cli_ui.section("Flashing Radio")
        flasher_tool = root_dir / "tools" / "flasher.py"
        flash_src = dist_xfw if dist_xfw.exists() else dist_qs
        flash_argv = [sys.executable, str(flasher_tool), str(flash_src)]
        if args.port:
            flash_argv.extend(["--port", args.port])
        rc_flash = subprocess.call(flash_argv, cwd=str(root_dir), env=env)
        if rc_flash != 0:
            sys.exit(rc_flash)

    return telemetry


def _snapshot_tree(root_dir: Path) -> dict[str, float]:
    """Collect mtimes of Rust/config sources for zero-dependency `--watch` mode."""
    snap: dict[str, float] = {}
    for rel in ("farad.toml", "Cargo.toml", ".cargo/config.toml"):
        p = root_dir / rel
        if p.is_file():
            snap[str(p)] = p.stat().st_mtime
    src_dir = root_dir / "src"
    if src_dir.is_dir():
        for p in src_dir.rglob("*"):
            if p.suffix in (".rs", ".toml", ".x") and p.is_file():
                snap[str(p)] = p.stat().st_mtime
    return snap


def _run_watch_loop(root_dir: Path, args: argparse.Namespace, cfg: dict[str, Any] | None, device_raw: str, config_label: str) -> None:
    cli_ui.header("Farad Watch Mode", "Polling src/ & farad.toml · press Ctrl+C to stop")
    prev = _snapshot_tree(root_dir)

    def trigger() -> None:
        try:
            build_single_target(root_dir, args, cfg, device_raw, is_default_target=True, config_label=config_label)
        except SystemExit:
            pass

    trigger()
    while True:
        time.sleep(0.45)
        cur = _snapshot_tree(root_dir)
        changed = [k for k, v in cur.items() if prev.get(k) != v] + [k for k in prev if k not in cur]
        if changed:
            prev = cur
            rel_list = [os.path.relpath(c, root_dir) for c in changed[:3]]
            more = f" (+{len(changed) - 3} more)" if len(changed) > 3 else ""
            cli_ui.header("Change Detected", f"{', '.join(rel_list)}{more}")
            trigger()


def main(argv: list[str] | None = None) -> int:
    root_dir = find_root_dir()
    os.chdir(root_dir)

    parser = argparse.ArgumentParser(
        prog="farad build",
        description="Farad firmware builder, memory analyzer & multi-target orchestrator",
    )
    parser.add_argument("--config", "-c", default="farad.toml", help="Path to config TOML (default: farad.toml)")
    parser.add_argument(
        "--target",
        "-t",
        help="Override [target].device with any board from src/board/*/board.toml (or 'all')",
    )
    parser.add_argument("--profile", choices=["release", "fast", "dev"], default="release", help="Cargo profile (default: release)")
    parser.add_argument("--fast", action="store_true", help="Shorthand for --profile fast (thin LTO + incremental)")
    parser.add_argument("--dev", action="store_true", help="Shorthand for --profile dev")
    parser.add_argument("--preset", choices=["full", "security", "lean"], help="Build using a predefined feature preset")
    parser.add_argument("--features", help="Comma-separated list of extra features to enable")
    parser.add_argument("--no-config", action="store_true", help="Ignore farad.toml and use Cargo default features")
    parser.add_argument("--check", action="store_true", help="Run cargo check instead of emitting binary")
    parser.add_argument("--dry-run", action="store_true", help="Show resolved configuration without compiling")
    parser.add_argument("--watch", "-w", action="store_true", help="Watch src/ & farad.toml and rebuild automatically")
    parser.add_argument("--flash", "-f", action="store_true", help="Auto-flash to radio bootloader after build")
    parser.add_argument("--port", "-p", help="Serial port for flashing (e.g. /dev/ttyACM0, COM3)")
    parser.add_argument("--clean", action="store_true", help="Clean cargo build artifacts before compiling")
    parser.add_argument("--size", action="store_true", help="Display memory & stack breakdown and exit")
    parser.add_argument("--no-stack", action="store_true", help="Skip static Cortex-M0+ nested-IRQ stack check")
    parser.add_argument("--allow-stack-overflow", action="store_true", help="Warn instead of failing if worst-case stack exceeds SRAM room")
    parser.add_argument("--no-invariants", action="store_true", help="Skip check_firmware_invariants.py during build")
    parser.add_argument("--deny-warnings", action="store_true", help="Fail if any compiler warnings are emitted")
    parser.add_argument("--reproducible", action="store_true", help="Pin SOURCE_DATE_EPOCH to HEAD commit timestamp")
    parser.add_argument("--timings", action="store_true", help="Generate Cargo HTML build timings report")
    parser.add_argument("-j", "--jobs", type=int, help="Number of parallel Cargo build jobs")
    parser.add_argument("--no-sccache", action="store_true", help="Disable automatic sccache detection")
    parser.add_argument("-v", "--verbose", action="store_true", help="Stream raw Cargo compiler output")
    parser.add_argument("-q", "--quiet", action="store_true", help="Minimal output (errors & requested JSON only)")
    parser.add_argument("--json", dest="json_out", help="Write structured memory usage telemetry to a JSON file")
    parser.add_argument("--version", dest="fw_version", help="Override firmware SemVer embedded in target/farad.xfw")
    parser.add_argument("--sec-cnt", type=int, default=0, help="Monotonic anti-rollback security counter for .xfw")
    parser.add_argument("--lms-key", help="LMS-Ascon private key JSON to sign .xfw (or env KERN_LMS_KEY)")
    parser.add_argument("--mac-key", help="16-byte hex key/file for Ascon-128-MAC signing (or env KERN_MAC_KEY)")
    parser.add_argument("--signer", default="krel", help="4-char ASCII signer tag for .xfw auth trailer")
    parser.add_argument("--require-signed", action="store_true", help="Fail build if no signing key is configured")

    args = parser.parse_args(argv)

    cfg = None
    config_file = root_dir / args.config
    if not args.no_config and config_file.exists():
        cfg = load_build_config(config_file)
        config_label = config_file.name
    else:
        config_label = "defaults (no farad.toml)"

    fallback_board = boards.default_board(root_dir)
    fallback_name = fallback_board.display if fallback_board else ""
    default_device = (cfg.get("target", {}).get("device", fallback_name) if cfg else fallback_name).strip()
    default_board_obj = boards.resolve_board(default_device, root_dir) or fallback_board

    # Multi-target matrix build (`--target all`)
    if args.target and args.target.strip().lower() == "all":
        all_boards = boards.buildable_boards(root_dir)
        if not args.quiet:
            cli_ui.header(
                "Farad Multi-Target Matrix Build",
                f"{len(all_boards)} buildable platform(s) from src/board/*/board.toml",
            )
        results: list[dict[str, Any]] = []
        for b in all_boards:
            if not args.quiet:
                cli_ui.section(f"Platform: {b.display} ({b.id})")
            res = build_single_target(
                root_dir,
                args,
                cfg,
                b.display,
                is_default_target=(default_board_obj is not None and b.slug == default_board_obj.slug),
                config_label=config_label,
            )
            results.append(res)
        if not args.quiet and results and not args.check and not args.dry_run:
            cli_ui.section("Matrix Build Summary")
            cli_ui.table(
                ("Target", "Flash", "Budget", "Util", "SRAM", "Stack", "Time"),
                (
                    (
                        r["target"],
                        f"{r['flash_used']:,} B",
                        f"{r['flash_budget']:,} B",
                        f"{r['flash_pct']:.1f}%",
                        f"{r['ram_used']:,} B",
                        f"{r['stack']['worst']:,}/{r['stack']['stack_room']:,} B" if r.get("stack") else "—",
                        f"{r.get('duration_s', 0.0):.2f}s",
                    )
                    for r in results
                ),
                right_align=(1, 2, 3, 4, 5, 6),
            )
        return cli_ui.EXIT_OK

    device_raw = args.target.strip() if args.target else default_device

    if args.watch:
        _run_watch_loop(root_dir, args, cfg, device_raw, config_label)
        return cli_ui.EXIT_OK

    if not args.quiet:
        cli_ui.header("Farad Firmware Builder & Analyzer")
    build_single_target(
        root_dir,
        args,
        cfg,
        device_raw,
        is_default_target=(not args.target),
        config_label=config_label,
    )
    return cli_ui.EXIT_OK


if __name__ == "__main__":
    cli_ui.run_main(main)
