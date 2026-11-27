//! Non-finite shader requests fail before looking up Blender's node tree.

use blr::error::BlError;
use blr::result::BlResult;
use blr::runtime::BlenderSession;
use blr::types::{Material, MaterialExt, World, WorldExt};
use pyo3::intern;
use pyo3::prelude::{PyModule, Python};
use pyo3::types::PyAnyMethods;

#[test]
fn nonfinite_shader_requests_do_not_lookup_fake_bpy_node_tree() -> BlResult<()> {
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let modules = py
            .import(intern!(py, "sys"))?
            .getattr(intern!(py, "modules"))?;
        let fake = PyModule::from_code(
            py,
            c"import sys, types
counter = {'lookup': 0}
class GuardedMaterial:
    @property
    def node_tree(self):
        counter['lookup'] += 1
        raise RuntimeError('unexpected material node-tree lookup')
class GuardedWorld:
    @property
    def node_tree(self):
        counter['lookup'] += 1
        raise RuntimeError('unexpected world node-tree lookup')
fake_bpy = types.ModuleType('bpy')
fake_bpy.app = types.SimpleNamespace(version=(5, 3, 0), handlers=types.SimpleNamespace())
fake_bpy.app.handlers.load_pre = []
fake_bpy.app.handlers.load_post = []
fake_bpy.app.handlers.load_post_fail = []
def persistent(callback):
    callback._bpy_persistent = None
    return callback
fake_bpy.app.handlers.persistent = persistent
fake_types = types.ModuleType('bpy.types')
fake_types.Material = GuardedMaterial
fake_types.World = GuardedWorld
fake_bpy.types = fake_types
sys.modules['bpy'] = fake_bpy
sys.modules['bpy.types'] = fake_types
",
            c"shader_preflight.py",
            c"shader_preflight",
        )?;
        modules
            .getattr(intern!(py, "__setitem__"))?
            .call1(("bpy", fake.getattr(intern!(py, "fake_bpy"))?))?;
        modules
            .getattr(intern!(py, "__setitem__"))?
            .call1(("bpy.types", fake.getattr(intern!(py, "fake_types"))?))?;

        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let material =
            Material::from_py_any(fake.getattr(intern!(py, "GuardedMaterial"))?.call0()?)?;
        let world = World::from_py_any(fake.getattr(intern!(py, "GuardedWorld"))?.call0()?)?;
        let assert_value_error = |result: BlResult<()>| {
            assert!(
                matches!(&result, Err(BlError::ValueError(message)) if message == "shader input values must be finite"),
                "non-finite shader request must be rejected before Blender is called: {result:?}"
            );
        };
        let invalid = [f64::NAN, f64::INFINITY, f64::NEG_INFINITY];

        for value in invalid {
            for channel in 0..4 {
                let mut rgba = [0.25; 4];
                rgba[channel] = value;
                assert_value_error(material.set_base_color(access, rgba));
                assert_value_error(material.set_pbr(access, rgba, 0.25, 0.5));
                assert_value_error(world.set_background(access, rgba, 1.0));
            }
            assert_value_error(material.set_pbr(access, [0.25; 4], value, 0.5));
            assert_value_error(material.set_pbr(access, [0.25; 4], 0.25, value));
            assert_value_error(world.set_background(access, [0.25; 4], value));
        }

        let counter = fake.getattr(intern!(py, "counter"))?;
        assert_eq!(counter.get_item("lookup")?.extract::<usize>()?, 0);
        Ok(())
    })
}
