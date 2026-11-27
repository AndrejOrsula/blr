# blr

Create and edit Blender scenes in Rust. Use `blr::raw` for direct Python bindings.

## Runtime

Use CPython 3.10 or newer with an ABI matching Blender 5.3.0's `bpy`. CPython 3.13 is tested. Set
`PYO3_PYTHON` to that interpreter. In a source checkout, use a path dependency to build against
the local crate.

## Create and save a cube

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

The first session owns the process runtime and its thread. Calls from other threads return
`BlError::ValueError`. Use owner-checked `SessionAccess` for safe calls. The runtime cannot be reset,
so clean runs need a fresh process. Raw Python values and generated handles may expire when Blender
replaces a document.

## Importing and exporting

Importers and exporters can be reused. `operator_request` validates and inspects a request without
dispatching it.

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

Parse operator tokens with `FromStr`. Use typed options such as `GltfFormat::Glb` and primitive
options like `PrimitivePlacement`, `PrimitiveFill`, and `TorusRadii`. `SceneRecipe` validates
names, placement, colors, and primitives before Blender access, and attempts cleanup if creation
fails.

## Features and release

Default features are empty. `glam` adds math conversions. `python` is a compatibility marker.

## Upgrading from 0.1

Version 0.2.0 breaks compatibility with 0.1.0. Create empty projects with
`BlendProject::empty(&session)` after initializing a `BlenderSession`, and pass owner-checked
`SessionAccess` to safe Blender calls. Fallible data constructors use `try_new`, and I/O format
enums are under `blr::enums::io`.

Run `cargo doc --all-features --open` for the full API. Licensed under [MIT](LICENSE-MIT) or
[Apache-2.0](LICENSE-APACHE).
