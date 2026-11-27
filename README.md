# blr

`blr` provides a Rust interface to Blender's Python API. The native library targets Blender 5.3.0.
The separate [experimental browser demo](https://andrejorsula.github.io/blr/) currently runs
Blender 5.2.2.

`blr` 0.2.0 and `blr_sys` 0.1.0 remain unpublished. `blr` 0.2.0 breaks source compatibility with
published 0.1.0. See the [migration notes](CHANGELOG.md#changed-breaking-changes).

## Using blr

### First cube

Run in a configured Blender/Python environment:

```bash
cargo run --locked -p blr --example hello_blender
```

It creates one cube and prints `Created one cube in Blender.`. See the
[runnable source](crates/blr/examples/hello_blender.rs).

### Requirements and installation

`blr` requires CPython 3.10 or newer. The selected CPython ABI must match Blender 5.3.0's `bpy`.
Install Blender separately and set `PYO3_PYTHON` to that interpreter before building. Launch-time
changes have no effect.

Until 0.2.0 ships, use a path dependency:

```toml
[dependencies]
blr = { path = "../blr/crates/blr" }
```

See the [installation guide](docs/site/getting-started.html) for runtime setup and build/run
commands. For the source image, see [Docker](#docker).

### Features

See [Architecture](#architecture) for the `python` feature.

### Runtime diagnosis

```bash
cargo run --locked -p blr --example doctor
```

It reports compiler, target, embedded Python, Blender version and activation status. Use exit code 0
for a passed inspection, 1 for runtime or diagnostic failure, and 2 for invalid arguments. `--help`
skips Python initialization. Run each diagnosis in a fresh process because activation claims the
process runtime.

If Rust cannot start, select the matching Blender Python and check its library configuration.

```bash
export PYO3_PYTHON=/absolute/path/to/python
"$PYO3_PYTHON" -c 'import sysconfig, bpy; print(sysconfig.get_config_var("LIBDIR"), bpy.app.version)'
CARGO_TARGET_DIR=/absolute/path/to/new-target cargo run --locked -p blr --example doctor
```

On Linux, `LIBRARY_PATH` controls linking and `LD_LIBRARY_PATH` controls loading. See the
[recovery guide](docs/site/recovery.html) when Python imports work but the executable fails.

<a id="browser-execution-feasibility"></a>

### Browser playground

The playground runs Blender 5.2.2 with Rust/Python examples, bounded Rust recipes, GLB preview and a
Workbench editor when WebGPU is available. It lacks the full native API, EEVEE/Cycles rendering and
general `.blend` round trips.

Rust recipes support six primitive kinds, transforms, display colors and up to 64 objects. Python
runs trusted code and can leave scene changes after a failed run. See the
[browser guide](web/README.md#what-runs-in-the-browser) for drafts, cancellation and recovery.

### Examples and outputs

<a id="procedural-asset"></a> **Procedural asset.** The
[example](crates/blr/examples/procedural_asset.rs) writes a textured prism, `.blend`, GLB, CPU
preview and manifest to a new directory. Its seed fixes recipe choices. Output bytes and pixels may
vary across platforms. A failure may leave partial output. See the [Geometry Nodes](crates/blr/examples/geometry_nodes.rs)
and [camera turntable](crates/blr/examples/camera_turntable.rs) examples. `--help` lists options.

<a id="render-observation"></a> **Render observation.** The
[example](crates/blr/examples/render_observation.rs) writes owned 64×48 CPU color, depth, normal
and object-index buffers plus camera/render metadata to JSON. See [camera calibration](#camera-calibration).

<a id="task-documentation-and-local-gallery"></a>

### Guides and gallery

Build task docs and Rust API references in a new or empty directory:

```bash
bash scripts/build_docs.sh /absolute/path/to/new-site
```

Includes [installation](docs/site/getting-started.html), [workflows](docs/site/workflows.html),
[conventions](docs/site/conventions.html), [recovery](docs/site/recovery.html), examples and API
references. Follow the [gallery procedure](scripts/asset_tools/README.md#local-gallery-procedure) for previews.

## Architecture

[`blr`](crates/blr) provides the checked API. [`blr_sys`](crates/blr_sys) contains generated Blender
5.3.0 bindings. Prefer named `blr` modules. `blr::raw::{blr_sys, pyo3, bpy}` exposes Python access.
`domain` models operations without Python handles. `runtime` supplies the operator adapter. See
[direct API tests](crates/blr/tests/direct_api.rs) and the [generator guide](crates/blr_sys/generated/README.md).

Edition 2024, Rust 1.92. `nalgebra` is the default math backend. `glam` 0.33.12 adds conversions.
The `python` feature marks compatibility, and the runtime still requires Python. Re-exported
dependency types follow pinned versions ([compatibility policy](CHANGELOG.md#compatibility-policy)).

<a id="idiomatic-api-migration"></a>

## API changes

### Files and scene data

<a id="files-and-libraries"></a> **Files and libraries.**

Importer and exporter settings are borrowed, reusable and inspectable. `operator_request` validates
them into an owned request without dispatch. `BlendProject::save` adds `.blend` when absent, accepts
case variants and rejects other extensions. Path checks validate shape. `OperatorArguments` preserves key order and
uses the latest replacement value. It supports owned and borrowed iteration, `Extend` and
`FromIterator`. `BlendImporter` and `BlendExporter` implement `Clone` and `Debug`. Append/link names
borrow string-like slices. `OperatorValue` accepts `i64`, `u64` and `f64` without narrowing. See the
[crate guide](crates/blr/README.md#importing-and-exporting) and
[library tests](crates/blr/tests/library.rs) for project save/load and reusable names.

<a id="primitives-and-scene-recipes"></a> **Primitives and scene recipes.**

Create primitives with `MeshPrimitive` and `PrimitivePlacement`. `PrimitiveFill` sets circle,
cylinder and cone fills. `TorusRadii` sets torus sizes. `SceneRecipe` stores validated `MeshRecipe`
values without Blender handles, preserves insertion order and instantiates through checked access.
It supports all ten primitive kinds. Torus placement requires unit scale. Recipes create fresh
objects, set scale after creation and set display color without a material. `try_extend` restores
the original recipe and stops at the first invalid item. Owned and borrowed iterators preserve
order. Direct adders use `PrimitiveUvs`. Poly and Bézier adders use `SplineCycle`. See
[recipe tests](crates/blr/tests/scene_recipe.rs) for validation and instantiation.

### Modeling and editing

<a id="curves-objects-and-transforms"></a> **Curves, objects and transforms.**

`NurbsOptions` defaults to order 4, non-cyclic, without endpoints. Weighted splines use
`add_nurbs_spline_with_weights`. Parenting selects `KeepWorld` or `Inherit`. Checked extensions edit
shape keys, view-layer membership and the scene camera. `ObjectExt::try_from_name` and `SceneExt::try_world` return
`None` when absent and preserve access errors. See
[curve](crates/blr/tests/curve.rs), [object](crates/blr/tests/object_facade.rs) and
[workflow](docs/site/workflows.html).

Parenting, shape-key source and spline-cycle choices use explicit enums.

<a id="nodes-and-materials"></a> **Nodes and materials.**

Use `input_at_as` or `set_input_at` to address repeated socket names by index. Typed node/socket
operations need generated traits. Repeat and closure zones support geometry, shader and base tree
handles. Simulation zones support geometry and base handles. Material colors validate scene-linear
RGBA and are checked by readback. Failed or mismatched writes attempt exact restoration.
`set_base_color_image` borrows an image, connects the first Principled BSDF and leaves an occupied
Base Color unchanged. `ImageExt::pack_into_blend` packs image data for a later project save. See the
[Geometry Nodes example](crates/blr/examples/geometry_nodes.rs) and [shader](crates/blr/tests/shader.rs),
[image](crates/blr/tests/image.rs) and [node workflow](crates/blr/tests/nodes_workflow.rs) tests.

<a id="physics-settings"></a> **Physics settings.**

Physics specs separate an option's enabled state from its configured value. Enabling a force-field
distance limit preserves its value. Mutations validate finite Blender-float values and signed 32-bit
integers. Blender applies property-specific ranges. Fluid remains quarantined. See
[force-field tests](crates/blr/tests/physics_force_field.rs).

<a id="bmesh-editing"></a> **BMesh editing.**

`BMesh::with` consumes the handle and lends `BMeshScope` only during its callback. It checks for
non-finite coordinates and Blender float overflow. It does not save changes automatically. Call
`to_mesh` explicitly. Writes invalidate evaluated-mesh reservations and may partially mutate on
failure. See [BMesh tests](crates/blr/tests/bmesh.rs).

<a id="mesh-replacement"></a> **Mesh replacement.**

`MeshExt::set_geometry` replaces geometry on the existing mesh from borrowed vertex, edge and face
slices and returns `Result<()>`. A failure after writes begin reports partial mutation. Blender
does not guarantee rollback. `from_data` retains owned inputs and returns a clone of the receiver. See
[mesh tests](crates/blr/tests/mesh.rs).

<a id="owned-mesh-reads"></a> **Owned mesh reads.**

`MeshGeometryExt::snapshot` copies local geometry. `ObjectExt::mesh_snapshot` selects original or
evaluated geometry and local or world coordinates. Snapshots outlive the Python callback. Evaluated
reads sync before borrowing temporary meshes. Original reads reject Edit Mode. Snapshots preserve
topology order. World snapshots transform positions and requested normals. Typed attribute reads
report storage and domain, and reject unsupported representations. See
[snapshot tests](crates/blr/tests/mesh_snapshots.rs) and
[attribute-read tests](crates/blr/tests/mesh_attribute_reads.rs).

### Animation and observation

<a id="rotation-aware-keyframes"></a> **Rotation-aware keyframes.**

`keyframe_transform_for_rotation_mode` inserts properties for the active rotation mode. It leaves
rotation mode and interpolation unchanged. A supplied frame marks the insertion destination. Scene
evaluation remains a separate operation. Results report the active mode and each channel's insertion
outcome. Dispatch is sequential, so earlier keys may remain after a later insertion fails. See the
[turntable example](crates/blr/examples/camera_turntable.rs) and
[rotation-keyframe tests](crates/blr/tests/rotation_keyframes.rs) for quaternion animation.

<a id="camera-calibration"></a> **Camera calibration.**

`CameraCalibration::from_object` owns evaluated parameters and projection matrices. Projection
accounts for render percentage, aspect ratios, sensor fit, lens shift and camera type. Perspective
and orthographic models work. Panoramic models and render borders are rejected. CPU observations
use top-left pixel centers, scene-linear color, camera-axis depth and world normals. See
[calibration tests](crates/blr/tests/camera_calibration.rs) and the
[render observation example](crates/blr/examples/render_observation.rs).

<a id="observed-glb-conversion"></a> **Observed GLB conversion.**

GLB conversion reports observed objects, transforms and unsupported options. It uses scene
`scale_length`. glTF import converts meters using its inverse. Import reports identify new objects
without reusable RNA handles. Export candidates are separate from observed output. Imports check
source identity before and after opening. Exports reject existing destinations and may leave partial
output. They offer no atomic-write guarantee. Successful conversion gives no guarantee of fidelity
or safe retry. See
[observation](crates/blr/tests/glb_observations.rs)
and [animation](crates/blr/tests/glb_animation.rs) for conversion and animation behavior.

### Runtime and errors

<a id="checked-object-editing"></a> **Checked object editing.**

`inventory_objects` returns bounded snapshots. Unique-name selection reports missing or ambiguous
matches. `set_object_transform` checks the current transform, applies an absolute target and reads
it back. Opaque selectors bind document and object identity and become stale after document
replacement. Inspect current state before retrying a failed dispatched transform. See the
[object_edit example](crates/blr/examples/object_edit.rs) and
[workflow tests](crates/blr/tests/object_edit_workflow.rs).

<a id="runtime"></a> **Runtime.**

The first `BlenderSession` owns the process runtime on its thread. Later sessions share it there.
Other threads cannot initialize it. It cannot be reset, so clean runs need a fresh process. Safe
calls require owner-checked `SessionAccess`. Raw Python values and generated handles may expire when
Blender replaces a document.

After `PartialMutation`, inspect the structured error and Blender state. Failed loads can leave stale
state. Do not load recursively from a raw load handler. Resume in a fresh process unless recovery
explicitly accepts the document. The [recovery guide](docs/site/recovery.html) covers stale state and
cleanup. Panic safety does not rely on panic cleanup.

<a id="observability"></a> **Observability.**

Errors are non-exhaustive. Match stable kinds and inspect structured causes.
`PartialMutation` reports completed steps, but a failed step may still have effects. Tracing emits
structured lifecycle and operator spans. See [error contract tests](crates/blr/tests/operator_adapter_error_contract.rs)
and [tracing contract](crates/blr/tests/tracing_contract.rs).

### Example

This doctest initializes Blender, creates a cube and saves a project. See the
[hello_blender example](crates/blr/examples/hello_blender.rs).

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

## Docker

Run `.docker/build.bash latest` to build the source image with Blender’s bundled CPython. The
[installation guide](docs/site/getting-started.html) shows how to build and run the wheel image
under your user ID.

### Running and testing containers

The run wrapper defaults to a non-root user, private network and IPC namespaces, dropped
capabilities, `no-new-privileges` and a read-only timezone bind. Extra binds, host namespaces,
devices, custom environment and arbitrary Docker options need fresh trusted-local confirmation.
Docker daemon access is effectively host-root access. Keep credentials and sensitive data out of
untrusted workloads. See the [run wrapper](.docker/run.bash) and
[development wrapper](.docker/dev.bash).

<a id="prepare-image-distribution-locally"></a>

### Prepare an image bundle

Prepare bundles for local review only. Preparation does not publish or approve redistribution. Use
a fresh image ID from a successful test build, an output directory outside the checkout, and reviewed
source materials when available. Bundles record missing source or notices and set
`publication_ready` to false. Image config IDs and archive hashes differ from registry manifest digests.

The last command loads the image and runs its offline doctor.

```bash
python3 scripts/image_distribution.py prepare --kind source --image IMAGE_ID --release-tag v0.2.0 --source-root "$PWD" --materials-dir /absolute/path/to/image-materials --output-dir /absolute/path/to/new-bundle
python3 scripts/image_distribution.py verify --bundle-dir /absolute/path/to/new-bundle
python3 scripts/image_distribution.py smoke --bundle-dir /absolute/path/to/new-bundle
```

Repeat with `--kind wheel` and its test image ID. Review each image's license and source. If approved,
use its verified registry manifest digest. The project has no public image reference.

### Build the complete docs and showcase

The gallery creates four variants.

## Regeneration

Consumers build committed bindings without the generator. Follow the exact-pin
[generated binding guide](crates/blr_sys/generated/README.md) to regenerate or check freshness. The
[tools guide](crates/blr_sys/tools/README.md) covers schema dumps. Compile checks verify generated
binding types. The freshness check regenerates files and compares them with committed output.

## Status

Native tests cover Blender 5.3.0 with CPU rendering on Linux/amd64. The Ubuntu 26.10 source image
uses bundled CPython 3.13.13. The Debian 13 image uses the official wheel with CPython 3.13.18.
The live suite excludes [`physics_fluid`](scripts/quarantine/README.md).

DAE and X3D remain compatibility variants but return unsupported errors because Blender removed
their operators.

## License

This project is dual-licensed to be compatible with the Rust project, under either the [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE) licenses.

## Contributing

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
