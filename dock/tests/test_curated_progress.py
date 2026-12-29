"""Unit tests for curated live progress bars & strict headless suppression in DockLink."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
for p in (ROOT / "dock" / "src", ROOT / "tools"):
    if str(p) not in sys.path:
        sys.path.insert(0, str(p))

from farad_dock.core.events import EventBus  # noqa: E402
from farad_dock.core.security import SecurityController  # noqa: E402
from farad_dock.device.link import DockLink  # noqa: E402


class _FakeRigWireClient:
    def __init__(self) -> None:
        self.timeout = 2.5
        self.notifies: list[dict] = []
        self.writes: dict[str, bytes] = {}
        self.config_sets: list[tuple[int, bytes]] = []
        self.sideload_calls: list[dict] = []

    def post_notify(self, title: str, body: str, **kwargs) -> None:
        self.notifies.append({"title": title, "body": body, **kwargs})

    def push_bytes(self, data: bytes, remote_path: str, *, progress_cb=None, quiet: bool = False) -> None:
        if progress_cb is not None:
            progress_cb(0, len(data), 0.0)
            progress_cb(len(data), len(data), 42.0)
        self.writes[remote_path] = data

    def pull_bytes(self, remote_path: str, quiet: bool = False, *, progress_cb=None) -> bytes:
        data = self.writes.get(remote_path, b"CHAN" + b"\x00" * 60)
        if progress_cb is not None:
            progress_cb(0, len(data), 0.0)
            progress_cb(len(data), len(data), 55.0)
        return data

    def handle_set(self, domain: int, instance: int, facet: int, payload: bytes) -> None:
        self.config_sets.append((instance, payload))

    def sideload(self, path: str, **kwargs) -> dict:
        self.sideload_calls.append({"path": path, **kwargs})
        return {"remote_path": f"/apps/{Path(path).name}", "size": 128}


def _make_link(*, headless: bool = False) -> tuple[DockLink, _FakeRigWireClient]:
    bus = EventBus()
    sec = SecurityController(bus)
    lk = DockLink(bus, sec)
    cli = _FakeRigWireClient()
    lk.client = cli  # type: ignore[assignment]
    lk.connected = True
    lk.link_mode = "rigwire"
    lk.headless = headless
    return lk, cli


class TestCuratedProgressAndHeadless(unittest.TestCase):
    def test_push_curated_channels_shows_progress_and_completes(self) -> None:
        lk, cli = _make_link(headless=False)
        seen: list[tuple[float, str]] = []
        res = lk.push_curated(
            "/user/channels.ch",
            b"A" * 1024,
            kind="channels_write",
            label="16 ch",
            on_progress=lambda f, m: seen.append((f, m)),
        )
        self.assertEqual(res["size"], 1024)
        self.assertGreaterEqual(len(seen), 2)
        self.assertEqual(cli.notifies[0]["title"], "Write Channels")
        self.assertEqual(cli.notifies[-1]["progress"], 100)
        self.assertFalse(cli.notifies[-1]["sticky"])

    def test_pull_curated_channels_shows_progress_and_completes(self) -> None:
        lk, cli = _make_link(headless=False)
        cli.writes["/user/channels.ch"] = b"B" * 2048
        raw = lk.pull_curated("/user/channels.ch", kind="channels_read", label="Channels")
        self.assertEqual(raw, b"B" * 2048)
        self.assertEqual(cli.notifies[0]["title"], "Read Channels")
        self.assertEqual(cli.notifies[-1]["progress"], 100)
        self.assertFalse(cli.notifies[-1]["sticky"])

    def test_set_config_domain_notifies_on_display_radio(self) -> None:
        lk, cli = _make_link(headless=False)
        lk.set_config_domain(0, b"\x01\x02\x03\x04", label="Backlight")
        self.assertEqual(len(cli.config_sets), 1)
        self.assertEqual(len(cli.notifies), 1)
        self.assertEqual(cli.notifies[0]["title"], "Settings")
        self.assertEqual(cli.notifies[0]["body"], "Backlight")

    def test_headless_suppresses_all_radio_notifications(self) -> None:
        lk, cli = _make_link(headless=True)
        lk.push_curated("/user/channels.ch", b"X" * 512, kind="channels_write", label="8 ch")
        lk.pull_curated("/user/channels.ch", kind="channels_read", label="Channels")
        lk.push_curated("/user/scripts/demo.lua", b"print(1)", kind="script_write", label="demo.lua")
        lk.pull_curated("/user/scripts/demo.lua", kind="script_read", label="demo.lua")
        lk.set_config_domain(0, b"\x01\x02\x03\x04", label="Backlight")
        lk.notify_status("Clock Sync", "RTC updated")
        lk.sideload(ROOT / "packages/core/home/home.pkg", notify_progress=True)
        self.assertEqual(cli.notifies, [])
        self.assertEqual(len(cli.sideload_calls), 1)
        self.assertFalse(cli.sideload_calls[0]["notify_progress"])


if __name__ == "__main__":
    unittest.main()
