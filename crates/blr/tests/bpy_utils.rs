//! Host and Blender runtime coverage for `bpy.utils` helpers.
//!
//! Host seam tests run normally. Live Blender cases require an embedded `bpy` and are ignored
//! in ordinary host runs; run them with `bash scripts/run_live_tests.sh --only bpy_utils` in the
//! bpy container.

#[cfg(test)]
#[path = "test_support/native_child.rs"]
mod native_child;

#[cfg(test)]
mod tests {
    use blr::bpy;
    use blr::bpy::utils::{
        RegistrationFunctions, ScriptRefresh, ScriptReload, ToolGrouping, ToolSeparator,
    };
    use blr::error::BlError;
    use blr::project::BlendProject;
    use blr::result::BlResult;
    use blr::runtime::BlenderSession;
    use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
    use pyo3::{Py, PyAny, Python, intern};
    use std::ffi::CString;
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::{Mutex, MutexGuard};
    use std::{env, fs};

    fn python_test_lock() -> MutexGuard<'static, ()> {
        static LOCK: Mutex<()> = Mutex::new(());
        LOCK.lock()
            .expect("Python test lock poisoned; embedded Python state may be unreliable")
    }

    #[test]
    fn execfile_passes_mod_as_a_keyword_and_executes_the_module() -> BlResult<()> {
        let _python = python_test_lock();
        let directory = tempfile::tempdir()?;
        let script = directory.path().join("blr_execfile_probe.py");
        fs::write(&script, b"exported_value = 42\n")?;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                r"from types import ModuleType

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
",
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
    fn load_scripts_passes_keyword_flags_to_python() -> BlResult<()> {
        // This host seam catches a regression where either keyword-only flag is passed
        // positionally. The isolated live fixture below covers actual script loading.
        let _python = python_test_lock();
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let globals = PyDict::new(py);
            let code = CString::new(
                r"from types import ModuleType

class Utils:
    def __init__(self):
        self.calls = []

    def load_scripts(self, *, reload_scripts=False, refresh_scripts=False):
        self.calls.append((reload_scripts, refresh_scripts))

fake_bpy = ModuleType('bpy')
fake_bpy.utils = Utils()
",
            )
            .expect("fake load_scripts source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let fake_bpy = globals
                .get_item("fake_bpy")?
                .ok_or_else(|| BlError::ValueError("fake bpy module was not created".to_owned()))?;
            let fake_utils = fake_bpy.getattr(intern!(py, "utils"))?;

            let sys = py.import(intern!(py, "sys"))?;
            let modules_object = sys.getattr(intern!(py, "modules"))?;
            let modules = modules_object
                .cast::<PyDict>()
                .map_err(|_| BlError::TypeError("sys.modules was not a dict".to_owned()))?;
            let previous = modules.get_item("bpy")?;
            modules.set_item("bpy", &fake_bpy)?;

            let result = (|| -> BlResult<()> {
                bpy::utils::load_scripts(py, ScriptReload::Reload, ScriptRefresh::All)?;
                bpy::utils::load_scripts(py, ScriptReload::Keep, ScriptRefresh::NewOnly)?;
                let calls = fake_utils
                    .getattr(intern!(py, "calls"))?
                    .extract::<Vec<(bool, bool)>>()?;
                assert_eq!(calls, [(true, false), (false, true)]);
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
    #[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
    fn bpy_utils_load_scripts_loads_fixture_and_reloads_in_order() -> BlResult<()> {
        const CHILD: &str = "BLR_TEST_LOAD_SCRIPTS_CHILD";
        if env::var_os(CHILD).is_none() {
            let directory = tempfile::tempdir()?;
            let startup = directory.path().join("startup");
            fs::create_dir(&startup)?;
            let events = directory.path().join("load_scripts_events.log");
            fs::write(&events, b"")?;

            fs::write(
                startup.join("blr_load_scripts_probe.py"),
                br#"import os

def _record(event):
    with open(os.environ["BLR_BPY_UTILS_LOAD_SCRIPTS_EVENTS"], "a", encoding="utf-8") as stream:
        stream.write(event + "\n")

def register():
    _record("register")

def unregister():
    _record("unregister")
"#,
            )?;

            // Configure child-only environment before the test harness and native threads start.
            let child = Command::new(env::current_exe()?)
                .args([
                    "--exact",
                    "tests::bpy_utils_load_scripts_loads_fixture_and_reloads_in_order",
                    "--ignored",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .env("BLENDER_SYSTEM_SCRIPTS", directory.path())
                .env("BLR_BPY_UTILS_LOAD_SCRIPTS_EVENTS", &events)
                .output()?;
            super::native_child::assert_passed(
                &child,
                "tests::bpy_utils_load_scripts_loads_fixture_and_reloads_in_order",
                "load-scripts child",
            )
            .unwrap_or_else(|error| panic!("{error}"));
            return Ok(());
        }
        let directory =
            PathBuf::from(env::var_os("BLENDER_SYSTEM_SCRIPTS").expect("child script directory"));
        let events = PathBuf::from(
            env::var_os("BLR_BPY_UTILS_LOAD_SCRIPTS_EVENTS").expect("child events path"),
        );

        Python::initialize();

        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            assert!(
                bpy::utils::script_paths(py)?
                    .iter()
                    .any(|path| path == &directory),
                "BLENDER_SYSTEM_SCRIPTS fixture must be visible to bpy.utils"
            );
            bpy::utils::refresh_script_paths(py)?;

            let read_events = || -> BlResult<Vec<String>> {
                Ok(fs::read_to_string(&events)?
                    .lines()
                    .map(str::to_owned)
                    .collect())
            };

            // Importing bpy registered the fixture exactly once.
            assert_eq!(read_events()?, ["register"]);

            // Refresh skips modules already present in sys.modules, leaving the fixture's
            // registration state untouched.
            bpy::utils::load_scripts(py, ScriptReload::Keep, ScriptRefresh::NewOnly)?;
            assert_eq!(read_events()?, ["register"]);

            // Reload first unregisters the prior module, then registers it again after the
            // source scan. The fixture writes only from these callbacks.
            bpy::utils::load_scripts(py, ScriptReload::Reload, ScriptRefresh::All)?;
            assert_eq!(read_events()?, ["register", "unregister", "register"]);
            Ok(())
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
        let directory = tempfile::tempdir()?;
        let script = directory.path().join("blr_live_execfile_probe.py");
        fs::write(&script, b"exported_value = 42\n")?;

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
        let directory = tempfile::tempdir()?;
        let image_file = directory.path().join("blr_blend_paths_source.png");
        fs::write(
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
        let directory = tempfile::tempdir()?;
        let module_path = directory.path().join("blr_live_module_probe.py");
        fs::write(&module_path, b"exported_value = 17\n")?;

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
                r"import bpy
class BlrQaOperator(bpy.types.Operator):
    bl_idname = 'wm.blr_qa_operator'
    bl_label = 'BLR QA Operator'
    def execute(self, context):
        return {'FINISHED'}
classes = (BlrQaOperator,)
",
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
            assert!(
                types.getattr(registered_type_name).is_ok(),
                "registered class should appear in bpy.types",
            );
            bpy::utils::unregister_class(py, &operator)?;
            assert!(
                types.getattr(registered_type_name).is_err(),
                "unregistered class should be absent from bpy.types",
            );

            let functions = bpy::utils::register_classes_factory(py, &classes)?;
            functions.register.call0()?;
            assert!(
                types.getattr(registered_type_name).is_ok(),
                "registered class should appear in bpy.types",
            );
            functions.unregister.call0()?;
            assert!(
                types.getattr(registered_type_name).is_err(),
                "unregistered class should be absent from bpy.types",
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
    fn bpy_utils_submodule_factory_registers_in_order_and_cleans_modules() -> BlResult<()> {
        let directory = tempfile::tempdir()?;
        let package_name = "blr_live_submodule_probe";
        let package = directory.path().join(package_name);
        fs::create_dir(&package)?;
        fs::write(package.join("__init__.py"), b"events = []\n")?;
        fs::write(
            package.join("first.py"),
            br#"import sys

def register():
    sys.modules[__package__].events.append("first.register")

def unregister():
    sys.modules[__package__].events.append("first.unregister")
"#,
        )?;
        fs::write(
            package.join("second.py"),
            br#"import sys

def register():
    sys.modules[__package__].events.append("second.register")

def unregister():
    sys.modules[__package__].events.append("second.unregister")
"#,
        )?;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let sys = py.import(intern!(py, "sys"))?;
            let sys_path = sys.getattr(intern!(py, "path"))?;
            let directory_string = directory.path().to_str().ok_or_else(|| {
                BlError::ValueError("temporary submodule path is not UTF-8".to_owned())
            })?;
            sys_path.call_method1(intern!(py, "insert"), (0, directory_string))?;

            let RegistrationFunctions {
                register,
                unregister,
            } = bpy::utils::register_submodule_factory(py, package_name, vec!["first", "second"])?;
            register.call0()?;

            let modules_object = sys.getattr(intern!(py, "modules"))?;
            let modules = modules_object
                .cast::<PyDict>()
                .map_err(|_| BlError::TypeError("sys.modules was not a dict".to_owned()))?;
            let package_module = modules.get_item(package_name)?.ok_or_else(|| {
                BlError::ValueError("submodule package was not imported".to_owned())
            })?;
            let events = package_module
                .getattr(intern!(py, "events"))?
                .extract::<Vec<String>>()?;
            assert_eq!(events, ["first.register", "second.register"]);
            assert!(
                modules
                    .get_item("blr_live_submodule_probe.first")?
                    .is_some(),
                "first registered submodule should be present in sys.modules",
            );
            assert!(
                modules
                    .get_item("blr_live_submodule_probe.second")?
                    .is_some(),
                "second registered submodule should be present in sys.modules",
            );

            unregister.call0()?;

            let events = package_module
                .getattr(intern!(py, "events"))?
                .extract::<Vec<String>>()?;
            assert_eq!(
                events,
                [
                    "first.register",
                    "second.register",
                    "second.unregister",
                    "first.unregister",
                ]
            );
            assert!(
                package_module.getattr(intern!(py, "first")).is_err(),
                "first submodule attribute should be removed from the package",
            );
            assert!(
                package_module.getattr(intern!(py, "second")).is_err(),
                "second submodule attribute should be removed from the package",
            );
            assert!(
                modules
                    .get_item("blr_live_submodule_probe.first")?
                    .is_none(),
                "first unregistered submodule should be absent from sys.modules",
            );
            assert!(
                modules
                    .get_item("blr_live_submodule_probe.second")?
                    .is_none(),
                "second unregistered submodule should be absent from sys.modules",
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
    fn bpy_utils_manual_map_hook_is_first_and_unregisters_cleanly() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let globals = PyDict::new(py);
            let code = CString::new(
                r"hook_calls = []

def blr_manual_map_hook():
    hook_calls.append('called')
    return ('https://example.invalid/blr-manual', [('BLR_QA', 'utility')])
",
            )
            .expect("manual map source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let hook = globals
                .get_item("blr_manual_map_hook")?
                .ok_or_else(|| BlError::ValueError("manual map hook was not created".to_owned()))?;

            bpy::utils::register_manual_map(py, &hook)?;
            let first = bpy::utils::manual_map(py)?.call_method0(intern!(py, "__next__"))?;
            let (prefix, mapping): (String, Vec<(String, String)>) = first.extract()?;
            assert_eq!(prefix, "https://example.invalid/blr-manual");
            assert_eq!(mapping, [("BLR_QA".to_owned(), "utility".to_owned())]);
            assert_eq!(
                globals
                    .get_item("hook_calls")?
                    .ok_or_else(|| BlError::ValueError("manual hook calls missing".to_owned()))?
                    .extract::<Vec<String>>()?,
                ["called"]
            );

            bpy::utils::unregister_manual_map(py, &hook)?;
            let first_after_unregister =
                bpy::utils::manual_map(py)?.call_method0(intern!(py, "__next__"))?;
            let (prefix_after_unregister, _): (String, Py<PyAny>) =
                first_after_unregister.extract()?;
            assert_ne!(
                prefix_after_unregister,
                "https://example.invalid/blr-manual"
            );
            assert_eq!(
                globals
                    .get_item("hook_calls")?
                    .ok_or_else(|| BlError::ValueError("manual hook calls missing".to_owned()))?
                    .extract::<Vec<String>>()?,
                ["called"]
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
    fn bpy_utils_tool_registration_preserves_group_separator_and_cleanup() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let globals = PyDict::new(py);
            let code = CString::new(
                r"import bpy
from bl_ui.space_toolsystem_common import ToolSelectPanelHelper

class BlrQaTool(bpy.types.WorkSpaceTool):
    bl_idname = 'blr_qa.utility_tool'
    bl_label = 'BLR QA Utility Tool'
    bl_space_type = 'VIEW_3D'
    bl_context_mode = 'OBJECT'

def tool_ids():
    tools = ToolSelectPanelHelper._tool_class_from_space_type('VIEW_3D')._tools['OBJECT']
    return [item.idname for item in ToolSelectPanelHelper._tools_flatten(tools) if item is not None]

def tool_tail_shape():
    tools = ToolSelectPanelHelper._tool_class_from_space_type('VIEW_3D')._tools['OBJECT']
    return (tools[-2] is None, isinstance(tools[-1], tuple), len(tools[-1]), tools[-1][0].idname)
",
            )
            .expect("tool registration source has no interior NUL");
            py.run(code.as_c_str(), Some(&globals), None)?;
            let tool = globals
                .get_item("BlrQaTool")?
                .ok_or_else(|| BlError::ValueError("tool class was not created".to_owned()))?;
            let tool_ids = globals
                .get_item("tool_ids")?
                .ok_or_else(|| BlError::ValueError("tool id helper was not created".to_owned()))?;
            let tool_tail_shape = globals.get_item("tool_tail_shape")?.ok_or_else(|| {
                BlError::ValueError("tool shape helper was not created".to_owned())
            })?;
            let before = tool_ids.call0()?.extract::<Vec<String>>()?;

            bpy::utils::register_tool(
                py,
                &tool,
                ToolSeparator::Before,
                ToolGrouping::WithPrevious,
            )?;
            let after = tool_ids.call0()?.extract::<Vec<String>>()?;
            assert_eq!(after, {
                let mut expected = before.clone();
                expected.push("blr_qa.utility_tool".to_owned());
                expected
            });
            assert_eq!(
                tool_tail_shape
                    .call0()?
                    .extract::<(bool, bool, usize, String)>()?,
                (true, true, 1, "blr_qa.utility_tool".to_owned())
            );
            assert!(
                tool.getattr(intern!(py, "_bl_tool")).is_ok(),
                "registered tool should have its Blender tool marker",
            );

            bpy::utils::unregister_tool(py, &tool)?;
            assert_eq!(tool_ids.call0()?.extract::<Vec<String>>()?, before);
            assert!(
                tool.getattr(intern!(py, "_bl_tool")).is_err(),
                "unregistered tool should not have its Blender tool marker",
            );
            Ok(())
        })
    }
}
