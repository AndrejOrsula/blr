//! Host checks for the export path boundary: blr validates the shape of a destination path but does
//! not confine it, so relative components and absolute paths reach Blender unchanged.

use blr::export::{BlendExport, ObjExporter};
use std::env;
use std::path::{Path, PathBuf};

fn rejection(filepath: impl AsRef<Path>) -> String {
    ObjExporter::default()
        .check_export_filepath(filepath)
        .expect_err("path must be rejected")
        .to_string()
}

#[test]
fn export_path_rejects_an_empty_path() {
    assert!(
        rejection("").contains("Filepath cannot be empty"),
        "empty path rejection"
    );
}

#[test]
fn export_path_rejects_an_existing_directory() {
    let dir = tempfile::tempdir().expect("create scratch directory");
    let message = rejection(dir.path());
    assert!(
        message.contains("Filepath cannot be a directory"),
        "{message}"
    );
}

#[test]
fn export_path_rejects_a_foreign_extension() {
    assert!(
        rejection("scene.fbx").contains("Invalid file extension"),
        "foreign extension rejection"
    );
}

#[test]
fn export_path_keeps_relative_components_and_appends_the_extension() {
    assert_eq!(
        ObjExporter::default()
            .check_export_filepath("out/../scene")
            .expect("extensionless path is accepted"),
        PathBuf::from("out/../scene.obj")
    );
}

#[test]
fn export_path_passes_an_absolute_path_through_unchanged() {
    let absolute = env::temp_dir()
        .join("blr-export-path-boundary")
        .join("scene.OBJ");
    assert_eq!(
        ObjExporter::default()
            .check_export_filepath(&absolute)
            .expect("matching extension is accepted case-insensitively"),
        absolute
    );
}
