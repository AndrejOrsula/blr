use blr::{BlError, BlResult, BlendProject, BlenderSession};
use pyo3::{Python, prelude::PyAnyMethods};
use tempfile::tempdir;

#[test]
#[ignore = "requires a live bpy runtime; run in the Blender 5.2 container"]
fn empty_open_and_failed_load_update_document_epoch() -> BlResult<()> {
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
        let directory = tempdir()?;
        let source = directory.path().join("epoch-source.blend");
        first.save(&source)?;

        let second = BlendProject::open(&session, &source)?;
        let stale_path = directory.path().join("stale.blend");
        assert!(matches!(
            first.save(&stale_path),
            Err(BlError::StaleDocument { .. })
        ));

        let current_path = directory.path().join("epoch-current.blend");
        second.save(&current_path)?;

        let invalid = directory.path().join("invalid.blend");
        std::fs::write(&invalid, b"not a Blender file")?;
        assert!(BlendProject::open(&session, &invalid).is_err());
        assert!(matches!(
            second.save(&current_path),
            Err(BlError::StaleDocument { .. })
        ));

        let recovered = BlendProject::attach_current(&session)?;
        let recovered_path = directory.path().join("epoch-recovered.blend");
        recovered.save(&recovered_path)?;
        assert!(recovered_path.is_file());

        handlers.getattr("load_pre")?.call_method0("clear")?;
        assert!(matches!(
            session.with_python(|_| Ok(())),
            Err(BlError::DependencyError(_))
        ));
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; run in the Blender 5.2 container"]
fn persistent_handler_marker_change_invalidates_safe_access() -> BlResult<()> {
    Python::initialize();
    Python::attach(|py| {
        let session = BlenderSession::from_attached(py)?;
        let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
        let callback = handlers.getattr("load_pre")?.get_item(0)?;
        assert!(callback.getattr("_bpy_persistent")?.is_none());
        py.run(
            c"import sys\n\
registry = sys.modules['_blr_runtime_handlers']\n\
registry._blr_load_pre_callback._bpy_persistent = True\n",
            None,
            None,
        )?;

        let entered = std::cell::Cell::new(false);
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
        assert!(!entered.get());
        Ok(())
    })
}

#[test]
#[ignore = "requires a live bpy runtime; run in the Blender 5.2 container"]
fn extra_load_post_from_persistent_handler_is_ambiguous() -> BlResult<()> {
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
                .extract::<bool>()?
        );
        assert!(
            result.is_err(),
            "extra load_post must make the outer project transition ambiguous"
        );
        let _recovered = BlendProject::attach_current(&session)?;
        Ok(())
    })
}
