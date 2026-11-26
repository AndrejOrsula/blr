# blr

Create and edit Blender scenes in Rust. Use `blr::raw` for direct Python bindings.

## Runtime requirements

Use CPython 3.10 or newer with an ABI matching Blender 5.3.0's `bpy`. Set `PYO3_PYTHON` to that
interpreter. CPython 3.13 is the tested runtime. Until 0.2.0 ships, use local `crates/blr` as a path
dependency.

## Example

Create and save a cube as `scene.blend`.

```rust,no_run
use blr::prelude::*;

fn main() -> BlResult<()> {
    let session = BlenderSession::initialize()?;
    let project = BlendProject::empty(&session)?;

    session.with_python(|access| {
        Object::try_new_mesh_primitive(
            access,
            MeshPrimitive::Cube {
                size: 1.0,
                calc_uvs: true,
            },
            PrimitivePlacement::default(),
        )?;
        Ok(())
    })?;

    project.save("scene.blend")?;
    Ok(())
}
```

The first session owns the process runtime and its thread. Other threads get
`BlError::ValueError`. Use `SessionAccess` for checked calls.

## Importing and exporting

Borrow importers and exporters for reuse. `operator_request` inspects requests without dispatch.

```rust,no_run
use blr::export::GltfExporter;
use blr::import::{BlendImport, PlyImporter};
use blr::{BlResult, BlendProject};
use std::path::Path;

fn transfer(project: &BlendProject, input: &Path, output: &Path) -> BlResult<()> {
    let importer = PlyImporter::default();
    let exporter = GltfExporter::default();
    project.import(&importer, input)?;
    let _request = importer.operator_request(input)?;
    project.export(&exporter, output)?;
    Ok(())
}
```

## Choosing options

- Parse operator tokens with `FromStr` and use typed options such as `GltfFormat::Glb`.
- Use `PrimitivePlacement`, `PrimitiveFill` and `TorusRadii` to configure mesh primitives.
- `SceneRecipe` validates names, placement and color before Blender access. It checks primitives and attempts cleanup if creation fails.

## Features

Default features are empty. `glam` adds math conversions. `python` is a compatibility marker.

## Release status

Version 0.2.0 is unpublished. Run `cargo doc --open` for API docs. Licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
