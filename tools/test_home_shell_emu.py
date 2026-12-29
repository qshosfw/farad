#!/usr/bin/env python3
"""Real-emulator (`farad-emu`) Home shell key responsiveness & anti-runaway stress test.

Verifies on the actual ARMv6-M + PY32F071 silicon twin:
  1. Light taps (40 ms press/release) advance selection by EXACTLY 1 with zero runaway scrolling.
  2. Orphan PRESS without RELEASE (dropped release / RigWire inject) NEVER triggers runaway repeat.
  3. Rapid 8-tap navigation burst has zero dropped presses and settles cleanly.
  4. Genuine sustained HOLD (PRESS + HELD) auto-repeats smoothly and stops immediately on RELEASE.
"""

from __future__ import annotations

import sys
import time
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent
ROOT_DIR = TOOLS_DIR.parent
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import rigwire  # noqa: E402
from emu import Emulator  # noqa: E402


def _selected_tile_3x2(fb: bytes) -> int:
    """Identify which 3x2 grid tile (0..5) holds the inverted selection capsule on the ST7565 LCD."""
    best_idx = -1
    best_lit = -1
    for idx in range(6):
        col = idx % 3
        row = idx // 3
        x0 = 2 + col * 42
        y0 = 9 + row * 27
        lit = 0
        for y in range(y0, y0 + 25):
            page = y >> 3
            bit = 1 << (y & 7)
            row_off = page * 128
            for x in range(x0, x0 + 40):
                if fb[row_off + x] & bit:
                    lit += 1
        if lit > best_lit:
            best_lit = lit
            best_idx = idx
    return best_idx


def _wait_tile(emu: Emulator, wait_s: float = 0.25) -> int:
    time.sleep(wait_s)
    return _selected_tile_3x2(emu.framebuffer(direct=True))


def main() -> int:
    print("=== Farad Home Shell Key & Anti-Runaway Emulator Stress Test ===")
    emu = Emulator(
        ephemeral_flash=True,
        flash_mode="blank",
        turbo=True,
        serial_port=4478,
        ctl_port=4473,
        state_file=Path("/tmp/farad-emu-home-stress.json"),
    )
    emu.start(wait_rigwire=True, timeout=6.0)
    try:
        w = emu.wire()
        w.hello()
        for rel, remote in (
            ("assets/media/sys_icons.icn", "/sys/icons.icn"),
            ("packages/core/home/home.pkg", "/apps/home.pkg"),
            ("packages/core/vfo/vfo.pkg", "/apps/vfo.pkg"),
            ("packages/core/channels/channels.pkg", "/apps/channels.pkg"),
            ("packages/core/settings/settings.pkg", "/apps/settings.pkg"),
        ):
            p = ROOT_DIR / rel
            if p.is_file():
                w.push_bytes(p.read_bytes(), remote, quiet=True)
        w.reboot(0)
        time.sleep(1.4)

        w = emu.wire()
        w.hello()
        tile0 = _wait_tile(emu, 0.30)
        assert tile0 == 0, f"Expected initial Home tile 0, got {tile0}"

        # 1. Light tap: PRESS + 30ms + RELEASE, then wait 650ms -> must move ONCE (0 -> 1) and stay rock-still.
        w.inject_key(rigwire.KEY_CODES["down"], rigwire.KEY_STATES["press"])
        time.sleep(0.03)
        w.inject_key(rigwire.KEY_CODES["down"], rigwire.KEY_STATES["release"])
        t_tap = _wait_tile(emu, 0.22)
        assert t_tap == 1, f"Light tap expected tile 1, got {t_tap}"
        t_idle = _wait_tile(emu, 0.65)
        assert t_idle == 1, f"Runaway scroll after light tap! tile moved {t_tap} -> {t_idle}"
        print("  • Test 1 (Light tap 0 -> 1 + 650ms idle, zero runaway): PASS")

        # 2. Orphan PRESS without RELEASE (simulates dropped release / RigWire single-shot inject):
        #    Must advance ONCE (1 -> 2) and NEVER runaway-scroll over 700ms!
        w.inject_key(rigwire.KEY_CODES["down"], rigwire.KEY_STATES["press"])
        t_orp = _wait_tile(emu, 0.22)
        assert t_orp == 2, f"Orphan PRESS expected tile 2, got {t_orp}"
        t_orp_idle = _wait_tile(emu, 0.70)
        assert t_orp_idle == 2, f"Orphan PRESS triggered runaway scroll! tile moved {t_orp} -> {t_orp_idle}"
        print("  • Test 2 (Orphan PRESS 1 -> 2 without RELEASE, zero runaway): PASS")

        # 3. Rapid 8-tap burst (4 tiles -> 8 taps wraps cleanly back to tile 2!):
        t0 = time.monotonic()
        for _ in range(8):
            w.inject_key(rigwire.KEY_CODES["down"], rigwire.KEY_STATES["press"])
            w.inject_key(rigwire.KEY_CODES["down"], rigwire.KEY_STATES["release"])
            time.sleep(0.025)
        burst_s = time.monotonic() - t0
        t_burst = _wait_tile(emu, 0.30)
        t_burst_idle = _wait_tile(emu, 0.50)
        assert t_burst == 2, f"8-tap wrap expected tile 2, got {t_burst}"
        assert t_burst_idle == 2, f"Trailing runaway after rapid burst! {t_burst} -> {t_burst_idle}"
        print(f"  • Test 3 (Rapid 8-tap burst in {burst_s:.2f}s, 0 drops, exact wrap -> tile 2): PASS")

        # 4. Genuine sustained HOLD (PRESS + HELD + 350ms + RELEASE):
        #    Must repeat while held, then freeze immediately after RELEASE.
        w.inject_key(rigwire.KEY_CODES["down"], rigwire.KEY_STATES["press"])
        time.sleep(0.05)
        t_hold_start = _selected_tile_3x2(emu.framebuffer(direct=True))
        w.inject_key(rigwire.KEY_CODES["down"], rigwire.KEY_STATES["hold"])
        seen_tiles = {t_hold_start}
        for _ in range(10):
            time.sleep(0.04)
            seen_tiles.add(_selected_tile_3x2(emu.framebuffer(direct=True)))
        w.inject_key(rigwire.KEY_CODES["down"], rigwire.KEY_STATES["release"])
        t_hold_end = _wait_tile(emu, 0.25)
        assert len(seen_tiles) >= 2, f"Sustained HOLD did not auto-repeat (only saw tiles {seen_tiles})!"
        t_hold_idle = _wait_tile(emu, 0.55)
        assert t_hold_end == t_hold_idle, f"Repeat failed to stop after RELEASE ({t_hold_end} -> {t_hold_idle})!"
        print(f"  • Test 4 (Sustained HOLD auto-repeat across {sorted(seen_tiles)} + immediate stop at tile {t_hold_end}): PASS")

        # 5. List View pixel layout & declarative package icons WITHOUT /sys/icons.icn:
        #    Remove /sys/icons.icn, reboot, switch to List View (*), and verify every row
        #    (Radio, Settings, Channels, Torch) renders its own 8x8 icon at x=5..13,
        #    keeps a clean 3px air gap at x=13..16 (zero icon-text collision), and renders text at x>=16.
        w.rm("/sys/icons.icn")
        w.reboot(0)
        time.sleep(1.4)
        w = emu.wire()
        w.hello()
        w.inject_key(rigwire.KEY_CODES["star"], rigwire.KEY_STATES["press"])
        time.sleep(0.03)
        w.inject_key(rigwire.KEY_CODES["star"], rigwire.KEY_STATES["release"])
        time.sleep(0.35)
        fb = emu.framebuffer(direct=True)

        def _px(x: int, y: int) -> int:
            return (fb[(y >> 3) * 128 + x] >> (y & 7)) & 1

        for row in range(4):
            y0 = 9 + row * 13
            is_sel = row == 0
            fg = 0 if is_sel else 1
            icon_fg = sum(_px(x, y) == fg for y in range(y0 + 2, y0 + 10) for x in range(5, 13))
            gap_fg = sum(_px(x, y) == fg for y in range(y0 + 2, y0 + 10) for x in range(13, 16))
            text_fg = sum(_px(x, y) == fg for y in range(y0 + 2, y0 + 11) for x in range(16, 60))
            assert icon_fg > 0, f"Row {row} missing declarative 8x8 icon without /sys/icons.icn!"
            assert gap_fg == 0, f"Row {row} icon/text collision in x=13..15 gutter ({gap_fg} px)!"
            assert text_fg > 0, f"Row {row} missing title text at x>=16!"
        print("  • Test 5 (List View without /sys/icons.icn: all 4 rows have declarative 8x8 icons + clean 3px gap): PASS")

        # 6. Focus Carousel View (press * again from List -> Focus):
        #    Verify center 36x30 hero squircle, peeking left/right 16x16 neighbor icons, and title.
        w.inject_key(rigwire.KEY_CODES["star"], rigwire.KEY_STATES["press"])
        time.sleep(0.03)
        w.inject_key(rigwire.KEY_CODES["star"], rigwire.KEY_STATES["release"])
        time.sleep(0.35)
        fb = emu.framebuffer(direct=True)
        left_peek = sum(_px(x, y) for y in range(19, 35) for x in range(16, 32))
        right_peek = sum(_px(x, y) for y in range(19, 35) for x in range(96, 112))
        hero_lit = sum(_px(x, y) for y in range(11, 41) for x in range(46, 82))
        title_lit = sum(_px(x, y) for y in range(44, 54) for x in range(36, 92))
        assert left_peek > 0, "Focus carousel missing left peeking neighbor icon!"
        assert right_peek > 0, "Focus carousel missing right peeking neighbor icon!"
        assert hero_lit > 400, f"Focus carousel hero squircle not rendered ({hero_lit} px)!"
        assert title_lit > 0, "Focus carousel missing centered app title!"
        print("  • Test 6 (Focus Carousel View: 36x30 hero squircle + peeking neighbors + title): PASS")
    finally:
        emu.stop()
    print("All Home shell key & anti-runaway emulator stress tests PASSED.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
