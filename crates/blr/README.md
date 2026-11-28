# blr

Create and edit Blender scenes from Rust. Use `blr::raw` when direct Python bindings are needed.

## Setup

Add `blr = "0.2"` under `[dependencies]`. See [the migration notes](#migration) when upgrading
from 0.1.

The library targets Blender 5.3.0 and requires CPython 3.10+ with a compatible `bpy` ABI; CPython
3.13 is tested. Set `PYO3_PYTHON` before building. The repository's
[`Dockerfile`](https://github.com/AndrejOrsula/blr/blob/main/Dockerfile) builds the pinned `bpy`
module and configures the interpreter and link settings. The first `BlenderSession` owns the
process runtime and its OS thread; start a fresh process for each independent run.

## Build a spiral staircase

```rust,no_run
use blr::{Material, prelude::*};
use std::f64::consts::TAU;

fn main() -> BlResult<()> {
    let session = BlenderSession::initialize()?;
    let project = BlendProject::empty(&session)?;

    session.run(|bl| {
        for i in 0..24 {
            let t = f64::from(i) / 23.0;
            let angle = 1.25 * TAU * t;
            let step = Object::new_mesh_primitive(
                bl,
                MeshPrimitive::Cube { size: 1.0, calc_uvs: false },
                PrimitivePlacement {
                    location: [0.8 * angle.cos(), 0.8 * angle.sin(), 3.2 * t],
                    rotation: [0.0, 0.0, angle],
                    scale: [0.6, 0.2, 0.08],
                },
            )?;
            let paint = Material::new(bl, &format!("Step {i}"))?;
            paint.set_base_color(bl, [t, 0.25, 1.0 - t, 1.0])?;
            step.add_material(bl, &paint)?;
        }
        Ok(())
    })?;

    project.save("staircase.blend")?;
    Ok(())
}
```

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
- Initialize a `BlenderSession` and call `BlendProject::empty(&session)`. Make safe calls inside
  `session.run(|bl| ...)`, which passes the owner-checked `SessionAccess`.
- Rename `MeshExt::replace_geometry` to `set_geometry`. `MeshExt::from_data` clears UV layers,
  attributes and vertex-group weights. Inspect the scene after `BlError::PartialMutation`.
- Replace `PlyImporter {}` with `PlyImporter::default()` or its builder.

Run `cargo doc --all-features --open` for the complete API reference.

Licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
