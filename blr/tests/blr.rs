//! Run blr tests in a single thread.

#[cfg(test)]
mod tests {
    use blr::{
        export::{
            AbcExporter, BlendExport, DaeExporter, FbxExporter, GltfExporter, ObjExporter,
            PlyExporter, StlExporter, UsdExporter, X3dExporter,
        },
        prelude::*,
        BlResult, Object,
    };
    use pyo3::{prelude::PyAnyMethods, Python};
    use std::path::Path;
    use tempfile::tempdir;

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
            Ok(())
        })
    }

    fn thread_safety(py: Python) -> BlResult<()> {
        // Assert (any thread is compatible before the first instantiation)
        assert!(is_current_thread_bpy_safe());

        // Arrange + Act
        let blend1 = BlendProject::empty(py);
        let blend2 = BlendProject::empty(py);

        // Assert
        if let Err(e) = blend1 {
            panic!("Failed to instantiate BlendProject: {e}");
        }
        if let Err(e) = blend2 {
            panic!("Failed to instantiate BlendProject: {e}");
        }
        assert!(is_current_thread_bpy_safe());

        drop(blend1);
        drop(blend2);

        std::thread::spawn(|| {
            assert!(!is_current_thread_bpy_safe());
        })
        .join()
        .unwrap();

        Ok(())
    }

    fn parse_version(py: Python) -> BlResult<()> {
        // Act
        let version = bpy_version(py)?;
        let version_major = bpy_version_major(py)?;
        let version_minor = bpy_version_minor(py)?;
        let version_patch = bpy_version_patch(py)?;

        // Assert
        assert_eq!(version_major, version.major as u8);
        assert_eq!(version_minor, version.minor as u8);
        assert_eq!(version_patch, version.patch as u8);
        Ok(())
    }

    fn setup_scene(py: Python) -> BlResult<BlendProject> {
        let blend = BlendProject::empty(py)?;

        let _object = Object::new_mesh_primitive_cube(
            py,
            1.0,
            true,
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        )?;

        Ok(blend)
    }

    /// Exports a primitive to OBJ, then re-imports it into a fresh scene through the
    /// extension-based dispatch — exercising the import path and its filepath validation, which
    /// the rest of the live suite never touches.
    fn import_roundtrip(py: Python) -> BlResult<()> {
        // Arrange: a scene with a single cube, written to a temporary `.obj`.
        let blend = BlendProject::empty(py)?;
        let _cube = Object::new_mesh_primitive_cube(
            py,
            1.0,
            true,
            [0.0, 0.0, 0.0],
            [0.0, 0.0, 0.0],
            [1.0, 1.0, 1.0],
        )?;
        let dir = tempdir().unwrap();
        let filepath = dir.path().join("roundtrip.obj");
        blend.export(ObjExporter::default(), &filepath)?;

        // Act: a fresh empty scene, then extension-dispatched import of the just-written file.
        let reimported = BlendProject::empty(py)?;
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

    fn export(blend: &BlendProject) -> BlResult<()> {
        // Act + Assert
        export_default(blend)?;
        export_default_from_extension(blend)?;
        export_with_builder(blend)?;
        export_invalid_filepath(blend);
        export_removed_formats(blend);

        fn export_default(blend: &BlendProject) -> BlResult<()> {
            // Arrange
            let tempdir = tempdir().unwrap();
            let dirpath = tempdir.path();

            fn test_with<T: BlendExport + Default>(
                blend: &BlendProject,
                dirpath: &Path,
            ) -> BlResult<()> {
                // Arrange
                let exporter = T::default();
                let filepath = dirpath.join(format!("test.{}", exporter.extension()));

                // Act
                let result_filepath = blend.export(exporter, &filepath)?;

                // Assert
                assert_eq!(result_filepath, filepath);
                Ok(())
            }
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
            // Arrange
            let tempdir = tempdir().unwrap();
            let dirpath = tempdir.path();

            fn test_with<T: BlendExport + Default>(
                blend: &BlendProject,
                dirpath: &Path,
            ) -> BlResult<()> {
                // Arrange
                let filepath = dirpath.join(format!("test.{}", T::EXTENSIONS[0]));

                // Act
                let result_filepath = blend.export_default(&filepath)?;

                // Assert
                assert_eq!(result_filepath, filepath);
                Ok(())
            }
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
            let tempdir = tempdir().unwrap();
            let dirpath = tempdir.path();
            let filepath = dirpath.join("test");

            macro_rules! test_with {
                ($exporter:ty) => {
                    // Arrange
                    let exporter = <$exporter>::builder().build();
                    let ext = exporter.extension().to_string();

                    // Act
                    let result_filepath = blend.export(exporter, &filepath)?;

                    // Assert
                    assert_eq!(
                        result_filepath.to_str().unwrap(),
                        format!("{filepath}.{ext}", filepath = filepath.display(),)
                    );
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
            let dir = tempdir().unwrap();
            let dirpath = dir.path();

            // Act + Assert (invalid filepath - existing directory)
            let result = blend.export(StlExporter::default(), dirpath);
            assert!(result.is_err());

            // Act + Assert (invalid filepath - invalid extension)
            let result = blend.export(ObjExporter::default(), dirpath.join("test.stl"));
            assert!(result.is_err());

            // Act + Assert (invalid filepath - unsupported extension)
            let result = blend.export_default(dirpath.join("test.txt"));
            assert!(result.is_err());

            // Act + Assert (invalid filepath - no extension)
            let result = blend.export_default(dirpath.join("test"));
            assert!(result.is_err());
        }

        /// COLLADA (.dae) and X3D (.x3d) were removed in Blender 5.2; their exporters must
        /// report the format as unsupported instead of writing a file.
        fn export_removed_formats(blend: &BlendProject) {
            let dir = tempdir().unwrap();
            let dirpath = dir.path();

            assert!(blend
                .export(DaeExporter::default(), dirpath.join("test.dae"))
                .is_err());
            assert!(blend
                .export(X3dExporter::default(), dirpath.join("test.x3d"))
                .is_err());
        }

        Ok(())
    }
}
