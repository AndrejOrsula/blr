//! Run blr tests in a single thread.

#[cfg(test)]
mod tests {
    // Exercise the public prelude as downstream integration tests commonly import it.
    use blr::Mesh;
    use blr::enums::{AxisEnum, DirectionXYZ, PlyImportColors};
    use blr::export::{
        AbcExporter, BlendExport, DaeExporter, FbxExporter, GltfExporter, ObjExporter, PlyExporter,
        StlExporter, UsdExporter, X3dExporter,
    };
    use blr::import::PlyImporter;
    use blr::prelude::*;
    use pyo3::prelude::PyAnyMethods;
    use pyo3::{PyErr, Python};
    use std::path::Path;
    use std::{fs, thread};

    /// All tests must be run sequentially because the Python API of Blender is not thread-safe
    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn blr() -> BlResult<()> {
        // The workspace intentionally builds pyo3 without `auto-initialize` (incompatible with
        // Blender's static-only libpython), so the embedded interpreter must be started explicitly
        // before the first `Python::attach`.
        Python::initialize();
        Python::attach(|py| {
            thread_safety(py)?;
            parse_version(py)?;
            let blend = setup_scene(py)?;
            export(&blend)?;
            import_roundtrip(py)?;
            ply_import_with_options(py)?;
            project_open(py)?;
            Ok(())
        })
    }

    /// Round-trips a project through `save` + `open`.
    fn project_open(py: Python<'_>) -> BlResult<()> {
        // Save a project containing a distinctively-NAMED object — a name absent from Blender's
        // factory startup file, so a broken `open` that silently falls back to factory settings
        // (which ship a "Cube") cannot make the assertion below pass spuriously.
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let blend = BlendProject::empty(&session)?;
        let cube = Object::try_new_mesh_primitive_cube(
            access,
            2.0,
            PrimitiveUvs::Generate,
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        )?;
        cube.set_name(py, "RoundtripProbe")?;
        let dir = tempfile::tempdir().expect("create roundtrip directory");
        let path = dir.path().join("roundtrip.blend");
        blend.save(&path)?;

        // Open it fresh; the distinctively-named saved object must come back by name.
        let _opened = BlendProject::open(&session, &path)?;
        assert!(
            Object::from_name(access, "RoundtripProbe").is_ok(),
            "opening the saved project restores its distinctively-named object"
        );

        Ok(())
    }

    fn thread_safety(py: Python<'_>) -> BlResult<()> {
        // Assert (any thread is compatible before the first instantiation)
        assert!(
            is_current_thread_bpy_safe(),
            "the attached Python thread must be Blender-safe before instantiation"
        );

        // Arrange + Act
        let session1 = BlenderSession::from_attached(py)?;
        let session2 = BlenderSession::from_attached(py)?;
        let blend1 = BlendProject::empty(&session1);
        let blend2 = BlendProject::empty(&session2);

        // Assert
        if let Err(e) = blend1 {
            panic!("Failed to instantiate BlendProject: {e}");
        }
        if let Err(e) = blend2 {
            panic!("Failed to instantiate BlendProject: {e}");
        }
        assert!(
            is_current_thread_bpy_safe(),
            "the current Blender thread must remain marked safe"
        );

        drop(blend1);
        drop(blend2);

        thread::spawn(|| {
            assert!(
                !is_current_thread_bpy_safe(),
                "a spawned non-Blender thread must not be marked safe"
            );
        })
        .join()
        .expect("thread safety probe must join");

        Ok(())
    }

    fn parse_version(py: Python<'_>) -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;

        // Act
        let version = bpy_version(access)?;
        let version_major = bpy_version_major(access)?;
        let version_minor = bpy_version_minor(access)?;
        let version_patch = bpy_version_patch(access)?;

        // Assert
        assert_eq!(u64::from(version_major), version.major);
        assert_eq!(u64::from(version_minor), version.minor);
        assert_eq!(u64::from(version_patch), version.patch);
        Ok(())
    }

    fn setup_scene(py: Python<'_>) -> BlResult<BlendProject> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let blend = BlendProject::empty(&session)?;

        let _object = Object::try_new_mesh_primitive_cube(
            access,
            1.0,
            PrimitiveUvs::Generate,
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        )?;

        Ok(blend)
    }

    /// Exports a primitive to OBJ, then re-imports it into a fresh scene through the
    /// extension-based dispatch — exercising the import path and its filepath validation, which
    /// the rest of the live suite never touches.
    fn import_roundtrip(py: Python<'_>) -> BlResult<()> {
        // Arrange: a scene with a single cube, written to a temporary `.obj`.
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let blend = BlendProject::empty(&session)?;
        let _cube = Object::try_new_mesh_primitive_cube(
            access,
            1.0,
            PrimitiveUvs::Generate,
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        )?;
        let dir = tempfile::tempdir().expect("create OBJ roundtrip directory");
        let filepath = dir.path().join("roundtrip.obj");
        blend.export(&ObjExporter::default(), &filepath)?;

        // Act: a fresh empty scene, then extension-dispatched import of the just-written file.
        let reimported = BlendProject::empty(&session)?;
        reimported.import_default(&filepath)?;

        // Assert: the import produced at least one object.
        let object_count = py
            .import("bpy")?
            .getattr("data")?
            .getattr("objects")?
            .len()?;
        assert!(
            object_count >= 1,
            "extension-dispatched OBJ import must add at least one object (found {object_count})"
        );
        Ok(())
    }

    /// Imports a PLY file through the public configured importer, exercising every Blender 5.2
    /// PLY option exposed by [`PlyImporter`].
    #[expect(
        clippy::too_many_lines,
        reason = "one hand-written PLY fixture is checked against every import option in sequence"
    )]
    #[expect(
        clippy::float_cmp,
        reason = "the fixture's local vertex coordinates are small integers stored exactly in f32"
    )]
    fn ply_import_with_options(py: Python<'_>) -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let dir = tempfile::tempdir().expect("create configured PLY import directory");
        let filepath = dir.path().join("configured.ply");
        // Keep the fixture in the test instead of exporting a preexisting object. This makes the
        // assertions about import options independent of Blender's startup scene and export code.
        fs::write(
            &filepath,
            concat!(
                "ply\n",
                "format ascii 1.0\n",
                "element vertex 4\n",
                "property float x\n",
                "property float y\n",
                "property float z\n",
                "property uchar red\n",
                "property uchar green\n",
                "property uchar blue\n",
                "property float intensity\n",
                "element face 2\n",
                "property list uchar int vertex_indices\n",
                "end_header\n",
                "2 0 0 128 64 32 1.5\n",
                "2 0 0 64 128 16 2.5\n",
                "0 2 0 16 32 128 3.5\n",
                "0 0 2 32 64 255 4.5\n",
                "3 0 2 3\n",
                "3 1 2 3\n",
            ),
        )?;

        {
            let imported = BlendProject::empty(&session)?;
            set_metric_unit_scale(py, 0.1)?;
            let ply_importer = PlyImporter::builder()
                .global_scale(0.5)
                .use_scene_unit(true)
                .forward_axis(AxisEnum::from(DirectionXYZ::NegX))
                .up_axis(AxisEnum::from(DirectionXYZ::NegY))
                .merge_verts(false)
                .import_colors(PlyImportColors::Linear)
                .import_attributes(true)
                .build()?;
            imported.import(&ply_importer, &filepath)?;

            let mesh = Mesh::from_active(access)?;
            let mesh_data = mesh.bind(py);
            let vertices = mesh_data.getattr("vertices")?;
            assert_eq!(
                vertices.len()?,
                4,
                "merge_verts=false preserves duplicate vertices"
            );
            let positions = vertices
                .try_iter()?
                .map(|vertex| {
                    let vertex = vertex?;
                    let coordinates = vertex.getattr("co")?;
                    Ok::<_, PyErr>([
                        coordinates.get_item(0)?.extract::<f64>()?,
                        coordinates.get_item(1)?.extract::<f64>()?,
                        coordinates.get_item(2)?.extract::<f64>()?,
                    ])
                })
                .collect::<Result<Vec<[f64; 3]>, _>>()?;
            assert_eq!(
                positions
                    .iter()
                    .filter(|position| **position == [2.0, 0.0, 0.0])
                    .count(),
                2,
                "the hand-written fixture must retain its duplicate input vertices"
            );
            for expected in [[0.0, 2.0, 0.0], [0.0, 0.0, 2.0]] {
                assert!(
                    positions.contains(&expected),
                    "the hand-written fixture must retain input position {expected:?}"
                );
            }
            let object =
                Object::try_from_active(access)?.expect("PLY import must make its object active");
            let matrix_world = object
                .bind(py)
                .getattr("matrix_world")?
                .try_iter()?
                .map(|row| {
                    let row = row?;
                    Ok::<_, PyErr>([
                        row.get_item(0)?.extract::<f64>()?,
                        row.get_item(1)?.extract::<f64>()?,
                        row.get_item(2)?.extract::<f64>()?,
                        row.get_item(3)?.extract::<f64>()?,
                    ])
                })
                .collect::<Result<Vec<[f64; 4]>, _>>()?;
            assert_axis_mapping(&matrix_world, 5.0);

            let colors = mesh_data
                .getattr("color_attributes")?
                .call_method1("get", ("Col",))?;
            assert!(
                !colors.is_none(),
                "Linear color import must create the Col layer"
            );
            let color = colors.getattr("data")?.get_item(0)?.getattr("color")?;
            let color_values = color
                .try_iter()?
                .map(|channel| channel?.extract::<f64>())
                .collect::<Result<Vec<_>, _>>()?;
            assert_eq!(
                color_values.len(),
                4,
                "vertex colors must expose RGBA channels"
            );
            for (actual, expected) in
                color_values
                    .into_iter()
                    .zip([128.0 / 255.0, 64.0 / 255.0, 32.0 / 255.0, 1.0])
            {
                assert!(
                    (actual - expected).abs() < 1e-5,
                    "Linear color import must preserve normalized channel values"
                );
            }

            let intensity = mesh_data
                .getattr("attributes")?
                .call_method1("get", ("intensity",))?;
            assert!(
                !intensity.is_none(),
                "import_attributes=true must create the custom intensity attribute"
            );
            let intensity_value = intensity
                .getattr("data")?
                .get_item(0)?
                .getattr("value")?
                .extract::<f64>()?;
            assert!(
                (intensity_value - 1.5).abs() < 1e-5,
                "custom PLY attributes must preserve values (got {intensity_value})"
            );
        }

        {
            let imported = BlendProject::empty(&session)?;
            set_metric_unit_scale(py, 0.1)?;
            let ply_importer = PlyImporter::builder()
                .global_scale(0.5)
                .use_scene_unit(false)
                .forward_axis(AxisEnum::from(DirectionXYZ::NegX))
                .up_axis(AxisEnum::from(DirectionXYZ::NegY))
                .merge_verts(true)
                .import_colors(PlyImportColors::None)
                .import_attributes(false)
                .build()?;
            imported.import(&ply_importer, &filepath)?;

            let mesh = Mesh::from_active(access)?;
            let mesh_data = mesh.bind(py);
            let object =
                Object::try_from_active(access)?.expect("PLY import must make its object active");
            let matrix_world = object
                .bind(py)
                .getattr("matrix_world")?
                .try_iter()?
                .map(|row| {
                    let row = row?;
                    Ok::<_, PyErr>([
                        row.get_item(0)?.extract::<f64>()?,
                        row.get_item(1)?.extract::<f64>()?,
                        row.get_item(2)?.extract::<f64>()?,
                        row.get_item(3)?.extract::<f64>()?,
                    ])
                })
                .collect::<Result<Vec<[f64; 4]>, _>>()?;
            assert_axis_mapping(&matrix_world, 0.5);
            assert_eq!(
                mesh_data.getattr("vertices")?.len()?,
                3,
                "merge_verts=true must merge the duplicate vertices"
            );
            assert!(
                mesh_data
                    .getattr("color_attributes")?
                    .call_method1("get", ("Col",))?
                    .is_none(),
                "import_colors=NONE must omit the Col layer"
            );
            assert!(
                mesh_data
                    .getattr("attributes")?
                    .call_method1("get", ("intensity",))?
                    .is_none(),
                "import_attributes=false must omit custom attributes"
            );
        }

        {
            let imported = BlendProject::empty(&session)?;
            set_metric_unit_scale(py, 0.1)?;
            let ply_importer = PlyImporter::builder()
                .global_scale(0.5)
                .use_scene_unit(false)
                .forward_axis(AxisEnum::from(DirectionXYZ::NegX))
                .up_axis(AxisEnum::from(DirectionXYZ::NegY))
                .merge_verts(false)
                .import_colors(PlyImportColors::Srgb)
                .import_attributes(false)
                .build()?;
            imported.import(&ply_importer, &filepath)?;

            let mesh = Mesh::from_active(access)?;
            let mesh_data = mesh.bind(py);
            let colors = mesh_data
                .getattr("color_attributes")?
                .call_method1("get", ("Col",))?;
            assert!(
                !colors.is_none(),
                "sRGB color import must create the Col layer"
            );
            let red = colors
                .getattr("data")?
                .get_item(0)?
                .getattr("color")?
                .get_item(0)?
                .extract::<f64>()?;
            assert!(
                (red - 0.215_860_56).abs() < 1e-5,
                "sRGB color import must linearize red=128/255 (got {red})"
            );
            assert!(
                (red - (128.0 / 255.0)).abs() > 0.1,
                "sRGB color import must differ from the unconverted linear channel"
            );
        }

        Ok(())
    }

    fn set_metric_unit_scale(py: Python<'_>, scale_length: f64) -> BlResult<()> {
        let scene = py.import("bpy")?.getattr("context")?.getattr("scene")?;
        let unit_settings = scene.getattr("unit_settings")?;
        unit_settings.setattr("system", "METRIC")?;
        unit_settings.setattr("scale_length", scale_length)?;
        Ok(())
    }

    fn assert_axis_mapping(matrix_world: &[[f64; 4]], scale: f64) {
        assert_eq!(matrix_world.len(), 4, "matrix_world must have four rows");
        for (input, expected) in [
            ([2.0, 0.0, 0.0], [0.0, -2.0 * scale, 0.0]),
            ([0.0, 2.0, 0.0], [0.0, 0.0, -2.0 * scale]),
            ([0.0, 0.0, 2.0], [2.0 * scale, 0.0, 0.0]),
        ] {
            let transformed = [
                matrix_world[0][0] * input[0]
                    + matrix_world[0][1] * input[1]
                    + matrix_world[0][2] * input[2]
                    + matrix_world[0][3],
                matrix_world[1][0] * input[0]
                    + matrix_world[1][1] * input[1]
                    + matrix_world[1][2] * input[2]
                    + matrix_world[1][3],
                matrix_world[2][0] * input[0]
                    + matrix_world[2][1] * input[1]
                    + matrix_world[2][2] * input[2]
                    + matrix_world[2][3],
            ];
            assert!(
                transformed.iter().zip(expected).all(|(actual, expected)| {
                    (*actual - expected).abs() <= 1e-5 * scale.max(1.0)
                }),
                "global scale {scale} and axis conversion must map {input:?} to {expected:?}; got {transformed:?}"
            );
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "nested per-scenario export helpers share one project fixture in a single scope"
    )]
    fn export(blend: &BlendProject) -> BlResult<()> {
        fn export_default(blend: &BlendProject) -> BlResult<()> {
            fn test_with<Exporter: BlendExport + Default>(
                blend: &BlendProject,
                dirpath: &Path,
            ) -> BlResult<()> {
                // Arrange
                let exporter = Exporter::default();
                let filepath = dirpath.join(format!("test.{}", exporter.extension()));

                // Act
                let result_filepath = blend.export(&exporter, &filepath)?;

                // Assert: the returned path matches the request AND names a real, non-empty file on
                // disk — guards against an exporter that returns a plausible path but writes nothing
                // (only OBJ/PNG are proven to write bytes elsewhere in the suite).
                assert_eq!(result_filepath, filepath);
                assert!(
                    result_filepath.exists(),
                    "exporter did not write {result_filepath:?}"
                );
                let written = fs::metadata(&result_filepath)?.len();
                assert!(written > 0, "exported file {result_filepath:?} is empty");
                Ok(())
            }

            // Arrange
            let tempdir = tempfile::tempdir().expect("create exporter output directory");
            let dirpath = tempdir.path();
            test_with::<AbcExporter>(blend, dirpath)?;
            test_with::<FbxExporter>(blend, dirpath)?;
            test_with::<GltfExporter>(blend, dirpath)?;
            test_with::<ObjExporter>(blend, dirpath)?;
            test_with::<PlyExporter>(blend, dirpath)?;
            test_with::<StlExporter>(blend, dirpath)?;
            test_with::<UsdExporter>(blend, dirpath)?;
            Ok(())
        }

        fn export_default_from_extension(blend: &BlendProject) -> BlResult<()> {
            fn test_with<Exporter: BlendExport + Default>(
                blend: &BlendProject,
                dirpath: &Path,
            ) -> BlResult<()> {
                // Arrange
                let filepath = dirpath.join(format!("test.{}", Exporter::EXTENSIONS[0]));

                // Act
                let result_filepath = blend.export_default(&filepath)?;

                // Assert
                assert_eq!(result_filepath, filepath);
                Ok(())
            }

            // Arrange
            let tempdir = tempfile::tempdir().expect("create exporter output directory");
            let dirpath = tempdir.path();
            test_with::<AbcExporter>(blend, dirpath)?;
            test_with::<FbxExporter>(blend, dirpath)?;
            test_with::<GltfExporter>(blend, dirpath)?;
            test_with::<ObjExporter>(blend, dirpath)?;
            test_with::<PlyExporter>(blend, dirpath)?;
            test_with::<StlExporter>(blend, dirpath)?;
            test_with::<UsdExporter>(blend, dirpath)?;
            Ok(())
        }

        fn export_with_builder(blend: &BlendProject) -> BlResult<()> {
            // Arrange
            let tempdir = tempfile::tempdir().expect("create exporter output directory");
            let dirpath = tempdir.path();
            let filepath = dirpath.join("test");

            macro_rules! test_with {
                ($exporter:ty) => {
                    // Arrange
                    let exporter = <$exporter>::builder().build()?;
                    let ext = exporter.extension().to_string();

                    // Act
                    let result_filepath = blend.export(&exporter, &filepath)?;

                    // Assert
                    assert_eq!(result_filepath, filepath.with_extension(ext));
                };
            }
            test_with!(AbcExporter);
            test_with!(FbxExporter);
            test_with!(GltfExporter);
            test_with!(ObjExporter);
            test_with!(PlyExporter);
            test_with!(StlExporter);
            test_with!(UsdExporter);
            Ok(())
        }

        fn export_invalid_filepath(blend: &BlendProject) {
            // Arrange
            let dir = tempfile::tempdir().expect("create invalid-export fixture directory");
            let dirpath = dir.path();

            // Act + Assert (invalid filepath - existing directory)
            let result = blend.export(&StlExporter::default(), dirpath);
            assert!(
                result.is_err(),
                "exporting to an existing directory must fail"
            );

            // Act + Assert (invalid filepath - invalid extension)
            let result = blend.export(&ObjExporter::default(), dirpath.join("test.stl"));
            assert!(
                result.is_err(),
                "an OBJ exporter must reject a .stl filepath"
            );

            // Act + Assert (invalid filepath - unsupported extension)
            let result = blend.export_default(dirpath.join("test.txt"));
            assert!(
                result.is_err(),
                "default export must reject an unsupported .txt extension"
            );

            // Act + Assert (invalid filepath - no extension)
            let result = blend.export_default(dirpath.join("test"));
            assert!(
                result.is_err(),
                "default export must reject a filepath without an extension"
            );
        }

        /// COLLADA (.dae) and X3D (.x3d) were removed in Blender 5.2; their exporters must
        /// report the format as unsupported instead of writing a file.
        fn export_removed_formats(blend: &BlendProject) {
            let dir = tempfile::tempdir().expect("create removed-exporter fixture directory");
            let dirpath = dir.path();

            assert!(
                blend
                    .export(&DaeExporter::default(), dirpath.join("test.dae"))
                    .is_err(),
                "the removed COLLADA exporter must report an unsupported format"
            );
            assert!(
                blend
                    .export(&X3dExporter::default(), dirpath.join("test.x3d"))
                    .is_err(),
                "the removed X3D exporter must report an unsupported format"
            );
        }

        // Act + Assert
        export_default(blend)?;
        export_default_from_extension(blend)?;
        export_with_builder(blend)?;
        export_invalid_filepath(blend);
        export_removed_formats(blend);

        Ok(())
    }
}
