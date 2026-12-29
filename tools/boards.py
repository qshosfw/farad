#!/usr/bin/env python3
"""Declarative Hardware Platform & Board Registry (`tools/boards.py`).

Single source of truth for all Farad target platforms, dynamically discovered
from `src/board/*/board.toml`. Eliminates hardcoded target dicts across
`builder.py`, `release.py`, and `farad_cli.py`, making new platform bring-up
purely declarative.
"""

from __future__ import annotations

import tomllib
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

TOOLS_DIR = Path(__file__).resolve().parent
REPO_ROOT = TOOLS_DIR.parent
BOARDS_DIR = REPO_ROOT / "src" / "board"

# Map declarative `board.toml` ISA identifiers to Rust target triples (fallback if platform.toml omits rust_target).
ISA_TO_RUST_TARGET: dict[str, str] = {
    "armv6m": "thumbv6m-none-eabi",
    "armv7m": "thumbv7m-none-eabi",
    "armv7em": "thumbv7em-none-eabihf",
    "rv32imac": "riscv32imac-unknown-none-elf",
    "rv32imacb": "riscv32imac-unknown-none-elf",
}


def discover_platforms(root: Path = REPO_ROOT) -> dict[str, dict[str, Any]]:
    """Load all `src/mcu/*/platform.toml` descriptors keyed by MCU `id`."""
    mcu_dir = root / "src" / "mcu"
    out: dict[str, dict[str, Any]] = {}
    if mcu_dir.is_dir():
        for toml_path in sorted(mcu_dir.glob("*/platform.toml")):
            try:
                data = tomllib.loads(toml_path.read_text(encoding="utf-8"))
                pid = str(data.get("id", "")).strip()
                if pid:
                    data["_path"] = toml_path
                    out[pid] = data
            except Exception:
                continue
    return out


@dataclass(frozen=True)
class BoardProfile:
    slug: str
    id: str
    name: str
    display: str
    mcu: str
    isa: str
    rust_target: str
    clock_hz: int
    flash_origin: int
    flash_limit: int
    flash_budget: int
    ram_budget: int
    external_flash_bytes: int
    xfw_slug: str
    artifact_slug: str
    cargo_features: tuple[str, ...]
    aliases: tuple[str, ...]
    buildable: bool
    evidence_build: str
    tier: str = "experimental"
    form_factor: str = "handheld"
    board_crate: str = ""
    platform_crate: str = ""
    display_controller: str = "st7565"
    display_width: int = 128
    display_height: int = 64
    display_format: str = "mono1"
    display_backlight: str = "mono"
    power_source: str = "battery"
    rf_caps: tuple[str, ...] = field(default_factory=tuple)
    io_caps: tuple[str, ...] = field(default_factory=tuple)
    rf_chips: tuple[str, ...] = field(default_factory=tuple)
    toml_path: Path | None = None

    @property
    def clock_mhz(self) -> int:
        return max(1, self.clock_hz // 1_000_000)

    def to_dict(self) -> dict[str, Any]:
        return {
            "slug": self.slug,
            "id": self.id,
            "name": self.name,
            "display": self.display,
            "mcu": self.mcu,
            "isa": self.isa,
            "rust_target": self.rust_target,
            "clock_hz": self.clock_hz,
            "flash_origin": f"0x{self.flash_origin:08X}",
            "flash_budget": self.flash_budget,
            "ram_budget": self.ram_budget,
            "external_flash_bytes": self.external_flash_bytes,
            "xfw_slug": self.xfw_slug,
            "cargo_features": list(self.cargo_features),
            "aliases": list(self.aliases),
            "buildable": self.buildable,
            "evidence_build": self.evidence_build,
            "tier": self.tier,
            "form_factor": self.form_factor,
            "board_crate": self.board_crate,
            "platform_crate": self.platform_crate,
            "display_panel": {
                "controller": self.display_controller,
                "width": self.display_width,
                "height": self.display_height,
                "format": self.display_format,
                "backlight": self.display_backlight,
            },
            "power_source": self.power_source,
            "caps": {
                "rf": list(self.rf_caps),
                "io": list(self.io_caps),
            },
            "rf_chips": list(self.rf_chips),
            "toml_path": str(self.toml_path.relative_to(REPO_ROOT)) if self.toml_path else None,
        }


_CACHE: list[BoardProfile] | None = None


def discover_boards(root: Path = REPO_ROOT, *, refresh: bool = False) -> list[BoardProfile]:
    """Load all `src/board/*/board.toml` descriptors into typed `BoardProfile`s."""
    global _CACHE
    if _CACHE is not None and not refresh and root == REPO_ROOT:
        return list(_CACHE)

    board_dir = root / "src" / "board"
    platforms = discover_platforms(root)
    profiles: list[BoardProfile] = []
    if board_dir.is_dir():
        for toml_path in sorted(board_dir.glob("*/board.toml")):
            slug = toml_path.parent.name
            try:
                data = tomllib.loads(toml_path.read_text(encoding="utf-8"))
            except Exception:
                continue

            mcu_id = str(data.get("mcu", "unknown"))
            plat = platforms.get(mcu_id, {})
            bld = data.get("build", {})
            isa = str(data.get("isa", plat.get("isa", "armv6m"))).strip().lower()
            rust_target = str(plat.get("rust_target") or ISA_TO_RUST_TARGET.get(isa, "thumbv6m-none-eabi"))
            fl = data.get("flash", {})
            sr = data.get("sram", {})
            ev = data.get("evidence", {})
            disp = data.get("display", {})
            pwr = data.get("power", {})
            caps = data.get("caps", {})
            build_ev = str(ev.get("build", "experimental"))
            tier = str(bld.get("tier", "experimental")).strip().lower()
            form_factor = str(data.get("form_factor", "handheld")).strip().lower()
            board_crate = str(bld.get("board_crate", "")).strip()
            platform_crate = str(plat.get("platform_crate", "")).strip()
            rf_caps = tuple(str(c).strip() for c in caps.get("rf", []) if str(c).strip())
            io_caps = tuple(str(c).strip() for c in caps.get("io", []) if str(c).strip())

            app_origin = int(fl.get("app_origin", 0x0800_2800))
            app_limit = int(fl.get("app_limit", 120_832))
            vault_res = int(bld.get("vault_reserve_bytes", 0))
            flash_budget = max(0, app_limit - vault_res)
            ram_budget = int(sr.get("bytes", plat.get("sram", {}).get("bytes", 16_384)))
            ext_bytes = int(fl.get("external_bytes", 0))

            rf_chains = data.get("rf", {}).get("chain", [])
            rf_chips = tuple(str(c.get("chip", "?")) for c in rf_chains if isinstance(c, dict))

            buildable = bool(bld.get("buildable", build_ev == "verified"))
            raw_aliases = bld.get("aliases")
            aliases = (
                tuple(str(a).strip().lower() for a in raw_aliases)
                if isinstance(raw_aliases, list) and raw_aliases
                else (slug, str(data.get("id", slug)).lower())
            )
            raw_feats = bld.get("cargo_features", [])
            cargo_features = tuple(str(f).strip() for f in raw_feats) if isinstance(raw_feats, list) else ()

            profiles.append(
                BoardProfile(
                    slug=slug,
                    id=str(data.get("id", slug)),
                    name=str(data.get("name", slug)),
                    display=str(bld.get("display", slug.upper())),
                    mcu=mcu_id,
                    isa=isa,
                    rust_target=rust_target,
                    clock_hz=int(data.get("clock_hz", plat.get("nominal_clock_hz", 48_000_000))),
                    flash_origin=app_origin,
                    flash_limit=app_limit,
                    flash_budget=flash_budget,
                    ram_budget=ram_budget,
                    external_flash_bytes=ext_bytes,
                    xfw_slug=str(bld.get("xfw_slug", slug)),
                    artifact_slug=str(bld.get("artifact_slug", slug)),
                    cargo_features=cargo_features,
                    aliases=aliases,
                    buildable=buildable,
                    evidence_build=build_ev,
                    tier=tier,
                    form_factor=form_factor,
                    board_crate=board_crate,
                    platform_crate=platform_crate,
                    display_controller=str(disp.get("controller", "unknown")),
                    display_width=int(disp.get("width", 0)),
                    display_height=int(disp.get("height", 0)),
                    display_format=str(disp.get("format", "mono1")),
                    display_backlight=str(disp.get("backlight", "mono")),
                    power_source=str(pwr.get("source", "battery")),
                    rf_caps=rf_caps,
                    io_caps=io_caps,
                    rf_chips=rf_chips,
                    toml_path=toml_path,
                )
            )

    if root == REPO_ROOT:
        _CACHE = list(profiles)
    return profiles


def resolve_board(name: str, root: Path = REPO_ROOT) -> BoardProfile | None:
    """Resolve a board by slug, display name, alias (e.g. `UV-K5v3`), or `board.toml` id."""
    key = name.strip().lower()
    for b in discover_boards(root):
        if key in (b.slug.lower(), b.display.lower(), b.id.lower()) or key in b.aliases:
            return b
    return None


def buildable_boards(root: Path = REPO_ROOT) -> list[BoardProfile]:
    """Return all boards currently ready for firmware compilation."""
    return [b for b in discover_boards(root) if b.buildable]


def default_board(root: Path = REPO_ROOT) -> BoardProfile | None:
    """Resolve the active default board from `farad.toml` or the highest-tier buildable board.

    Never hardcodes a specific board slug (such as `uv-k1`).
    """
    cfg_path = root / "farad.toml"
    if cfg_path.is_file():
        try:
            cfg = tomllib.loads(cfg_path.read_text(encoding="utf-8"))
            dev = str(cfg.get("target", {}).get("device", "")).strip()
            if dev:
                resolved = resolve_board(dev, root)
                if resolved is not None:
                    return resolved
        except Exception:
            pass
    ready = buildable_boards(root)
    for tier in ("release", "bringup", "experimental"):
        for b in ready:
            if b.tier == tier:
                return b
    return ready[0] if ready else None
