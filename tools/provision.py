#!/usr/bin/env python3
"""Farad RigWire Provisioning Tool (`./farad provision`).

Provisions compiled `.pkg` / `.mod` / `.dmn` / `.drv` packages onto a connected
Farad radio (or emulator) over a **single persistent RigWire session** with:
  • Dynamic package discovery via `tools/pkg.py` (no stale hardcoded aliases)
  • Incremental CRC-32 delta sync (skips packages already identical on device unless `--force`)
  • Local KRX header & CRC-32 verification before upload
  • Cross-platform auto-port detection (`36b7:ffff` RigWire CDC, Linux/macOS/Windows, or `tcp://`)
  • Rich `cli_ui` progress & `--json` output
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
REPO_ROOT = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import cli_ui  # noqa: E402
import pack_krx  # noqa: E402
import pkg as pkg_mod  # noqa: E402
import rigwire  # noqa: E402

BUNDLES: dict[str, list[str]] = {
    "core": [
        "core/home",
        "core/vfo",
        "core/channels",
        "core/settings",
    ],
    "sys": [
        "core/home",
        "core/vfo",
        "core/channels",
        "core/settings",
        "sys/notifyd",
        "sys/modald",
        "sys/txhud",
        "sys/swap",
        "sys/pkgman",
        "sys/power",
        "sys/textinput",
        "sys/iconpicker",
        "sys/calib",
        "sys/sysinfo",
        "sys/recovery",
        "sys/panic",
        "sys/dfu",
        "sys/storage",
        "sys/rtc",
    ],
    "radio": [
        "core/home",
        "core/vfo",
        "core/channels",
        "core/settings",
        "sys/liveseek",
        "sys/cw_suite",
        "sys/pttid",
    ],
    "usb": [
        "usb/cat",
        "usb/hid",
        "usb/link",
        "usb/midi",
        "usb/msc",
        "usb/webusb",
    ],
    "examples": [
        "examples/hello_rust",
        "examples/hello_c",
    ],
}


def _discover_all_non_examples(pkg_map: dict[str, str]) -> list[str]:
    seen: set[str] = set()
    out: list[str] = []
    for k, pdir in sorted(pkg_map.items()):
        if "/" in k and not k.startswith("examples/") and pdir not in seen:
            seen.add(pdir)
            out.append(k)
    return out


def _resolve_package_id(name: str, pkg_map: dict[str, str]) -> str:
    if name in pkg_map:
        pdir = pkg_map[name]
        return os.path.relpath(pdir, os.path.join(REPO_ROOT, "packages")).replace("\\", "/")
    raise SystemExit(f"Unknown package '{name}' (run `./farad pkg --list` to see available packages)")


def find_artifact(rel_pkg: str) -> Path:
    pkg_dir = REPO_ROOT / "packages" / rel_pkg
    if not pkg_dir.is_dir():
        raise SystemExit(f"Package directory not found: {pkg_dir}")
    for entry in sorted(pkg_dir.iterdir()):
        if entry.is_file() and entry.suffix in (".pkg", ".mod", ".dmn", ".drv"):
            return entry
    raise SystemExit(f"No built .pkg/.mod/.dmn/.drv artifact in {pkg_dir} (pass --build)")


def main(argv: list[str] | None = None) -> int:
    pkg_map = pkg_mod.discover_packages()
    bundle_choices = sorted([*BUNDLES.keys(), "all"])

    ap = argparse.ArgumentParser(
        prog="farad provision",
        description="Provision Farad .pkg/.mod/.dmn/.drv packages over a single persistent RigWire session",
    )
    ap.add_argument("-p", "--port", default=rigwire.detect_default_port(), help="Serial port or tcp://host:port (default: auto-detect)")
    ap.add_argument("-b", "--baud", type=int, default=115200, help="Serial baud rate (default: 115200)")
    ap.add_argument("--bundle", choices=bundle_choices, default=None, help="Named package bundle (default: core)")
    ap.add_argument("--icons", choices=["classic", "bold", "minimal", "retro", "none"], default=None, help="System UI icon theme + symbol kits to provision (default: classic for bundles)")
    ap.add_argument("--icons-only", action="store_true", help="Only provision icon packs (/sys/icons.icn & /sys/icons/*.icn) without apps")
    ap.add_argument("--list-bundles", action="store_true", help="List available bundles and exit")
    ap.add_argument("--build", action="store_true", help="Build selected packages in parallel before provisioning")
    ap.add_argument("-f", "--force", action="store_true", help="Re-upload even when device CRC-32 already matches")
    ap.add_argument("--dry-run", action="store_true", help="Show planned uploads without connecting")
    ap.add_argument("--json", dest="as_json", action="store_true", help="Emit JSON provisioning summary")
    ap.add_argument("packages", nargs="*", help="Explicit package names (e.g. settings sysinfo clock)")
    args = ap.parse_args(argv)

    if args.list_bundles:
        all_pkgs = _discover_all_non_examples(pkg_map)
        rows = [(name, len(items), ", ".join(items[:5]) + ("…" if len(items) > 5 else "")) for name, items in sorted(BUNDLES.items())]
        rows.append(("all", len(all_pkgs), "All non-example packages"))
        if args.as_json:
            print(json.dumps({**BUNDLES, "all": all_pkgs}, indent=2))
        else:
            cli_ui.header("Provisioning Bundles")
            cli_ui.table(("Bundle", "Count", "Packages"), rows, right_align=(1,))
        return cli_ui.EXIT_OK

    selected: list[str] = []
    if not args.icons_only:
        if args.bundle == "all":
            selected.extend(_discover_all_non_examples(pkg_map))
        elif args.bundle:
            selected.extend(BUNDLES[args.bundle])
        for name in args.packages:
            rel = _resolve_package_id(name, pkg_map)
            if rel not in selected:
                selected.append(rel)
        if not selected:
            selected = list(BUNDLES["core"])

    icon_theme = args.icons
    if icon_theme is None:
        if args.icons_only or args.bundle in ("core", "sys", "all") or not args.packages:
            icon_theme = "classic"
        else:
            icon_theme = "none"

    if args.build and selected:
        cmd = [sys.executable, str(TOOLS_DIR / "pkg.py"), *selected]
        rc = subprocess.call(cmd, cwd=str(REPO_ROOT), env=cli_ui.cargo_env())
        if rc != 0:
            return rc

    # Collect (label, remote_path, local_path, raw_bytes, crc32, is_mod)
    uploads: list[tuple[str, str, Path, bytes, int, bool]] = []
    if icon_theme != "none":
        media_dir = REPO_ROOT / "assets" / "media"
        sys_fname = "sys_icons.icn" if icon_theme == "classic" else f"sys_icons_{icon_theme}.icn"
        icon_specs = [
            (f"icons:{icon_theme}", "/sys/icons.icn", media_dir / sys_fname),
            ("icons:symbols", "/sys/icons/symbols.icn", media_dir / "symbols.icn"),
            ("icons:apps_16", "/sys/icons/apps_16.icn", media_dir / "apps_16.icn"),
        ]
        for label, remote, ipath in icon_specs:
            if ipath.is_file():
                raw = ipath.read_bytes()
                uploads.append((label, remote, ipath, raw, rigwire.crc32_ieee(raw), False))
    for rel_pkg in selected:
        art = find_artifact(rel_pkg)
        raw = art.read_bytes()
        pack_krx.verify_package(raw)
        uploads.append((rel_pkg, f"/apps/{art.name}", art, raw, rigwire.crc32_ieee(raw), art.suffix == ".mod"))

    if args.dry_run:
        if args.as_json:
            print(json.dumps([{"item": lbl, "remote": rem, "size": len(b), "crc32": f"{c:#010x}"} for lbl, rem, _, b, c, _ in uploads], indent=2))
        else:
            cli_ui.header("Farad Provisioning (Dry Run)", f"Target: {args.port} @ {args.baud}")
            cli_ui.table(
                ("Item", "Remote Path", "Size", "CRC-32"),
                ((lbl, rem, f"{len(b):,} B", f"{c:#010x}") for lbl, rem, _, b, c, _ in uploads),
                right_align=(2,),
            )
        return cli_ui.EXIT_OK

    if not args.as_json:
        cli_ui.header("Farad Package & Icon Provisioning", f"{len(uploads)} item(s) → {args.port} @ {args.baud}")

    t_start = time.monotonic()
    try:
        client = rigwire.RigWireClient(args.port, args.baud)
    except Exception as exc:
        cli_ui.err(f"Could not open {args.port}: {exc}")
        return cli_ui.EXIT_ERR

    results: list[dict[str, object]] = []
    total_bytes_sent = 0
    try:
        client.hello()
        with cli_ui.LiveStep("SYNC", f"Provisioning {len(uploads)} item(s)", quiet=args.as_json) as live:
            for idx, (label, remote_path, art, raw, crc, is_mod) in enumerate(uploads, 1):
                t0 = time.monotonic()

                # Incremental delta check: skip if identical file already exists on device
                if not args.force:
                    try:
                        st = client.stat(remote_path)
                        if st.get("exists") and not st.get("is_dir") and st.get("size") == len(raw) and st.get("crc32") == crc:
                            live.update(f"{idx}/{len(uploads)} · {art.name} (unchanged)")
                            results.append({"pkg": label, "remote": remote_path, "size": len(raw), "status": "unchanged", "duration_s": round(time.monotonic() - t0, 3)})
                            continue
                    except Exception:
                        pass

                # Remove stale `.pkg` sibling when upgrading a `.mod` system module
                if is_mod:
                    try:
                        client.rm(f"/apps/{art.stem}.pkg")
                    except Exception:
                        pass

                short_name = art.name if len(art.name) <= 13 else (art.name[:12] + "~")
                last_nt = [0.0]

                def _try_nt(body: str, pct: int, *, icon: int = 85, timeout_ms: int = 3000, sticky: bool = True, chime: bool = False) -> None:
                    if args.as_json or client.is_headless():
                        return
                    try:
                        client.post_notify(
                            "Syncing",
                            body[:25],
                            tag_id=0x504B,
                            icon_id=icon,
                            progress=pct,
                            timeout_ms=timeout_ms,
                            sticky=sticky,
                            wake=True,
                            chime=chime,
                        )
                    except Exception:
                        try:
                            client._deferred_frames.clear()
                        except Exception:
                            pass

                def _cb(done: int, total: int, kbs: float, _name: str = art.name, _i: int = idx, _sn: str = short_name, _lt: list[float] = last_nt) -> None:
                    pct = int((done / max(total, 1)) * 100)
                    live.update(f"{_i}/{len(uploads)} · {_name} {pct}% ({kbs:.1f} KB/s)")
                    now = time.monotonic()
                    if done == 0 or (now - _lt[0]) >= 0.5:
                        _lt[0] = now
                        _try_nt(f"{_i}/{len(uploads)} {_sn}", pct)

                client.push_bytes(raw, remote_path, progress_cb=_cb, quiet=True)
                _try_nt(
                    f"{idx}/{len(uploads)} {short_name}",
                    100,
                    icon=87,
                    timeout_ms=1500 if idx == len(uploads) else 800,
                    sticky=False,
                    chime=(idx == len(uploads)),
                )
                total_bytes_sent += len(raw)
                results.append({"pkg": label, "remote": remote_path, "size": len(raw), "status": "pushed", "duration_s": round(time.monotonic() - t0, 3)})

            pushed_n = sum(1 for r in results if r["status"] == "pushed")
            skip_n = len(results) - pushed_n
            live.finish(True, f"{pushed_n} uploaded ({total_bytes_sent:,} B), {skip_n} unchanged")
    except Exception as exc:
        cli_ui.err(f"Provisioning failed: {exc}")
        return cli_ui.EXIT_ERR
    finally:
        client.close()

    total_s = time.monotonic() - t_start
    if args.as_json:
        print(json.dumps({"port": args.port, "duration_s": round(total_s, 3), "bytes_sent": total_bytes_sent, "packages": results}, indent=2))
    else:
        cli_ui.table(
            ("Package", "Remote Path", "Size", "Status", "Time"),
            (
                (
                    r["pkg"],
                    r["remote"],
                    f"{int(r['size']):,} B",
                    cli_ui.green("pushed") if r["status"] == "pushed" else cli_ui.gray("unchanged"),
                    f"{float(r['duration_s']):.2f}s",
                )
                for r in results
            ),
            right_align=(2, 4),
        )
    return cli_ui.EXIT_OK


if __name__ == "__main__":
    cli_ui.run_main(main)
