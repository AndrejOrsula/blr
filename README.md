# blr

`blr` provides a Rust interface to Blender's Python API. The native library targets Blender 5.3.0.
The separate [experimental browser demo](https://andrejorsula.github.io/blr/) currently runs
Blender 5.2.2.

`blr` 0.2.0 and `blr_sys` 0.1.0 remain unpublished. `blr` 0.2.0 breaks source compatibility with
public 0.1.0. [CHANGELOG.md](CHANGELOG.md) records changes.

## Using blr

### First cube

Run in a configured Blender/Python environment:

```bash
cargo run --locked -p blr --example hello_blender
```

It creates one cube and prints `Created one cube in Blender.`. See the
[runnable source](crates/blr/examples/hello_blender.rs).

### Requirements and installation

`blr` needs Blender 5.3.0's importable `bpy` and its matching CPython ABI. The runtime accepts
CPython 3.10 and newer, but you must select the version matching that `bpy`. The crate does not
install Blender or select Python. Set `PYO3_PYTHON` at build time. Changing it at launch has no
effect.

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

It reports compiler and target identity, embedded Python details, Blender version and activation
status. Exit 0 means inspection passed, 1 means runtime or diagnostic failure, and 2 means invalid
arguments. `--help` skips Python initialization. Normal activation claims the process-lifetime
owner, so run each diagnosis in a fresh process.

If Rust cannot start, select the matching Blender Python and check its library configuration.

```bash
export PYO3_PYTHON=/absolute/path/to/python
"$PYO3_PYTHON" -c 'import sysconfig, bpy; print(sysconfig.get_config_var("LIBDIR"), bpy.app.version)'
CARGO_TARGET_DIR=/absolute/path/to/new-target cargo run --locked -p blr --example doctor
```

On Linux, `LIBRARY_PATH` controls linking and `LD_LIBRARY_PATH` controls loading. See the
[recovery guide](docs/site/recovery.html) when Python imports work but the executable fails.

### Browser execution feasibility

The deployed playground runs Blender 5.2.2. It offers editable Rust and Python examples, bounded
Rust scene recipes, a GLB preview, and a Blender Workbench editor when WebGPU is available. It lacks
the full native API, EEVEE and Cycles rendering, and general `.blend` round trips.

Rust recipes support six primitive kinds, transforms, display colors and up to 64 objects. Python
runs trusted code and can leave scene changes after a failed run.

### Examples and outputs

<a id="procedural-asset"></a> **Procedural asset.** The
[example](crates/blr/examples/procedural_asset.rs) writes a textured prism, `.blend`, GLB, CPU
preview and manifest into a new directory. Its seed fixes recipe choices, not cross-platform bytes
or pixels. Failures can leave partial output. The
[Geometry Nodes](crates/blr/examples/geometry_nodes.rs) and
[camera turntable](crates/blr/examples/camera_turntable.rs) cover evaluated geometry and animation.
`--help` lists their options.

<a id="render-observation"></a> **Render observation.** The
[example](crates/blr/examples/render_observation.rs) writes owned 64×48 CPU color, depth, normal
and object-index buffers with camera/render metadata to JSON. See [camera calibration](#camera-calibration).

### Task documentation and local gallery

Build task docs and Rust API references in a new or empty directory:

```bash
bash scripts/build_docs.sh /absolute/path/to/new-site
```

Includes [installation](docs/site/getting-started.html), [workflows](docs/site/workflows.html),
[conventions](docs/site/conventions.html), [recovery](docs/site/recovery.html), examples and API
references. Follow the [gallery procedure](scripts/asset_tools/README.md#local-gallery-procedure) for previews.

## Architecture

The workspace has two crates: [`blr`](crates/blr) provides the checked API, and
[`blr_sys`](crates/blr_sys) contains generated Blender 5.3.0 RNA bindings. Use named modules such as
`blr::project`, `blr::types`, `blr::import` and `blr::export`. The prelude and root re-exports are
conveniences. `blr::raw::{blr_sys, pyo3, bpy}` exposes lower-level access. `domain` describes
validated operations without Python handles. `runtime` provides the production operator adapter.
See [direct API tests](crates/blr/tests/direct_api.rs) for raw-tier use and the
[generator guide](crates/blr_sys/generated/README.md) to review or refresh bindings.

The workspace uses edition 2024 and Rust 1.92. `nalgebra` is the default math backend. `glam` adds
conversions for 0.33.12. `python` is a compatibility marker and does not remove the runtime
requirement. Re-exported dependency types use `blr`'s pinned versions, so incompatible updates may
break callers ([compatibility policy](CHANGELOG.md#compatibility-policy)).

## Idiomatic API migration

These sections link to examples and focused tests.

### Files and scene data

<a id="files-and-libraries"></a> **Files and libraries.**

Importer and exporter configurations are borrowed, reusable and inspectable.
`BlendProject::save` adds `.blend` when absent, accepts case variants and rejects other extensions.
See the [crate guide](crates/blr/README.md#importing-and-exporting) and
[library tests](crates/blr/tests/library.rs).

<a id="primitives-and-scene-recipes"></a> **Primitives and scene recipes.**

Create primitives with `MeshPrimitive` and `PrimitivePlacement`. `PrimitiveFill` sets circle,
cylinder and cone fills. `TorusRadii` sets torus sizes. `SceneRecipe` stores validated
`MeshRecipe` values without Blender handles and instantiates them through checked session access.
See the [recipe tests](crates/blr/tests/scene_recipe.rs).

### Modeling and editing

<a id="curves-objects-and-transforms"></a> **Curves, objects and transforms.**

`NurbsOptions` defaults to Blender's order-4, non-cyclic spline without endpoints. Weighted splines
use `add_nurbs_spline_with_weights`. Parenting selects `KeepWorld` or `Inherit`. Checked extensions
edit shape keys, view-layer membership and the scene camera. See
[curve](crates/blr/tests/curve.rs), [object](crates/blr/tests/object_facade.rs) and
[workflow](docs/site/workflows.html).

<a id="nodes-and-materials"></a> **Nodes and materials.**

Use typed node lookup or `set_input_at` when socket names repeat. Material colors use validated
scene-linear RGBA. `set_base_color_image` connects the first Principled BSDF.
`ImageExt::pack_into_blend` embeds image data. See [shader](crates/blr/tests/shader.rs),
[image](crates/blr/tests/image.rs) and [node workflow](crates/blr/tests/nodes_workflow.rs) tests.

<a id="physics-settings"></a> **Physics settings.**

Physics specs separate enabled state from configured value. Enabling a force-field distance limit
preserves its distance. See [force-field tests](crates/blr/tests/physics_force_field.rs).

<a id="bmesh-editing"></a> **BMesh editing.**

`BMesh::with` consumes the handle and lends `BMeshScope` to its callback. It checks coordinates for
non-finite values and Blender float overflow. See [BMesh tests](crates/blr/tests/bmesh.rs).

<a id="mesh-replacement"></a> **Mesh replacement.**

`MeshExt::set_geometry` borrows vertex, edge and face slices. Failures after writes begin report
partial mutation. Blender does not promise rollback. See [mesh tests](crates/blr/tests/mesh.rs).

<a id="owned-mesh-reads"></a> **Owned mesh reads.**

`MeshGeometryExt::snapshot` copies local geometry. `ObjectExt::mesh_snapshot` selects original or
evaluated geometry and local or world coordinates. Owned snapshots outlive the Python callback.
See [snapshot tests](crates/blr/tests/mesh_snapshots.rs) and
[attribute-read tests](crates/blr/tests/mesh_attribute_reads.rs).

### Animation and observation

<a id="rotation-aware-keyframes"></a> **Rotation-aware keyframes.**

`keyframe_transform_for_rotation_mode` selects properties for the active rotation mode.
[Rotation-keyframe tests](crates/blr/tests/rotation_keyframes.rs) cover quaternion animation.

<a id="camera-calibration"></a> **Camera calibration.**

`CameraCalibration::from_object` owns evaluated parameters and projection matrices. Projection
uses render percentage, aspect ratios, sensor fit, lens shift and camera type. See
[calibration tests](crates/blr/tests/camera_calibration.rs).

<a id="observed-glb-conversion"></a> **Observed GLB conversion.**

GLB conversion reports observed objects, transforms and unsupported options. It uses scene
`scale_length`. glTF import applies its inverse to meters. See [observation](crates/blr/tests/glb_observations.rs)
and [animation](crates/blr/tests/glb_animation.rs) tests.

### Runtime and errors

<a id="checked-object-editing"></a> **Checked object editing.**

`inventory_objects` returns owned snapshots. Unique-name selection reports missing or ambiguous
matches. `set_object_transform` checks the current transform before applying and reading back an
absolute target. See the [object_edit example](crates/blr/examples/object_edit.rs) and
[tests](crates/blr/tests/object_edit_workflow.rs).

<a id="runtime"></a> **Runtime.**

The first `BlenderSession` owns the process runtime on its thread. Later sessions share it there, and
other threads cannot initialize it. It cannot be reset, so clean runs need a fresh process. Safe
calls require owner-checked `SessionAccess`. Raw Python values and generated handles may expire when
Blender replaces a document.

After `PartialMutation`, inspect the structured error and Blender state. Failed loads can leave stale
state. Do not load recursively from a raw load handler. Resume in a fresh process unless recovery
explicitly accepts the document. The [recovery guide](docs/site/recovery.html) covers stale state and
cleanup. Panic safety does not rely on panic cleanup.

<a id="observability"></a> **Observability.**

Errors are non-exhaustive. Match stable kinds and inspect structured causes, not display strings.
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

Build either Linux/amd64 image locally. The source image uses Blender’s bundled CPython. The wheel
image uses Blender 5.3.0's official wheel and shared CPython. See the [installation
guide](docs/site/getting-started.html) to build and run it under your user ID.

### Running and testing containers

The run wrapper defaults to a non-root user, private network and IPC namespaces, dropped
capabilities, `no-new-privileges` and a read-only timezone bind. Extra binds, host namespaces,
devices, custom environment and arbitrary Docker options need fresh trusted-local confirmation.
Docker daemon access is effectively host-root access. Keep credentials and sensitive data out of
untrusted workloads. See the [run wrapper](.docker/run.bash) and
[development wrapper](.docker/dev.bash).

### Prepare image distribution locally

Prepare bundles for local review only. This does not publish, log in or approve redistribution. Use
a fresh image ID from a successful test build, a new output directory outside the checkout, and reviewed
supplemental source materials where available. Bundles record missing source and notice coverage and
set `publication_ready` to false. Image config IDs and archive hashes are not registry manifest digests.

```bash
python3 scripts/image_distribution.py prepare --kind source --image IMAGE_ID --release-tag v0.2.0 --source-root "$PWD" --materials-dir /absolute/path/to/image-materials --output-dir /absolute/path/to/new-bundle
python3 scripts/image_distribution.py verify --bundle-dir /absolute/path/to/new-bundle
python3 scripts/image_distribution.py smoke --bundle-dir /absolute/path/to/new-bundle
```

Repeat with `--kind wheel` and its test image ID. Review each image's license and source separately.
No public image reference exists. If approved, use its verified registry manifest digest, not a
local image ID or archive hash.

### Build the complete docs and showcase

The gallery creates four variants.

## Regeneration

Consumers build committed bindings without the generator. Follow the exact-pin
[generated binding guide](crates/blr_sys/generated/README.md) to regenerate or check freshness. Its
tools guide covers schema dumps. Host tests do not prove generated freshness.

## Status

Qualification covers Linux/amd64, source-built and official-wheel Blender 5.3.0, and CPU rendering.
It does not establish support for other platforms or render backends. `physics_fluid` remains
quarantined.

DAE and X3D remain compatibility variants but return unsupported errors because Blender removed
their operators.

## License

This project is dual-licensed to be compatible with the Rust project, under either the [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE) licenses.

## Contributing

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
