//! Redacted, bounded rendering of filesystem paths for tracing fields.

use std::borrow::Cow;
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
#[must_use]
pub(crate) fn redacted_path(path: &Path) -> Cow<'_, str> {
    path.file_name()
        .map_or(Cow::Borrowed("<unnamed>"), |name| name.to_string_lossy())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    #[test]
    fn redacted_path_records_only_the_file_name() {
        assert_eq!(
            super::redacted_path(Path::new("/home/someone/secret-project/scene.blend")),
            "scene.blend"
        );
        assert_eq!(
            super::redacted_path(Path::new("relative/dir/asset.obj")),
            "asset.obj"
        );
        assert_eq!(super::redacted_path(Path::new("plain.glb")), "plain.glb");
    }

    #[test]
    fn redacted_path_handles_paths_without_a_file_name() {
        assert_eq!(super::redacted_path(Path::new("/")), "<unnamed>");
        assert_eq!(super::redacted_path(Path::new("")), "<unnamed>");
        assert_eq!(super::redacted_path(Path::new("/tmp/..")), "<unnamed>");
    }

    #[cfg(unix)]
    #[test]
    fn redacted_path_renders_non_utf8_names_lossily() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let name = OsStr::from_bytes(b"bad-\xff-name.blend");
        let path = Path::new("/tmp").join(name);
        assert_eq!(super::redacted_path(&path), "bad-\u{fffd}-name.blend");
    }
}
