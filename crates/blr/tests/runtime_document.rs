//! Runtime document epochs in fresh Blender child processes: opening, raw loads and failed loads
//! advance the epoch, embedded scripts never auto-run, and handler tampering invalidates safe access.

use blr::{BlError, BlResult, BlendProject, BlenderSession};
use pyo3::Python;
use pyo3::prelude::PyAnyMethods;
use pyo3::types::PyDict;
use std::cell::Cell;
use std::process::Command;
use std::{env, fs};

fn run_isolated_live_test(test_name: &str, child_variable: &str) {
    if env::var_os(child_variable).is_some() {
        return;
    }

    let output = Command::new(env::current_exe().expect("test binary path"))
        // Two harness threads keep Blender's direct stdout from splitting libtest's result line.
        .args(["--exact", test_name, "--ignored", "--test-threads=2"])
        .env(child_variable, "1")
        .output()
        .expect("run live test in an isolated process");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let details = format!("stdout:\n{stdout}\nstderr:\n{stderr}");
    assert!(
        output.status.success(),
        "isolated live test {test_name} failed: {details}"
    );
    assert!(
        stdout
            .lines()
            .any(|line| line.trim() == format!("test {test_name} ... ok")),
        "isolated process did not report the exact intended live test as passed: {details}"
    );
    let summaries = stdout
        .lines()
        .filter(|line| line.starts_with("test result:"))
        .collect::<Vec<_>>();
    assert_eq!(
        summaries.len(),
        1,
        "isolated live test summary missing or ambiguous: {details}"
    );
    assert!(
        summaries[0].starts_with("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured;"),
        "isolated process did not execute exactly one passing live test: {details}"
    );
}

#[test]
#[ignore = "requires a live bpy runtime; run in the Blender 5.3.0 container"]
fn empty_open_and_failed_load_update_document_epoch() -> BlResult<()> {
    const CHILD: &str = "BLR_RUNTIME_DOCUMENT_SAFE_LOAD_CHILD";
    if env::var_os(CHILD).is_none() {
        run_isolated_live_test("empty_open_and_failed_load_update_document_epoch", CHILD);
        return Ok(());
    }

    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let first = BlendProject::empty(&session)?;
        let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
        for list_name in ["load_pre", "load_post", "load_post_fail"] {
            let callback = handlers.getattr(list_name)?.get_item(0)?;
            assert!(
                callback.getattr("_bpy_persistent")?.is_none(),
                "{list_name} callback must retain Blender's None persistent marker"
            );
        }
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("epoch-source.blend");
        first.save(&source)?;

        let second = BlendProject::open(&session, &source)?;
        let stale_path = directory.path().join("stale.blend");
        assert!(
            matches!(first.save(&stale_path), Err(BlError::StaleDocument { .. })),
            "opening a document must stale the previous project"
        );

        let current_path = directory.path().join("epoch-current.blend");
        second.save(&current_path)?;

        let invalid = directory.path().join("invalid.blend");
        fs::write(&invalid, b"not a Blender file")?;
        assert!(
            BlendProject::open(&session, &invalid).is_err(),
            "invalid project open must fail"
        );
        assert!(
            matches!(
                second.save(&current_path),
                Err(BlError::StaleDocument { .. })
            ),
            "failed open must stale the previous project"
        );

        let recovered = BlendProject::attach_current(&session)?;
        let recovered_path = directory.path().join("epoch-recovered.blend");
        recovered.save(&recovered_path)?;
        assert!(
            recovered_path.is_file(),
            "recovered project must save to disk"
        );

        handlers.getattr("load_pre")?.call_method0("clear")?;
        assert!(
            matches!(
                session.with_python(|_| Ok(())),
                Err(BlError::DependencyError(_))
            ),
            "cleared load handler must invalidate safe access"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; run in the Blender 5.3.0 container"]
fn raw_load_stales_projects_and_can_be_attached_once() -> BlResult<()> {
    const CHILD: &str = "BLR_RUNTIME_DOCUMENT_RAW_LOAD_CHILD";
    if env::var_os(CHILD).is_none() {
        run_isolated_live_test("raw_load_stales_projects_and_can_be_attached_once", CHILD);
        return Ok(());
    }

    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let first = BlendProject::empty(&session)?;
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("raw-load-source.blend");
        first.save(&source)?;

        let kwargs = PyDict::new(py);
        kwargs.set_item(
            "filepath",
            source.to_str().expect("temporary path is UTF-8"),
        )?;
        py.import("bpy")?
            .getattr("ops")?
            .getattr("wm")?
            .getattr("open_mainfile")?
            .call((), Some(&kwargs))?;

        let stale_path = directory.path().join("raw-load-stale.blend");
        assert!(
            matches!(first.save(&stale_path), Err(BlError::StaleDocument { .. })),
            "raw load must stale the previous project"
        );
        let attached = BlendProject::attach_current(&session)?;
        assert!(
            matches!(
                BlendProject::attach_current(&session),
                Err(BlError::StaleDocument { .. })
            ),
            "current document must only be attached once"
        );
        let attached_path = directory.path().join("raw-load-attached.blend");
        attached.save(&attached_path)?;
        assert!(
            attached_path.is_file(),
            "attached project must save to disk"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; run in the Blender 5.3.0 container"]
fn raw_failed_load_invalidates_then_allows_attachment() -> BlResult<()> {
    const CHILD: &str = "BLR_RUNTIME_DOCUMENT_RAW_FAILED_LOAD_CHILD";
    if env::var_os(CHILD).is_none() {
        run_isolated_live_test("raw_failed_load_invalidates_then_allows_attachment", CHILD);
        return Ok(());
    }

    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let project = BlendProject::empty(&session)?;
        let directory = tempfile::tempdir()?;
        let invalid = directory.path().join("raw-invalid.blend");
        fs::write(&invalid, b"not a Blender file")?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(
            "filepath",
            invalid.to_str().expect("temporary path is UTF-8"),
        )?;
        assert!(
            py.import("bpy")?
                .getattr("ops")?
                .getattr("wm")?
                .getattr("open_mainfile")?
                .call((), Some(&kwargs))
                .is_err(),
            "raw open of an invalid file must fail"
        );

        let stale_path = directory.path().join("raw-failed-stale.blend");
        assert!(
            matches!(
                project.save(&stale_path),
                Err(BlError::StaleDocument { .. })
            ),
            "failed raw load must stale the previous project"
        );
        let attached = BlendProject::attach_current(&session)?;
        let recovered_path = directory.path().join("raw-failed-recovered.blend");
        attached.save(&recovered_path)?;
        assert!(
            recovered_path.is_file(),
            "attached project after failed load must save"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; run in the Blender 5.3.0 container"]
fn open_never_auto_runs_embedded_scripts() -> BlResult<()> {
    const CHILD: &str = "BLR_RUNTIME_DOCUMENT_NO_AUTORUN_CHILD";
    if env::var_os(CHILD).is_none() {
        run_isolated_live_test("open_never_auto_runs_embedded_scripts", CHILD);
        return Ok(());
    }

    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let project = BlendProject::empty(&session)?;
        // A registered text block runs on load whenever script auto-execution is enabled.
        py.run(
            c"import bpy
text = bpy.data.texts.new('blr_b123_autorun.py')
text.write('import sys\\nsys._blr_b123_autorun = True\\n')
text.use_module = True
",
            None,
            None,
        )?;
        let directory = tempfile::tempdir()?;
        let source = directory.path().join("autorun-source.blend");
        project.save(&source)?;

        let bpy = py.import("bpy")?;
        bpy.getattr("context")?
            .getattr("preferences")?
            .getattr("filepaths")?
            .setattr("use_scripts_auto_execute", true)?;
        let _opened = BlendProject::open(&session, &source)?;

        let sys = py.import("sys")?;
        assert!(
            !sys.hasattr("_blr_b123_autorun")?,
            "BlendProject::open must not auto-run embedded scripts"
        );
        let text = bpy
            .getattr("data")?
            .getattr("texts")?
            .get_item("blr_b123_autorun.py")?;
        assert!(
            text.getattr("use_module")?.extract::<bool>()?,
            "embedded script must remain registered"
        );
        let app = bpy.getattr("app")?;
        assert!(
            app.getattr("autoexec_fail")?.extract::<bool>()?,
            "auto execution failure must be reported"
        );
        assert!(
            app.getattr("autoexec_fail_message")?
                .extract::<String>()?
                .contains("blr_b123_autorun.py"),
            "auto execution failure must identify the embedded script"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; run in the Blender 5.3.0 container"]
fn persistent_handler_marker_change_invalidates_safe_access() -> BlResult<()> {
    const CHILD: &str = "BLR_RUNTIME_DOCUMENT_HANDLER_MARKER_CHILD";
    if env::var_os(CHILD).is_none() {
        run_isolated_live_test(
            "persistent_handler_marker_change_invalidates_safe_access",
            CHILD,
        );
        return Ok(());
    }

    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
        let callback = handlers.getattr("load_pre")?.get_item(0)?;
        assert!(
            callback.getattr("_bpy_persistent")?.is_none(),
            "handler marker must begin unset"
        );
        py.run(
            c"import sys\n\
registry = sys.modules['_blr_runtime_handlers']\n\
registry._blr_load_pre_callback._bpy_persistent = True\n",
            None,
            None,
        )?;

        let entered = Cell::new(false);
        let result = session.with_python(|_| {
            entered.set(true);
            Ok::<(), BlError>(())
        });
        assert!(
            matches!(
                result,
                Err(BlError::DependencyError(ref message))
                    if message.contains("persistent marker was changed")
            ),
            "marker mutation must invalidate safe entry: {result:?}"
        );
        assert!(
            !entered.get(),
            "invalid handler marker must block safe entry"
        );
        assert!(
            matches!(
                BlendProject::attach_current(&session),
                Err(BlError::DependencyError(_))
            ),
            "invalid handler marker must block project attachment"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; run in the Blender 5.3.0 container"]
fn replacing_handler_terminally_invalidates_safe_access() -> BlResult<()> {
    const CHILD: &str = "BLR_RUNTIME_DOCUMENT_HANDLER_REPLACEMENT_CHILD";
    if env::var_os(CHILD).is_none() {
        run_isolated_live_test(
            "replacing_handler_terminally_invalidates_safe_access",
            CHILD,
        );
        return Ok(());
    }

    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let _project = BlendProject::empty(&session)?;
        py.run(
            c"import bpy, sys\nregistry = sys.modules['_blr_runtime_handlers']\ndef replacement(*args, **kwargs):\n    return None\nhandlers = bpy.app.handlers.load_pre\nhandlers[handlers.index(registry._blr_load_pre_callback)] = replacement\n",
            None,
            None,
        )?;

        let entered = Cell::new(false);
        let result = session.with_python(|_| {
            entered.set(true);
            Ok::<(), BlError>(())
        });
        assert!(
            matches!(
                result,
                Err(BlError::DependencyError(ref message)) if message.contains("was removed")
            ),
            "replaced handler must invalidate safe access"
        );
        assert!(!entered.get(), "replaced handler must block safe entry");
        assert!(
            matches!(
                BlendProject::attach_current(&session),
                Err(BlError::DependencyError(_))
            ),
            "replaced handler must block project attachment"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; run in the Blender 5.3.0 container"]
fn duplicating_handler_terminally_invalidates_safe_access() -> BlResult<()> {
    const CHILD: &str = "BLR_RUNTIME_DOCUMENT_HANDLER_DUPLICATION_CHILD";
    if env::var_os(CHILD).is_none() {
        run_isolated_live_test(
            "duplicating_handler_terminally_invalidates_safe_access",
            CHILD,
        );
        return Ok(());
    }

    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let _project = BlendProject::empty(&session)?;
        py.run(
            c"import bpy, sys\nregistry = sys.modules['_blr_runtime_handlers']\nbpy.app.handlers.load_post.append(registry._blr_load_post_callback)\n",
            None,
            None,
        )?;

        let entered = Cell::new(false);
        let result = session.with_python(|_| {
            entered.set(true);
            Ok::<(), BlError>(())
        });
        assert!(
            matches!(
                result,
                Err(BlError::DependencyError(ref message)) if message.contains("duplicated")
            ),
            "duplicated handler must invalidate safe access"
        );
        assert!(!entered.get(), "duplicated handler must block safe entry");
        assert!(
            matches!(
                BlendProject::attach_current(&session),
                Err(BlError::DependencyError(_))
            ),
            "duplicated handler must block project attachment"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; run in the Blender 5.3.0 container"]
fn native_handler_binding_tamper_terminally_invalidates_safe_access() -> BlResult<()> {
    const CHILD: &str = "BLR_RUNTIME_DOCUMENT_NATIVE_BINDING_CHILD";
    if env::var_os(CHILD).is_none() {
        run_isolated_live_test(
            "native_handler_binding_tamper_terminally_invalidates_safe_access",
            CHILD,
        );
        return Ok(());
    }

    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let _project = BlendProject::empty(&session)?;
        py.run(
            c"import sys\nregistry = sys.modules['_blr_runtime_handlers']\nregistry._blr_load_post_callback.__globals__['_blr_native'] = lambda *args, **kwargs: None\n",
            None,
            None,
        )?;

        let entered = Cell::new(false);
        let result = session.with_python(|_| {
            entered.set(true);
            Ok::<(), BlError>(())
        });
        assert!(
            matches!(
                result,
                Err(BlError::DependencyError(ref message)) if message.contains("native binding changed")
            ),
            "changed native binding must invalidate safe access"
        );
        assert!(
            !entered.get(),
            "changed native binding must block safe entry"
        );
        assert!(
            matches!(
                BlendProject::attach_current(&session),
                Err(BlError::DependencyError(_))
            ),
            "changed native binding must block project attachment"
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; run in the Blender 5.3.0 container"]
fn extra_load_post_from_persistent_handler_is_ambiguous() -> BlResult<()> {
    const CHILD: &str = "BLR_RUNTIME_DOCUMENT_EXTRA_POST_CHILD";
    if env::var_os(CHILD).is_none() {
        run_isolated_live_test(
            "extra_load_post_from_persistent_handler_is_ambiguous",
            CHILD,
        );
        return Ok(());
    }

    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let _initial = BlendProject::empty(&session)?;
        py.run(
            c"import bpy

from _blr_runtime_handlers import _blr_load_post_callback
blr_extra_post_sent = False

@bpy.app.handlers.persistent
def blr_extra_load_post(filepath):
    global blr_extra_post_sent
    _blr_load_post_callback(filepath)
    blr_extra_post_sent = True

bpy.app.handlers.load_post.append(blr_extra_load_post)
",
            None,
            None,
        )?;

        // Real recursive Blender loads crash before the outer operator returns; the pure-bpy
        // reproduction lives under scripts/quarantine. Here a real load receives an extra
        // callback without recursively replacing native Blender document storage.
        let result = BlendProject::empty(&session);
        assert!(
            py.import("__main__")?
                .getattr("blr_extra_post_sent")?
                .extract::<bool>()?,
            "extra load handler must run during project transition"
        );
        assert!(
            result.is_err(),
            "extra load_post must make the outer project transition ambiguous"
        );
        let _recovered = BlendProject::attach_current(&session)?;
        Ok(())
    })
}
