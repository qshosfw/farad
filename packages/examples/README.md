# Farad Example Packages

<sub><a href="../README.md">← Back to Packages</a> · <a href="../../README.md">Farad</a></sub>

Minimal starter templates for building relocatable `.pkg` applications with [`sdk/`](../../sdk/README.md).

| Example | Language | Runtime | Purpose |
|---|---|---|---|
| [`hello_rust/`](hello_rust/README.md) | Rust (`no_std`) | `resident` (PIC) | Starter Rust app using `kern-sdk`, `rel_strings!`, and custom `8x8`/`16x16` icons |
| [`hello_c/`](hello_c/README.md) | C | `resident` (PIC) | Starter C app using `sdk/c/krx.h` and custom `8x8`/`16x16` icons |

## Build Any Example

```bash
./farad pkg hello_rust
./farad pkg hello_c
```

---

<div align="center">
  <sub>Part of the <a href="../../README.md">Farad</a> / <b>Lattice Initiative</b> ecosystem · <a href="../README.md">Packages</a> · <a href="../../sdk/README.md">SDK</a></sub>
</div>
