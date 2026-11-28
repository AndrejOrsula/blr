# blr

Create and edit Blender scenes from Rust. Use `blr::raw` when direct Python bindings are needed.

## Requirements

The library targets Blender 5.3.0 and requires CPython 3.10+ with a compatible `bpy` ABI; CPython
3.13 is tested. Set `PYO3_PYTHON` before building. The first `BlenderSession` owns the process
runtime and its OS thread; start a fresh process for each independent run.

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

Add `blr = "0.2"` under `[dependencies]` when your registry has `blr` 0.2 and `blr_sys` 0.1.0.
For a sibling checkout, use `blr = { path = "../blr/crates/blr" }`. See
[the migration notes](#migration) when upgrading from 0.1.

Safe calls require owner-checked `SessionAccess`; calls from other threads fail. Raw Python values
and generated handles may expire when Blender replaces a document.

## Import and export

Reuse importers and exporters. `operator_request` validates and describes a request without dispatch.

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

Use typed options such as `GltfFormat::Glb`, `PrimitivePlacement`, `PrimitiveFill`, and
`TorusRadii`. `SceneRecipe` validates before Blender access and attempts cleanup after failure.
Operations can still partially mutate; inspect the error and scene state.

## Features and compatibility

Features default empty. `glam` enables math conversions. `python` is a compatibility marker; Python
support is always enabled.

<a id="migration"></a>

## Upgrade from 0.1 to 0.2

- Import PyO3 0.30 through `blr::pyo3`. Move `blr::objects` to `blr::types::objects`, `blr::io`
  to `blr::enums::io`, and generated types to `blr::raw::blr_sys::bpy::types`.
- Initialize a `BlenderSession` and call `BlendProject::empty(&session)`. Pass owner-checked
  `SessionAccess` to safe calls. Handle errors from `try_new` and `try_new_*` constructors.
- Rename `MeshExt::replace_geometry` to `set_geometry`. `MeshExt::from_data` clears UV layers,
  attributes and vertex-group weights. Inspect the scene after `BlError::PartialMutation`.
- Replace `PlyImporter {}` with `PlyImporter::default()` or its builder.

Run `cargo doc --all-features --open` for the complete API reference.

Licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
