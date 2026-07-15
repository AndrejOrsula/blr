//! Compile-only smoke test for the ported, `blr_sys`-wired public API (G5).
//!
//! The functions that touch Blender's Python runtime are never executed here (there is no Blender
//! available in CI); they exist purely to type-check that the wired API composes. A small set of
//! assertions that do *not* require Python are run as real tests.
#![allow(dead_code, unused_variables)]

use blr::{
    bpy,
    export::{BlendExport, BlendExporter, DaeExporter, GltfExporter, ObjExporter, X3dExporter},
    import::{BlendImport, BlendImporter, SvgImporter},
    prelude::*,
    types::{Mesh, Object},
};
use blr_sys::bpy::types::{Light_type, Object_mode};
use nalgebra::UnitQuaternion;
use pyo3::prelude::*;

/// `BlendProject` facade: open / empty / save / export.
fn smoke_project(py: Python) -> BlResult<()> {
    let project = BlendProject::empty(py)?;
    let opened = BlendProject::open(py, "scene.blend")?;
    let _saved = opened.save(py, "out.blend")?;
    opened.export(GltfExporter::default(), "out.glb")?;
    opened.export_default("out.obj")?;
    opened.import_default("in.obj")?;
    Ok(())
}

/// `Object` ergonomics including the math-layer transform helpers.
fn smoke_object(py: Python) -> BlResult<()> {
    let mesh_obj = Object::new_mesh(py, [0.0, 0.0, 0.0], [0.0, 0.0, 0.0])?;
    let cube = Object::new_mesh_primitive_cube(py, 1.0, true, [0.0; 3], [0.0; 3], [1.0; 3])?;
    let light = Object::new_light(py, Light_type::Point, [0.0; 3], [0.0; 3])?;

    // Transform via the math layer.
    cube.translate(py, [1.0, 2.0, 3.0])?;
    cube.resize(py, [2.0, 2.0, 2.0])?;
    cube.rotate_euler(py, [0.1, 0.2, 0.3])?;
    cube.rotate_quaternion(py, UnitQuaternion::identity())?;
    cube.set_mode(py, Object_mode::Object)?;

    let by_name = Object::from_name(py, "Cube")?;
    // Smoke: Mesh::from_name compiles and accepts the same lookup key type as Object::from_name.
    let _mesh_by_name = Mesh::from_name(py, "Cube")?;
    Ok(())
}

/// Dynamic context accessor: `active_object` -> `Option<Object>`.
fn smoke_context(py: Python) -> BlResult<Option<Object>> {
    let active: Option<Object> = bpy::context_manifest::active_object(py)?;
    let selected: Vec<Object> = bpy::context_manifest::selected_objects(py)?;
    // Tier-1 RNA-backed accessor.
    let _scene = bpy::context::scene(py)?;
    Ok(active)
}

/// Mesh ergonomics: from raw data.
fn smoke_mesh(py: Python, mesh: Mesh) -> BlResult<Mesh> {
    mesh.from_data(
        py,
        "Generated",
        vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        vec![],
        vec![vec![0, 1, 2]],
    )
}

/// Exporter builder -> keyword dict.
fn smoke_export_kwargs(py: Python) -> BlResult<()> {
    let exporter = GltfExporter::builder().export_format("GLB").build();
    let _kwargs = exporter.to_kwargs(py)?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Runnable assertions that do not require a Blender runtime.
// ---------------------------------------------------------------------------------------------

#[test]
fn export_extension_dispatch_is_case_insensitive() {
    // Upper-case extensions must still resolve.
    assert!(matches!(
        BlendExporter::from_filepath_extension("MODEL.OBJ").unwrap(),
        BlendExporter::Obj(_)
    ));
    assert!(matches!(
        BlendImporter::from_filepath_extension("LOGO.SVG").unwrap(),
        BlendImporter::Svg(_)
    ));
}

#[test]
fn gltf_format_string_selects_extension() {
    // glb vs gltf is driven by the export_format string.
    assert_eq!(
        GltfExporter::builder()
            .export_format("GLB")
            .build()
            .extension(),
        "glb"
    );
    assert_eq!(
        GltfExporter::builder()
            .export_format("GLTF_SEPARATE")
            .build()
            .extension(),
        "gltf"
    );
}

#[test]
fn unknown_and_missing_extensions_error() {
    assert!(BlendExporter::from_filepath_extension("model.xyz").is_err());
    assert!(BlendExporter::from_filepath_extension("noext").is_err());
    assert!(BlendImporter::from_filepath_extension("model.xyz").is_err());
}

#[test]
fn removed_collada_x3d_report_unsupported() {
    assert!(DaeExporter::default().operator().is_err());
    assert!(X3dExporter::default().operator().is_err());
}

#[test]
fn smoke_exporter_dispatch_and_operators() {
    // Builder configures the chosen extension.
    let gltf = GltfExporter::builder().export_format("GLB").build();
    assert_eq!(gltf.extension(), "glb");

    // Extension-based dispatch resolves to the right variant.
    assert!(matches!(
        BlendExporter::from_filepath_extension("model.obj").unwrap(),
        BlendExporter::Obj(_)
    ));
    assert!(matches!(
        BlendImporter::from_filepath_extension("logo.svg").unwrap(),
        BlendImporter::Svg(_)
    ));

    // Supported formats map to a verified operator.
    assert_eq!(
        ObjExporter::default().operator().unwrap(),
        ("wm", "obj_export")
    );
    assert_eq!(
        SvgImporter::default().operator().unwrap(),
        ("import_curve", "svg")
    );

    // COLLADA / X3D were removed in Blender 5.2 and are reported as unsupported.
    assert!(DaeExporter::default().operator().is_err());
    assert!(X3dExporter::default().operator().is_err());
}
