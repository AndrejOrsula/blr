# blr

<p align="left">
  <a href="https://crates.io/crates/blr">                                     <img alt="crates.io"  src="https://img.shields.io/crates/v/blr.svg"></a>
  <a href="https://docs.rs/blr">                                              <img alt="docs.rs"    src="https://docs.rs/blr/badge.svg"></a>
  <a href="https://github.com/AndrejOrsula/blr/actions/workflows/rust.yml">   <img alt="Rust"       src="https://github.com/AndrejOrsula/blr/actions/workflows/rust.yml/badge.svg"></a>
  <a href="https://github.com/AndrejOrsula/blr/actions/workflows/docker.yml"> <img alt="Docker"     src="https://github.com/AndrejOrsula/blr/actions/workflows/docker.yml/badge.svg"></a>
  <a href="https://deps.rs/repo/github/AndrejOrsula/blr">                     <img alt="deps.rs"    src="https://deps.rs/repo/github/AndrejOrsula/blr/status.svg"></a>
  <a href="https://codecov.io/gh/AndrejOrsula/blr">                           <img alt="codecov.io" src="https://codecov.io/gh/AndrejOrsula/blr/branch/main/graph/badge.svg"></a>
</p>

Rust interface for the Python API of [Blender](https://www.blender.org), facilitated via [PyO3](https://pyo3.rs). The type layer is **generated** from Blender's own RNA schema with [`pyo3_bindgen`](https://github.com/AndrejOrsula/pyo3_bindgen), then wrapped in a hand-written idiomatic API. The bindings target **Blender 5.2 LTS**.

## Architecture

`blr` is a two-crate workspace:

- **[`blr_sys`](crates/blr_sys)** — the raw, generated binding layer. `pyo3_bindgen` emits it from the pinned RNA schema (`crates/blr_sys/schema/rna_5_2.json`), producing 1865 newtypes that mirror `bpy.types` with a trait-based inheritance hierarchy (`ObjectMethods: IDMethods: …`), checked up/downcasts, typed collections (`PyCollection<T>`), enums (including flag-sets), fixed-size vectors/matrices (`[f64; N]` / `[[f64; N]; M]`), and operators. It is generated, never hand-edited, and drift-checked against the schema.
- **[`blr`](crates/blr)** — the hand-written idiomatic layer on top: a [`BlendProject`](crates/blr/src/project.rs) workflow facade, ergonomic extension traits over the generated newtypes (`ObjectExt`, `MeshExt`, `ViewLayerExt`, primitive constructors), a typed math layer, the dynamic `bpy.context` member manifest, and file export/import.

This mirrors the `gymnasium_sys` / `gymnasium` split of the sibling [`gymnasium_rs`](https://github.com/AndrejOrsula/gymnasium_rs) project.

## Instructions

### <a href="#-rust"><img src="https://rustacean.net/assets/rustacean-flat-noshadow.svg" width="16" height="16"></a> Rust

Add `blr` as a Rust dependency to your [`Cargo.toml`](https://doc.rust-lang.org/cargo/reference/manifest.html) manifest.

```toml
[dependencies]
blr = { version = "0.2" }
```

#### Features

- **`glam`** *(optional)* — adds [`glam`](https://docs.rs/glam) conversions to the math layer. [`nalgebra`](https://docs.rs/nalgebra) is the always-on default backend.

#### Runtime

`blr` calls into a live `bpy` at runtime, so a Blender 5.2 Python environment must be importable. No PyPI [`bpy`](https://pypi.org/project/bpy) wheel is published for Blender 5.2, so the `bpy` module is **built from source** against Blender's bundled CPython. The [`Dockerfile`](Dockerfile) does exactly this — a multi-stage build compiles the `bpy` module (reusing the [`crates/blr_sys/tools/Dockerfile.blr`](crates/blr_sys/tools/Dockerfile.blr) gcc-14 toolchain), then runs the suite against it; see the [Docker](#-docker) workflow below for the reproducible setup.

Because pyo3 is built **without** `auto-initialize` (Blender ships a static-only libpython), callers must start the embedded interpreter explicitly with `Python::initialize()` before the first `Python::attach`.

#### Example

Callers may write `use blr::pyo3;` (or `blr::pyo3::prelude::*`) instead of declaring a direct `pyo3` dependency, inheriting the pinned version and the abi3/no-auto-initialize contract automatically.

```rust
use blr::export::GltfExporter;
use blr::prelude::*;
use blr::types::Object;
use blr::blr_sys::bpy::types::Light_type;
use pyo3::prelude::*;

fn main() -> BlResult<()> {
    // Blender's CPython is static-only, so start the embedded interpreter explicitly
    // (pyo3 is built without `auto-initialize`).
    Python::initialize();
    Python::attach(|py| {
        // Start from an empty scene; add a cube and a light.
        let project = BlendProject::empty(py)?;
        let cube = Object::new_mesh_primitive_cube(py, 1.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
        let _light = Object::new_light(py, Light_type::Point, [0.0, 0.0, 5.0], [0.0; 3])?;

        // Transform through the typed math layer.
        cube.translate(py, [1.0, 2.0, 3.0])?;
        cube.rotate_euler(py, [0.0, 0.0, std::f64::consts::FRAC_PI_4])?;

        // Query the active object from the dynamic context.
        let _active: Option<Object> = bpy::context_manifest::active_object(py)?;

        // Export to glTF and save the project.
        project.export(py, GltfExporter::default(), "scene.glb")?;
        project.save(py, "scene.blend")?;
        Ok(())
    })
}
```

<details>
<summary><h3><a href="#-docker"><img src="https://www.svgrepo.com/show/448221/docker.svg" width="16" height="16"></a> Docker</h3></summary>

> To install [Docker](https://docs.docker.com/get-docker) on your system, you can run [`.docker/host/install_docker.bash`](.docker/host/install_docker.bash) to configure Docker with NVIDIA GPU support.
>
> ```bash
> .docker/host/install_docker.bash
> ```

#### Build Image

To build a new Docker image from [`Dockerfile`](Dockerfile), you can run [`.docker/build.bash`](.docker/build.bash) as shown below.

```bash
.docker/build.bash ${TAG:-latest} ${BUILD_ARGS}
```

#### Run Container

To run the Docker container, you can use [`.docker/run.bash`](.docker/run.bash) as shown below.

```bash
.docker/run.bash ${TAG:-latest} ${CMD}
```

#### Run Dev Container

To run the Docker container in a development mode (source code mounted as a volume), you can use [`.docker/dev.bash`](.docker/dev.bash) as shown below.

```bash
.docker/dev.bash ${TAG:-latest} ${CMD}
```

As an alternative, users familiar with [Dev Containers](https://code.visualstudio.com/docs/devcontainers/containers) can modify the included [`.devcontainer/devcontainer.json`](.devcontainer/devcontainer.json) to their needs. For convenience, [`.devcontainer/open.bash`](.devcontainer/open.bash) script is available to open this repository as a Dev Container in VS Code.

```bash
.devcontainer/open.bash
```

#### Join Container

To join a running Docker container from another terminal, you can use [`.docker/join.bash`](.docker/join.bash) as shown below.

```bash
.docker/join.bash ${CMD:-bash}
```

</details>

### Regenerating `blr_sys`

The generated bindings are checked in. To regenerate them from the pinned schema (requires a sibling [`pyo3_bindgen`](https://github.com/AndrejOrsula/pyo3_bindgen) checkout):

```bash
cargo run -p blr_sys --example generate            # regenerate generated/blr.rs
cargo run -p blr_sys --example generate -- --check # verify the committed output is fresh
```

The `BLR_CHECK_GENERATED=1` drift gate enforces the same check from `cargo test`.

## Status

This project is in early development: the API is not yet stable and coverage of the idiomatic hand layer is growing. The generated `blr_sys` type layer covers the full Blender 5.2 RNA surface and has been validated against a live `bpy` 5.2 runtime; some long-tail conveniences in the hand layer are still stubbed (marked `TODO(port)`).

## License

This project is dual-licensed to be compatible with the Rust project, under either the [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE) licenses.

## Contributing

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
