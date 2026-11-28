//! Build and compare two Geometry Nodes extrusions.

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
use std::fs;
use std::path::Path;
use std::process::ExitCode;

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
        let ((scene, texture), snapshot) = session.run(|bl| {
            let py = bl.raw_python();
            let scene = procedural_asset::author_geometry(bl, &variant, &directory, grid(options))?;
            let object = Object::from_name(bl, "ProceduralAsset")?;
            let tree = GeometryNodeTree::new(bl, "ExtrudedGrid")?;
            let interface = tree
                .group_interface(bl)?
                .ok_or_else(|| procedural_asset::invalid("missing node interface"))?;
            interface.add_geometry_io(bl)?;
            interface.add_input::<NodeSocketFloat>(bl, "Height")?;
            let input = tree.add_node::<NodeGroupInput>(bl)?;
            let output = tree.add_node::<NodeGroupOutput>(bl)?;
            let extrude = tree.add_node::<GeometryNodeExtrudeMesh>(bl)?;
            extrude.set_input(bl, "Individual", false)?;
            tree.link(bl, &input, "Geometry", &extrude, "Mesh")?;
            tree.link(bl, &input, "Height", &extrude, "Offset Scale")?;
            tree.link(bl, &extrude, "Mesh", &output, "Geometry")?;
            object
                .add_geometry_nodes(bl, &tree)?
                .set_input(bl, "Height", variant.height)?;
            // The owned result keeps the UV corner mapping after temporary data is removed.
            let graph = bpy::evaluated_depsgraph_get(py)?;
            let mut snapshot_options = MeshSnapshotOptions::default();
            snapshot_options.normals = MeshSnapshotNormals::Corner;
            snapshot_options.attributes = vec!["UVMap".to_owned()];
            snapshot_options.preserve_all_data_layers = true;
            let snapshot = object.mesh_snapshot(
                bl,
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
        let exporter = GltfExporter::builder()
            .use_selection(true)
            .export_format(GltfFormat::Glb)
            .build()?;
        procedural_asset::export_with_checker_image(
            &session,
            &texture,
            &directory.join("checker.png"),
            || project.export(&exporter, directory.join("asset.glb")),
        )?;
        before_render(&directory)?;
        session.run(|bl| {
            scene.render_to_file(bl, &directory.join("preview.png"))?;
            scene.set_render_filepath(bl, Path::new("//preview.png"))?;
            texture.set_filepath_raw(bl.raw_python(), "//checker.png")?;
            Ok(())
        })?;
        project.save(directory.join("asset.blend"))?;
        session.run(|bl| {
            let record = procedural_asset::manifest_record(bl, &variant, &directory, &scene)?;
            record.set_item("recipe", "geometry_nodes")?;
            record.set_item("variant", name)?;
            let source = record
                .get_item("source")?
                .ok_or_else(|| procedural_asset::invalid("missing source"))?;
            source.set_item(
                "shared_recipe_sha256",
                procedural_asset::sha256(bl.raw_python(), include_bytes!("procedural_asset.rs"))?,
            )?;
            source.set_item(
                "recipe_sha256",
                procedural_asset::sha256(bl.raw_python(), include_bytes!("geometry_nodes.rs"))?,
            )?;
            procedural_asset::write_manifest(&directory, &record)
        })?;
    }
    session.run(|bl| {
        let py = bl.raw_python();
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
    procedural_asset::run_cli(
        &help,
        "\nCreates low/high variants at half/full height.",
        "Partial outputs remain in",
        run,
    )
}
