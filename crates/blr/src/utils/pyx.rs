//! Shared raw-pyo3 idioms used across the hand type layer, kept in one place so the
//! `Ext` modules don't each re-implement them.
use pyo3::{intern, prelude::*, types::PyDict, Bound};

use crate::result::Result;

/// Runs a guarded operation whose cleanup must always execute.
///
/// The caller runs the primary body and cleanup unconditionally, then combines their results here.
/// When both fail, the returned [`crate::error::BlError::PrimaryAndCleanup`] retains both
/// diagnostics instead of silently discarding the secondary cleanup failure.
pub(crate) fn finish_with_cleanup<T>(primary: Result<T>, cleanup: Result<()>) -> Result<T> {
    match (primary, cleanup) {
        (Err(primary), Err(cleanup)) => {
            tracing::warn!(
                primary_error = %primary,
                cleanup_error = %cleanup,
                "cleanup failed after primary operation failed; preserving both errors",
            );
            Err(crate::error::BlError::PrimaryAndCleanup {
                primary: Box::new(primary),
                cleanup: Box::new(cleanup),
            })
        }
        (Err(primary), Ok(())) => Err(primary),
        (Ok(_value), Err(cleanup)) => {
            tracing::warn!(
                cleanup_error = %cleanup,
                "cleanup failed; cleanup error returned",
            );
            Err(cleanup)
        }
        (Ok(value), Ok(())) => Ok(value),
    }
}

/// Reads `len` floats from `collection.foreach_get` into an `array.array('f')` out-buffer
/// (a Rust `Vec` passed to `foreach_get` is not filled in place). `attr = Some(name)` uses
/// the two-argument form for a collection of structs (e.g. mesh `vertices`,
/// `foreach_get("co", buf)`); `attr = None` uses the single-argument form for a flat
/// property array (e.g. `image.pixels`, `foreach_get(buf)`).
pub(crate) fn foreach_get_f32<'py>(
    collection: &Bound<'py, PyAny>,
    py: Python<'py>,
    attr: Option<&str>,
    len: usize,
) -> Result<Vec<f32>> {
    let buf = py
        .import(intern!(py, "array"))?
        .call_method1(intern!(py, "array"), ("f", vec![0.0f32; len]))?;
    match attr {
        Some(name) => {
            collection.call_method1(intern!(py, "foreach_get"), (name, &buf))?;
        }
        None => {
            collection.call_method1(intern!(py, "foreach_get"), (&buf,))?;
        }
    }
    Ok(buf.extract::<Vec<f32>>()?)
}

/// `collection.get(key)` → `Some(extract::<T>())`, or `None` when the key is absent
/// (the value is Python `None`). Works for both bpy prop-collections and id-property
/// mappings.
pub(crate) fn get_opt<'py, T>(
    collection: &Bound<'py, PyAny>,
    py: Python<'py>,
    key: &str,
) -> Result<Option<T>>
where
    T: for<'a> FromPyObject<'a, 'py>,
{
    let value = collection.call_method1(intern!(py, "get"), (key,))?;
    if value.is_none() {
        Ok(None)
    } else {
        Ok(Some(value.extract::<T>().map_err(Into::<PyErr>::into)?))
    }
}

/// Stable Blender RNA identity from `bpy_struct.as_pointer()`.
///
/// Collection iteration may create a fresh Python wrapper for the same RNA value, so Python
/// wrapper identity (`is`) is not a valid ownership or membership proof.
pub(crate) fn rna_pointer(value: &Bound<'_, PyAny>) -> Result<usize> {
    Ok(value
        .call_method0(intern!(value.py(), "as_pointer"))?
        .extract::<usize>()?)
}

/// Flattens `rows` of `K`-element f32 arrays into one row-major `Vec<f32>`, for feeding
/// `foreach_set`.
pub(crate) fn flatten<const K: usize>(rows: &[[f32; K]]) -> Vec<f32> {
    rows.iter().flatten().copied().collect()
}

/// A `bpy.context.temp_override` kwargs dict targeting a single object as the active +
/// sole selected object — the context most object-scoped `bpy.ops` operators read.
pub(crate) fn single_object_override<'py>(
    py: Python<'py>,
    object: &Bound<'py, PyAny>,
) -> Result<Bound<'py, PyDict>> {
    let overrides = PyDict::new(py);
    overrides.set_item(intern!(py, "object"), object)?;
    overrides.set_item(intern!(py, "active_object"), object)?;
    overrides.set_item(intern!(py, "selected_objects"), vec![object])?;
    overrides.set_item(intern!(py, "selected_editable_objects"), vec![object])?;
    Ok(overrides)
}

/// The active scene's master collection (`bpy.context.scene.collection`).
pub(crate) fn scene_master_collection(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "context"))?
        .getattr(intern!(py, "scene"))?
        .getattr(intern!(py, "collection"))?)
}

#[cfg(test)]
mod tests {
    use super::{finish_with_cleanup, flatten};
    use crate::BlError;

    #[test]
    fn flatten_is_row_major() {
        assert_eq!(
            flatten(&[[1.0f32, 2.0, 3.0], [4.0, 5.0, 6.0]]),
            vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]
        );
        assert_eq!(flatten::<2>(&[]), Vec::<f32>::new());
    }

    #[test]
    fn cleanup_combination_preserves_both_errors() {
        let primary = BlError::ValueError("primary".to_owned());
        let cleanup = BlError::ValueError("cleanup".to_owned());
        let result = finish_with_cleanup::<()>(Err(primary), Err(cleanup));
        match result {
            Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                assert!(matches!(*primary, BlError::ValueError(message) if message == "primary"));
                assert!(matches!(*cleanup, BlError::ValueError(message) if message == "cleanup"));
            }
            other => panic!("expected both cleanup errors to be retained, got {other:?}"),
        }

        let cleanup = BlError::ValueError("cleanup".to_owned());
        let result = finish_with_cleanup(Ok(42), Err(cleanup));
        assert!(matches!(
            result,
            Err(BlError::ValueError(message)) if message == "cleanup"
        ));
        assert_eq!(finish_with_cleanup(Ok(42), Ok(())).unwrap(), 42);
    }

    #[test]
    fn cleanup_failure_events_follow_the_tracing_contract() {
        use crate::utils::test_tracing::with_capture;
        use tracing::Level;

        // Dual failure: one warning that names both diagnostics.
        let (result, log) = with_capture(|| {
            finish_with_cleanup::<()>(
                Err(BlError::ValueError("primary boom".to_owned())),
                Err(BlError::ValueError("cleanup boom".to_owned())),
            )
        });
        result.expect_err("dual failure must fail");
        assert_eq!(
            log.event_messages(),
            ["cleanup failed after primary operation failed; preserving both errors"]
        );
        let event = &log.events[0];
        assert_eq!(event.level, Level::WARN);
        assert_eq!(event.field_keys(), ["primary_error", "cleanup_error"]);
        assert!(event
            .field("primary_error")
            .unwrap()
            .contains("primary boom"));
        assert!(event
            .field("cleanup_error")
            .unwrap()
            .contains("cleanup boom"));

        // Cleanup-only failure: the diagnostic keeps the `cleanup_error` key.
        let (result, log) = with_capture(|| {
            finish_with_cleanup(Ok(7), Err(BlError::ValueError("cleanup boom".to_owned())))
        });
        result.expect_err("cleanup failure must fail");
        assert_eq!(
            log.event_messages(),
            ["cleanup failed; cleanup error returned"]
        );
        let event = &log.events[0];
        assert_eq!(event.level, Level::WARN);
        assert_eq!(event.field_keys(), ["cleanup_error"]);
        assert!(event
            .field("cleanup_error")
            .unwrap()
            .contains("cleanup boom"));

        // Primary-only failure and full success stay silent: the primary error is owned by the
        // failing operation's own seam, not by this combinator.
        let (_, log) = with_capture(|| {
            let primary_only = finish_with_cleanup::<()>(
                Err(BlError::ValueError("primary boom".to_owned())),
                Ok(()),
            );
            primary_only.expect_err("primary failure must fail");
            finish_with_cleanup(Ok(1), Ok(())).expect("success must succeed")
        });
        assert!(
            log.events.is_empty(),
            "silent paths must not emit events: {log:?}"
        );
    }
}
