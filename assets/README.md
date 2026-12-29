<div align="center">

<img src="../dock/assets/icons/org.farad.Dock.svg" alt="Farad Assets" width="72" height="72" />

# `assets/` — Fonts, Icons & Localization

**Source pixel fonts, 1-bit icon catalogs, and 13-language localization packs compiled for external SPI Flash.**

[![Languages](https://img.shields.io/badge/Languages-13%20%28EN%20%2B%2012%29-1f6feb)](#localization)
[![Packs](https://img.shields.io/badge/Packs-.fnt%20%7C%20.icn%20%7C%20.lng-0091bd)](#assets--fonts-icons--localization)
[![CLI](https://img.shields.io/badge/Build-.%2Ffarad%20media-22c55e)](#localization)

<sub>
  <a href="../README.md">← Back to Farad</a> ·
  <a href="#localization">Localization</a> ·
  <a href="../media/README.md">Screenshots</a>
</sub>

</div>

---

Source assets compiled by `./farad media` (`tools/pack_media.py`) into binary packs stored on the radio's external flash, outside MCU ROM.

| Path | Contents |
|---|---|
| [`fonts/`](fonts/) | Source pixel fonts (`Tiny5.bdf`, `OFL.txt`) |
| [`icons/`](icons/) | ASCII icon catalogs (`farad_apps_16.txt`, `farad_kit.txt`) compiled to 1-bit `.icn` packs |
| [`lang/`](lang/) | TOML string catalogs, one per language (12 translations alongside built-in English) |
| [`media/`](media/) | Compiled `.fnt` (`tiny5.fnt`, `cjk_ja.fnt`, `cjk_zh.fnt`), `.icn` (`farad_apps_16.icn`, `farad_kit.icn`, `sys_icons.icn`), and `lang/*.lng` packs (do not edit by hand; rebuild with `./farad media`) |

## Localization

Farad supports **13 languages** (built-in English plus 12 TOML string catalogs in [`lang/`](lang/)) compiled with pixel fonts and icon catalogs by `./farad media` (`tools/pack_media.py`):

| Script | Languages |
|---|---|
| Latin | English (`en`), German (`de`), Spanish (`es`), French (`fr`), Italian (`it`), Dutch (`nl`), Polish (`pl`), Portuguese (`pt`) |
| Cyrillic | Russian (`ru`), Ukrainian (`uk`) |
| Greek | Greek (`el`) |
| CJK | Japanese (`ja`), Chinese (`zh`) |

`./farad media` compiles:
- **`.fnt`** — Compact pixel font packs (`build-tiny5` for extended Latin/Cyrillic/Greek; `pack-bdf` for BDF 2.1 fonts including Fusion Pixel CJK, Ark Pixel, and Misaki).
- **`.icn`** — 1-bit pixel icon packs from ASCII catalogs (`icons/farad_apps_16.txt`).
- **`.lng`** — Binary localization packs validated against target `.fnt` glyph coverage (`check-lang`) with CRC verification (`inspect`).

To add a language: copy an existing file in `lang/`, translate the values (keys stay English), then run `./farad media check-lang` to confirm every glyph is covered by the target font.

---

<div align="center">
  <sub>Part of the <a href="../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../specs/README.md">Specs</a> · See also <a href="../media/README.md">Media</a> · <a href="../tools/README.md">Tools</a></sub>
</div>
