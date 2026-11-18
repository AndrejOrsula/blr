use blr::pyo3::exceptions::PyRuntimeError;
use blr::pyo3::prelude::Python;
use blr::pyo3::types::PyDict;
use blr::{BlError, BlResult, BlenderSession};
use std::env;
use std::ffi::{CStr, OsString};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "../test_support/native_child.rs"]
mod native_child;

/// Builds the command-line arguments for a workflow recipe.
#[must_use]
pub fn args(output: &Path) -> [OsString; 6] {
    [
        "--output".into(),
        output.as_os_str().to_owned(),
        "--segments".into(),
        "4".into(),
        "--resolution".into(),
        "64".into(),
    ]
}

/// Output paths a recipe must refuse before startup, each with the filesystem error that proves
/// the refusal came from creating the output directory: the directory already exists, or a
/// parent component is a regular file.
#[must_use]
pub fn colliding_outputs(root: &Path) -> [(PathBuf, ErrorKind); 2] {
    [
        (root.to_owned(), ErrorKind::AlreadyExists),
        (root.join("keep/child"), ErrorKind::NotADirectory),
    ]
}

/// Asserts that a recipe rejected `output` with exactly the expected I/O error.
pub fn assert_output_rejected(error: &BlError, output: &Path, kind: ErrorKind) {
    assert!(
        matches!(error, BlError::IoError(source) if source.kind() == kind),
        "{} must be rejected with an {kind:?} I/O error, got {error:?}",
        output.display(),
    );
}

/// Asserts that a render onto an existing directory failed inside Blender's render operator.
///
/// The filepath assignment is the one confirmed step of `render to file`; the render operator
/// then raised after dispatch, so its Python error stays wrapped as an attempted mutation.
pub fn assert_render_to_directory_failed(error: &BlError) {
    let BlError::PartialMutation {
        operation: "render to file",
        completed_steps: 1,
        source,
    } = error
    else {
        panic!("expected a partial `render to file` after its filepath step, got {error:?}");
    };
    let BlError::PartialMutation {
        operation: "Blender operator",
        completed_steps: 0,
        source,
    } = source.as_ref()
    else {
        panic!("expected the render operator dispatch to fail, got {source:?}");
    };
    let BlError::PyError(python) = source.as_ref() else {
        panic!("expected the render operator to raise a Python error, got {source:?}");
    };
    Python::attach(|py| {
        assert!(
            python.is_instance_of::<PyRuntimeError>(py),
            "expected Blender's render operator RuntimeError, got {python:?}"
        );
    });
}

/// Runs the named ignored workflow test in a child process.
///
/// Returns an error if the child cannot be started or read. Panics if the child test fails.
pub fn child(test: &str, phase: &str, output: &Path) -> BlResult<()> {
    let child = Command::new(env::current_exe()?)
        .args(["--exact", test, "--ignored", "--nocapture"])
        .env("BLR_WORKFLOW_PHASE", phase)
        .env("BLR_WORKFLOW_OUTPUT", output)
        .output()?;
    native_child::assert_passed(&child, test, phase).unwrap_or_else(|error| panic!("{error}"));
    Ok(())
}

/// Checks the workflow output in Blender and runs the supplied validation script.
///
/// Panics if `output` is not a UTF-8 path.
pub fn verify(session: &BlenderSession, output: &Path, script: &CStr) -> BlResult<()> {
    use blr::pyo3::types::PyDictMethods;

    session.with_python(|access| {
        let py = access.raw_python();
        let globals = PyDict::new(py);
        globals.set_item("root", output.to_str().expect("UTF-8 test path"))?;
        py.run(
            c"
import bpy, hashlib, json, math, pathlib
root = pathlib.Path(root)
manifest = json.loads((root / 'manifest.json').read_text())
assert manifest['schema_version'] == 1
assert manifest['runtime']['engine'] == 'CYCLES'
assert manifest['runtime']['device'] == 'CPU'
for name, record in manifest['files'].items():
    data = (root / name).read_bytes()
    assert len(data) == record['bytes'], name
    assert hashlib.sha256(data).hexdigest() == record['sha256'], name
def pixels(name):
    image = bpy.data.images.load(str(root / name), check_existing=False)
    assert tuple(image.size) == (64,64), name
    values = list(image.pixels)
    assert len(values) == 64*64*4 and all(math.isfinite(v) for v in values)
    assert sum(values[i] > 0.99 for i in range(3,len(values),4)) > 0.04*64*64, name
    assert all(values[i*4+3] < 0.01 for i in (0,63,63*64,64*64-1)), name
    bpy.data.images.remove(image)
    return values
",
            Some(&globals),
            None,
        )?;
        py.run(script, Some(&globals), None)?;
        Ok(())
    })
}
