# blr

`blr` is a Rust interface to Blender's Python API. The native library targets Blender 5.3.0. The
separate [browser demo](https://andrejorsula.github.io/blr/) runs Blender 5.2.2.

Versions `blr` 0.2.0 and `blr_sys` 0.1.0 are unpublished. `blr` 0.2.0 breaks compatibility with
published 0.1.0. Read the [migration notes](CHANGELOG.md#changed-breaking-changes) before upgrading.

<a id="using-blr"></a>

## Quick start

Run this in a configured Blender and Python environment:

```bash
cargo run --locked -p blr --example hello_blender
```

<a id="first-cube"></a>
<a id="example"></a>

It creates one cube and prints `Created one cube in Blender.`. See the
[example source](crates/blr/examples/hello_blender.rs).

This Rust example creates the cube and saves it to `scene.blend`:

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

<a id="requirements-and-installation"></a>

`blr` requires CPython 3.10 or newer with an ABI matching Blender 5.3.0's `bpy`. Install Blender
separately and set `PYO3_PYTHON` to its interpreter before building. Until 0.2.0 ships, use a path
dependency:

```toml
[dependencies]
blr = { path = "../blr/crates/blr" }
```

The [installation guide](docs/site/getting-started.html) covers runtime setup and commands.

<a id="runtime-diagnosis"></a>

## Diagnose the runtime

```bash
cargo run --locked -p blr --example doctor
```

The doctor reports compiler, target, embedded Python, Blender version and activation status. Exit
codes are 0 for a passed inspection, 1 for runtime or diagnostic failure, and 2 for invalid
arguments. `--help` skips Python initialization. Run it in a fresh process: activation claims that
process's runtime.

If Rust cannot start, check the matching Blender Python and its library configuration:

```bash
export PYO3_PYTHON=/absolute/path/to/python
"$PYO3_PYTHON" -c 'import sysconfig, bpy; print(sysconfig.get_config_var("LIBDIR"), bpy.app.version)'
CARGO_TARGET_DIR=/absolute/path/to/new-target cargo run --locked -p blr --example doctor
```

On Linux, `LIBRARY_PATH` controls linking and `LD_LIBRARY_PATH` controls loading. See the
[recovery guide](docs/site/recovery.html) if Python imports work but the executable fails.

<a id="browser-playground"></a>
<a id="browser-execution-feasibility"></a>

## Browser demo

The playground runs Blender 5.2.2 with Rust and Python examples, bounded Rust recipes, GLB preview,
and a Workbench editor when WebGPU is available. It lacks the full native API, EEVEE/Cycles
rendering, and general `.blend` round trips. Rust recipes support six primitive kinds, transforms,
display colors, and up to 64 objects. Python runs trusted code. A failed run may leave scene changes.
See the [browser guide](web/README.md#what-runs-in-the-browser) for cancellation and recovery.

<a id="examples-and-outputs"></a>

## Examples and guides

<a id="procedural-asset"></a>

The [procedural asset example](crates/blr/examples/procedural_asset.rs) writes a textured prism,
`.blend`, GLB, CPU preview, and manifest to a new directory. Its seed fixes recipe choices, but
output bytes and pixels may vary by platform. A failure may leave partial output. See also the
[Geometry Nodes](crates/blr/examples/geometry_nodes.rs) and
[camera turntable](crates/blr/examples/camera_turntable.rs) examples. `--help` lists options.

<a id="render-observation"></a>

The [render observation example](crates/blr/examples/render_observation.rs) writes owned 64×48 CPU
color, depth, normal, and object-index buffers with camera and render metadata as JSON.

<a id="task-documentation-and-local-gallery"></a>
<a id="guides-and-gallery"></a>
<a id="build-the-complete-docs-and-showcase"></a>

Build task docs and Rust API references in a new or empty directory:

```bash
bash scripts/build_docs.sh /absolute/path/to/new-site
```

The output includes [installation](docs/site/getting-started.html),
[workflows](docs/site/workflows.html), [conventions](docs/site/conventions.html),
[recovery](docs/site/recovery.html), examples, and API references. Use the
[gallery procedure](scripts/asset_tools/README.md#local-gallery-procedure) to build previews.

<a id="architecture"></a>
<a id="api-changes"></a>

## API guide

[`blr`](crates/blr) provides checked APIs. [`blr_sys`](crates/blr_sys) provides generated Blender
5.3.0 bindings. Prefer named `blr` modules. `blr::raw::{blr_sys, pyo3, bpy}` exposes Python access.
The `domain` module models operations without Python handles. The `runtime` module adapts operators.
See the [crate guide](crates/blr/README.md) and [generated binding guide](crates/blr_sys/generated/README.md).

<a id="features"></a>

The workspace uses edition 2024 and Rust 1.92. `nalgebra` is the default math backend. `glam`
0.33.12 adds conversions. The `python` feature is a compatibility marker, but Python is still
required. Re-exported dependency types follow pinned versions. See the
[compatibility policy](CHANGELOG.md#compatibility-policy) and
[migration notes](CHANGELOG.md#changed-breaking-changes).

Run `cargo doc --workspace --all-features --open` for this checkout. On crates.io, each
published version links to its API once docs.rs finishes building it.

<a id="idiomatic-api-migration"></a>

### Files and scene data

<a id="files-and-libraries"></a>The [crate guide](crates/blr/README.md#importing-and-exporting)
shows how to import and export files. For <a id="observed-glb-conversion"></a>GLB conversion, see
[asset workflows](docs/site/workflows.html). A failed export may leave a partial file. Check the
destination before retrying. Exports do not replace files atomically.

### Modeling and editing

- <a id="primitives-and-scene-recipes"></a>Build a scene with the
  [Geometry Nodes workflow](docs/site/workflows.html) and its
  [Rust example](crates/blr/examples/geometry_nodes.rs).
- <a id="curves-objects-and-transforms"></a>Use `CurveExt` for curves, `ObjectExt` for transforms,
  <a id="mesh-replacement"></a>`MeshExt` to edit meshes, and <a id="owned-mesh-reads"></a>`MeshGeometryExt`
  for snapshots. In <a id="bmesh-editing"></a>`BMeshScope`, call `to_mesh` to save edits. A failed
  write may partly change the mesh.
- <a id="nodes-and-materials"></a>Use `MaterialExt` for materials. The Rust API lists
  <a id="physics-settings"></a>settings for each physics type. Fluid tests remain quarantined.
- <a id="animation-and-observation"></a>The [camera turntable workflow](docs/site/workflows.html)
  shows how to set <a id="rotation-aware-keyframes"></a>keyframes. An error can leave earlier
  keyframes in place. The [render observation example](crates/blr/examples/render_observation.rs)
  records <a id="camera-calibration"></a>camera calibration.
- <a id="checked-object-editing"></a>The [object editing example](crates/blr/examples/object_edit.rs)
  shows how to check an object before changing it.

### Runtime and errors

<a id="runtime"></a>

The first `BlenderSession` owns the process runtime on its thread. Safe calls require owner-checked
`SessionAccess`. The runtime cannot be reset, so clean runs need a fresh process. Raw Python values
and generated handles may expire when Blender replaces a document. After `PartialMutation`, inspect
the structured error and Blender state. Failed loads can leave stale state. Do not load recursively
from a raw load handler. Resume in a fresh process unless recovery explicitly accepts the document.
The [recovery guide](docs/site/recovery.html) covers stale state and cleanup.

<a id="observability"></a>

`PartialMutation` reports completed steps, but a failed step may still have effects. Use `BlErrorKind` to match stable
error kinds and `BlError` to inspect their causes. Errors are non-exhaustive. Tracing emits structured
lifecycle and operator spans. See [error contract tests](crates/blr/tests/operator_adapter_error_contract.rs)
and [tracing contract](crates/blr/tests/tracing_contract.rs).

<a id="docker"></a>

## Docker

Run `.docker/build.bash latest` to build the source image with Blender's bundled CPython. The
[installation guide](docs/site/getting-started.html) covers the wheel image.

<a id="running-and-testing-containers"></a>

The run wrapper uses a non-root user, private network and IPC namespaces, dropped capabilities,
`no-new-privileges`, and a read-only timezone bind. Extra binds, host namespaces, devices, custom
environment, or arbitrary Docker options need fresh trusted-local confirmation. Docker daemon
access is effectively host-root access. Keep credentials and sensitive data out of untrusted
workloads. See the
[run wrapper](.docker/run.bash) and [development wrapper](.docker/dev.bash).

<a id="prepare-image-distribution-locally"></a>
<a id="prepare-an-image-bundle"></a>

Prepare image bundles for local review only. Preparation does not publish or approve redistribution.
Use a fresh image ID, an output directory outside the checkout, and reviewed source materials.
Bundles record missing materials and set `publication_ready` to false. Image config IDs and archive
hashes differ from registry manifest digests. The final command loads the image and runs its offline
doctor:

```bash
python3 scripts/image_distribution.py prepare --kind source --image IMAGE_ID --release-tag v0.2.0 --source-root "$PWD" --materials-dir /absolute/path/to/image-materials --output-dir /absolute/path/to/new-bundle
python3 scripts/image_distribution.py verify --bundle-dir /absolute/path/to/new-bundle
python3 scripts/image_distribution.py test --bundle-dir /absolute/path/to/new-bundle
```

Repeat with `--kind wheel` and its test image ID. Review each image's license and source. The
project has no public image reference.

<a id="regeneration"></a>

## Regenerate bindings and status

Consumers build committed bindings without the generator. Follow the exact-pin
[generated binding guide](crates/blr_sys/generated/README.md) to regenerate or check freshness.
the [tools guide](crates/blr_sys/tools/README.md) covers schema dumps.

<a id="status"></a>

Native tests cover Blender 5.3.0 with CPU rendering on Linux/amd64: Ubuntu 26.10 source image with
bundled CPython 3.13.13, and Debian 13 official wheel with CPython 3.13.18. The live suite excludes
[`physics_fluid`](scripts/quarantine/README.md). DAE and X3D types remain compatibility variants,
but their operators are unavailable and calls return unsupported errors.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE).

## Contributing

Unless you state otherwise, contributions submitted for inclusion are dual-licensed under these
terms, as described by the Apache-2.0 license.
