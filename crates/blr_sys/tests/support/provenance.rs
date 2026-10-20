//! Shared provenance rules for everything that runs the pinned `pyo3_bindgen`
//! generator: the drift/enum-mirror gates (`tests/generated_drift.rs`) and the
//! regeneration example (`examples/generate.rs`), which include this file via
//! `#[path]` so both enforce identical rules.
//!
//! Canonical identity lives in the committed `generated/provenance.json`
//! manifest. The helpers below deliberately avoid a Rust JSON dependency: the
//! Python interpreter that runs the RNA provider is already required by both
//! callers. All fields are type-checked before they cross into Rust, and every
//! path, source count, artifact count, and hash is checked against the file it
//! names.
#![allow(dead_code)] // included by two independent targets; each uses a subset

use std::{
    collections::BTreeMap,
    env,
    ffi::OsStr,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, ErrorKind, Seek, SeekFrom},
    path::{Component, Path, PathBuf},
    process::{Command, Output},
    sync::atomic::{AtomicU64, Ordering},
};

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};

const EXPECTED_MANIFEST_VERSION: u64 = 1;
const EXPECTED_GENERATOR_REPOSITORY: &str = "https://github.com/AndrejOrsula/pyo3_bindgen";
const EXPECTED_PYO3_VERSION: &str = "0.29.3";
const EXPECTED_IR_SCHEMA_VERSION: u64 = 1;
const EXPECTED_SCHEMA_PATH: &str = "schema/rna_5_2.json";
const EXPECTED_PROVIDER_PATH: &str = "tools/build_schema_ir.py";
const EXPECTED_OUTPUT_PATH: &str = "generated/blr.rs";
const EXPECTED_EMIT_FLAGS: &[&str] = &["--no-inherent-forwarders"];

/// `blr_sys::BLENDER_VERSION` in the `major.minor.patch` form recorded by provenance.
fn expected_blender() -> String {
    let (major, minor, patch) = blr_sys::BLENDER_VERSION;
    format!("{major}.{minor}.{patch}")
}

static TEMP_DIRECTORY_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Counts recorded under `output.counts` in the provenance manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputCounts {
    pub classes: u64,
    pub enums: u64,
    pub module_anchors: u64,
    pub operators_dropped: u64,
}

/// A private, process-owned temporary directory for provider and generator
/// intermediates. The directory is created atomically below the platform
/// temporary directory with mode 0700 on Unix; its children can therefore be
/// passed by path without exposing a predictable shared-temp filename.
pub struct SecureTempDir {
    path: PathBuf,
}

/// An exclusively reserved temporary file whose descriptor remains open while
/// a child process consumes its path. The descriptor lets the caller verify
/// that the child opened the original inode rather than a same-UID replacement.
pub struct SecureTempFile {
    path: PathBuf,
    file: File,
}

/// A same-directory staging file for durable replacement of a generated artifact.
/// The owner copies a completed child artifact into the reserved stage, flushes
/// the file, atomically replaces the destination, and syncs the containing
/// directory. The destination remains untouched if the child exits before
/// publication. If the post-replace directory sync fails, the new bytes may
/// already be installed but durable publication is unproven.
pub struct AtomicOutput {
    target: PathBuf,
    target_mode: Option<u32>,
    directory: File,
    staged: Option<SecureTempFile>,
}

impl SecureTempFile {
    /// The path handed to a child process.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Fail closed if the path was replaced or redirected while the child had
    /// access to it. Unix compares the descriptor's device/inode identity;
    /// other platforms still reject a symlink or non-regular replacement.
    pub fn assert_path_identity(&self) {
        let path_metadata = fs::symlink_metadata(&self.path).unwrap_or_else(|error| {
            panic!(
                "secure temporary file {} disappeared during child handoff: {error}",
                self.path.display()
            )
        });
        assert!(
            path_metadata.file_type().is_file(),
            "secure temporary file {} was replaced by a non-regular path",
            self.path.display()
        );
        #[cfg(unix)]
        assert_eq!(
            path_metadata.mode() & 0o777,
            0o600,
            "secure temporary file {} permissions changed during child handoff",
            self.path.display()
        );
        #[cfg(unix)]
        {
            let descriptor_metadata = self.file.metadata().unwrap_or_else(|error| {
                panic!(
                    "failed to inspect secure temporary descriptor {}: {error}",
                    self.path.display()
                )
            });
            assert_eq!(
                descriptor_metadata.dev(),
                path_metadata.dev(),
                "secure temporary file {} changed device during child handoff",
                self.path.display()
            );
            assert_eq!(
                descriptor_metadata.ino(),
                path_metadata.ino(),
                "secure temporary file {} was replaced during child handoff",
                self.path.display()
            );
        }
    }

    fn path_identity_matches(&self) -> bool {
        let Ok(path_metadata) = fs::symlink_metadata(&self.path) else {
            return false;
        };
        if !path_metadata.file_type().is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            let Ok(descriptor_metadata) = self.file.metadata() else {
                return false;
            };
            descriptor_metadata.dev() == path_metadata.dev()
                && descriptor_metadata.ino() == path_metadata.ino()
        }
        #[cfg(not(unix))]
        {
            true
        }
    }
}

impl AsRef<Path> for SecureTempFile {
    fn as_ref(&self) -> &Path {
        self.path()
    }
}

impl SecureTempDir {
    /// Create a private temporary directory using an exclusive directory create.
    pub fn new(prefix: &str) -> Self {
        assert!(
            !prefix.is_empty()
                && prefix
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-')),
            "temporary-directory prefix must be a single safe filename component"
        );

        let parent = env::temp_dir();
        let pid = std::process::id();
        let serial = TEMP_DIRECTORY_COUNTER.fetch_add(1, Ordering::Relaxed);
        for attempt in 0..128_u32 {
            let path = parent.join(format!(".{prefix}-{pid}-{serial}-{attempt}"));
            #[cfg(unix)]
            let builder = {
                let mut builder = DirBuilder::new();
                builder.mode(0o700);
                builder
            };
            #[cfg(not(unix))]
            let builder = DirBuilder::new();
            match builder.create(&path) {
                Ok(()) => {
                    // DirBuilderExt gives the create operation its private mode. Set it
                    // again for filesystems where the process umask or a non-standard
                    // directory builder ignored the requested mode.
                    #[cfg(unix)]
                    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap_or_else(
                        |error| {
                            panic!(
                                "failed to lock down temporary directory {}: {error}",
                                path.display()
                            )
                        },
                    );
                    return Self { path };
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => panic!(
                    "failed to create private temporary directory {}: {error}",
                    path.display()
                ),
            }
        }
        panic!(
            "could not allocate a unique private temporary directory below {}",
            parent.display()
        );
    }

    /// Return a safe child path that may be created by a cooperating child process.
    pub fn path(&self, name: &str) -> PathBuf {
        assert_safe_leaf(name);
        self.path.join(name)
    }

    /// The private directory itself, for permission checks in tooling tests.
    pub fn directory(&self) -> &Path {
        &self.path
    }

    /// Reserve a child file with an exclusive create and mode 0600 on Unix.
    /// Keep the returned descriptor alive through every child handoff, then
    /// call [`SecureTempFile::assert_path_identity`] before consuming output.
    pub fn create_file(&self, name: &str) -> SecureTempFile {
        let path = self.path(name);
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        let file = options.open(&path).unwrap_or_else(|error| {
            panic!(
                "failed to reserve secure temporary file {}: {error}",
                path.display()
            )
        });
        let reserved = SecureTempFile { path, file };
        reserved.assert_path_identity();
        reserved
    }
}

impl AtomicOutput {
    /// Reserve an exclusive 0600 staging file in the destination's directory.
    /// The destination must have a real, non-symlink parent; an existing
    /// destination must be a regular non-symlink file.
    #[cfg(unix)]
    pub fn new(target: &Path) -> Self {
        Self::new_unix(target)
    }

    /// Durable atomic output publication is unavailable on non-Unix platforms.
    #[cfg(not(unix))]
    pub fn new(_target: &Path) -> Self {
        panic!("durable atomic output publication is unsupported on this platform");
    }

    #[cfg(unix)]
    fn new_unix(target: &Path) -> Self {
        let target_name = target
            .file_name()
            .unwrap_or_else(|| panic!("atomic output {} has no filename", target.display()));
        let parent = target.parent().unwrap_or_else(|| Path::new("."));
        let parent = if parent.is_absolute() {
            parent.to_path_buf()
        } else {
            env::current_dir()
                .unwrap_or_else(|error| panic!("failed to resolve current directory: {error}"))
                .join(parent)
        };
        let canonical_parent = parent.canonicalize().unwrap_or_else(|error| {
            panic!(
                "atomic output parent {} is missing or unreadable: {error}",
                parent.display()
            )
        });
        assert_eq!(
            canonical_parent,
            parent,
            "atomic output parent {} contains a symlink; refusing an ambiguous destination",
            parent.display()
        );
        assert!(
            canonical_parent.is_dir(),
            "atomic output parent {} is not a directory",
            canonical_parent.display()
        );
        let directory = {
            let directory = File::open(&canonical_parent).unwrap_or_else(|error| {
                panic!(
                    "atomic output parent {} cannot be opened for durable sync: {error}",
                    canonical_parent.display()
                )
            });
            directory.sync_all().unwrap_or_else(|error| {
                panic!(
                    "atomic output parent {} does not support durable directory sync: {error}",
                    canonical_parent.display()
                )
            });
            directory
        };

        let target = parent.join(target_name);
        let target_mode = match fs::symlink_metadata(&target) {
            Ok(metadata) => {
                assert!(
                    metadata.file_type().is_file() && !metadata.file_type().is_symlink(),
                    "atomic output {} is not a regular file",
                    target.display()
                );
                Some(metadata.mode() & 0o7777)
            }
            Err(error) if error.kind() == ErrorKind::NotFound => None,
            Err(error) => panic!(
                "atomic output {} cannot inspect its destination: {error}",
                target.display()
            ),
        };

        let serial = TEMP_DIRECTORY_COUNTER.fetch_add(1, Ordering::Relaxed);
        let pid = std::process::id();
        for attempt in 0..128_u32 {
            let path = parent.join(format!(".blr-output-{pid}-{serial}-{attempt}"));
            let mut options = OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            options.mode(0o600);
            match options.open(&path) {
                Ok(file) => {
                    let staged = SecureTempFile { path, file };
                    staged.assert_path_identity();
                    return Self {
                        target,
                        target_mode,
                        directory,
                        staged: Some(staged),
                    };
                }
                Err(error) if error.kind() == ErrorKind::AlreadyExists => {}
                Err(error) => panic!(
                    "failed to reserve atomic output staging file {}: {error}",
                    path.display()
                ),
            }
        }
        panic!(
            "could not allocate a unique atomic output staging file beside {}",
            target.display()
        );
    }

    /// The reserved owner staging path.
    pub fn path(&self) -> &Path {
        &self
            .staged
            .as_ref()
            .expect("atomic output staging file already published")
            .path
    }

    /// Copy a completed generator artifact into the reserved owner staging file.
    /// The generator is free to atomically replace its own private output path;
    /// this copy keeps the final destination under the owner's inode-checked
    /// publication protocol.
    pub fn stage_from(&mut self, source: &Path) -> io::Result<()> {
        let staged = self
            .staged
            .as_mut()
            .expect("atomic output staging file already published");
        staged.assert_path_identity();
        let source_metadata = fs::symlink_metadata(source)?;
        if source_metadata.file_type().is_symlink() || !source_metadata.file_type().is_file() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                format!(
                    "generator output {} is not a regular non-symlink file",
                    source.display()
                ),
            ));
        }
        let mut source_file = File::open(source)?;
        staged.file.set_len(0)?;
        staged.file.seek(SeekFrom::Start(0))?;
        io::copy(&mut source_file, &mut staged.file)?;
        staged.file.sync_all()?;
        staged.assert_path_identity();
        Ok(())
    }

    /// Flush the staged bytes, atomically replace the destination, then flush its
    /// containing directory. On non-Unix platforms construction fails closed
    /// because the required replacement and directory-sync guarantees are not
    /// portable here.
    pub fn publish(&mut self) -> io::Result<()> {
        let staged = self
            .staged
            .as_ref()
            .expect("atomic output staging file already published");
        staged.assert_path_identity();
        #[cfg(unix)]
        if let Some(mode) = self.target_mode {
            staged
                .file
                .set_permissions(fs::Permissions::from_mode(mode))?;
        }
        staged.file.sync_all()?;

        #[cfg(unix)]
        {
            fs::rename(staged.path(), &self.target)?;
            self.staged.take();
            self.directory.sync_all()
        }
        #[cfg(not(unix))]
        {
            Err(io::Error::new(
                ErrorKind::Unsupported,
                "durable atomic output publication is unsupported on this platform",
            ))
        }
    }
}

impl Drop for AtomicOutput {
    fn drop(&mut self) {
        let Some(staged) = self.staged.as_ref() else {
            return;
        };
        if !staged.path.exists() {
            return;
        }
        if staged.path_identity_matches() {
            if let Err(error) = fs::remove_file(&staged.path) {
                eprintln!(
                    "warning: failed to clean atomic output staging file {}: {error}",
                    staged.path.display()
                );
            }
        } else {
            eprintln!(
                "warning: leaving replaced atomic output staging path {} untouched",
                staged.path.display()
            );
        }
    }
}

impl Drop for SecureTempDir {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_dir_all(&self.path) {
            eprintln!(
                "warning: failed to clean secure temporary directory {}: {error}",
                self.path.display()
            );
        }
    }
}

fn assert_safe_leaf(name: &str) {
    let path = Path::new(name);
    assert!(
        !name.is_empty()
            && !path.is_absolute()
            && path.components().count() == 1
            && matches!(path.components().next(), Some(Component::Normal(_))),
        "temporary child must be a single relative filename component"
    );
}

/// The fields of `generated/provenance.json` enforced by this module.
pub struct Provenance {
    pub root: PathBuf,
    pub blender: String,
    pub schema_path: PathBuf,
    pub schema_sha256: String,
    pub provider_path: PathBuf,
    pub provider_sha256: String,
    pub generator_repository: String,
    pub generator_revision: String,
    pub pyo3_version: String,
    pub emit_flags: Vec<String>,
    pub ir_schema_version: u64,
    pub output_path: PathBuf,
    pub output_sha256: String,
    pub output_bytes: u64,
    pub output_counts: OutputCounts,
}

/// Load and validate `generated/provenance.json`, failing closed with an
/// actionable message when it is missing, malformed, incomplete, or points
/// outside the crate root.
#[expect(
    clippy::too_many_lines,
    reason = "one fail-closed loader checks every manifest field against the file it names"
)]
pub fn load(root: &Path) -> Provenance {
    let root = root.canonicalize().unwrap_or_else(|error| {
        panic!(
            "blr_sys crate root {} is not readable: {error}",
            root.display()
        )
    });
    assert!(
        root.is_dir(),
        "blr_sys crate root {} is not a directory",
        root.display()
    );

    let manifest = contained_file(
        &root,
        &root.join("generated/provenance.json"),
        "provenance manifest",
    );
    let flatten = r#"
import json, re, sys

def no_duplicates(pairs):
    out = {}
    for key, value in pairs:
        if key in out:
            raise ValueError("duplicate JSON key: %s" % key)
        out[key] = value
    return out

with open(sys.argv[1], encoding="utf-8") as stream:
    document = json.load(stream, object_pairs_hook=no_duplicates)

def exact_object(value, expected, label):
    if not isinstance(value, dict):
        raise TypeError("%s must be an object" % label)
    actual = set(value)
    expected = set(expected)
    missing = sorted(expected - actual)
    unknown = sorted(actual - expected)
    if missing or unknown:
        raise ValueError("%s keys mismatch (missing=%r unknown=%r)" % (label, missing, unknown))

def integer(value, label):
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise TypeError("%s must be a non-negative integer" % label)
    return value

def string(value, label):
    if not isinstance(value, str) or not value or any(c in value for c in "\t\n\x1f"):
        raise TypeError("%s must be a non-empty string without control separators" % label)
    return value

exact_object(document, ["manifest_version", "blender", "schema", "provider", "generator", "pyo3_version", "flags", "ir", "output"], "manifest")
manifest_version = integer(document["manifest_version"], "manifest_version")
blender = string(document["blender"], "blender")

exact_object(document["schema"], ["path", "sha256"], "schema")
schema_path = string(document["schema"]["path"], "schema.path")
schema_sha256 = string(document["schema"]["sha256"], "schema.sha256")

exact_object(document["provider"], ["path", "sha256"], "provider")
provider_path = string(document["provider"]["path"], "provider.path")
provider_sha256 = string(document["provider"]["sha256"], "provider.sha256")

exact_object(document["generator"], ["repository", "revision"], "generator")
generator_repository = string(document["generator"]["repository"], "generator.repository")
generator_revision = string(document["generator"]["revision"], "generator.revision")
pyo3_version = string(document["pyo3_version"], "pyo3_version")

flags = document["flags"]
if not isinstance(flags, list) or any(not isinstance(flag, str) or not flag or any(c in flag for c in "\t\n\x1f") for flag in flags):
    raise TypeError("flags must be a list of non-empty strings")

exact_object(document["ir"], ["schema_version"], "ir")
ir_schema_version = integer(document["ir"]["schema_version"], "ir.schema_version")

exact_object(document["output"], ["path", "sha256", "bytes", "counts"], "output")
output_path = string(document["output"]["path"], "output.path")
output_sha256 = string(document["output"]["sha256"], "output.sha256")
output_bytes = integer(document["output"]["bytes"], "output.bytes")
exact_object(document["output"]["counts"], ["classes", "enums", "module_anchors", "operators_dropped"], "output.counts")
output_counts = {key: integer(document["output"]["counts"][key], "output.counts." + key) for key in ["classes", "enums", "module_anchors", "operators_dropped"]}

if not re.fullmatch(r"[0-9a-f]{64}", schema_sha256):
    raise ValueError("schema.sha256 must be 64 lowercase hexadecimal characters")
if not re.fullmatch(r"[0-9a-f]{64}", provider_sha256):
    raise ValueError("provider.sha256 must be 64 lowercase hexadecimal characters")
if not re.fullmatch(r"[0-9a-f]{64}", output_sha256):
    raise ValueError("output.sha256 must be 64 lowercase hexadecimal characters")
if not re.fullmatch(r"[0-9a-f]{40}", generator_revision):
    raise ValueError("generator.revision must be a full 40-character lowercase commit")

def emit(key, value):
    print("%s\t%s" % (key, value))

emit("manifest_version", manifest_version)
emit("blender", blender)
emit("schema.path", schema_path)
emit("schema.sha256", schema_sha256)
emit("provider.path", provider_path)
emit("provider.sha256", provider_sha256)
emit("generator.repository", generator_repository)
emit("generator.revision", generator_revision)
emit("pyo3_version", pyo3_version)
emit("flags", "\x1f".join(flags))
emit("ir.schema_version", ir_schema_version)
emit("output.path", output_path)
emit("output.sha256", output_sha256)
emit("output.bytes", output_bytes)
for key in ["classes", "enums", "module_anchors", "operators_dropped"]:
    emit("output.counts." + key, output_counts[key])
"#;
    let parsed = run_python(flatten, &[&manifest], "parse generated/provenance.json");
    assert!(
        parsed.status.success(),
        "{} is UNPARSEABLE, incomplete, or has invalid field types — refusing to run against an unverifiable generator.\n--- python stderr ---\n{}",
        manifest.display(),
        String::from_utf8_lossy(&parsed.stderr)
    );
    let fields = parse_fields(&parsed, "provenance flattener");
    let field = |key: &str| -> String {
        fields
            .get(key)
            .unwrap_or_else(|| panic!("provenance flattener output is missing `{key}`"))
            .clone()
    };

    let manifest_version = parse_u64(&field("manifest_version"), "manifest_version");
    assert_eq!(
        manifest_version, EXPECTED_MANIFEST_VERSION,
        "generated/provenance.json declares manifest_version {manifest_version}, but this tooling only understands version {EXPECTED_MANIFEST_VERSION}"
    );
    let blender = field("blender");
    let expected_blender = expected_blender();
    assert_eq!(
        blender, expected_blender,
        "generated/provenance.json declares Blender {blender}, but this crate is pinned to {expected_blender}"
    );
    let generator_repository = field("generator.repository");
    assert_eq!(
        generator_repository, EXPECTED_GENERATOR_REPOSITORY,
        "generated/provenance.json declares generator repository {generator_repository}, expected {EXPECTED_GENERATOR_REPOSITORY}"
    );
    let pyo3_version = field("pyo3_version");
    assert_eq!(
        pyo3_version, EXPECTED_PYO3_VERSION,
        "generated/provenance.json declares PyO3 {pyo3_version}, expected {EXPECTED_PYO3_VERSION}"
    );
    let flags = split_flags(&field("flags"));
    let expected_flags: Vec<String> = EXPECTED_EMIT_FLAGS
        .iter()
        .map(|flag| (*flag).to_owned())
        .collect();
    assert_eq!(
        flags, expected_flags,
        "generated/provenance.json emit flags do not match the pinned generator invocation"
    );
    let ir_schema_version = parse_u64(&field("ir.schema_version"), "ir.schema_version");
    assert_eq!(
        ir_schema_version, EXPECTED_IR_SCHEMA_VERSION,
        "generated/provenance.json records IR schema version {ir_schema_version}, but the provider emits v{EXPECTED_IR_SCHEMA_VERSION}"
    );

    let schema_raw = field("schema.path");
    let provider_raw = field("provider.path");
    let output_raw = field("output.path");
    assert_eq!(
        schema_raw, EXPECTED_SCHEMA_PATH,
        "provenance schema.path is not the pinned RNA dump"
    );
    assert_eq!(
        provider_raw, EXPECTED_PROVIDER_PATH,
        "provenance provider.path is not the pinned provider"
    );
    assert_eq!(
        output_raw, EXPECTED_OUTPUT_PATH,
        "provenance output.path is not the committed generated artifact"
    );

    let schema_path = resolve_manifest_file(&root, &schema_raw, "schema.path");
    let provider_path = resolve_manifest_file(&root, &provider_raw, "provider.path");
    let output_path = resolve_manifest_file(&root, &output_raw, "output.path");
    let output_counts = OutputCounts {
        classes: parse_u64(&field("output.counts.classes"), "output.counts.classes"),
        enums: parse_u64(&field("output.counts.enums"), "output.counts.enums"),
        module_anchors: parse_u64(
            &field("output.counts.module_anchors"),
            "output.counts.module_anchors",
        ),
        operators_dropped: parse_u64(
            &field("output.counts.operators_dropped"),
            "output.counts.operators_dropped",
        ),
    };

    Provenance {
        root,
        blender,
        schema_path,
        schema_sha256: field("schema.sha256"),
        provider_path,
        provider_sha256: field("provider.sha256"),
        generator_repository,
        generator_revision: field("generator.revision"),
        pyo3_version,
        emit_flags: flags,
        ir_schema_version,
        output_path,
        output_sha256: field("output.sha256"),
        output_bytes: parse_u64(&field("output.bytes"), "output.bytes"),
        output_counts,
    }
}

fn parse_u64(value: &str, field: &str) -> u64 {
    value
        .parse()
        .unwrap_or_else(|_| panic!("provenance field `{field}` value `{value}` is not an integer"))
}

fn split_flags(value: &str) -> Vec<String> {
    if value.is_empty() {
        Vec::new()
    } else {
        value.split('\u{1f}').map(str::to_owned).collect()
    }
}

fn parse_fields(output: &Output, context: &str) -> BTreeMap<String, String> {
    let text = String::from_utf8(output.stdout.clone())
        .unwrap_or_else(|error| panic!("{context} emitted non-UTF-8 output: {error}"));
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let (key, value) = line
            .split_once('\t')
            .unwrap_or_else(|| panic!("{context} emitted a malformed line: {line:?}"));
        assert!(
            fields.insert(key.to_owned(), value.to_owned()).is_none(),
            "{context} emitted duplicate field `{key}`"
        );
    }
    fields
}

fn run_python(script: &str, args: &[&Path], context: &str) -> Output {
    let mut command = Command::new(python_interpreter());
    command.arg("-c").arg(script);
    for arg in args {
        command.arg(arg);
    }
    command
        .output()
        .unwrap_or_else(|error| panic!("failed to spawn Python for {context}: {error}"))
}

fn contained_file(root: &Path, candidate: &Path, label: &str) -> PathBuf {
    let canonical = candidate.canonicalize().unwrap_or_else(|error| {
        panic!(
            "{label} {} is missing or unreadable: {error}",
            candidate.display()
        )
    });
    assert!(
        canonical.starts_with(root),
        "{label} {} resolves outside the blr_sys crate root {}",
        candidate.display(),
        root.display()
    );
    assert!(
        canonical.is_file(),
        "{label} {} is not a regular file",
        canonical.display()
    );
    canonical
}

fn resolve_manifest_file(root: &Path, raw: &str, label: &str) -> PathBuf {
    let relative = Path::new(raw);
    assert!(
        !relative.is_absolute(),
        "provenance {label} must be crate-relative: {raw:?}"
    );
    assert!(
        relative
            .components()
            .all(|component| !matches!(component, Component::ParentDir)),
        "provenance {label} contains parent traversal: {raw:?}"
    );
    contained_file(root, &root.join(relative), label)
}

/// The interpreter used by the provenance helpers.
pub fn python_interpreter() -> std::ffi::OsString {
    env::var_os("PYO3_PYTHON").unwrap_or_else(|| std::ffi::OsString::from("python3"))
}

/// SHA-256 of a file, via Python's stdlib `hashlib` (lowercase hex).
pub fn sha256_file(path: &Path) -> String {
    let out = run_python(
        "import hashlib, sys; print(hashlib.sha256(open(sys.argv[1], 'rb').read()).hexdigest())",
        &[path],
        &format!("hash {}", path.display()),
    );
    assert!(
        out.status.success(),
        "failed to hash {}: {}",
        path.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn cargo_executable() -> std::ffi::OsString {
    let candidate = env::var_os("CARGO").unwrap_or_else(|| std::ffi::OsString::from("cargo"));
    let path = Path::new(&candidate);
    let name = path.file_name().and_then(OsStr::to_str).unwrap_or_else(|| {
        panic!(
            "CARGO does not name a cargo executable: `{}`",
            path.display()
        )
    });
    assert!(
        matches!(name, "cargo" | "cargo.exe"),
        "CARGO must name cargo or cargo.exe, got `{}`",
        path.display()
    );
    if path.components().count() > 1 {
        let metadata = fs::metadata(path).unwrap_or_else(|error| {
            panic!(
                "CARGO executable `{}` is missing or unreadable: {error}",
                path.display()
            )
        });
        assert!(
            metadata.is_file(),
            "CARGO executable `{}` is not a regular file",
            path.display()
        );
        #[cfg(unix)]
        assert!(
            metadata.permissions().mode() & 0o111 != 0,
            "CARGO executable `{}` is not executable",
            path.display()
        );
    }
    candidate
}

fn repository_identity(value: &str) -> String {
    let value = value.trim().trim_end_matches('/');
    let value = if let Some(rest) = value.strip_prefix("git@") {
        rest.split_once(':')
            .map_or_else(|| rest.to_owned(), |(host, path)| format!("{host}/{path}"))
    } else if let Some(rest) = value.strip_prefix("ssh://git@") {
        rest.to_owned()
    } else if let Some(rest) = value.strip_prefix("https://") {
        rest.to_owned()
    } else if let Some(rest) = value.strip_prefix("http://") {
        rest.to_owned()
    } else if let Some(rest) = value.strip_prefix("git://") {
        rest.to_owned()
    } else {
        value.to_owned()
    };
    value
        .trim_end_matches('/')
        .trim_end_matches(".git")
        .to_ascii_lowercase()
}

#[derive(Debug, PartialEq, Eq)]
struct SchemaMetadata {
    blender: String,
    types: u64,
    operators: u64,
    functions: u64,
    functions_on_types: u64,
    function_args_total: u64,
    operator_args_total: u64,
    properties_total: u64,
    enum_properties: u64,
    typed_pointer_props: u64,
    max_inheritance_depth: u64,
}

#[expect(
    clippy::too_many_lines,
    reason = "the embedded Python schema reader is kept inline with its Rust result parsing"
)]
fn schema_metadata(path: &Path) -> SchemaMetadata {
    let script = r#"
import json, sys

def no_duplicates(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key: %s" % key)
        result[key] = value
    return result

with open(sys.argv[1], encoding="utf-8") as stream:
    document = json.load(stream, object_pairs_hook=no_duplicates)

def exact_keys(value, expected, label):
    if not isinstance(value, dict):
        raise TypeError("%s must be an object" % label)
    actual = set(value)
    expected = set(expected)
    missing = sorted(expected - actual)
    unknown = sorted(actual - expected)
    if missing or unknown:
        raise ValueError("%s keys mismatch (missing=%r unknown=%r)" % (label, missing, unknown))

exact_keys(
    document,
    {"blender_version", "blender_version_string", "counts", "types", "operators"},
    "RNA schema",
)

def required_string(value, label, allow_empty=False):
    if not isinstance(value, str) or (not allow_empty and not value):
        raise TypeError("%s must be a string" % label)
    return value

def required_bool(value, label):
    if not isinstance(value, bool):
        raise TypeError("%s must be bool" % label)
    return value

def required_integer(value, label):
    if isinstance(value, bool) or not isinstance(value, int) or value < 0:
        raise TypeError("%s must be a non-negative integer" % label)
    return value

def required_list(value, label):
    if not isinstance(value, list):
        raise TypeError("%s must be a list" % label)
    return value

def nullable_string(value, label):
    if value is not None:
        required_string(value, label)

PROPERTY_KEYS = {
    "identifier", "type", "subtype", "is_array", "array_length", "array_dimensions",
    "is_readonly", "is_required", "is_never_none", "is_argument_optional", "default_str",
    "fixed_type", "collection_srna",
}
SUPPORTED_PROPERTY_TYPES = {"boolean", "float", "int", "enum", "pointer", "collection", "string"}

def validate_property(value, label):
    if not isinstance(value, dict):
        raise TypeError("%s must be an object" % label)
    if "type" not in value:
        exact_keys(value, PROPERTY_KEYS, label)
    prop_type = required_string(value["type"], label + ".type")
    if prop_type not in SUPPORTED_PROPERTY_TYPES:
        raise ValueError("%s.type is unsupported" % label)
    exact_keys(value, PROPERTY_KEYS | ({"is_enum_flag", "enum_items"} if prop_type == "enum" else set()), label)
    required_string(value["identifier"], label + ".identifier")
    required_string(value["subtype"], label + ".subtype", allow_empty=True)
    required_bool(value["is_array"], label + ".is_array")
    required_integer(value["array_length"], label + ".array_length")
    dimensions = required_list(value["array_dimensions"], label + ".array_dimensions")
    for index, dimension in enumerate(dimensions):
        required_integer(dimension, "%s[%d]" % (label + ".array_dimensions", index))
    for key in ("is_readonly", "is_required", "is_never_none", "is_argument_optional"):
        required_bool(value[key], label + "." + key)
    required_string(value["default_str"], label + ".default_str", allow_empty=True)
    nullable_string(value["fixed_type"], label + ".fixed_type")
    nullable_string(value["collection_srna"], label + ".collection_srna")

    if prop_type == "enum":
        required_bool(value["is_enum_flag"], label + ".is_enum_flag")
        for index, item in enumerate(required_list(value["enum_items"], label + ".enum_items")):
            item_label = "%s[%d]" % (label + ".enum_items", index)
            if not isinstance(item, list) or len(item) < 3:
                raise TypeError("%s must contain three strings" % item_label)
            for field, text in enumerate(item[:3]):
                required_string(text, "%s[%d]" % (item_label, field), allow_empty=True)

def validate_function(value, label):
    exact_keys(value, {"identifier", "is_classmethod", "args", "returns"}, label)
    required_string(value["identifier"], label + ".identifier")
    required_bool(value["is_classmethod"], label + ".is_classmethod")
    for index, argument in enumerate(required_list(value["args"], label + ".args")):
        validate_property(argument, "%s[%d]" % (label + ".args", index))
    for index, returned in enumerate(required_list(value["returns"], label + ".returns")):
        validate_property(returned, "%s[%d]" % (label + ".returns", index))

def validate_type(name, value):
    label = "types[%r]" % name
    exact_keys(value, {"module", "base", "bases", "nested", "n_functions", "functions", "properties"}, label)
    required_string(value["module"], label + ".module")
    nullable_string(value["base"], label + ".base")
    for index, base in enumerate(required_list(value["bases"], label + ".bases")):
        required_string(base, "%s[%d]" % (label + ".bases", index))
    nullable_string(value["nested"], label + ".nested")
    functions = required_list(value["functions"], label + ".functions")
    if required_integer(value["n_functions"], label + ".n_functions") != len(functions):
        raise ValueError("%s.n_functions does not match functions" % label)
    for index, function in enumerate(functions):
        validate_function(function, "%s[%d]" % (label + ".functions", index))
    for index, prop in enumerate(required_list(value["properties"], label + ".properties")):
        validate_property(prop, "%s[%d]" % (label + ".properties", index))

def validate_operator(name, value):
    label = "operators[%r]" % name
    exact_keys(value, {"module", "n_args", "args"}, label)
    required_string(value["module"], label + ".module")
    args = required_list(value["args"], label + ".args")
    if required_integer(value["n_args"], label + ".n_args") != len(args):
        raise ValueError("%s.n_args does not match args" % label)
    for index, argument in enumerate(args):
        validate_property(argument, "%s[%d]" % (label + ".args", index))

version = document["blender_version"]
if (not isinstance(version, list) or len(version) != 3
        or any(isinstance(item, bool) or not isinstance(item, int) or item < 0 for item in version)):
    raise TypeError("blender_version must be a three-item non-negative integer list")
required_string(document["blender_version_string"], "blender_version_string")
types = document["types"]
operators = document["operators"]
if not isinstance(types, dict) or not isinstance(operators, dict):
    raise TypeError("types and operators must be objects")
for name, info in types.items():
    required_string(name, "type name")
    validate_type(name, info)
for name, info in operators.items():
    required_string(name, "operator name")
    validate_operator(name, info)

functions_on_types = 0
function_args_total = 0
properties_total = 0
enum_properties = 0
typed_pointer_props = 0
max_inheritance_depth = 0
for info in types.values():
    bases = info["bases"]
    properties = info["properties"]
    functions = info["functions"]
    if not isinstance(bases, list) or not isinstance(properties, list) or not isinstance(functions, list):
        raise TypeError("type bases, properties, and functions must be lists")
    max_inheritance_depth = max(max_inheritance_depth, len(bases))
    properties_total += len(properties)
    enum_properties += sum(1 for prop in properties if prop["type"] == "enum")
    typed_pointer_props += sum(1 for prop in properties if prop["fixed_type"])
    functions_on_types += len(functions)
    for function in functions:
        args = function["args"]
        if not isinstance(args, list):
            raise TypeError("function args must be lists")
        function_args_total += len(args)
operator_args_total = 0
for operator in operators.values():
    args = operator["args"]
    if not isinstance(args, list):
        raise TypeError("operator args must be lists")
    operator_args_total += len(args)

computed = {
    "types": len(types),
    "operators": len(operators),
    # BuildRNAInfo currently exposes type functions as its top-level function map;
    # the two counts are intentionally bound together by the serialized schema.
    "functions": functions_on_types,
    "functions_on_types": functions_on_types,
    "function_args_total": function_args_total,
    "operator_args_total": operator_args_total,
    "properties_total": properties_total,
    "enum_properties": enum_properties,
    "typed_pointer_props": typed_pointer_props,
    "max_inheritance_depth": max_inheritance_depth,
}
declared = document["counts"]
if not isinstance(declared, dict) or set(declared) != set(computed):
    raise ValueError("schema counts keys do not match the recomputable schema surface")
for key, value in computed.items():
    if isinstance(declared[key], bool) or not isinstance(declared[key], int) or declared[key] < 0:
        raise TypeError("schema counts.%s must be a non-negative integer" % key)
    if declared[key] != value:
        raise ValueError("schema counts.%s declares %r, recomputed %r" % (key, declared[key], value))

print("blender\t%s" % ".".join(str(item) for item in version))
for key, value in computed.items():
    print("counts.%s\t%s" % (key, value))
    "#;
    let output = run_python(
        script,
        &[path],
        &format!("validate RNA schema {}", path.display()),
    );
    assert!(
        output.status.success(),
        "RNA schema {} failed internal count/version validation:\n{}",
        path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    let fields = parse_fields(&output, "RNA schema validator");
    let field = |key: &str| -> &str {
        fields
            .get(key)
            .unwrap_or_else(|| panic!("RNA schema validator omitted `{key}`"))
    };
    SchemaMetadata {
        blender: field("blender").to_owned(),
        types: parse_u64(field("counts.types"), "schema counts.types"),
        operators: parse_u64(field("counts.operators"), "schema counts.operators"),
        functions: parse_u64(field("counts.functions"), "schema counts.functions"),
        functions_on_types: parse_u64(
            field("counts.functions_on_types"),
            "schema counts.functions_on_types",
        ),
        function_args_total: parse_u64(
            field("counts.function_args_total"),
            "schema counts.function_args_total",
        ),
        operator_args_total: parse_u64(
            field("counts.operator_args_total"),
            "schema counts.operator_args_total",
        ),
        properties_total: parse_u64(
            field("counts.properties_total"),
            "schema counts.properties_total",
        ),
        enum_properties: parse_u64(
            field("counts.enum_properties"),
            "schema counts.enum_properties",
        ),
        typed_pointer_props: parse_u64(
            field("counts.typed_pointer_props"),
            "schema counts.typed_pointer_props",
        ),
        max_inheritance_depth: parse_u64(
            field("counts.max_inheritance_depth"),
            "schema counts.max_inheritance_depth",
        ),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "the embedded Python output counter is kept inline with its Rust result parsing"
)]
fn generated_output_counts(output_path: &Path, schema_path: &Path) -> OutputCounts {
    let script = r##"
import json, sys

def no_duplicates(pairs):
    result = {}
    for key, value in pairs:
        if key in result:
            raise ValueError("duplicate JSON key: %s" % key)
        result[key] = value
    return result

with open(sys.argv[1], encoding="utf-8") as stream:
    source = stream.read()
with open(sys.argv[2], encoding="utf-8") as stream:
    schema = json.load(stream, object_pairs_hook=no_duplicates)
operators = schema["operators"]
if not isinstance(operators, dict):
    raise TypeError("schema operators must be an object")

def rust_tokens(text):
    """Tokenize enough Rust syntax to prove module/item ownership.

    This is intentionally a lexical parser, not an indentation or substring
    count: comments, strings, raw strings, and nested block comments cannot
    manufacture generated items. Braces are tracked so only direct members of
    `bpy` and `bpy::types` contribute to the pinned surface counts.
    """
    tokens = []
    index = 0
    size = len(text)

    def skip_quoted(start, quote):
        cursor = start + 1
        while cursor < size:
            if text[cursor] == "\\":
                cursor += 2
            elif text[cursor] == quote:
                return cursor + 1
            else:
                cursor += 1
        raise ValueError("unterminated Rust quoted literal")

    def raw_start(start):
        cursor = start
        if text[cursor] == "b":
            cursor += 1
            if cursor < size and text[cursor] == "r":
                cursor += 1
        elif text[cursor] == "r":
            cursor += 1
        else:
            return None
        hash_start = cursor
        while cursor < size and text[cursor] == "#":
            cursor += 1
        hashes = cursor - hash_start
        if text[cursor:cursor + 1] != '"':
            return None
        return cursor, hashes

    while index < size:
        if text[index].isspace():
            index += 1
            continue
        if text.startswith("//", index):
            newline = text.find("\n", index + 2)
            index = size if newline < 0 else newline + 1
            continue
        if text.startswith("/*", index):
            depth = 1
            index += 2
            while index < size and depth:
                if text.startswith("/*", index):
                    depth += 1
                    index += 2
                elif text.startswith("*/", index):
                    depth -= 1
                    index += 2
                else:
                    index += 1
            if depth:
                raise ValueError("unterminated Rust block comment")
            continue
        raw = raw_start(index) if text[index] in "br" else None
        if raw is not None:
            quote, hashes = raw
            marker = '"' + ("#" * hashes)
            end = text.find(marker, quote + 1)
            if end < 0:
                raise ValueError("unterminated Rust raw string")
            index = end + len(marker)
            continue
        if text[index] in '"':
            index = skip_quoted(index, text[index])
            continue
        if text[index] == "'":
            # Lifetimes (`'py`) are not character literals. Keep their name as
            # a harmless token; skip actual character literals completely.
            next_char = text[index + 1:index + 2]
            if next_char and (next_char.isalpha() or next_char == "_"):
                tokens.append("'")
                index += 1
                continue
            index = skip_quoted(index, "'")
            continue
        if text[index].isalpha() or text[index] == "_":
            end = index + 1
            while end < size and (text[end].isalnum() or text[end] == "_"):
                end += 1
            tokens.append(text[index:end])
            index = end
            continue
        tokens.append(text[index])
        index += 1
    return tokens


tokens = rust_tokens(source)
module_path = []
brace_stack = []
pending_module = None
modules = []
classes = []
enums = []
root_functions = []
operator_modules = []
operator_functions = []
index = 0
while index < len(tokens):
    token = tokens[index]
    if token == "mod" and index + 1 < len(tokens):
        name = tokens[index + 1]
        if name.isidentifier():
            pending_module = name
    elif token == ";":
        pending_module = None
    elif token == "{":
        if pending_module is not None:
            module_path.append(pending_module)
            brace_stack.append(("module", pending_module))
            modules.append(tuple(module_path))
            if tuple(module_path) == ("bpy", "ops"):
                operator_modules.append(tuple(module_path))
            pending_module = None
        else:
            brace_stack.append(("block", None))
    elif token == "}":
        if not brace_stack:
            raise ValueError("generated Rust has an unmatched closing brace")
        kind, name = brace_stack.pop()
        if kind == "module":
            if not module_path or module_path[-1] != name:
                raise ValueError("generated Rust module nesting is malformed")
            module_path.pop()
    elif token == "pub" and index + 2 < len(tokens):
        item_kind = tokens[index + 1]
        item_name = tokens[index + 2]
        direct_module = bool(brace_stack) and brace_stack[-1][0] == "module"
        if item_kind == "struct" and tuple(module_path) == ("bpy", "types") and direct_module:
            classes.append(item_name)
        elif item_kind == "enum" and tuple(module_path) == ("bpy", "types") and direct_module:
            enums.append(item_name)
        elif item_kind == "fn" and tuple(module_path) == ("bpy",) and direct_module:
            root_functions.append(item_name)
        elif item_kind == "fn" and tuple(module_path[:2]) == ("bpy", "ops"):
            operator_functions.append(item_name)
    index += 1

if brace_stack or module_path:
    raise ValueError("generated Rust has an unterminated module or block")
if modules != [("bpy",), ("bpy", "types")]:
    raise ValueError("generated Rust must contain exactly the bpy and bpy::types modules")
if len(classes) != len(set(classes)) or len(enums) != len(set(enums)):
    raise ValueError("generated Rust has duplicate direct bpy::types items")
if sorted(root_functions) != ["context", "data"]:
    raise ValueError("generated bpy module anchors must be exactly data and context")
if operator_modules or operator_functions:
    raise ValueError("generated Rust contains bpy.ops operators despite the blocklist")

counts = {
    "classes": len(classes),
    "enums": len(enums),
    "module_anchors": len(root_functions),
    "operators_dropped": len(operators),
}
for key, value in counts.items():
    print("%s\t%s" % (key, value))
    "##;
    let output = run_python(
        script,
        &[output_path, schema_path],
        &format!(
            "recompute generated output counts for {}",
            output_path.display()
        ),
    );
    assert!(
        output.status.success(),
        "generated output {} failed structural count validation:\n{}",
        output_path.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    let fields = parse_fields(&output, "generated output counter");
    let field = |key: &str| -> &str {
        fields
            .get(key)
            .unwrap_or_else(|| panic!("generated output counter omitted `{key}`"))
    };
    OutputCounts {
        classes: parse_u64(field("classes"), "output counts.classes"),
        enums: parse_u64(field("enums"), "output counts.enums"),
        module_anchors: parse_u64(field("module_anchors"), "output counts.module_anchors"),
        operators_dropped: parse_u64(
            field("operators_dropped"),
            "output counts.operators_dropped",
        ),
    }
}

impl Provenance {
    /// Stale-manifest guard: the pinned schema and provider script on disk must
    /// hash to exactly what the manifest recorded, and the schema's own version
    /// and counts must recompute to the declared values, before any pipeline runs.
    pub fn assert_inputs_fresh(&self) {
        for (name, path, recorded) in [
            ("schema", &self.schema_path, &self.schema_sha256),
            ("provider", &self.provider_path, &self.provider_sha256),
        ] {
            let actual = sha256_file(path);
            assert_eq!(
                &actual,
                recorded,
                "STALE MANIFEST: {name} {} hashes to {actual}, but generated/provenance.json records {recorded}; update the manifest together with an intentional regeneration or restore the file",
                path.display()
            );
        }

        let metadata = schema_metadata(&self.schema_path);
        assert_eq!(
            metadata.blender, self.blender,
            "provenance Blender version {} does not match the recomputed schema version {}",
            self.blender, metadata.blender
        );
    }

    /// Bind the committed artifact to the manifest: its byte count, SHA-256,
    /// and generated structural counts must all match the recorded identity.
    pub fn assert_output_bound(&self) {
        let bytes = fs::read(&self.output_path).unwrap_or_else(|error| {
            panic!("failed to read {}: {error}", self.output_path.display())
        });
        let actual_len = bytes.len() as u64;
        let actual_sha = sha256_file(&self.output_path);
        assert_eq!(
            actual_len,
            self.output_bytes,
            "committed {} has {actual_len} bytes, but generated/provenance.json records {}",
            self.output_path.display(),
            self.output_bytes
        );
        assert_eq!(
            actual_sha,
            self.output_sha256,
            "committed {} has SHA-256 {actual_sha}, but generated/provenance.json records {}",
            self.output_path.display(),
            self.output_sha256
        );

        let actual_counts = generated_output_counts(&self.output_path, &self.schema_path);
        assert_eq!(
            actual_counts,
            self.output_counts,
            "generated output counts for {} are {:?}, but generated/provenance.json records {:?}",
            self.output_path.display(),
            actual_counts,
            self.output_counts
        );
    }

    /// Verify that the provider emitted the IR envelope version recorded by the
    /// manifest before handing the file to the generator.
    pub fn assert_ir_bound(&self, ir_path: &Path) {
        let output = run_python(
            r#"
import json, sys
with open(sys.argv[1], encoding="utf-8") as stream:
    document = json.load(stream)
if not isinstance(document, dict) or set(document) != {"schema_version", "schema"}:
    raise ValueError("IR envelope must contain exactly schema_version and schema")
if isinstance(document["schema_version"], bool) or not isinstance(document["schema_version"], int):
    raise TypeError("IR envelope schema_version must be an integer")
if document["schema_version"] != int(sys.argv[2]):
    raise ValueError("IR envelope schema_version %r does not match manifest %s" % (document["schema_version"], sys.argv[2]))
if not isinstance(document["schema"], dict):
    raise TypeError("IR envelope schema must be an object")
"#,
            &[ir_path, Path::new(&self.ir_schema_version.to_string())],
            &format!("validate generated IR envelope {}", ir_path.display()),
        );
        assert!(
            output.status.success(),
            "provider IR {} does not match provenance ir.schema_version {}:\n{}",
            ir_path.display(),
            self.ir_schema_version,
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Return the exact, manifest-bound emitter flags.
    pub fn emit_flags(&self) -> &[String] {
        &self.emit_flags
    }

    /// Resolve the `pyo3_bindgen` CLI under the pinned-generator contract.
    ///
    /// `PYO3_BINDGEN_BIN` remains an explicit, acknowledged escape because a
    /// binary has no checkout metadata to inspect. The normal path requires the
    /// supplied manifest to be the canonical tracked-root `Cargo.toml`, the
    /// checkout to be clean and at the pinned revision, and its lockfile to
    /// resolve exactly the manifest's `PyO3` version.
    pub fn generator_command(&self) -> Command {
        if let Some(bin) = env::var_os("PYO3_BINDGEN_BIN") {
            assert_eq!(
                env::var("PYO3_BINDGEN_BIN_UNPINNED_OK").as_deref(),
                Ok("1"),
                "PYO3_BINDGEN_BIN is set, which bypasses the pinned-generator checkout check; set PYO3_BINDGEN_BIN_UNPINNED_OK=1 to explicitly acknowledge an unpinned generator binary, or unset PYO3_BINDGEN_BIN"
            );
            let mut command = Command::new(bin);
            command
                .env("PYO3_BINDGEN_PYO3_VERSION", &self.pyo3_version)
                .env_remove("BLR_SCHEMA_IR_ALLOW_ABSENT_USED_TYPES");
            return command;
        }

        let manifest = env::var_os("PYO3_BINDGEN_MANIFEST_DIR").map_or_else(
            || self.root.join("../../../pyo3_bindgen/Cargo.toml"),
            PathBuf::from,
        );
        let manifest_metadata = fs::symlink_metadata(&manifest).unwrap_or_else(|error| {
            panic!(
                "generator manifest {} is missing or unreadable: {error}",
                manifest.display()
            )
        });
        assert!(
            manifest_metadata.file_type().is_file(),
            "generator manifest {} must be a regular, non-symlink file",
            manifest.display()
        );
        let manifest = manifest.canonicalize().unwrap_or_else(|error| {
            panic!(
                "generator manifest {} is missing or unreadable: {error}",
                manifest.display()
            )
        });
        self.assert_checkout_pinned(&manifest);

        let mut command = Command::new(cargo_executable());
        command
            .env("PYO3_BINDGEN_PYO3_VERSION", &self.pyo3_version)
            .env_remove("BLR_SCHEMA_IR_ALLOW_ABSENT_USED_TYPES")
            .arg("run")
            .arg("--quiet")
            .arg("--locked")
            .arg("--manifest-path")
            .arg(manifest)
            .arg("-p")
            .arg("pyo3_bindgen_cli")
            .arg("--");
        command
    }

    /// The generator checkout must be exactly the pinned revision with a clean
    /// tree, and `manifest` must be its tracked repository-root Cargo.toml.
    #[expect(
        clippy::too_many_lines,
        reason = "one fail-closed check covers every pinned-checkout precondition in sequence"
    )]
    fn assert_checkout_pinned(&self, manifest: &Path) {
        assert_eq!(
            manifest.file_name(),
            Some(OsStr::new("Cargo.toml")),
            "generator manifest {} must be named Cargo.toml",
            manifest.display()
        );
        assert!(
            manifest.is_file(),
            "generator manifest {} is not a regular file",
            manifest.display()
        );

        let checkout = manifest
            .parent()
            .unwrap_or_else(|| panic!("{} has no parent directory", manifest.display()));
        let fix = format!(
            "fix (clean scratch clone at the pin):\n  git clone {} <scratch> && git -C <scratch> checkout {}\n  export PYO3_BINDGEN_MANIFEST_DIR=<scratch>/Cargo.toml",
            self.generator_repository, self.generator_revision
        );

        let root_output = Command::new("git")
            .arg("-C")
            .arg(checkout)
            .args(["rev-parse", "--show-toplevel"])
            .output()
            .expect("failed to spawn git to locate the generator repository root");
        assert!(
            root_output.status.success(),
            "could not locate the generator repository root for {}:\n{}\n{fix}",
            manifest.display(),
            String::from_utf8_lossy(&root_output.stderr)
        );
        let git_root = PathBuf::from(String::from_utf8_lossy(&root_output.stdout).trim())
            .canonicalize()
            .unwrap_or_else(|error| panic!("generator git root is not canonical: {error}"));
        assert_eq!(
            manifest,
            &git_root.join("Cargo.toml"),
            "PYO3_BINDGEN_MANIFEST_DIR must name the exact tracked-root Cargo.toml (got {}, root {}); refusing nested or redirected manifests\n{fix}",
            manifest.display(),
            git_root.display()
        );

        let remote = Command::new("git")
            .arg("-C")
            .arg(&git_root)
            .args(["remote", "get-url", "origin"])
            .output()
            .expect("failed to spawn git to verify the generator repository remote");
        assert!(
            remote.status.success(),
            "generator checkout {} has no readable origin remote; refusing to run an unbound source tree\n{fix}",
            git_root.display()
        );
        let actual_remote = repository_identity(&String::from_utf8_lossy(&remote.stdout));
        let expected_remote = repository_identity(&self.generator_repository);
        assert_eq!(
            actual_remote,
            expected_remote,
            "generator checkout {} origin remote {actual_remote:?} is not bound to the manifest repository {expected_remote:?}; refusing to run an ambiguously sourced generator\n{fix}",
            git_root.display()
        );

        let head = Command::new("git")
            .arg("-C")
            .arg(&git_root)
            .args(["rev-parse", "HEAD"])
            .output()
            .expect("failed to spawn git to verify the generator checkout revision");
        assert!(
            head.status.success(),
            "could not resolve the generator revision at {}:\n{}\n{fix}",
            git_root.display(),
            String::from_utf8_lossy(&head.stderr)
        );
        let head = String::from_utf8_lossy(&head.stdout).trim().to_owned();
        assert_eq!(
            head,
            self.generator_revision,
            "generator checkout {} is at revision {}, but generated/provenance.json pins {}; refusing to run an unpinned generator (this check never mutates the checkout)\n{fix}",
            git_root.display(),
            head,
            self.generator_revision
        );

        let status = Command::new("git")
            .arg("-C")
            .arg(&git_root)
            .args([
                "status",
                "--porcelain",
                "--ignored",
                "--untracked-files=all",
            ])
            .output()
            .expect("failed to spawn git to verify the generator checkout is clean");
        assert!(
            status.status.success(),
            "could not verify the generator checkout at {} is clean:\n{}\n{fix}",
            git_root.display(),
            String::from_utf8_lossy(&status.stderr)
        );
        let dirt = String::from_utf8_lossy(&status.stdout).trim().to_owned();
        assert!(
            dirt.is_empty(),
            "generator checkout {} has uncommitted or ignored files; refusing to run sources that do not match pinned revision {}\n{fix}\n--- git status --porcelain --ignored ---\n{dirt}",
            git_root.display(),
            self.generator_revision
        );

        let tracked = Command::new("git")
            .arg("-C")
            .arg(&git_root)
            .args(["ls-files", "--error-unmatch", "--stage", "Cargo.toml"])
            .output()
            .expect("failed to spawn git to verify the generator manifest is tracked");
        assert!(
            tracked.status.success(),
            "the generator manifest {} is not tracked at pinned revision {}; refusing to run an arbitrary package\n{fix}",
            manifest.display(),
            self.generator_revision
        );

        let lock = git_root.join("Cargo.lock");
        assert!(
            fs::symlink_metadata(&lock).is_ok_and(|metadata| metadata.file_type().is_file()),
            "generator checkout {} has no regular, non-symlink Cargo.lock\n{fix}",
            git_root.display()
        );
        let canonical_lock = lock.canonicalize().unwrap_or_else(|error| {
            panic!(
                "generator lockfile {} is missing or unreadable: {error}\n{fix}",
                lock.display()
            )
        });
        assert_eq!(
            canonical_lock,
            lock,
            "generator lockfile {} must resolve to the exact tracked repository-root Cargo.lock\n{fix}",
            lock.display()
        );
        let tracked_lock = Command::new("git")
            .arg("-C")
            .arg(&git_root)
            .args(["ls-files", "--error-unmatch", "--stage", "Cargo.lock"])
            .output()
            .expect("failed to spawn git to verify the generator lockfile is tracked");
        assert!(
            tracked_lock.status.success(),
            "the generator lockfile {} is not tracked at pinned revision {}; refusing to run an arbitrary dependency resolution\n{fix}",
            lock.display(),
            self.generator_revision
        );
        let lock_check = run_python(
            r#"
import re, sys
with open(sys.argv[1], encoding="utf-8") as stream:
    lock = stream.read()
versions = []
for package in re.split(r"(?m)^\[\[package\]\]\s*", lock)[1:]:
    name = re.search(r'(?m)^name\s*=\s*"([^"]+)"\s*$', package)
    if name and name.group(1) == "pyo3":
        version = re.search(r'(?m)^version\s*=\s*"([^"]+)"\s*$', package)
        versions.append(version.group(1) if version else None)
if versions != [sys.argv[2]]:
    raise ValueError("Cargo.lock pyo3 versions %r do not match provenance %s" % (versions, sys.argv[2]))
"#,
            &[&lock, Path::new(&self.pyo3_version)],
            "validate generator Cargo.lock PyO3 version",
        );
        assert!(
            lock_check.status.success(),
            "generator checkout {} does not resolve PyO3 {} from its tracked lockfile:\n{}\n{fix}",
            git_root.display(),
            self.pyo3_version,
            String::from_utf8_lossy(&lock_check.stderr)
        );
    }
}
