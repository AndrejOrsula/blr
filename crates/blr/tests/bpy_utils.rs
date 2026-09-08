//! Host and Blender runtime coverage for `bpy.utils` helpers.
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `cargo test -p blr -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::prelude::*;
    use blr::{bpy, BlError, BlResult};
    use pyo3::{intern, prelude::*, types::PyDict};
    use std::ffi::CString;
    use std::path::Path;
    use std::sync::{Mutex, MutexGuard};
    use tempfile::tempdir;

    fn python_test_lock() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        match LOCK.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    #[test]
    fn execfile_passes_mod_as_a_keyword_and_executes_the_module() -> BlResult<()> {
        let _python = python_test_lock();
        let directory = tempdir()?;
        let script = directory.path().join("blr_execfile_probe.py");
        std::fs::write(&script, b"exported_value = 42\n")?;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                r#"from types import ModuleType

def execfile(filepath, *, mod=None):
    if not isinstance(filepath, str):
        raise TypeError('filepath must be str')
    with open(filepath, 'rb') as source:
        code = compile(source.read(), filepath, 'exec')
    exec(code, mod.__dict__)
    return mod

fake_bpy = ModuleType('bpy')
fake_bpy.utils = ModuleType('bpy.utils')
fake_bpy.utils.execfile = execfile
module = ModuleType('blr_execfile_module')
"#,
            )
            .expect("fake execfile source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let fake_bpy = globals
                .get_item("fake_bpy")?
                .ok_or_else(|| BlError::ValueError("fake bpy module was not created".to_owned()))?;
            let module = globals
                .get_item("module")?
                .ok_or_else(|| BlError::ValueError("test module was not created".to_owned()))?;

            let sys = py.import(intern!(py, "sys"))?;
            let modules_object = sys.getattr(intern!(py, "modules"))?;
            let modules = modules_object
                .cast::<PyDict>()
                .map_err(|_| BlError::TypeError("sys.modules was not a dict".to_owned()))?;
            let previous = modules.get_item("bpy")?;
            modules.set_item("bpy", &fake_bpy)?;

            let result = (|| -> BlResult<()> {
                let executed = bpy::utils::execfile(py, &script, &module)?;
                assert_eq!(executed.getattr("exported_value")?.extract::<i32>()?, 42);
                Ok(())
            })();

            match previous {
                Some(previous) => modules.set_item("bpy", previous)?,
                None => modules.del_item("bpy")?,
            }
            result
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn bpy_utils_path_queries() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;

            // Each read-only query must call into `bpy.utils` and extract to its declared type
            // (success via `?` is the assertion). Resource-type strings use documented values.
            let _ = bpy::utils::blend_paths(py)?;
            let user_config = bpy::utils::resource_path(py, "USER")?;
            assert!(
                !user_config.as_os_str().is_empty(),
                "USER resource_path should resolve to a non-empty path"
            );
            let user_scripts = bpy::utils::user_resource(py, "SCRIPTS")?;
            assert!(
                !user_scripts.as_os_str().is_empty(),
                "user_resource(SCRIPTS) should resolve to a non-empty path"
            );
            let _ = bpy::utils::system_resource(py, "SCRIPTS")?;
            let _ = bpy::utils::script_paths(py)?;
            let _ = bpy::utils::script_paths_pref(py)?;
            // `script_path_user` returns a single path (`Option<PathBuf>`), not a list — exercise
            // the corrected signature so a regression is caught here.
            let _ = bpy::utils::script_path_user(py)?;
            bpy::utils::refresh_script_paths(py)?;
            assert!(
                !bpy::utils::is_path_builtin(py, Path::new("/tmp"))?,
                "the system temp dir is not one of Blender's built-in paths"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
    fn bpy_utils_execfile_executes_a_temporary_module() -> BlResult<()> {
        let directory = tempdir()?;
        let script = directory.path().join("blr_live_execfile_probe.py");
        std::fs::write(&script, b"exported_value = 42\n")?;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let no_module = py.None();
            let executed = bpy::utils::execfile(py, &script, no_module.bind(py))?;
            assert_eq!(executed.getattr("exported_value")?.extract::<i32>()?, 42);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
    fn bpy_utils_blend_paths_reports_relative_external_file_paths() -> BlResult<()> {
        let directory = tempdir()?;
        let image_file = directory.path().join("blr_blend_paths_source.png");
        std::fs::write(
            &image_file,
            [
                0x89u8, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49,
                0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00,
                0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x44, 0x41, 0x54,
                0x78, 0x9c, 0x63, 0x60, 0x60, 0x60, 0x00, 0x00, 0x00, 0x04, 0x00, 0x01, 0xe6, 0x26,
                0x05, 0x9b, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
            ],
        )?;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let images = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "images"))?;
            let image_path = image_file.to_str().ok_or_else(|| {
                BlError::ValueError("temporary image path is not UTF-8".to_owned())
            })?;
            let image = images.call_method1(intern!(py, "load"), (image_path,))?;
            image.setattr(intern!(py, "filepath"), "//blr-relative-external.png")?;
            let paths = bpy::utils::blend_paths(py)?;
            images.call_method1(intern!(py, "remove"), (&image,))?;
            assert!(
                paths
                    .iter()
                    .any(|path| path == Path::new("//blr-relative-external.png")),
                "blend_paths must preserve relative external paths"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
    fn bpy_utils_modules_from_path_imports_modules_and_tracks_names() -> BlResult<()> {
        let directory = tempdir()?;
        let module_path = directory.path().join("blr_live_module_probe.py");
        std::fs::write(&module_path, b"exported_value = 17\n")?;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let sys = py.import(intern!(py, "sys"))?;
            let sys_path = sys.getattr(intern!(py, "path"))?;
            let directory_string = directory.path().to_str().ok_or_else(|| {
                BlError::ValueError("temporary module path is not UTF-8".to_owned())
            })?;
            sys_path.call_method1(intern!(py, "insert"), (0, directory_string))?;

            let modules = bpy::utils::modules_from_path(py, directory.path())?;
            let module = modules
                .iter()
                .find(|module| {
                    module
                        .getattr(intern!(py, "__name__"))
                        .and_then(|name| name.extract::<String>())
                        .is_ok_and(|name| name == "blr_live_module_probe")
                })
                .ok_or_else(|| {
                    BlError::ValueError("temporary module was not imported".to_owned())
                })?;
            assert_eq!(
                module
                    .getattr(intern!(py, "exported_value"))?
                    .extract::<i32>()?,
                17
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
    fn bpy_utils_registration_helpers_register_and_unregister_operator_classes() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let globals = PyDict::new(py);
            let code = CString::new(
                r#"import bpy
class BlrQaOperator(bpy.types.Operator):
    bl_idname = 'wm.blr_qa_operator'
    bl_label = 'BLR QA Operator'
    def execute(self, context):
        return {'FINISHED'}
classes = (BlrQaOperator,)
"#,
            )
            .expect("operator source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let operator = globals
                .get_item("BlrQaOperator")?
                .ok_or_else(|| BlError::ValueError("operator class was not created".to_owned()))?;
            let classes = globals.get_item("classes")?.ok_or_else(|| {
                BlError::ValueError("operator classes were not created".to_owned())
            })?;
            let types = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "types"))?;
            let registered_type_name = intern!(py, "WM_OT_blr_qa_operator");

            bpy::utils::register_class(py, &operator)?;
            assert!(types.getattr(registered_type_name).is_ok());
            bpy::utils::unregister_class(py, &operator)?;
            assert!(types.getattr(registered_type_name).is_err());

            let factory = bpy::utils::register_classes_factory(py, &classes)?;
            let register = factory.get_item(0)?;
            let unregister = factory.get_item(1)?;
            register.call0()?;
            assert!(types.getattr(registered_type_name).is_ok());
            unregister.call0()?;
            assert!(types.getattr(registered_type_name).is_err());
            Ok(())
        })
    }
}
