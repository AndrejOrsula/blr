# blr_sys

Generated raw [PyO3](https://pyo3.rs) bindings for Blender's Python API (`bpy`), emitted
from a pinned Blender RNA schema via
[`pyo3_bindgen`](https://github.com/AndrejOrsula/pyo3_bindgen).

Most users want the higher-level [`blr`](https://github.com/AndrejOrsula/blr) crate, which wraps
these bindings in an idiomatic, hand-written layer. Depend on `blr_sys` directly only when
you need the raw generated surface.

The pinned schema is a full Blender 5.2 RNA dump, but the packaged artifact is deliberately
reduced to the closure reached by `blr`'s hand-written layer and committed tests: currently 215
classes, 427 enums, and no generated operators. `blr` calls operators dynamically. This crate is
therefore not a complete standalone mirror of every `bpy.types` class or `bpy.ops` function.

## Features

- **`python`** — compile the generated bindings (they call into `pyo3` at runtime). Off by
  default so the crate builds without a Python toolchain.

## Generated code

`generated/blr.rs` is **generated — never hand-edit it**. Its full identity (schema and
provider hashes, exact `pyo3_bindgen` generator revision, PyO3 version, flags, output hash) is
recorded in the canonical [`generated/provenance.json`](generated/provenance.json) manifest; see
[`generated/README.md`](generated/README.md) for the provenance rules and how to regenerate.
The committed artifact is verified against the pinned schema and the pinned generator revision
by an opt-in, fail-closed drift check (`BLR_CHECK_GENERATED`). Because that check is opt-in, a
normal host test alone does not prove freshness. Schema re-dumps are documented in the
repository's RNA schema tools guide, `crates/blr_sys/tools/README.md`, which this package
does not ship.

## Package boundary

The package archive contains the committed generated binding and runtime-facing compile tests. The
repository-only RNA schema, provider tools, generator example, and provenance-backed drift target
are excluded: regeneration and drift verification require the repository checkout and its pinned
generator. The release package gate extracts both crates and runs locked builds, tests, and docs in
each advertised feature mode before any distribution.

## License

Licensed under either of [Apache-2.0](LICENSE-APACHE) or [MIT](LICENSE-MIT) at your option.
