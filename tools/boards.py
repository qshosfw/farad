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

# Map declarative `board.toml` ISA identifiers to Rust target triples.
ISA_TO_RUST_TARGET: dict[str, str] = {
    "armv6m": "thumbv6m-none-eabi",
    "armv7m": "thumbv7m-none-eabi",
    "armv7em": "thumbv7em-none-eabihf",
    "rv32imac": "riscv32imac-unknown-none-elf",
    "rv32imacb": "riscv32imac-unknown-none-elf",
}

# Target-specific Cargo feature overlays and friendly CLI aliases.
# Boards sharing identical silicon & pinout (e.g. UV-K1 and UV-K5 v3) map to the same descriptor.
_BOARD_META: dict[str, dict[str, Any]] = {
    "uv-k1": {
        "display": "UV-K1",
        "aliases": ("uv-k1", "k1", "uv-k5v3", "k5v3", "quansheng.uv-k1"),
        "cargo_features": (),
        "xfw_slug": "uv-k1",
        "artifact_slug": "uv-k1-k5v3",
        "vault_reserve_bytes": 512,  # Top 512 B on-die A/B Monotonic Security Vault
        "buildable": True,
    },
    "uv-k10pro": {
        "display": "UV-K10Pro",
        "aliases": ("uv-k10pro", "k10pro", "uv-k10-pro", "quansheng.uv-k10pro"),
        "cargo_features": ("target_k10pro",),
        "xfw_slug": "uv-k10pro",
        "artifact_slug": "uv-k10pro",
        "vault_reserve_bytes": 0,
        "buildable": True,
    },
    "tk11": {
        "display": "TK11",
        "aliases": ("tk11", "quansheng.tk11"),
        "cargo_features": (),
        "xfw_slug": "tk11",
        "artifact_slug": "tk11",
        "vault_reserve_bytes": 0,
        "buildable": False,  # Stage-0 bring-up
    },
}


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
    profiles: list[BoardProfile] = []
    if board_dir.is_dir():
        for toml_path in sorted(board_dir.glob("*/board.toml")):
            slug = toml_path.parent.name
            try:
                data = tomllib.loads(toml_path.read_text(encoding="utf-8"))
            except Exception:
                continue

            meta = _BOARD_META.get(slug, {})
            isa = str(data.get("isa", "armv6m")).strip().lower()
            rust_target = ISA_TO_RUST_TARGET.get(isa, "thumbv6m-none-eabi")
            fl = data.get("flash", {})
            sr = data.get("sram", {})
            ev = data.get("evidence", {})
            build_ev = str(ev.get("build", "experimental"))

            app_origin = int(fl.get("app_origin", 0x0800_2800))
            app_limit = int(fl.get("app_limit", 120_832))
            vault_res = int(meta.get("vault_reserve_bytes", 0))
            flash_budget = max(0, app_limit - vault_res)
            ram_budget = int(sr.get("bytes", 16_384))
            ext_bytes = int(fl.get("external_bytes", 0))

            rf_chains = data.get("rf", {}).get("chain", [])
            rf_chips = tuple(str(c.get("chip", "?")) for c in rf_chains if isinstance(c, dict))

            buildable = bool(meta.get("buildable", build_ev == "verified"))
            aliases = tuple(meta.get("aliases", (slug, str(data.get("id", slug)).lower())))

            profiles.append(
                BoardProfile(
                    slug=slug,
                    id=str(data.get("id", slug)),
                    name=str(data.get("name", slug)),
                    display=str(meta.get("display", slug.upper())),
                    mcu=str(data.get("mcu", "unknown")),
                    isa=isa,
                    rust_target=rust_target,
                    clock_hz=int(data.get("clock_hz", 48_000_000)),
                    flash_origin=app_origin,
                    flash_limit=app_limit,
                    flash_budget=flash_budget,
                    ram_budget=ram_budget,
                    external_flash_bytes=ext_bytes,
                    xfw_slug=str(meta.get("xfw_slug", slug)),
                    artifact_slug=str(meta.get("artifact_slug", slug)),
                    cargo_features=tuple(meta.get("cargo_features", ())),
                    aliases=aliases,
                    buildable=buildable,
                    evidence_build=build_ev,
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
