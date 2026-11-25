# blr

`blr` is the hand-written Rust layer for working with Blender's Python API (`bpy`). It provides
checked Rust types and session access; generated Python bindings remain available for advanced
use through `blr::raw`.

## Runtime requirements

`pyo3` requires CPython 3.10 or newer, and `blr` also requires Blender 5.3.0's `bpy` module. The
Python interpreter must match the ABI of that installed `bpy`; any CPython version above 3.10 is
not interchangeable. The pinned local source and wheel environments use CPython 3.13. Adding the
crate does not install Blender or configure the interpreter and library paths.

Use one `BlenderSession` per process where possible. The first session claims its creating thread
as the owner of the one process-lifetime Blender runtime. Further sessions may be initialized on
that owner thread and share the runtime and its document generation; initialization from any
other thread returns `BlError::ValueError`. The runtime is not finalized or reset in-process. Run a new process when a fresh runtime is
needed. Use `SessionAccess` for checked calls into Blender; raw Python handles are an advanced
escape hatch with narrower safety guarantees.

## Example

This example initializes Blender, creates a cube, and saves a project:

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

Run `cargo doc --open` in a Rust project to browse the API documentation. Features are disabled by
default; `glam` enables optional conversions. The `python` feature is a compatibility marker and
does not disable the CPython and Blender runtime requirement.

Importer/exporter configurations are borrowed, so one validated configuration can serve repeated
project operations and request inspection:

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

Finite operator choices use enums from `blr::enums` while preserving Blender's serialized tokens
and Rust defaults. For example, use `GltfFormat::Glb` in exporter fields and builder calls, and
parse external tokens with `FromStr`. Primitive construction accepts `MeshPrimitive` and
`PrimitivePlacement`; shape-specific methods also remain available. Their circle, cylinder and
cone fill parameters take `PrimitiveFill`, and their torus methods take `TorusRadii` instead of a
string mode and four radius arguments. To describe several meshes as plain data, collect named
`blr::domain::MeshRecipe` values (primitive, placement and display color) in a `SceneRecipe`,
which validates names, placements and colors on insertion and owns no Blender handles.
`SceneRecipe::instantiate` creates the objects through `SessionAccess` after checking every
primitive, and attempts to remove the objects and meshes it created when a later step fails.

## Release status

This 0.2.0 revision has not been published to crates.io. Public release remains gated. For
development from the source checkout, use a path dependency pointing at `crates/blr`.
