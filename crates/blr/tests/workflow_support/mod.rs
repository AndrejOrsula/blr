use blr::{
    BlResult, BlenderSession,
    pyo3::{prelude::*, types::PyDict},
};
use std::{
    ffi::{CStr, OsString},
    path::Path,
    process::Command,
};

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

pub fn child(test: &str, phase: &str, output: &Path) -> BlResult<()> {
    let child = Command::new(std::env::current_exe()?)
        .args(["--exact", test, "--ignored", "--nocapture"])
        .env("BLR_WORKFLOW_PHASE", phase)
        .env("BLR_WORKFLOW_OUTPUT", output)
        .output()?;
    assert!(
        child.status.success(),
        "{phase}: {}{}",
        String::from_utf8_lossy(&child.stdout),
        String::from_utf8_lossy(&child.stderr)
    );
    Ok(())
}

pub fn verify(session: &BlenderSession, output: &Path, script: &CStr) -> BlResult<()> {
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
