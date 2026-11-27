# blr_sys

Raw [PyO3](https://pyo3.rs) bindings for Blender 5.3.0, generated from RNA by
[`pyo3_bindgen`](https://github.com/AndrejOrsula/pyo3_bindgen). For checked scene editing, use the
`blr` crate.

## Features and coverage

Enable `python` for bindings. Without it, the crate needs no Python toolchain. Bindings expose 215
classes and 428 enums. `blr` dynamically calls 2,552 RNA operators.

When moving raw calls from Blender 5.2.2 to 5.3.0:

- Rename `Brush::use_inverse_smooth_pressure` to `use_smooth_pressure`.
- `Node::internal_links` returns `Vec<Bound<PyAny>>` instead of `PyCollection<NodeLink>`.
- Pass `p_size_written_high` and `p_size_written_low` to
  `Window::asset_library_status_ping_asset_file_progress`.
- Pass `p_auto_keymap` to `Window::popover_begin__internal`.

## Generated files

The [provenance record](generated/provenance.json) identifies the schema and generator for
`generated/blr.rs`. Follow the [regeneration guide](generated/README.md) to update bindings or run
the `BLR_CHECK_GENERATED` freshness check. Schema dump and generation tools are available in the
source checkout. Consumers build committed bindings without them.

## License

Choose [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
