//! Utilities for locating and configuring the Blender application binary.
use crate::bpy;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime::SessionAccess;
use std::path::PathBuf;

/// The executable this crate looks for when autodetecting Blender.
const BLENDER_PROGRAM: &str = "blender";

/// Resolves `program` through `PATH`, mapping absence to the crate's dependency error.
///
/// Separated from [`try_autoupdate_app_binary_path`] so the not-found contract is testable without
/// a Blender runtime.
fn locate_binary(program: &str) -> Result<PathBuf> {
    which::which(program).map_err(|_| {
        BlError::DependencyError(format!("Unable to find the path of the {program} binary"))
    })
}

/// Autodetects and sets the path of the Blender binary to make it accessible within `bpy` module
/// via `bpy.app.binary_path`.
///
/// The embedded `bpy` module reports an empty `binary_path` because it is loaded as a Python
/// module rather than launched from the Blender executable. Call this when downstream code (or a
/// Blender add-on running inside this process) reads `bpy.app.binary_path` — for example to spawn
/// a background render — and a `blender` executable is expected on `PATH`. `blr` itself never
/// depends on it.
///
/// # Errors
///
/// Returns [`BlError::DependencyError`] if no `blender` executable is on `PATH` or the runtime
/// has been invalidated, [`BlError::ValueError`] if called off the owner thread or the resolved
/// path is not valid UTF-8, and [`BlError::PyError`] if importing `bpy`, accessing `bpy.app`, or
/// assigning its `binary_path` fails.
pub fn try_autoupdate_app_binary_path(access: SessionAccess<'_, '_>) -> Result<()> {
    let binary = locate_binary(BLENDER_PROGRAM)?;
    bpy::app::set_binary_path(access.checked_python()?, &binary)
}

#[cfg(test)]
mod tests {
    use super::{BLENDER_PROGRAM, locate_binary};
    use crate::error::BlError;

    #[test]
    fn missing_program_reports_a_dependency_error() {
        // A name that cannot exist on `PATH`, so the not-found branch is deterministic without
        // mutating the process environment.
        let error = locate_binary("blr-nonexistent-binary-probe")
            .expect_err("an absent program must not resolve");
        assert!(
            matches!(error, BlError::DependencyError(message) if message.contains("blr-nonexistent-binary-probe")),
            "the diagnostic must name the program that was searched"
        );
    }

    #[test]
    fn the_searched_program_is_the_blender_executable() {
        assert_eq!(BLENDER_PROGRAM, "blender");
    }
}
