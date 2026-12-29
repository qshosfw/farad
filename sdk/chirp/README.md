# Farad Native CHIRP-next Driver (`farad_chirp.py`)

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

## Supported Features

- Live **Download from Radio** and **Upload to Radio** of `/user/channels.ch` with IEEE CRC-32 header + CRC-16 per-record integrity verification.
- Full 18–1300 MHz range, 16-character channel names, Duplex (`+`, `-`, `split`, `off`), CTCSS / TSQL / DTCS / CrossMode (with `NN`/`NR`/`RN`/`RR` polarities), `FM`/`NFM`/`AM`/`NAM`/`USB`/`CW`, all 16 tuning steps including `8.33 kHz` airband, `0.5W`/`2.0W`/`5.0W` power, and Scan Skip.
- Per-channel **Extra** tab: Favorite, Busy Lockout (BCLO), Reverse, Talkaround, 13-step granular IF Bandwidth (`6.25 kHz` .. `40 kHz Open`), Compander, Roger Beep, and Scrambler.
- Standard CHIRP `.csv` & RepeaterBook `.csv` import/export is also built into **Farad Dock** and `./farad wire channels import/export`.
