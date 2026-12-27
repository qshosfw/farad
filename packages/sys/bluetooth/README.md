# `bluetooth.mod` — Farad Bluetooth Coprocessor System Module

Zero-internal-Flash-overhead System Settings module (`/apps/bluetooth.mod`, P1 v2 paged) for managing the BLE 5.4 coprocessor (`PHY6235SC` on Quansheng UV-K10 Pro) and enhanced `Farad-BT` coprocessor firmware.

## Views & Features
- **Main (`Bluetooth`)**: Power toggle, live link status (`Off` / `Booting` / `Discoverable` / `Hidden` / `Connected` / `OTA Hold`), editable advertising name (via `os.textinput` zero-wear SRAM handoff), visibility toggle, and submenus.
- **Pair & Link**: Live link state, manual `Re-Advertise` (`0x0321` `CONN_REQ`), `Auto-Enable`, `Protocol` (`Auto` / `RigWire` / `K5 Stock`), and `Safe Pacing` (`80 ms` RX quiet / `70 ms` TX gap stock PHY6235SC guard).
- **BLE Services**: Automatic capability detection (`FARAD-BT*` banner in `0x0320` `STARTUP_IND` vs `Stock UART`), GATT profile indicator (`FF12/FFF2-3` vs `Farad-GATT`), `BLE OTA DFU` host-TX hold switch (for wireless `5833FF01` OTA), capability-gated `Audio Stream` (`Farad-BT`), and `APRS Bridge`.
- **Device Info**: Coprocessor chip/mode, live chip firmware version, live BLE MAC (`0x0320`) alongside MCU hardware Host MAC (`KrxSysInfo.mac`), RX/TX frame counters, and stats reset.

## Persistence & Coexistence
- **Config File**: 32-byte power-of-two record at `/pref/app/bluetooth.cfg` (`BT01` format identifier).
- **Hardware Power & Hi-Z**: Powers `BT_3V` via `BK4829 GPIO5` (`Op::IoSerial` `FLUSH` on `COPROC_PORT`) and returns `PB10`/`PB11` (`USART3`) to Hi-Z when OFF.
- **Zero SRAM Cache Overhead**: `runtime = "paged"`, `page_size = 2048`, `cache_blocks = 0` (`page_ui`, `page_ble`, `page_edit`).
