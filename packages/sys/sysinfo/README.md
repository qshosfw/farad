# System Information Module (`/apps/sysinfo.mod`)

<sub><a href="../../README.md">← Back to Packages</a> · <a href="../../../README.md">Farad</a></sub>

A relocatable `#![no_std]` Rust **`paged` (`SYSTEM_PAGE`)** KRX system module that renders full firmware, hardware identity, live power/thermal telemetry, hardware `QS-1` AES-128-CBC validation, and K1 / K5 V3 regulatory documentation via shared `gfx` widgets (`TabbedSheet`, `ui_draw_menu_item`, `ui_draw_scrollbar`) without bloating the main firmware image.

---

## Screenshots

| Services List (`Settings → Apps → Services`) | `System` Tab (Firmware & Build) |
| :---: | :---: |
| ![Settings Services List](screenshots/settings_services.png) | ![System Tab](screenshots/sysinfo_system.png) |

| `Device` Tab (Identity & Verified `QS-1`) | `Status` Tab (Live Power & Thermal) |
| :---: | :---: |
| ![Device Tab](screenshots/sysinfo_device.png) | ![Status Tab](screenshots/sysinfo_status.png) |

| `Legal` Tab (FCC & CE Marks) | `Legal` Tab (RF Safety & SAR) |
| :---: | :---: |
| ![Legal Marks](screenshots/sysinfo_legal_marks.png) | ![Legal SAR](screenshots/sysinfo_legal_sar.png) |

---

## Sections & Information

- **`System`**: Firmware version (`FARAD vMAJOR.MINOR.PATCH`), separate **Build Date** (`YYYY-MM-DD`), separate **Commit** (`<branch>-<commit>`), factory **Bootloader** version, **Calibration** authentication status (`Valid` / `(none)`), live **CPU Clock** (`MHz`), and **OS ABI** version.
- **`Device`**: Radio **Model**, **MCU** (`PY32F071xB`), **Memory** (`Flash / RAM`), Crockford hardware **Serial**, EUI-48 **MAC** address, condensed **Chip ID** (`uid[0..2]..uid[10..12]`), and **`QS-1`** provisioning status with a `✓` / `✗` indicator (`<value>` when valid, plus `(none)`, `(empty)`, or `(invalid)`).
- **`Status`** (1 Hz live refresh): **Battery** (`V`, `%`, `CHG`/`LOW`/`CRIT`), **Batt Pack** curve (`1600mAh`..`K1 2500mAh` / `External`), **Batt ADC** raw reading, **MCU Temp** (`C`), **Uptime** (`HH:MM:SS`), and **Stack Free** (`current / min`).
- **`Legal`** (4 scrollable pages): FCC Part 15B / 97 & CE RED `2014/53/EU` (`SAR EN 62209-1528`) marks, `47 CFR 15.19` compliance notice, RF exposure (`~25mm` TX separation, belt clip, `0-40 C`, `< 2000m`), and battery / antenna safety precautions from the Quansheng UV-K1 / K5 V3 manuals.

---

## Architecture & Zero Firmware Bloat

- **Resident Root (`src/main.rs`, `src/shared.rs`)**: Handles the KRX event/render lifecycle, queries typed `sys_info`, manages tab navigation, and draws the integrated `TabbedSheet` alongside the partial status bar.
- **Paged Blocks (`page_size = 2048`)**:
  - `src/page_top.rs` — Top-level system summary &amp; build info.
  - `src/page_hw.rs` — Live power, battery, thermal &amp; clock telemetry.
  - `src/page_id.rs` — Hardware identity &amp; `QS-1` provisioning verification.
  - `src/page_reg.rs` — 4-page `Legal` tab with `FCC` / `CE` marks and regulatory safety notices.

---

## Controls

- **`1` – `4`**: Jump directly to `System`, `Device`, `Status`, or `Legal`.
- **`*` / `#` / `MENU`**: Cycle backward / forward across tabs.
- **`UP` / `DOWN` / Encoder**: Scroll rows or pages inside the active tab.
- **`EXIT`**: Close System Info and restore the full status bar.

---

## Package Structure

```text
packages/sys/sysinfo/
├── README.md                 # Module documentation and screenshots
├── krx.toml                  # Package manifest: paged blocks, capabilities, icon, Settings placement
├── sysinfo.mod               # Packed paged KRX module (-> /apps/sysinfo.mod)
├── screenshots/              # Rendered ST7565 128x64 UI screenshots
└── src/
    ├── main.rs               # Resident root app & tab dispatch
    ├── shared.rs             # Shared formatting & layout helpers
    ├── page_top.rs           # System / build info page
    ├── page_hw.rs            # Live hardware & power telemetry page
    ├── page_id.rs            # Device identity & QS-1 page
    └── page_reg.rs           # Legal & regulatory marks page
```

---

## Build & Install

```bash
./farad pkg sysinfo
./farad wire sideload packages/sys/sysinfo/sysinfo.mod --force
```

---

<div align="center">
  <sub>Part of the <a href="../../../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../../README.md">Packages</a> · <a href="../../../specs/README.md">Specs</a></sub>
</div>
