//! Shared helpers for the crate's tracing contract.
//!
//! The span/event surface emitted by this crate is a tested contract
//! (`tests/tracing_contract.rs`). This module owns the pieces of that contract that need real
//! code: currently the sanctioned path-redaction helper. Subscriber, filtering, and export
//! policy stay with the consuming application; nothing here installs a subscriber.

use std::path::Path;

/// Bounded, redacted rendering of a filesystem path for tracing fields.
///
/// Only the final path component (the file name) is recorded. Parent directories are
/// deliberately dropped: absolute paths routinely embed usernames and project layout, and
/// unbounded path strings break the bounded-cardinality budget of the tracing contract.
/// Paths without a final component (for example `/`, an empty path, or a path ending in
/// `..`) are rendered as `"<unnamed>"`; non-UTF-8 file names are rendered lossily.
///
/// This is the only sanctioned way to put a path-derived value into a tracing field; the
/// static contract test rejects raw `Path::display` values and unsanctioned path field keys.
pub(crate) fn redacted_path(path: &Path) -> String {
    path.file_name().map_or_else(
        || "<unnamed>".to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

#[cfg(test)]
mod tests {
    use super::redacted_path;
    use std::path::Path;

    #[test]
    fn redacted_path_records_only_the_file_name() {
        assert_eq!(
            redacted_path(Path::new("/home/someone/secret-project/scene.blend")),
            "scene.blend"
        );
        assert_eq!(
            redacted_path(Path::new("relative/dir/asset.obj")),
            "asset.obj"
        );
        assert_eq!(redacted_path(Path::new("plain.glb")), "plain.glb");
    }

    #[test]
    fn redacted_path_handles_paths_without_a_file_name() {
        assert_eq!(redacted_path(Path::new("/")), "<unnamed>");
        assert_eq!(redacted_path(Path::new("")), "<unnamed>");
        assert_eq!(redacted_path(Path::new("/tmp/..")), "<unnamed>");
    }

    #[cfg(unix)]
    #[test]
    fn redacted_path_renders_non_utf8_names_lossily() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let name = OsStr::from_bytes(b"bad-\xff-name.blend");
        let path = Path::new("/tmp").join(name);
        assert_eq!(redacted_path(&path), "bad-\u{fffd}-name.blend");
    }
}
