# blr_sys

Generated raw [PyO3](https://pyo3.rs) bindings for Blender's Python API (`bpy`), emitted
from a pinned Blender RNA schema via
[`pyo3_bindgen`](https://github.com/AndrejOrsula/pyo3_bindgen).

Most users want the higher-level [`blr`](https://crates.io/crates/blr) crate, which wraps
these bindings in an idiomatic, hand-written layer. Depend on `blr_sys` directly only when
you need the raw generated surface.

## Features

- **`python`** — compile the generated bindings (they call into `pyo3` at runtime). Off by
  default so the crate builds without a Python toolchain.

## Generated code

`generated/blr.rs` is **generated — never hand-edit it**. See
[`generated/README.md`](generated/README.md) for provenance (Blender version, schema
source) and how to regenerate. The committed artifact is verified against the pinned schema
by a drift check (`BLR_CHECK_GENERATED`).

## License

Licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT) at your option.
