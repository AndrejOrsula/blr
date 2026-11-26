# blr_sys

Raw [PyO3](https://pyo3.rs) bindings for Blender 5.3.0, generated from RNA by
[`pyo3_bindgen`](https://github.com/AndrejOrsula/pyo3_bindgen). For checked editing, use
[`blr`](https://github.com/AndrejOrsula/blr).

## Features

Enable `python` for bindings. Without it, builds need no Python toolchain.

## Coverage

The bindings expose 215 classes and 428 enums. `blr` calls 2,552 RNA operators dynamically.

When migrating raw calls from Blender 5.2.2 to 5.3.0:

- Replace `Brush::use_inverse_smooth_pressure` with `use_smooth_pressure`.
- `Node::internal_links` now returns `Vec<Bound<PyAny>>` in place of `PyCollection<NodeLink>`.
- Pass `p_size_written_high` and `p_size_written_low` to `Window::asset_library_status_ping_asset_file_progress`.
- Pass `p_auto_keymap` to `Window::popover_begin__internal`.

## Generated code

The [provenance record](generated/provenance.json) identifies the schema and generator for
`generated/blr.rs`. The [regeneration guide](generated/README.md) covers updates and the
`BLR_CHECK_GENERATED` freshness check.

## Package boundary

Unpublished 0.1.0 includes compile checks for typed collections, inherited methods, casts, fixed-size
arrays and flag sets. Use the source checkout to regenerate and compare bindings. Its
`crates/blr_sys/tools/README.md` explains how to dump RNA.

## License

Choose [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
