# blr

Create and edit Blender scenes in Rust. Use `blr::raw` for direct Python bindings.

## Runtime requirements

Build against Blender 5.3.0's `bpy` and set `PYO3_PYTHON` to its CPython 3.10+ interpreter. Tested
installations use 3.13. Depend on local `crates/blr` until 0.2.0 ships.

## Example

Create a cube and save it as `scene.blend`.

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

Sessions share the first session's thread and process runtime. Other threads get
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

- Parse operator tokens with `FromStr` and pass typed values such as `GltfFormat::Glb` to builders.
- Place `MeshPrimitive` with `PrimitivePlacement`. Fill circles, cylinders and cones with `PrimitiveFill`, and set torus sizes with `TorusRadii`.
- Add named `MeshRecipe` values to `SceneRecipe` to validate name, placement and color before Blender access. `instantiate` checks primitives and tries to remove created objects after failure.

## Features

Default features are empty. `glam` adds math conversions. `python` is a compatibility marker.

## Release status

Version 0.2.0 is unpublished. Run `cargo doc --open` for API docs. Licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
