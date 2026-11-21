use blr::blr_sys::bpy::types::{GeometryNodeTree, Mesh, ShaderNodeMath};
use blr::derive_builder::UninitializedFieldError;
use blr::domain::{
    MeshPrimitive, MeshRecipe, OperatorArguments, OperatorOutcome, OperatorRequest, OperatorValue,
    PrimitiveFill, PrimitivePlacement, SceneRecipe, TorusRadii,
};
use blr::enums::{
    DirectionXYZ, FbxApplyScaleMode, FbxObjectType, GltfAnimationMode, GltfFormat, GltfImageFormat,
    GltfMaterialMode, PlyImportColors, UsdTextureImportMode, VertexColorMode,
};
use blr::export::{
    BlendExport, BlendExporter, ExportRequest, FbxExporter, GltfExporter, ObjExporter, PlyExporter,
    StlExporter,
};
use blr::gltf::GlbObjectDescription;
use blr::import::{BlendImport, BlendImporter, FbxImporter, PlyImporter, StlImporter, UsdImporter};
use blr::project::BlendProject;
use blr::runtime::{OperatorExecutor, OperatorResult, SessionAccess};
use blr::types::{
    BoneSpec, Camera, Image, Material, MeshCoordinateSpace, MeshPolygonRange, MeshSnapshot, Object,
    Scene,
};
use blr::{BMesh, BlError};
use std::error::Error;
use std::iter::FusedIterator;
use std::path::{Path, PathBuf};
use std::str::FromStr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::{fs, io};

type Result<T> = std::result::Result<T, BlError>;

static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

/// Owns one exclusively created directory and every fixture inside it.
#[derive(Debug)]
struct FixtureDirectory {
    path: Option<PathBuf>,
}

impl FixtureDirectory {
    fn new() -> io::Result<Self> {
        let temp_dir = std::env::temp_dir();
        loop {
            let id = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
            let path = temp_dir.join(format!("blr-consumer-{}-{id}", std::process::id()));
            match Self::create(path) {
                Ok(directory) => return Ok(directory),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }

    fn create(path: PathBuf) -> io::Result<Self> {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path)?;
        Ok(Self { path: Some(path) })
    }

    fn path(&self) -> &Path {
        self.path
            .as_deref()
            .expect("fixture directory is still owned")
    }

    fn create_file(&self, name: &str, contents: &[u8]) -> io::Result<PathBuf> {
        use std::io::Write;

        let path = self.path().join(name);
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(contents)?;
        Ok(path)
    }

    fn cleanup(mut self) -> io::Result<()> {
        let path = self.path().to_path_buf();
        fs::remove_dir_all(&path)?;
        self.path = None;
        Ok(())
    }
}

impl Drop for FixtureDirectory {
    fn drop(&mut self) {
        use std::io::Write;

        let Some(path) = self.path.as_deref() else {
            return;
        };
        if let Err(error) = fs::remove_dir_all(path) {
            let _ = writeln!(
                io::stderr().lock(),
                "failed to clean consumer fixture {}: {error}",
                path.display()
            );
        } else {
            self.path = None;
        }
    }
}

#[derive(Debug)]
struct BlErrorSource(BlError);

impl std::fmt::Display for BlErrorSource {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&self.0, formatter)
    }
}

impl Error for BlErrorSource {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(&self.0)
    }
}

fn import_request<I: BlendImport>(config: &I, path: &Path) -> Result<OperatorRequest> {
    config.operator_request(path)
}

fn export_request<E: BlendExport>(config: &E, path: &Path) -> Result<ExportRequest> {
    config.operator_request(path)
}

fn parse_enum<T: FromStr>(token: &str) -> std::result::Result<T, T::Err> {
    token.parse()
}

fn assert_standard_iterator<'a, I>(mut iter: I)
where
    I: Iterator<Item = &'a MeshRecipe> + ExactSizeIterator + DoubleEndedIterator + FusedIterator,
{
    assert_eq!(iter.len(), 2);
    assert_eq!(iter.next().map(|mesh| mesh.name.as_str()), Some("first"));
    assert_eq!(
        iter.next_back().map(|mesh| mesh.name.as_str()),
        Some("second")
    );
    assert_eq!(iter.next(), None);
    assert_eq!(iter.next(), None);
}

fn consume_recipe_names<I>(recipes: I) -> Vec<String>
where
    I: IntoIterator<Item = MeshRecipe>,
{
    recipes.into_iter().map(|recipe| recipe.name).collect()
}

fn exercise_ecosystem_values() {
    let first = MeshRecipe::new(
        "first",
        MeshPrimitive::Cube {
            size: 1.0,
            calc_uvs: true,
        },
    );
    let second = MeshRecipe::new(
        "second",
        MeshPrimitive::Cube {
            size: 2.0,
            calc_uvs: true,
        },
    );
    let mut recipe = SceneRecipe::new();
    recipe.add(first).expect("first recipe is valid");
    recipe.add(second).expect("second recipe is valid");

    assert_standard_iterator(recipe.iter());
    assert_eq!(
        (&recipe)
            .into_iter()
            .map(|mesh| mesh.name.as_str())
            .collect::<Vec<_>>(),
        ["first", "second"]
    );
    assert_eq!(
        consume_recipe_names(recipe),
        [String::from("first"), String::from("second")]
    );

    let mut snapshot = MeshSnapshot {
        positions: Vec::new(),
        edges: Vec::new(),
        triangles: Vec::new(),
        triangle_loops: Vec::new(),
        triangle_polygons: Vec::new(),
        loop_vertices: vec![10, 11, 12, 13, 14],
        loop_edges: Vec::new(),
        polygon_loop_ranges: vec![
            MeshPolygonRange { start: 1, len: 3 },
            MeshPolygonRange { start: 4, len: 1 },
        ],
        vertex_normals: None,
        corner_normals: None,
        attributes: Vec::new(),
        space: MeshCoordinateSpace::Local,
        mirrored: false,
    };
    let polygons = snapshot
        .polygon_indices()
        .expect("valid polygon spans should be iterable")
        .collect::<Vec<_>>();
    assert_eq!(polygons, [&[11, 12, 13][..], &[14][..]]);
    assert!(
        std::ptr::eq(polygons[0], &snapshot.loop_vertices[1..4]),
        "polygon_indices result should borrow the original loop_vertices storage"
    );
    snapshot.polygon_loop_ranges[1] = MeshPolygonRange {
        start: u32::MAX,
        len: 2,
    };
    assert!(
        snapshot.polygon_indices().is_err(),
        "invalid polygon spans should be rejected"
    );

    let rows = [
        [1.0, 2.0, 3.0, 4.0],
        [5.0, 6.0, 7.0, 8.0],
        [9.0, 10.0, 11.0, 12.0],
        [13.0, 14.0, 15.0, 16.0],
    ];
    let mut description = GlbObjectDescription {
        name: String::from("matrix"),
        object_type: String::from("MESH"),
        data_name: None,
        matrix_world: rows.iter().map(|row| row.to_vec()).collect(),
    };
    let rows = description
        .matrix_world_rows()
        .expect("four rows of four values should convert");
    assert_eq!(
        blr::math::mat4_to_rows(&blr::math::mat4_from_rows(rows)),
        rows
    );
    #[cfg(feature = "glam")]
    assert_eq!(
        blr::math::glam_conv::dmat4_to_rows(blr::math::glam_conv::dmat4_from_rows(rows)),
        rows
    );
    description.matrix_world.pop();
    assert!(
        description.matrix_world_rows().is_err(),
        "matrix with fewer than four rows should be rejected"
    );

    let bone_plan = vec![BoneSpec {
        name: String::from("root"),
        ..BoneSpec::default()
    }];
    assert_eq!(
        bone_plan,
        bone_plan.clone(),
        "bone specifications should remain clone-equivalent"
    );
}

#[derive(Default)]
struct RecordingExecutor {
    requests: Vec<OperatorRequest>,
}

impl OperatorExecutor for RecordingExecutor {
    fn execute(&mut self, request: &OperatorRequest) -> OperatorResult<OperatorOutcome> {
        self.requests.push(request.clone());
        Ok(OperatorOutcome::finished())
    }
}

fn propagate_builder_error() -> Result<()> {
    let _: () = Err(UninitializedFieldError::new("consumer_field"))?;
    Ok(())
}

#[allow(dead_code)]
fn compile_borrowed_hand_api(
    camera: &Camera,
    image: &Image,
    material: &Material,
    scene: &Scene,
    access: SessionAccess<'_, '_>,
) -> Result<()> {
    use blr::types::{CameraExt, ImageExt, MaterialExt, ObjectExt, SceneExt};

    camera.set_clip(access, 0.1, 250.0)?;
    material.set_base_color_image(access, image)?;
    image.pack_into_blend(access)?;
    let _ = Scene::current(access)?;
    let _ = scene.active_camera(access)?;
    scene.set_active_camera(access, None)?;
    let _ = scene.try_world(access)?;
    let _ = Object::try_from_name(access, "consumer-object")?;
    Ok(())
}

#[allow(dead_code)]
fn compile_borrowed_project_api(
    project: &BlendProject,
    importer: &FbxImporter,
    exporter: &ObjExporter,
    gltf_exporter: &GltfExporter,
    ply_importer: &PlyImporter,
) -> Result<()> {
    project.import(importer, "consumer-input.fbx")?;
    let _ = project.export(exporter, "consumer-output.obj")?;
    let _ = project.export_glb_observed(gltf_exporter, "consumer-output.glb");
    let _ = project.import_default("consumer-input.ply");
    let _ = ply_importer.operator_request("consumer-input.ply");
    Ok(())
}

#[allow(dead_code)]
fn compile_borrowed_library_names(project: &BlendProject) -> Result<()> {
    let owned = [String::from("Chair")];
    let borrowed = ["Chair"];
    let _ = project.append_objects("assets.blend", &owned)?;
    let _ = project.link_objects("assets.blend", &borrowed)?;
    let _ = project.append_collections("assets.blend", &borrowed)?;
    let _ = project.link_collections("assets.blend", &owned)?;
    let _ = project.append_materials("assets.blend", &owned)?;
    let _ = project.link_materials("assets.blend", &borrowed)?;
    let _ = project.append_node_groups("assets.blend", &borrowed)?;
    let _ = project.link_node_groups("assets.blend", &owned)?;
    Ok(())
}

#[allow(dead_code)]
fn compile_node_lookup_and_create(
    tree: &GeometryNodeTree,
    access: SessionAccess<'_, '_>,
) -> Result<()> {
    use blr::types::nodes::NodeTreeExt;

    // Required names remain ordinary `&str`; optional lookup enables idempotent edits.
    let _required = tree.find_node(access, "Output")?;
    if tree.try_find_node(access, "Math")?.is_none() {
        let _ = tree.add_node_by_name(access, "ShaderNodeMath")?;
    }
    let _typed_required = tree.find_node_of::<ShaderNodeMath>(access)?;
    if tree.try_find_node_of::<ShaderNodeMath>(access)?.is_none() {
        let _ = tree.add_node::<ShaderNodeMath>(access)?;
    }
    Ok(())
}

#[allow(dead_code)]
fn compile_scoped_bmesh(access: SessionAccess<'_, '_>) -> Result<()> {
    BMesh::try_new(access)?.with(access, |access, bm| {
        let a = bm.add_vert(access, [0.0, 0.0, 0.0])?;
        let b = bm.add_vert(access, [1.0, 0.0, 0.0])?;
        let c = bm.add_vert(access, [0.0, 1.0, 0.0])?;
        bm.add_face(access, &[a, b, c])
    })
}

#[allow(dead_code)]
fn compile_typed_primitives(access: SessionAccess<'_, '_>, mesh: &Mesh) -> Result<()> {
    use blr::types::objects::primitives::{MeshPrimitivesExt, ObjectPrimitivesExt};

    let placement = PrimitivePlacement::default();
    let _ = Object::try_new_mesh_primitive(
        access,
        MeshPrimitive::Torus {
            major_segments: 48,
            minor_segments: 12,
            radii: TorusRadii::MajorMinor {
                major_radius: 1.0,
                minor_radius: 0.25,
            },
            generate_uvs: true,
        },
        placement,
    )?;
    let _ = Object::try_new_mesh_primitive(
        access,
        MeshPrimitive::Circle {
            vertices: 32,
            radius: 1.0,
            fill_type: PrimitiveFill::Ngon,
            calc_uvs: true,
        },
        placement,
    )?;
    mesh.add_primitive(
        access,
        MeshPrimitive::Cylinder {
            vertices: 32,
            radius: 1.0,
            depth: 2.0,
            end_fill_type: PrimitiveFill::TriFan,
            calc_uvs: true,
        },
        placement,
    )
}

fn assert_string_argument(request: &OperatorRequest, name: &str, expected: &str) {
    assert!(
        matches!(
            request.arguments().get(name),
            Some(OperatorValue::String(value)) if value == expected
        ),
        "{name} should serialize to {expected}"
    );
}

fn check_operator_argument_collections() {
    let mut arguments: OperatorArguments = [
        ("first", OperatorValue::from(1_i32)),
        ("second", OperatorValue::from("old")),
    ]
    .into_iter()
    .collect();
    arguments.extend([
        ("second", OperatorValue::from("new")),
        ("third", OperatorValue::from(true)),
    ]);

    let borrowed: Vec<_> = arguments
        .iter()
        .map(|(name, value)| (name.to_owned(), value.clone()))
        .collect();
    assert_eq!(
        borrowed,
        [
            ("first".to_owned(), OperatorValue::from(1_i32)),
            ("second".to_owned(), OperatorValue::from("new")),
            ("third".to_owned(), OperatorValue::from(true)),
        ]
    );

    let owned: Vec<_> = arguments.into_iter().collect();
    assert_eq!(owned.len(), 3);
    assert_eq!(owned[0].0, "first");
    assert_eq!(owned[1].0, "second");
    assert_eq!(owned[2].0, "third");
}

fn main() -> std::result::Result<(), Box<dyn Error>> {
    // The consumer is an ordinary host app. It checks public configuration requests without
    // initializing Python or Blender, then leaves mutation APIs compiled for a real caller.
    exercise_ecosystem_values();
    let fixtures = FixtureDirectory::new()?;
    let input = fixtures.create_file("input.fbx", b"consumer fixture")?;
    let ply_input = fixtures.create_file("input.ply", b"consumer fixture")?;
    let stl_input = fixtures.create_file("input.stl", b"consumer fixture")?;
    let usd_input = fixtures.create_file("input.usdc", b"consumer fixture")?;
    let importer_config = FbxImporter::builder().global_scale(2.5).build()?;
    let importer = BlendImporter::Fbx(importer_config.clone());
    let importer_job = importer.clone();
    let importer_debug = format!("{importer_job:?}");
    assert!(
        importer_debug.contains("global_scale: 2.5"),
        "configured importer debug output should include global scale"
    );
    let concrete_import_request = import_request(&importer_config, input.as_path())?;
    assert!(
        matches!(
            concrete_import_request.arguments().get("global_scale"),
            Some(OperatorValue::Float(value)) if *value == 2.5
        ),
        "import request should preserve configured global scale"
    );
    let repeated_import_request = import_request(&importer_config, input.as_path())?;
    assert_eq!(repeated_import_request, concrete_import_request);
    let mut executor = RecordingExecutor::default();
    importer_config.import_with(&mut executor, input.as_path())?;
    assert_eq!(
        executor.requests,
        std::slice::from_ref(&concrete_import_request)
    );

    // The type-erased wrapper keeps the same inspectable request surface as a concrete config.
    let erased_importer = BlendImporter::Fbx(importer_config.clone());
    let erased_request = erased_importer.operator_request(input.as_path())?;
    assert_eq!(erased_request, concrete_import_request);

    let output = PathBuf::from("consumer-output.obj");
    let exporter_config = ObjExporter::builder().global_scale(3.0).build()?;
    let exporter = BlendExporter::Obj(exporter_config.clone());
    let exporter_job = exporter.clone();
    let exporter_debug = format!("{exporter_job:?}");
    assert!(
        exporter_debug.contains("global_scale: 3.0"),
        "configured exporter debug output should include global scale"
    );
    let concrete_export_request = export_request(&exporter_config, &output)?.request;
    assert!(
        matches!(
            concrete_export_request.arguments().get("global_scale"),
            Some(OperatorValue::Float(value)) if *value == 3.0
        ),
        "export request should preserve configured global scale"
    );
    let erased_exporter = BlendExporter::Obj(exporter_config.clone());
    assert_eq!(
        erased_exporter.operator_request(&output)?,
        ExportRequest {
            filepath: output.clone(),
            request: concrete_export_request.clone(),
        }
    );

    // Parse hand-authored enum fields through one generic standard-library helper, then use the
    // same typed values in a builder and a struct literal as an external crate would.
    let gltf_format = parse_enum::<GltfFormat>("GLB")?;
    let image_format = parse_enum::<GltfImageFormat>("AUTO")?;
    let material_mode = parse_enum::<GltfMaterialMode>("EXPORT")?;
    let animation_mode = parse_enum::<GltfAnimationMode>("ACTIONS")?;
    let _: DirectionXYZ = parse_enum("Z")?;
    let ply_colors = parse_enum::<PlyImportColors>("SRGB")?;

    let typed_gltf = GltfExporter::builder()
        .export_format(gltf_format)
        .export_image_format(image_format)
        .export_materials(material_mode)
        .export_animation_mode(animation_mode)
        .build()?;
    let _typed_ply = PlyImporter::builder().import_colors(ply_colors).build()?;
    let typed_literal = GltfExporter {
        export_format: GltfFormat::Glb,
        export_image_format: GltfImageFormat::Auto,
        export_materials: GltfMaterialMode::Export,
        export_animation_mode: GltfAnimationMode::Actions,
        ..GltfExporter::default()
    };
    let gltf_output = PathBuf::from("consumer-output.glb");
    let typed_request = export_request(&typed_gltf, &gltf_output)?.request;
    let literal_request = export_request(&typed_literal, &gltf_output)?.request;
    assert_eq!(
        typed_request, literal_request,
        "builder and struct literal should produce equal gltf requests"
    );
    assert!(
        matches!(
            typed_request.arguments().get("export_format"),
            Some(OperatorValue::String(value)) if value == "GLB"
        ),
        "typed gltf format should serialize to its wire token"
    );
    assert!(
        matches!(
            typed_request.arguments().get("export_image_format"),
            Some(OperatorValue::String(value)) if value == "AUTO"
        ),
        "typed gltf image format should serialize to its wire token"
    );

    // Default and configured file options stay typed in Rust and keep their canonical Blender
    // wire values when converted into ordinary operator requests.
    let fbx_default = FbxExporter::default()
        .operator_request("consumer-default.fbx")?
        .request;
    assert_string_argument(&fbx_default, "apply_scale_options", "FBX_SCALE_NONE");
    assert_string_argument(&fbx_default, "colors_type", "SRGB");
    let default_objects = match fbx_default.arguments().get("object_types") {
        Some(OperatorValue::StringSet(values)) => values,
        other => panic!("FBX object_types should be a wire token set, got {other:?}"),
    };
    assert_eq!(
        default_objects,
        &std::collections::HashSet::from([
            "EMPTY".to_owned(),
            "CAMERA".to_owned(),
            "LIGHT".to_owned(),
            "ARMATURE".to_owned(),
            "MESH".to_owned(),
            "OTHER".to_owned(),
        ])
    );

    let typed_fbx = FbxExporter::builder()
        .apply_scale_options(FbxApplyScaleMode::All)
        .colors_type(VertexColorMode::Linear)
        .object_types(std::collections::HashSet::from([
            FbxObjectType::Mesh,
            FbxObjectType::Camera,
        ]))
        .build()?;
    let typed_fbx_request = typed_fbx.operator_request("consumer-typed.fbx")?.request;
    assert_string_argument(&typed_fbx_request, "apply_scale_options", "FBX_SCALE_ALL");
    assert_string_argument(&typed_fbx_request, "colors_type", "LINEAR");
    assert!(
        matches!(
            typed_fbx_request.arguments().get("object_types"),
            Some(OperatorValue::StringSet(values))
                if values == &std::collections::HashSet::from(["MESH".to_owned(), "CAMERA".to_owned()])
        ),
        "typed fbx object types should serialize to their wire tokens"
    );

    let fbx_import_request = FbxImporter::default().operator_request(&input)?;
    assert_string_argument(&fbx_import_request, "colors_type", "SRGB");
    let ply_import_request = PlyImporter::default().operator_request(&ply_input)?;
    assert_string_argument(&ply_import_request, "import_colors", "SRGB");
    let ply_exporter = PlyExporter::builder()
        .export_colors(VertexColorMode::Linear)
        .build()?;
    let ply_export_request = ply_exporter
        .operator_request("consumer-linear.ply")?
        .request;
    assert_string_argument(&ply_export_request, "export_colors", "LINEAR");
    let stl_import_request = StlImporter::default().operator_request(&stl_input)?;
    assert_string_argument(&stl_import_request, "forward_axis", "Y");
    assert_string_argument(&stl_import_request, "up_axis", "Z");
    let stl_export_request = StlExporter::default()
        .operator_request("consumer-default.stl")?
        .request;
    assert_string_argument(&stl_export_request, "evaluation_mode", "DAG_EVAL_VIEWPORT");
    let usd_default_request = UsdImporter::default().operator_request(&usd_input)?;
    assert_string_argument(&usd_default_request, "import_textures_mode", "IMPORT_PACK");
    let usd_importer = UsdImporter::builder()
        .import_textures_mode(UsdTextureImportMode::Copy)
        .build()?;
    let usd_import_request = usd_importer.operator_request(&usd_input)?;
    assert_string_argument(&usd_import_request, "import_textures_mode", "IMPORT_COPY");

    check_operator_argument_collections();
    println!("BLR_API_CONSUMER_ASSERTIONS_PASS");

    let error = propagate_builder_error().expect_err("typed builder failure must propagate");
    // `BlError::BuilderUninitializedFieldError` is transparent, so its own `source()` delegates
    // to derive_builder's source (which is absent). Keep that contract and downcast the complete
    // BlError through a standard `Error::source` wrapper instead.
    let wrapped = BlErrorSource(error);
    let source = wrapped
        .source()
        .and_then(|source| source.downcast_ref::<BlError>())
        .expect("standard error source must preserve the converted BlError");
    match source {
        BlError::BuilderUninitializedFieldError(error) => {
            assert_eq!(error.field_name(), "consumer_field");
        }
        _ => panic!("? must preserve the typed builder error variant"),
    }
    fixtures.cleanup()?;

    let wide_i64 = OperatorValue::from(i64::MAX);
    let wide_u64 = OperatorValue::from(u64::MAX);
    let precise_f64 = 1.0_f64 + f64::EPSILON;
    let wide_f64 = OperatorValue::from(precise_f64);
    assert_eq!(wide_i64, OperatorValue::Signed(i64::MAX));
    assert_eq!(wide_u64, OperatorValue::Unsigned(u64::MAX));
    assert_eq!(wide_f64, OperatorValue::Float(precise_f64));

    #[cfg(feature = "glam")]
    let _: blr::glam::Vec3 = blr::glam::Vec3::ZERO;
    println!("BLR_DOWNSTREAM_CONSUMER_PASS");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::FixtureDirectory;
    use std::{fs, io};

    #[test]
    fn partial_fixture_creation_error_cleans_owned_directory() {
        let fixtures = FixtureDirectory::new().expect("fixture directory should be created");
        let path = fixtures.path().to_path_buf();
        fixtures
            .create_file("input.fbx", b"partial fixture")
            .expect("first fixture should be created");

        let error = fixtures
            .create_file("missing/input.ply", b"second fixture")
            .expect_err("missing parent should fail after the first file exists");
        assert_eq!(error.kind(), io::ErrorKind::NotFound);

        drop(fixtures);
        assert!(!path.exists(), "owned fixture directory must be removed");
    }

    #[test]
    fn unwinding_cleans_owned_directory() {
        let (path_sender, path_receiver) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let fixtures = FixtureDirectory::new().expect("fixture directory should be created");
            let path = fixtures.path().to_path_buf();
            fixtures
                .create_file("input.fbx", b"unwinding fixture")
                .expect("fixture file should be created");
            path_sender
                .send(path)
                .expect("test thread should receive fixture path before injected panic");
            panic!("exercise fixture Drop during unwind");
        });

        let path = path_receiver
            .recv()
            .expect("worker should send fixture path before injected panic");
        assert!(
            worker.join().is_err(),
            "worker should report injected panic"
        );
        assert!(
            !path.exists(),
            "owned fixture directory must be removed during unwind"
        );
    }

    #[test]
    fn directory_collision_preserves_preexisting_path() {
        let path = std::env::temp_dir().join(format!(
            "blr-consumer-collision-{}-{}",
            std::process::id(),
            super::NEXT_FIXTURE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&path).expect("collision fixture directory should be created");
        let sentinel = path.join("keep.txt");
        fs::write(&sentinel, b"preexisting data").expect("sentinel should be created");

        let error = FixtureDirectory::create(path.clone())
            .expect_err("exclusive directory creation must reject an existing directory");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read(&sentinel).expect("preexisting sentinel should remain readable"),
            b"preexisting data"
        );

        fs::remove_dir_all(path).expect("test-owned collision directory should be removed");
    }

    #[test]
    fn file_collision_preserves_preexisting_file() {
        let fixtures = FixtureDirectory::new().expect("fixture directory should be created");
        let path = fixtures
            .create_file("input.fbx", b"preexisting data")
            .expect("fixture file should be created");

        let error = fixtures
            .create_file("input.fbx", b"replacement")
            .expect_err("exclusive file creation must reject an existing file");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(
            fs::read(path).expect("preexisting fixture file should remain readable"),
            b"preexisting data"
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_collision_preserves_preexisting_link() {
        use std::os::unix;

        let path = std::env::temp_dir().join(format!(
            "blr-consumer-symlink-{}-{}",
            std::process::id(),
            super::NEXT_FIXTURE_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let target = path.with_extension("target");
        unix::fs::symlink(&target, &path).expect("collision symlink should be created");

        let error = FixtureDirectory::create(path.clone())
            .expect_err("exclusive directory creation must reject an existing symlink");
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(
            fs::symlink_metadata(&path)
                .expect("preexisting symlink should remain")
                .file_type()
                .is_symlink(),
            "failed directory creation should preserve the existing symlink"
        );
        assert!(
            !target.exists(),
            "symlink target must not be created or removed"
        );

        fs::remove_file(path).expect("test-owned collision symlink should be removed");
    }
}
