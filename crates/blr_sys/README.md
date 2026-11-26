# blr_sys

Raw [PyO3](https://pyo3.rs) bindings for Blender 5.3.0. [`pyo3_bindgen`](https://github.com/AndrejOrsula/pyo3_bindgen)
generates them from its RNA schema. For checked editing, use [`blr`](https://github.com/AndrejOrsula/blr).

## Features

Enable `python` for bindings. Without it, builds need no Python toolchain.

## Coverage

The package includes 215 classes and 428 enums used by `blr` and its tests. `blr` dynamically calls
the schema's 2,552 operators.

When migrating raw calls from Blender 5.2.2 to 5.3.0:

- Replace `Brush::use_inverse_smooth_pressure` with `use_smooth_pressure`.
- `Node::internal_links` now returns `Vec<Bound<PyAny>>` in place of `PyCollection<NodeLink>`.
- Pass `p_size_written_high` and `p_size_written_low` to `Window::asset_library_status_ping_asset_file_progress`.
- Pass `p_auto_keymap` to `Window::popover_begin__internal`.

## Generated code

The [provenance record](generated/provenance.json) identifies the schema and generator for
`generated/blr.rs`. The [regeneration guide](generated/README.md) covers updates and pin checks with
`BLR_CHECK_GENERATED`.

## Package boundary

Unpublished 0.1.0 ships bindings and compile tests. Regeneration and drift checks require the source
checkout. Its schema, provider, generator and tests support those tasks. For RNA dumps, see
`crates/blr_sys/tools/README.md`.

## License

Choose [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
