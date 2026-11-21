//! Two evaluated variants of a parameterized Geometry Nodes extrusion.

#[expect(
    dead_code,
    reason = "this target uses only part of the included example, never its `main`"
)]
mod procedural_asset;

use blr::enums::GltfFormat;
use blr::export::GltfExporter;
use blr::prelude::{BlResult, BlendProject, BlenderSession, Object, bpy};
use blr::pyo3::prelude::PyErr;
use blr::pyo3::types::PyDict;
use blr::raw::blr_sys::bpy::types::{GeometryNodeExtrudeMesh, NodeGroupInput, NodeGroupOutput};
use blr::{
    GeometryNodeTree, MeshAttributeData, MeshCoordinateSpace, MeshSnapshotNormals,
    MeshSnapshotOptions, MeshSnapshotSource, NodeSocketFloat,
};
use procedural_asset::Geometry;
pub(crate) use procedural_asset::Options;
use std::path::Path;
use std::process::ExitCode;
use std::{env, fs};

#[expect(
    clippy::cast_precision_loss,
    reason = "validated segments stay within 3..=64, so grid indices are exact in f32 and f64"
)]
fn grid(options: &Options) -> Geometry {
    let n = options.segments as usize;
    let mut vertices = Vec::with_capacity((n + 1).pow(2));
    for y in 0..=n {
        for x in 0..=n {
            vertices.push([
                options.radius * (2.0 * x as f64 / n as f64 - 1.0),
                options.radius * (2.0 * y as f64 / n as f64 - 1.0),
                0.0,
            ]);
        }
    }
    let mut faces = Vec::with_capacity(n * n);
    let mut uvs = Vec::with_capacity(4 * n * n);
    for y in 0..n {
        for x in 0..n {
            let a = y * (n + 1) + x;
            faces.push(vec![a, a + 1, a + n + 2, a + n + 1]);
            for (u, v) in [(x, y), (x + 1, y), (x + 1, y + 1), (x, y + 1)] {
                uvs.push([u as f32 / n as f32, v as f32 / n as f32]);
            }
        }
    }
    Geometry {
        vertices,
        faces,
        uvs,
    }
}

pub(crate) fn run(options: &Options) -> BlResult<()> {
    run_with_checkpoint(options, |_| Ok(()))
}

#[expect(
    clippy::too_many_lines,
    reason = "linear example workflow reads clearest as one author, export and verify sequence"
)]
pub(crate) fn run_with_checkpoint(
    options: &Options,
    mut before_render: impl FnMut(&Path) -> BlResult<()>,
) -> BlResult<()> {
    use blr::pyo3::prelude::{PyAnyMethods, PyDictMethods};
    use blr::raw::blr_sys::bpy::types::ImageMethods;
    use blr::{
        NodeExt, NodeTreeExt, NodeTreeInterfaceExt, NodeTreeNewExt, NodesModifierExt, ObjectExt,
        SceneExt,
    };

    options.validate()?;
    fs::create_dir(&options.output)?;
    let output = fs::canonicalize(&options.output)?;
    let session = BlenderSession::initialize()?;
    for (name, scale) in [("low", 0.5), ("high", 1.0)] {
        let directory = output.join(name);
        fs::create_dir(&directory)?;
        let mut variant = options.clone();
        variant.height *= scale;
        let project = BlendProject::empty(&session)?;
        let ((scene, texture), snapshot) = session.with_python(|access| {
            let py = access.raw_python();
            let scene =
                procedural_asset::author_geometry(access, &variant, &directory, grid(options))?;
            let object = Object::from_name(access, "ProceduralAsset")?;
            let tree = GeometryNodeTree::try_new(access, "ExtrudedGrid")?;
            let interface = tree
                .group_interface(access)?
                .ok_or_else(|| procedural_asset::invalid("missing node interface"))?;
            interface.add_geometry_io(access)?;
            interface.add_input::<NodeSocketFloat>(access, "Height")?;
            let input = tree.add_node::<NodeGroupInput>(access)?;
            let output = tree.add_node::<NodeGroupOutput>(access)?;
            let extrude = tree.add_node::<GeometryNodeExtrudeMesh>(access)?;
            extrude.set_input(access, "Individual", false)?;
            tree.link(access, &input, "Geometry", &extrude, "Mesh")?;
            tree.link(access, &input, "Height", &extrude, "Offset Scale")?;
            tree.link(access, &extrude, "Mesh", &output, "Geometry")?;
            object.add_geometry_nodes(access, &tree)?.set_input(
                access,
                "Height",
                variant.height,
            )?;
            // The owned result includes the UV corner mapping and survives temporary cleanup.
            let graph = bpy::evaluated_depsgraph_get(py)?;
            let mut snapshot_options = MeshSnapshotOptions::default();
            snapshot_options.normals = MeshSnapshotNormals::Corner;
            snapshot_options.attributes = vec!["UVMap".to_owned()];
            snapshot_options.preserve_all_data_layers = true;
            let snapshot = object.mesh_snapshot(
                access,
                MeshSnapshotSource::Evaluated(&graph),
                MeshCoordinateSpace::Local,
                &snapshot_options,
            )?;
            Ok((scene, snapshot))
        })?;
        if snapshot.positions.is_empty() || snapshot.triangles.is_empty() {
            return Err(procedural_asset::invalid("Geometry Nodes produced no mesh"));
        }
        let Some(MeshAttributeData::Float2(uvs)) =
            snapshot.attributes.first().map(|attribute| &attribute.data)
        else {
            return Err(procedural_asset::invalid(
                "Geometry Nodes did not retain the UV map",
            ));
        };
        if uvs.len() != snapshot.loop_vertices.len()
            || snapshot.corner_normals.as_ref().map(Vec::len) != Some(uvs.len())
        {
            return Err(procedural_asset::invalid(
                "evaluated UV and normal corner mappings disagree",
            ));
        }
        project.export(
            &GltfExporter::builder()
                .use_selection(true)
                .export_format(GltfFormat::Glb)
                .build()?,
            directory.join("asset.glb"),
        )?;
        before_render(&directory)?;
        session.with_python(|access| {
            scene.render_to_file(access, &directory.join("preview.png"))?;
            scene.set_render_filepath(access, Path::new("//preview.png"))?;
            texture.set_filepath(access.raw_python(), "//checker.png")?;
            Ok(())
        })?;
        project.save(directory.join("asset.blend"))?;
        session.with_python(|access| {
            let record = procedural_asset::manifest_record(access, &variant, &directory, &scene)?;
            record.set_item("recipe", "geometry_nodes")?;
            record.set_item("variant", name)?;
            let source = record
                .get_item("source")?
                .ok_or_else(|| procedural_asset::invalid("missing source"))?;
            source.set_item(
                "shared_recipe_sha256",
                procedural_asset::sha256(
                    access.raw_python(),
                    include_bytes!("procedural_asset.rs"),
                )?,
            )?;
            source.set_item(
                "recipe_sha256",
                procedural_asset::sha256(access.raw_python(), include_bytes!("geometry_nodes.rs"))?,
            )?;
            procedural_asset::write_manifest(&directory, &record)
        })?;
    }
    session.with_python(|access| {
        let py = access.raw_python();
        let record = py.import("json")?.call_method1(
            "loads",
            (fs::read_to_string(output.join("high/manifest.json"))?,),
        )?;
        let record = record.cast_into::<PyDict>().map_err(PyErr::from)?;
        for key in [
            "variant",
            "geometry",
            "camera_to_world",
            "camera_lens_mm",
            "camera_sensor_mm",
        ] {
            record.del_item(key)?;
        }
        let files = PyDict::new(py);
        for name in ["low/manifest.json", "high/manifest.json"] {
            files.set_item(
                name,
                procedural_asset::file_record(py, &output, name, "application/json")?,
            )?;
        }
        record.set_item("files", files)?;
        record.set_item("variants", ["low", "high"])?;
        procedural_asset::write_manifest(&output, &record)
    })
}

fn main() -> ExitCode {
    let help = procedural_asset::help(
        "geometry_nodes",
        "Grid cells per axis",
        "Grid half-width",
        "Square preview size",
    );
    match Options::parse(env::args_os().skip(1)) {
        Ok(None) => {
            println!("{help}\nCreates low/high variants at half/full height.");
            ExitCode::SUCCESS
        }
        Ok(Some(options)) => match run(&options) {
            Ok(()) => {
                println!("Created {}", options.output.display());
                ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!(
                    "{error}\nPartial outputs remain in {}",
                    options.output.display()
                );
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("{error}\n{help}");
            ExitCode::from(2)
        }
    }
}
