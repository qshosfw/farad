# Hello C (`hello_c.pkg`)

<sub><a href="../README.md">← Back to Examples</a> · <a href="../../README.md">Packages</a></sub>

Minimal C `resident` position-independent `.pkg` starter app built with [`sdk/c/krx.h`](../../../sdk/c/krx.h).

- Manifest: [`krx.toml`](krx.toml)
- Source: [`src/hello_c.c`](src/hello_c.c)
- Demonstrates: `.text.entry`, reading OS properties via `KRX_OP_PROP_GET`, keypad handling, LCD drawing, and embedding custom `8x8`/`16x16` icons in `SECTION_ASSETS`.

```bash
./farad pkg hello_c
```

---

<div align="center">
  <sub>Part of the <a href="../../../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../README.md">Examples</a> · <a href="../../../sdk/README.md">SDK</a></sub>
</div>
