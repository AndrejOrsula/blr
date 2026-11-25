//! Diagnose the configured embedded runtime in a fresh process, without loading a document.

use blr::pyo3::{PyErr, Python};
use blr::{BlResult, BlenderSession};
use std::env;
use std::ffi::OsString;
use std::process::ExitCode;

const HELP: &str = "Usage: doctor [--help]\n\
Reports build, Python and Blender identities and activates a BlenderSession.\n\
Run in a fresh process; activation claims the owner and installs document handlers.\n\
No installation, environment changes, document loading or runtime reset.\n\
Exit: 0 healthy, 1 runtime/diagnostic failure, 2 invalid arguments.\n\
Set PYO3_PYTHON before building; it cannot relink an existing executable.";

#[derive(Default)]
struct Report {
    fields: Vec<(&'static str, String)>,
    errors: Vec<(&'static str, String)>,
}

impl Report {
    fn render(&self) -> String {
        use std::fmt::Write;

        let mut output = String::from("blr runtime diagnostic\n");
        for (key, value) in self.fields.iter().chain(&self.errors) {
            // Escaping prevents multiline Python errors or path values from forging report rows.
            writeln!(output, "{key}={value:?}").expect("writing into a String cannot fail");
        }
        let status = if self.errors.is_empty() {
            "healthy"
        } else {
            "failed"
        };
        writeln!(output, "status={status}").expect("writing into a String cannot fail");
        if !self.errors.is_empty() {
            output.push_str(
                "Check the reported Python and bpy identities against README.md's runtime setup.\n\
                 Rebuild with the matching PYO3_PYTHON; retry only in a fresh process.\n",
            );
        }
        output
    }

    fn exit_code(&self) -> ExitCode {
        if self.errors.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        }
    }
}

fn inspect_runtime(py: Python<'_>, report: &mut Report) -> BlResult<()> {
    use blr::pyo3::prelude::PyAnyMethods;
    use blr::pyo3::types::{PyDict, PyDictMethods, PyStringMethods};

    let sys = py.import("sys")?;
    for (key, name) in [
        ("python.version", "version"),
        ("python.executable", "executable"),
        ("python.prefix", "prefix"),
        ("python.base_prefix", "base_prefix"),
    ] {
        report.fields.push((key, sys.getattr(name)?.extract()?));
    }
    let config = py.import("sysconfig")?;
    for (key, name) in [
        ("python.config.LIBDIR", "LIBDIR"),
        ("python.config.LDLIBRARY", "LDLIBRARY"),
        ("python.config.Py_ENABLE_SHARED", "Py_ENABLE_SHARED"),
        ("python.config.SOABI", "SOABI"),
    ] {
        let value = config.call_method1("get_config_var", (name,))?;
        report.fields.push((key, value.str()?.to_str()?.to_owned()));
    }

    // Do not re-import bpy after failed activation. A version-rejected module may already be
    // present; an import failure must remain visible without running a second import attempt.
    let modules = sys
        .getattr("modules")?
        .cast_into::<PyDict>()
        .map_err(PyErr::from)?;
    match modules.get_item("bpy")?.filter(|bpy| !bpy.is_none()) {
        Some(bpy) => {
            let app = bpy.getattr("app")?;
            let (major, minor, patch): (u32, u32, u32) = app.getattr("version")?.extract()?;
            report
                .fields
                .push(("bpy.version", format!("{major}.{minor}.{patch}")));
            if let Ok(path) = bpy.getattr("__file__") {
                report
                    .fields
                    .push(("bpy.module_file", path.str()?.to_str()?.to_owned()));
            }
            if let Ok(hash) = app.getattr("build_hash") {
                let bytes: Vec<u8> = hash.extract()?;
                report.fields.push((
                    "bpy.build_hash",
                    String::from_utf8_lossy(&bytes).into_owned(),
                ));
            }
        }
        None => report
            .fields
            .push(("bpy.version", "unavailable".to_owned())),
    }
    Ok(())
}

fn diagnose() -> Report {
    let mut report = Report::default();
    for (key, value) in [
        ("build.blr_version", env!("CARGO_PKG_VERSION")),
        ("build.target", env!("BLR_BUILD_TARGET")),
        ("build.profile", env!("BLR_BUILD_PROFILE")),
        ("build.rustc", env!("BLR_BUILD_RUSTC")),
        (
            "build.PYO3_PYTHON",
            option_env!("PYO3_PYTHON").unwrap_or("not explicitly set"),
        ),
    ] {
        report.fields.push((key, value.to_owned()));
    }
    let (major, minor, patch) = blr_sys::BLENDER_VERSION;
    report.fields.push((
        "required.runtime",
        format!("Blender {major}.{minor}.{patch}; CPython >=3.10"),
    ));
    for name in [
        "PYO3_PYTHON",
        "PYTHONHOME",
        "PYTHONPATH",
        "BLR_SYS_PYLIB_DIR",
        "BLR_SYS_EMBED_NOPIE",
    ] {
        if let Some(value) = env::var_os(name) {
            let key = match name {
                "PYO3_PYTHON" => "launch.PYO3_PYTHON",
                "PYTHONHOME" => "launch.PYTHONHOME",
                "PYTHONPATH" => "launch.PYTHONPATH",
                "BLR_SYS_PYLIB_DIR" => "launch.BLR_SYS_PYLIB_DIR",
                _ => "launch.BLR_SYS_EMBED_NOPIE",
            };
            report
                .fields
                .push((key, value.to_string_lossy().into_owned()));
        }
    }

    let session = BlenderSession::initialize();
    let metadata = match &session {
        Ok(session) => {
            session.with_python(|access| inspect_runtime(access.raw_python(), &mut report))
        }
        Err(error) => {
            report.errors.push(("session.error", error.to_string()));
            // The main thread just attempted initialization and still owns this fresh process.
            // Raw diagnostic inspection cannot certify a session or retry its activation.
            let Some(result) = Python::try_attach(|py| inspect_runtime(py, &mut report)) else {
                report
                    .fields
                    .push(("python.metadata", "interpreter unavailable".to_owned()));
                return report;
            };
            result
        }
    };
    if let Err(error) = metadata {
        report.errors.push(("metadata.error", error.to_string()));
    }
    report
}

fn help_requested(args: impl IntoIterator<Item = OsString>) -> Result<bool, ()> {
    let mut args = args.into_iter();
    match (args.next(), args.next()) {
        (None, None) => Ok(false),
        (Some(arg), None) if arg == "--help" || arg == "-h" => Ok(true),
        _ => Err(()),
    }
}

fn main() -> ExitCode {
    match help_requested(env::args_os().skip(1)) {
        Ok(true) => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Ok(false) => {
            let report = diagnose();
            print!("{}", report.render());
            report.exit_code()
        }
        Err(()) => {
            eprintln!("{HELP}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn arguments_reject_extra_or_unknown_options_without_startup() {
        assert_eq!(help_requested([]), Ok(false));
        assert_eq!(help_requested(["--help".into()]), Ok(true));
        assert_eq!(help_requested(["--reset".into()]), Err(()));
        assert_eq!(help_requested(["--help".into(), "extra".into()]), Err(()));
    }

    #[test]
    fn diagnostic_preserves_startup_failures_in_fresh_processes() {
        const CASE: &str = "BLR_DOCTOR_TEST_CASE";
        if let Ok(case) = env::var(CASE) {
            Python::initialize();
            Python::attach(|py| {
                match case.as_str() {
                    "missing" => py
                        .run(c"import sys; sys.modules['bpy'] = None", None, None)
                        .expect("install missing bpy fixture"),
                    "version" => py
                        .run(c"import sys, types; bpy = types.ModuleType('bpy'); bpy.app = types.SimpleNamespace(version=(5, 1, 0)); sys.modules['bpy'] = bpy", None, None)
                        .expect("install mismatched bpy fixture"),
                    "activation" => {
                        let (major, minor, patch) = blr_sys::BLENDER_VERSION;
                        let source = std::ffi::CString::new(format!(
                            "import sys, types; bpy = types.ModuleType('bpy'); bpy.app = types.SimpleNamespace(version=({major}, {minor}, {patch})); sys.modules['bpy'] = bpy"
                        ))
                        .expect("version fixture has no NUL bytes");
                        py.run(&source, None, None).expect("install current bpy fixture");
                    }
                    _ => panic!("unexpected child case"),
                }
            });
            let report = diagnose();
            let output = report.render();
            assert_eq!(report.exit_code(), ExitCode::FAILURE, "{output}");
            assert!(output.contains("session.error="), "{output}");
            assert!(output.contains("python.version="), "{output}");
            assert!(output.contains("status=failed"), "{output}");
            assert!(!output.contains("status=healthy"), "{output}");
            let expected = match case.as_str() {
                "missing" => "Unable to import",
                "version" => "bpy.version=\"5.1.0\"",
                "activation" => "handlers",
                _ => unreachable!(),
            };
            assert!(output.contains(expected), "{output}");
            return;
        }
        for case in ["missing", "version", "activation"] {
            let output = Command::new(env::current_exe().expect("test binary"))
                .args([
                    "--exact",
                    "tests::diagnostic_preserves_startup_failures_in_fresh_processes",
                    "--nocapture",
                ])
                .env(CASE, case)
                .output()
                .expect("fresh diagnostic test process");
            assert!(
                output.status.success(),
                "{case}: {}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }
}
