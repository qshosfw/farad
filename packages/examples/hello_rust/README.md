# Hello Rust (`hello_rust.pkg`)

<sub><a href="../README.md">← Back to Examples</a> · <a href="../../README.md">Packages</a></sub>

Minimal `#![no_std]` Rust `resident` position-independent `.pkg` starter app built with [`kern-sdk`](../../../sdk/rust/).

- Manifest: [`krx.toml`](krx.toml)
- Source: [`src/main.rs`](src/main.rs)
- Demonstrates: `krx_entry!`, position-independent `rel_strings!`, reading OS properties (`prop::CONTRAST`), rendering to the compositor (`clear`, `draw_rect`, `draw_text`, `commit`), and embedding custom `8x8`/`16x16` launcher icons in `SECTION_ASSETS`.

```bash
./farad pkg hello_rust
```

---

<div align="center">
  <sub>Part of the <a href="../../../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../README.md">Examples</a> · <a href="../../../sdk/README.md">SDK</a></sub>
</div>
