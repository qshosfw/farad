# Farad Native CHIRP-next Driver & Full RigWire v2 Layer (`farad_chirp.py`)

Single-file, zero-external-dependency CHIRP-next live driver for all Farad radios
(**Quansheng UV-K1**, **UV-K5 v3**, **UV-K10 Pro**, **TK11**) over **RigWire v2**
on **Linux**, **macOS**, and **Windows**.

## Quick Start in CHIRP-next

1. Open **CHIRP-next** and enable developer modules if needed (*Help → Enable Developer Functions*).
2. Click **File → Load module...** and select [`farad_chirp.py`](farad_chirp.py).
3. Click **Radio → Download from radio**:
   - **Vendor:** `Farad`
   - **Model:**
     - `UV-K1 / K5v3 / K10 Pro / TK11 (RigWire)` — for standard K-plug UART cables (38400 baud)
     - `UV-K1 / K5v3 / K10 Pro / TK11 (RigWire USB)` — for native USB-CDC links (115200 baud)

## Full RigWire v2 Features in CHIRP

- **Channels (`/user/channels.ch`)**: Live Download & Upload with IEEE CRC-32 header + CRC-16 per-record verification, 18–1300 MHz, 16-char names, Duplex (`+`, `-`, `split`, `off`), CTCSS / TSQL / DTCS / CrossMode (`NN`/`NR`/`RN`/`RR`), `FM`/`NFM`/`AM`/`NAM`/`USB`/`CW`, all 16 tuning steps including `8.33 kHz`, `0.5W`/`2.0W`/`5.0W`, and Scan Skip.
- **16-Zone CHIRP Bank Model (`/user/zones.zn`)**: All 16 Farad Zones appear natively as CHIRP Banks with editable Zone names and per-channel membership (`zone_mask`).
- **Full Radio Settings Tab (`/pref/*.cfg`)**: Read & write Display, Audio, Keypad, System (Callsign, Tag, TX Lock, CPU Clock, Baud), and Battery/Power settings directly in CHIRP with CRC-32 sealing, plus read-only RigWire hardware/firmware telemetry (`HELLO` + `CORE::CAPS`).
- **Per-Channel Custom Icons (`ICO\x01` / `KIT\x01`)**: Pick any of the 16 built-in radio icons or 192 `/sys/icons/farad_kit.icn` symbols directly in CHIRP's per-channel **Extra** tab — rendered live on the radio's VFO and Channels screens.
- **Standalone Python RigWire API**: `RigWireLink` exposes `hello()`, `caps()`, `stat()`, `handle_get()`, `handle_set()`, `tune()`, `set_ptt()`, `pull_bytes()`, and `push_bytes()` with zero external dependencies.
