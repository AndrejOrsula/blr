# blr_sys

Raw PyO3 bindings for Blender 5.3.0, generated from Blender's RNA schema. For checked scene editing,
use the higher-level [`blr`](https://crates.io/crates/blr) crate.

## Features and use

Enable the `python` feature to use the bindings. Without it, the crate does not require a Python
toolchain. Generated types expose the supported `bpy.types` surface; operators are called through
Blender's dynamic `bpy.ops` API.

The bindings target Blender 5.3.0. Blender releases can change names, types, and arguments. Validate
code against the Blender version you run; version migration notes are in the
[changelog](https://github.com/AndrejOrsula/blr/blob/main/CHANGELOG.md).

## Generated files

The [provenance record](generated/provenance.json) identifies the schema and generator used for
`generated/blr.rs`. Consumers build the committed bindings without generation tools. The generator
source is not included in this crate. To regenerate, follow the [regeneration guide](generated/README.md)
with a clean [`pyo3_bindgen`](https://github.com/AndrejOrsula/pyo3_bindgen) checkout matching the
exact generator revision and tree recorded in provenance.

## License

Choose [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
