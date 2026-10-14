//! Host and Blender runtime coverage for `bpy.app` helpers.

use blr::prelude::*;
use blr::{BlError, BlResult, bpy};
use pyo3::{intern, prelude::*, types::PyDict};
use std::ffi::CString;
use std::sync::{Mutex, MutexGuard};

#[path = "test_support/native_child.rs"]
mod native_child;

fn python_test_lock() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    match LOCK.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

#[test]
fn set_binary_path_passes_a_utf8_string_to_python() -> BlResult<()> {
    let _python = python_test_lock();
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let globals = PyDict::new(py);
        let code = CString::new(
            r#"from types import ModuleType

class App:
    def __init__(self):
        self._binary_path = ''

    @property
    def binary_path(self):
        return self._binary_path

    @binary_path.setter
    def binary_path(self, value):
        if not isinstance(value, str):
            raise TypeError('binary_path requires str')
        self._binary_path = value

fake_bpy = ModuleType('bpy')
fake_bpy.app = App()
"#,
        )
        .expect("fake app source has no interior NUL");
        py.run(code.as_c_str(), Some(&globals), None)?;
        let fake_bpy = globals
            .get_item("fake_bpy")?
            .ok_or_else(|| BlError::ValueError("fake bpy module was not created".to_owned()))?;

        let sys = py.import(intern!(py, "sys"))?;
        let modules_object = sys.getattr(intern!(py, "modules"))?;
        let modules = modules_object
            .cast::<PyDict>()
            .map_err(|_| BlError::TypeError("sys.modules was not a dict".to_owned()))?;
        let previous = modules.get_item("bpy")?;
        modules.set_item("bpy", &fake_bpy)?;

        let result = (|| -> BlResult<()> {
            let expected = std::path::Path::new("/tmp/blr-binary-path");
            bpy::app::set_binary_path(py, expected)?;
            assert_eq!(bpy::app::binary_path(py)?, expected.to_path_buf());
            Ok(())
        })();

        match previous {
            Some(previous) => modules.set_item("bpy", previous)?,
            None => modules.del_item("bpy")?,
        }
        result
    })
}

#[cfg(unix)]
#[test]
fn set_binary_path_rejects_non_utf8_paths_before_python_assignment() -> BlResult<()> {
    use std::os::unix::ffi::OsStringExt;

    let _python = python_test_lock();
    let invalid = std::path::PathBuf::from(std::ffi::OsString::from_vec(vec![
        b'/', b'b', b'l', b'r', 0x80,
    ]));
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let error = bpy::app::set_binary_path(py, &invalid)
            .expect_err("non-UTF-8 paths must be rejected before entering Python");
        assert!(matches!(
            error,
            BlError::ValueError(message) if message.contains("Filepath is not valid UTF-8")
        ));
        Ok(())
    })
}

#[cfg(unix)]
#[test]
#[ignore = "requires a live bpy runtime; run with --ignored inside the bpy container"]
fn live_binary_path_assignment_and_autodetection_round_trip() -> BlResult<()> {
    use std::os::unix::fs::PermissionsExt;
    use tempfile::tempdir;

    const CHILD: &str = "BLR_TEST_BINARY_PATH_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let temp = tempdir()?;
        let fake_binary = temp.path().join("blender");
        std::fs::write(&fake_binary, b"#!/bin/sh\n")?;
        let mut permissions = std::fs::metadata(&fake_binary)?.permissions();
        permissions.set_mode(0o755);
        std::fs::set_permissions(&fake_binary, permissions)?;
        let mut search_path = vec![temp.path().to_path_buf()];
        if let Some(path) = std::env::var_os("PATH") {
            search_path.extend(std::env::split_paths(&path));
        }
        let new_path = std::env::join_paths(search_path)
            .map_err(|error| BlError::ValueError(format!("unable to construct PATH: {error}")))?;
        // The child starts with PATH configured before either Python or Blender starts threads.
        let child = std::process::Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "live_binary_path_assignment_and_autodetection_round_trip",
                "--ignored",
                "--nocapture",
            ])
            .env(CHILD, &fake_binary)
            .env("PATH", new_path)
            .output()?;
        native_child::assert_passed(
            &child,
            "live_binary_path_assignment_and_autodetection_round_trip",
            "binary-path child",
        )
        .unwrap_or_else(|error| panic!("{error}"));
        return Ok(());
    }
    let fake_binary = std::path::PathBuf::from(std::env::var_os(CHILD).expect("child binary path"));
    Python::initialize();
    Python::attach(|py| -> BlResult<()> {
        let session = BlenderSession::from_attached(py)?;
        let _blend = BlendProject::empty(&session)?;
        let original_binary_path = bpy::app::binary_path(py)?;
        let result = (|| -> BlResult<()> {
            let direct = std::path::Path::new("/tmp/blr-live-binary-path");
            bpy::app::set_binary_path(py, direct)?;
            assert_eq!(bpy::app::binary_path(py)?, direct.to_path_buf());

            let access = session.access(py)?;
            blr::utils::app::try_autoupdate_app_binary_path(access)?;
            assert_eq!(bpy::app::binary_path(py)?, fake_binary);
            Ok(())
        })();

        bpy::app::set_binary_path(py, &original_binary_path)?;
        result
    })
}
