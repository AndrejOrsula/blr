//! Compatibility facade for the session-owned Blender runtime requirements.
use crate::{result::Result, runtime::BlenderSession};

/// Verifies that the current attached environment is compatible with this crate.
///
/// The session enforces owner-thread access before attaching. The accepted runtime is CPython
/// 3.10 or newer with exactly Blender `5.2.0`.
pub fn verify_bpy_requirements(session: &BlenderSession) -> Result<()> {
    session.verify_compatibility()
}
