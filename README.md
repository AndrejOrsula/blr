# blr

<p align="center">
  <img src="docs/banner.svg" width="960" alt="Animated overview: a Rust program uses blr to add 24 cube steps whose colors fade from blue to orange. Running it builds a spiral staircase step by step in a Blender viewport and saves staircase.blend.">
</p>

Rust interface to Blender's Python API, targeting Blender 5.3.0.

## Usage

```toml
[dependencies]
blr = "0.2"
```

Set `PYO3_PYTHON` to a CPython 3.10+ interpreter compatible with Blender 5.3.0's `bpy` before
building.

Build a spiral staircase and save it as a `.blend` file:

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

## Examples

```bash
cargo run --locked -p blr --example hello_blender
cargo run --locked -p blr --example doctor
```

See [`crates/blr/examples`](crates/blr/examples) for more.

## Documentation

- [Crate guide](crates/blr/README.md)
- [API reference](https://docs.rs/blr)
- [Browser playground (experimental)](web/README.md)
- [Changelog](CHANGELOG.md)
