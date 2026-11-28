# blr

Rust interface to Blender's Python API, targeting Blender 5.3.0.

Try the [browser demo](https://andrejorsula.github.io/blr/).

## Usage

```toml
[dependencies]
blr = "0.2.0"
```

Set `PYO3_PYTHON` to a CPython 3.10+ interpreter compatible with Blender 5.3.0's `bpy` before
building.

```rust,no_run
use blr::prelude::*;

fn main() -> BlResult<()> {
    let session = BlenderSession::initialize()?;
    let project = BlendProject::empty(&session)?;
    session.with_python(|access| {
        Object::try_new_mesh_primitive(
            access,
            MeshPrimitive::Cube { size: 1.0, calc_uvs: true },
            PrimitivePlacement::default(),
        )?;
        Ok(())
    })?;
    project.save("scene.blend")?;
    Ok(())
}
```

## Examples

```bash
cargo run --locked -p blr --example hello_blender
cargo run --locked -p blr --example doctor
```

See [`crates/blr/examples`](crates/blr/examples) for more.

## Documentation

- [Crate guide](crates/blr/README.md)
- Guides and API reference: `bash scripts/build_docs.sh /path/to/new/site`
- [Browser demo](web/README.md)
- [Changelog](CHANGELOG.md)

## Docker

[`.docker/build.bash`](.docker/build.bash) builds a local image with the pinned Blender runtime.
Docker daemon access grants broad host privileges.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE).
