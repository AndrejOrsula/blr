//! Shared raw-pyo3 idioms used across the hand type layer, kept in one place so the
//! `Ext` modules don't each re-implement them.
use pyo3::intern;
use pyo3::prelude::{Bound, FromPyObject, PyAny, PyErr, Python};
use pyo3::types::{PyAnyMethods, PyBytes, PyDict, PyDictMethods};

use crate::foundation::error::BlError;
use crate::foundation::result::Result;

/// Runs a guarded operation whose cleanup must always execute.
///
/// The caller runs the primary body and cleanup unconditionally, then combines their results here.
/// When both fail, the returned [`crate::error::BlError::PrimaryAndCleanup`] retains both
/// diagnostics instead of silently discarding the secondary cleanup failure.
pub(crate) fn finish_with_cleanup<T>(primary: Result<T>, cleanup: Result<()>) -> Result<T> {
    match cleanup {
        Ok(()) => primary,
        Err(cleanup) => Err(fail_cleanup(primary, cleanup)),
    }
}

/// Combines a failed cleanup with the primary outcome; the result is an error by type.
///
/// A successful primary yields the cleanup error itself, and a failed one is paired with it by
/// [`primary_and_cleanup`].
pub(crate) fn fail_cleanup<T>(primary: Result<T>, cleanup: BlError) -> BlError {
    match primary {
        Err(primary) => primary_and_cleanup(primary, cleanup),
        Ok(_value) => {
            tracing::warn!(
                cleanup_category = cleanup.tracing_category(),
                "cleanup failed; cleanup error returned",
            );
            cleanup
        }
    }
}

/// Pairs a primary failure with the cleanup failure that followed it, keeping both diagnostics.
pub(crate) fn primary_and_cleanup(primary: BlError, cleanup: BlError) -> BlError {
    tracing::warn!(
        primary_category = primary.tracing_category(),
        cleanup_category = cleanup.tracing_category(),
        "cleanup failed after primary operation failed; preserving both errors",
    );
    BlError::PrimaryAndCleanup {
        primary: Box::new(primary),
        cleanup: Box::new(cleanup),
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
    let buf = new_zeroed_array(py, "f", len, size_of::<f32>())?;
    match attr {
        Some(name) => {
            collection.call_method1(intern!(py, "foreach_get"), (name, &buf))?;
        }
        None => {
            collection.call_method1(intern!(py, "foreach_get"), (&buf,))?;
        }
    }
    let raw: Vec<u8> = buf.call_method0(intern!(py, "tobytes"))?.extract()?;
    let expected_bytes = len.checked_mul(size_of::<f32>()).ok_or_else(|| {
        BlError::ValueError("foreach buffer byte length overflows usize".to_owned())
    })?;
    ensure_exact_byte_len(raw.len(), expected_bytes, "f32 foreach")?;
    let mut values = try_result_vec(len, "f32 foreach")?;
    values.extend(
        raw.as_chunks::<{ size_of::<f32>() }>()
            .0
            .iter()
            .map(|&bytes| f32::from_ne_bytes(bytes)),
    );
    Ok(values)
}

/// Allocates an `array.array` of `len` zeroed items of `typecode` from a byte buffer.
///
/// Building the array from `bytes` instead of a Python list of `len` numbers avoids creating and
/// destroying one Python object per element, and reading it back with `tobytes` avoids creating
/// one more per element. `array.array` stores machine-native values, so the caller's
/// `from_ne_bytes` split reproduces exactly what element-wise extraction produced. Measured on
/// 2026-09-03: reading 1,048,576 vertex positions fell from 131 ms to 27 ms.
fn new_zeroed_array<'py>(
    py: Python<'py>,
    typecode: &str,
    len: usize,
    width: usize,
) -> Result<Bound<'py, PyAny>> {
    let bytes = len.checked_mul(width).ok_or_else(|| {
        BlError::ValueError("foreach buffer byte length overflows usize".to_owned())
    })?;
    if bytes > isize::MAX as usize {
        return Err(BlError::ValueError(
            "foreach buffer byte length exceeds Python's maximum size".to_owned(),
        ));
    }
    let mut storage = Vec::new();
    storage
        .try_reserve_exact(bytes)
        .map_err(|_| BlError::ValueError("unable to allocate foreach buffer".to_owned()))?;
    storage.resize(bytes, 0_u8);
    let zeroed = PyBytes::new(py, &storage);
    let array = py
        .import(intern!(py, "array"))?
        .call_method1(intern!(py, "array"), (typecode, zeroed))?;
    ensure_array_itemsize(&array, width)?;
    Ok(array)
}

fn ensure_array_itemsize(buf: &Bound<'_, PyAny>, expected: usize) -> Result<()> {
    let actual: usize = buf.getattr(intern!(buf.py(), "itemsize"))?.extract()?;
    if actual != expected {
        return Err(BlError::ValueError(format!(
            "foreach buffer itemsize is {actual} byte(s); expected {expected}"
        )));
    }
    Ok(())
}

fn ensure_exact_byte_len(actual: usize, expected: usize, what: &str) -> Result<()> {
    if actual != expected {
        return Err(BlError::ValueError(format!(
            "{what} buffer has {actual} byte(s); expected exactly {expected}"
        )));
    }
    Ok(())
}

/// Allocates a zeroed native `array.array` for callers outside this module.
pub(crate) fn new_zeroed_i32_array(py: Python<'_>, len: usize) -> Result<Bound<'_, PyAny>> {
    new_zeroed_array(py, "i", len, size_of::<i32>())
}

/// Builds `array.array("f", ...)` holding the machine representation of `values`.
///
/// `foreach_set` accepts any sequence, but a Rust slice converts into a Python list of one float
/// object per element. Handing Blender a native array instead moves the same bytes without those
/// objects: the 2026-09-03 measurement recorded a 2,048 x 2,048 RGBA float image write
/// falling from 427 ms to 104 ms, and smaller writes improving by up to 20x.
pub(crate) fn native_f32_array<'py>(py: Python<'py>, values: &[f32]) -> Result<Bound<'py, PyAny>> {
    let mut bytes = try_result_vec(size_of_val(values), "pixel staging")?;
    for value in values {
        bytes.extend_from_slice(&value.to_ne_bytes());
    }
    Ok(py
        .import(intern!(py, "array"))?
        .call_method1(intern!(py, "array"), ("f", PyBytes::new(py, &bytes)))?)
}

/// Allocates a zeroed native `array.array` of signed bytes for boolean readback.
pub(crate) fn new_zeroed_i8_array(py: Python<'_>, len: usize) -> Result<Bound<'_, PyAny>> {
    new_zeroed_array(py, "b", len, size_of::<i8>())
}

/// Reads an `array.array` of machine-native `i32` values back into Rust.
pub(crate) fn array_to_i32_vec(buf: &Bound<'_, PyAny>) -> Result<Vec<i32>> {
    let width = size_of::<i32>();
    ensure_array_itemsize(buf, width)?;
    let raw: Vec<u8> = buf.call_method0(intern!(buf.py(), "tobytes"))?.extract()?;
    if !raw.len().is_multiple_of(width) {
        return Err(BlError::ValueError(format!(
            "i32 foreach buffer has {} byte(s), not a multiple of itemsize {width}",
            raw.len()
        )));
    }
    let mut values = try_result_vec(raw.len() / width, "i32 foreach")?;
    values.extend(
        raw.chunks_exact(width)
            .map(|chunk| i32::from_ne_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])),
    );
    Ok(values)
}

fn try_result_vec<T>(len: usize, what: &str) -> Result<Vec<T>> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(len)
        .map_err(|_| BlError::ValueError(format!("unable to allocate {what} result")))?;
    Ok(values)
}

/// `collection.get(key)` → `Some(extract::<T>())`, or `None` when the key is absent
/// (the value is Python `None`). Works for both bpy prop-collections and id-property
/// mappings.
pub(crate) fn get_optional<'py, T>(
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
    use crate::foundation::error::BlError;
    use crate::foundation::result;
    use pyo3::intern;
    use pyo3::prelude::{Bound, PyAny, Python};
    use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
    use std::ffi::CString;

    #[test]
    fn foreach_buffers_preserve_native_values_and_empty_lengths() {
        Python::initialize();
        Python::attach(|py| -> result::Result<()> {
            let floats = fake_collection(py, "out.extend([1.25, -2.5])");
            assert_eq!(
                super::foreach_get_f32(&floats, py, Some("co"), 2)?,
                [1.25, -2.5]
            );
            let empty = fake_collection(py, "pass");
            assert_eq!(
                super::foreach_get_f32(&empty, py, Some("co"), 0)?,
                Vec::<f32>::new()
            );

            let ints = super::new_zeroed_i32_array(py, 2)?;
            let zeroed_ints: Vec<u8> = ints.call_method0(intern!(py, "tobytes"))?.extract()?;
            assert_eq!(zeroed_ints, [0; 8]);
            let values = py
                .import(intern!(py, "array"))?
                .call_method1(intern!(py, "array"), ("i", vec![i32::MIN, i32::MAX]))?;
            assert_eq!(super::array_to_i32_vec(&values)?, [i32::MIN, i32::MAX]);
            assert_eq!(
                super::array_to_i32_vec(&super::new_zeroed_i32_array(py, 0)?)?,
                Vec::<i32>::new()
            );

            let bytes = super::new_zeroed_i8_array(py, 2)?;
            let zeroed_bytes: Vec<u8> = bytes.call_method0(intern!(py, "tobytes"))?.extract()?;
            assert_eq!(zeroed_bytes, [0; 2]);
            assert_eq!(
                bytes.getattr(intern!(py, "itemsize"))?.extract::<usize>()?,
                1
            );
            assert_eq!(
                ints.getattr(intern!(py, "itemsize"))?.extract::<usize>()?,
                4
            );
            Ok(())
        })
        .expect("Python buffer round trips must succeed");
    }

    #[test]
    fn native_f32_staging_preserves_bytes_and_reports_capacity_failure() {
        Python::initialize();
        Python::attach(|py| -> result::Result<()> {
            let values = [1.25_f32, -2.5, -0.0];
            let array = super::native_f32_array(py, &values)?;
            let actual: Vec<u8> = array.call_method0(intern!(py, "tobytes"))?.extract()?;
            let expected: Vec<u8> = values
                .iter()
                .flat_map(|value| value.to_ne_bytes())
                .collect();
            assert_eq!(actual, expected);
            assert_eq!(
                array.getattr(intern!(py, "itemsize"))?.extract::<usize>()?,
                4
            );
            Ok(())
        })
        .expect("native array staging checks must succeed");

        assert!(
            matches!(
                super::try_result_vec::<u8>(usize::MAX, "pixel staging"),
                Err(BlError::ValueError(message)) if message == "unable to allocate pixel staging result"
            ),
            "oversized pixel staging allocation must fail"
        );
    }

    fn fake_collection<'py>(py: Python<'py>, body: &str) -> Bound<'py, PyAny> {
        let globals = PyDict::new(py);
        let source = format!(
            "class FakeCollection:\n    def foreach_get(self, _attr, out):\n        del out[:]\n        {body}\n"
        );
        py.run(
            CString::new(source)
                .expect("fake collection source has no NUL")
                .as_c_str(),
            Some(&globals),
            None,
        )
        .expect("define fake collection");
        globals
            .get_item("FakeCollection")
            .expect("class lookup")
            .expect("class defined")
            .call0()
            .expect("construct fake collection")
    }

    #[test]
    fn foreach_readback_rejects_mutated_length_and_wrong_itemsize() {
        Python::initialize();
        Python::attach(|py| -> result::Result<()> {
            let extra_float = fake_collection(py, "out.extend([1.0, 2.0, 3.0])");
            assert!(matches!(
                super::foreach_get_f32(&extra_float, py, Some("co"), 2),
                Err(BlError::ValueError(message)) if message.contains("has 12 byte(s); expected exactly 8")
            ), "extra foreach values must be rejected");
            let short_float = fake_collection(py, "out.append(1.0)");
            assert!(matches!(
                super::foreach_get_f32(&short_float, py, Some("co"), 2),
                Err(BlError::ValueError(message)) if message.contains("has 4 byte(s); expected exactly 8")
            ), "short foreach values must be rejected");

            assert!(matches!(
                super::new_zeroed_array(py, "b", 1, 4),
                Err(BlError::ValueError(message)) if message.contains("itemsize is 1 byte(s); expected 4")
            ), "array itemsize mismatch must be rejected");
            Ok(())
        })
        .expect("mutated buffer checks must succeed");
    }

    #[test]
    fn i32_readback_rejects_trailing_bytes_and_huge_counts() {
        Python::initialize();
        Python::attach(|py| -> result::Result<()> {
            let malformed = PyDict::new(py);
            py.run(
                CString::new(
                    "class Malformed:\n    itemsize = 4\n    def tobytes(self): return b'abc'\n",
                )
                .expect("malformed class source has no NUL")
                .as_c_str(),
                Some(&malformed),
                None,
            )?;
            let value = malformed
                .get_item("Malformed")?
                .expect("class defined")
                .call0()?;
            assert!(
                matches!(
                    super::array_to_i32_vec(&value),
                    Err(BlError::ValueError(message)) if message.contains("not a multiple")
                ),
                "trailing i32 readback bytes must be rejected"
            );
            assert!(
                matches!(
                    super::new_zeroed_i32_array(py, usize::MAX),
                    Err(BlError::ValueError(message)) if message.contains("overflows")
                ),
                "overflowing i32 array length must be rejected"
            );
            Ok(())
        })
        .expect("i32 readback checks must succeed");
    }

    #[test]
    fn flatten_is_row_major() {
        assert_eq!(
            super::flatten(&[[1.0f32, 2.0, 3.0], [4.0, 5.0, 6.0]]),
            vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0]
        );
        assert_eq!(super::flatten::<2>(&[]), Vec::<f32>::new());
    }

    #[test]
    fn cleanup_combination_preserves_both_errors() {
        let primary = BlError::ValueError("primary".to_owned());
        let cleanup = BlError::ValueError("cleanup".to_owned());
        let result = super::finish_with_cleanup::<()>(Err(primary), Err(cleanup));
        match result {
            Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                assert!(
                    matches!(*primary, BlError::ValueError(message) if message == "primary"),
                    "combined error must retain the primary failure"
                );
                assert!(
                    matches!(*cleanup, BlError::ValueError(message) if message == "cleanup"),
                    "combined error must retain the cleanup failure"
                );
            }
            other => panic!("expected both cleanup errors to be retained, got {other:?}"),
        }

        let cleanup = BlError::ValueError("cleanup".to_owned());
        let result = super::finish_with_cleanup(Ok(42), Err(cleanup));
        assert!(
            matches!(
                result,
                Err(BlError::ValueError(message)) if message == "cleanup"
            ),
            "cleanup-only failure must be returned"
        );
        assert_eq!(
            super::finish_with_cleanup(Ok(42), Ok(()))
                .expect("successful cleanup must preserve the value"),
            42
        );
    }

    #[test]
    fn a_cleanup_failure_always_yields_an_error() {
        use crate::utils::test_tracing;

        let (paired, log) = test_tracing::with_capture(|| {
            super::primary_and_cleanup(
                BlError::ValueError("primary".to_owned()),
                BlError::ValueError("cleanup".to_owned()),
            )
        });
        let BlError::PrimaryAndCleanup { primary, cleanup } = paired else {
            panic!("pairing must keep both errors, got {paired:?}");
        };
        assert_eq!(primary.to_string(), "Value error: primary");
        assert_eq!(cleanup.to_string(), "Value error: cleanup");
        assert_eq!(
            log.event_messages(),
            ["cleanup failed after primary operation failed; preserving both errors"]
        );

        let (cleanup_only, log) = test_tracing::with_capture(|| {
            super::fail_cleanup(Ok(5), BlError::ValueError("cleanup".to_owned()))
        });
        assert!(
            matches!(&cleanup_only, BlError::ValueError(message) if message == "cleanup"),
            "a successful primary returns the cleanup error itself, got {cleanup_only:?}"
        );
        assert_eq!(
            log.event_messages(),
            ["cleanup failed; cleanup error returned"]
        );

        let both = super::fail_cleanup::<()>(
            Err(BlError::ValueError("primary".to_owned())),
            BlError::ValueError("cleanup".to_owned()),
        );
        assert!(
            matches!(both, BlError::PrimaryAndCleanup { .. }),
            "a failed primary pairs with the cleanup error, got {both:?}"
        );
    }

    #[test]
    fn cleanup_failure_events_follow_the_tracing_contract() {
        use crate::utils::test_tracing;
        use tracing::Level;

        // Dual failure: one warning that identifies both failure categories.
        let (result, log) = test_tracing::with_capture(|| {
            super::finish_with_cleanup::<()>(
                Err(BlError::ValueError(
                    "/private/example/user/primary.blend".to_owned(),
                )),
                Err(BlError::ValueError(
                    "/private/example/user/cleanup.blend".to_owned(),
                )),
            )
        });
        let Err(BlError::PrimaryAndCleanup { primary, cleanup }) = result else {
            panic!("dual failure must preserve both rich errors");
        };
        assert!(
            primary
                .to_string()
                .contains("/private/example/user/primary.blend"),
            "primary failure details must be preserved"
        );
        assert!(
            cleanup
                .to_string()
                .contains("/private/example/user/cleanup.blend"),
            "cleanup failure details must be preserved"
        );
        assert_eq!(
            log.event_messages(),
            ["cleanup failed after primary operation failed; preserving both errors"]
        );
        let event = &log.events[0];
        assert_eq!(event.level, Level::WARN);
        assert_eq!(event.field_keys(), ["primary_category", "cleanup_category"]);
        assert_eq!(event.field("primary_category"), Some("value"));
        assert_eq!(event.field("cleanup_category"), Some("value"));
        assert!(
            !format!("{event:?}").contains("/private/example/user/"),
            "cleanup warning must not expose file paths"
        );

        // Cleanup-only failure: the bounded category remains present.
        let (result, log) = test_tracing::with_capture(|| {
            super::finish_with_cleanup(Ok(7), Err(BlError::ValueError("cleanup boom".to_owned())))
        });
        drop(result.expect_err("cleanup failure must fail"));
        assert_eq!(
            log.event_messages(),
            ["cleanup failed; cleanup error returned"]
        );
        let event = &log.events[0];
        assert_eq!(event.level, Level::WARN);
        assert_eq!(event.field_keys(), ["cleanup_category"]);
        assert_eq!(event.field("cleanup_category"), Some("value"));

        // Primary-only failure and full success stay silent: the primary error is owned by the
        // failing operation's own seam, not by this combinator.
        let (_, log) = test_tracing::with_capture(|| {
            let primary_only = super::finish_with_cleanup::<()>(
                Err(BlError::ValueError("primary boom".to_owned())),
                Ok(()),
            );
            drop(primary_only.expect_err("primary failure must fail"));
            super::finish_with_cleanup(Ok(1), Ok(())).expect("success must succeed")
        });
        assert!(
            log.events.is_empty(),
            "silent paths must not emit events: {log:?}"
        );
    }
}
