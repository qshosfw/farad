# `si4732.drv` — Farad Zone A Resident Si4732-A10 All-Band RF Driver

Zero-internal-Flash-overhead resident driver (`/apps/si4732.drv`) for the Silicon Labs **Si4732-A10** AM/FM/LW/MW/SW/SSB/CW/RDS receiver (`U600` on Quansheng UV-K10 Pro).

## Drop-In Compatibility + Full `kern_sdk::si4732` Control Surface
- **Standard `SVC_RF_TUNER` (`0x5246`, v2)**: `OPEN`, `CLOSE`, `TUNE`, `SEEK`, `SCAN_STEP`, `SET_CFG`, `GET_STATUS` — works transparently with `fmradio.pkg` and any generic tuner app (honoring FM bands, de-emphasis, stereo/mono blend, soft-mute, and seek thresholds).
- **Extended Si4732 Ops (`0x10..=0x1B`, typed client in `kern_sdk::si4732`)**:
  - `0x10` `SI_OP_SET_MODE`: `FM` / `AM` (`150..30000 kHz`) / `LSB` / `USB` / `CW` (auto-streams `/sys/si4732_ssb.pat` + switches `GPO2` `AM_EN`).
  - `0x11` `SI_OP_SET_BFO`: Signed BFO offset (`-16000..=+16000` Hz, prop `0x0100`).
  - `0x12` `SI_OP_SET_BW`: AM (`0..=6` + `BW_FLAG_AMPLFLT` power-line filter) / SSB (`0..=5` + `BW_FLAG_SBCUTFLT` + `BW_FLAG_AFC_DIS`).
  - `0x13` `SI_OP_SET_AGC`: AGC enable/disable + manual attenuation dB (`0..=26` FM, `0..=37` AM/SSB).
  - `0x14` / `0x15` `SI_OP_SET_PROP` / `SI_OP_GET_PROP`: Arbitrary Silicon Labs property read/write.
  - `0x16` `SI_OP_SET_AVC`: AM/SSB AVC max gain (`12..=127` dB) + soft-mute max attenuation (`0..=32` dB).
  - `0x17` `SI_OP_SET_ANT_CAP`: Auto (`0`) or manual antenna tuning capacitor (`1..=191` FM, `1..=6143` AM/SW).
  - `0x18` `SI_OP_RDS_POLL`: Hardware FM RDS/RBDS FIFO reader (`16 B` `SiRdsGroup`, zero CPU DSP overhead).
  - `0x19` `SI_OP_GET_RSQ`: Full `16 B` `SiRsqStatus` (`rssi`, `snr`, `multipath`, `blend`, `freq_off`, `valid`, `afc_rail`, `soft_mute`, `bfo_hz`, `ant_cap`).
  - `0x1A` `SI_OP_LOAD_PATCH`: Load default `/sys/si4732_ssb.pat` or any app-supplied KernFS patch file (`*const SiPatchPath`).
  - `0x1B` `SI_OP_RAW_IO`: CTS-gated raw I2C command/response passthrough (`*mut SiRawIo`).

## Bus, RAM & Coexistence
- **Shared I2C1**: `PB8`/`PB9`, 7-bit `0x11` (`0x22` W / `0x23` R), pure-read CTS polling (`I2C_FLAG_NO_RESTART | (0xFF << 8)`), and post-`POWER_UP` NACK tolerance.
- **Ultra-Low RAM**: `~56 B` static state, zero heap, zero dynamic allocations, `call <= 320 B` Zone A driver stack ceiling.
