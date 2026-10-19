//! Compatibility facade for the session-owned Blender runtime requirements.
use crate::{result::Result, runtime::BlenderSession};

/// Verifies that the current attached environment is compatible with this crate.
///
/// The session enforces owner-thread access before attaching. The accepted runtime is `CPython`
/// 3.10 or newer with exactly Blender `5.2.0`.
///
/// # Errors
///
/// Returns [`BlError::ValueError`](crate::BlError::ValueError) when called off the session's owner
/// thread, [`BlError::StaleDocument`](crate::BlError::StaleDocument) during a document transition,
/// and [`BlError::DependencyError`](crate::BlError::DependencyError) if the runtime was
/// invalidated, `CPython` is older than 3.10, `bpy` cannot be imported, or its version is not
/// exactly `5.2.0`.
pub fn verify_bpy_requirements(session: &BlenderSession) -> Result<()> {
    session.verify_compatibility()
}
