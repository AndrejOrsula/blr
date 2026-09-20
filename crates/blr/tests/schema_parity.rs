//! Parity gates for the hand-curated Blender surfaces.
//!
//! The `blr` hand layer keeps three curated keep-sets that no compiler checks against
//! Blender evidence: the dynamic `bpy.context` member manifest
//! (`src/bpy/context_manifest.rs`), and the import/export operator identities, argument
//! sets, defaults, and extension families (`src/import.rs`, `src/export.rs`). These
//! tests verify each curated entry against the pinned RNA schema
//! (`crates/blr_sys/schema/rna_5_2.json`, the same artifact that drives codegen), so a
//! stale entry fails loudly instead of surviving as trust-me data.
//!
//! Direction of enforcement (deliberately asymmetric):
//!
//! - curated -> schema is MANDATORY: a curated entry naming a nonexistent schema
//!   type/operator/argument, or baking an enum token the operator does not accept,
//!   fails the test unless it is recorded in one of the documented exception lists
//!   below;
//! - schema -> curated is INFORMATIONAL: the curated files are deliberately selective
//!   keep-sets, not mirrors, so uncurated schema surface is only counted and printed
//!   (visible with `--nocapture`), never a failure.
//!
//! The curated *values* remain hand-written ergonomic policy (e.g. blr defaults may
//! differ from Blender's operator defaults); these tests check validity against the
//! schema, never equality with Blender's defaults.
//!
//! Host-only and unconditional: the evidence is committed data (`rna_5_2.json` plus
//! this crate's sources), parsed via `python3` (stdlib `json`, the same dependency the
//! `blr_sys` drift tooling shells out to) and `syn` (the `tracing_contract.rs`
//! tradition). No live Blender and no generator checkout are required.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

use blr::{
    BlError,
    domain::{OperatorArguments, OperatorId, OperatorValue},
    enums::{AxisEnum, DirectionXYZ, PlyImportColors},
    export::{
        AbcExporter, BlendExport, DaeExporter, FbxExporter, GltfExporter, ObjExporter, PlyExporter,
        StlExporter, UsdExporter, X3dExporter,
    },
    import::{
        AbcImporter, BlendImport, DaeImporter, FbxImporter, GltfImporter, ObjImporter, PlyImporter,
        StlImporter, SvgImporter, UsdImporter, X3dImporter,
    },
};

// ---------------------------------------------------------------------------------------------
// Documented exception lists (deliberate divergences from the pinned schema)
// ---------------------------------------------------------------------------------------------

/// Curated context members that are ALSO static RNA `Context` properties.
///
/// The manifest is Tier 2 by contract: it curates only the dynamic members Blender's context
/// system populates per editor area/mode, which are absent from the RNA `Context` type (its
/// static properties are covered by the generated binding instead). A member appearing in both
/// places means either redundant curation or an upstream member migration into RNA — record the
/// deliberate cases here with a reason, or fix the manifest. Empty at the current pin.
const CONTEXT_RNA_OVERLAP_EXCEPTIONS: &[&str] = &[];

/// Curated importer/exporter types whose `operator()` deliberately errors because Blender 5.2
/// removed the format's operator. An `Err` from any other type, or an `Ok` from one of these,
/// is curation drift and fails the test.
const EXPECTED_UNSUPPORTED: &[&str] = &["DaeImporter", "X3dImporter", "DaeExporter", "X3dExporter"];

/// Curated file extensions that are deliberately broader than the operator's `filter_glob`
/// default in the pinned schema, as `(dotted operator, extension)`.
///
/// `filter_glob` is only the file-browser UI filter; the operators genuinely accept these
/// forms, so the divergence is capability-true and kept:
/// - `wm.usd_import` / `wm.usd_export` filter on `*.usd` alone but handle every USD container
///   form (`.usda` ASCII, `.usdc` crate binary, `.usdz` package);
/// - `export_scene.gltf` filters on `*.glb` (its default container) but writes `.gltf` when
///   `export_format` selects a non-GLB layout.
const EXTENSION_GLOB_EXCEPTIONS: &[(&str, &str)] = &[
    ("wm.usd_import", "usda"),
    ("wm.usd_import", "usdc"),
    ("wm.usd_import", "usdz"),
    ("wm.usd_export", "usda"),
    ("wm.usd_export", "usdc"),
    ("wm.usd_export", "usdz"),
    ("export_scene.gltf", "gltf"),
];

/// Baked enum tokens that deliberately diverge from the pinned schema's `enum_items`, as
/// `(dotted operator, argument, token)`. Empty at the current pin: every baked token is
/// schema-valid. (Enum arguments whose `enum_items` are empty in the dump are dynamic
/// callback enums with no pinned evidence; they are skipped and counted, not excepted.)
const ENUM_TOKEN_EXCEPTIONS: &[(&str, &str, &str)] = &[];

const GLTF_LIGHTING_TOKENS: &[&str] = &["SPEC", "COMPAT", "RAW"];
const GLTF_UI_TOKENS: &[&str] = &["GENERAL", "MESHES", "OBJECTS", "ANIMATION"];
const GLTF_IMAGE_TOKENS: &[&str] = &["AUTO", "JPEG", "WEBP", "NONE"];
const GLTF_MATERIAL_TOKENS: &[&str] = &["EXPORT", "PLACEHOLDER", "VIEWPORT", "NONE"];
const GLTF_VERTEX_COLOR_TOKENS: &[&str] = &["MATERIAL", "ACTIVE", "NAME", "NONE"];
const GLTF_ANIMATION_TOKENS: &[&str] = &[
    "ACTIONS",
    "ACTIVE_ACTIONS",
    "BROADCAST",
    "NLA_TRACKS",
    "SCENE",
];
const GLTF_NEGATIVE_FRAME_TOKENS: &[&str] = &["SLIDE", "CROP"];
const USD_EVALUATION_TOKENS: &[&str] = &["RENDER", "VIEWPORT"];
const USD_TEXTURE_TOKENS: &[&str] = &["KEEP", "PRESERVE", "NEW"];

/// PLY's `ImportHelper` base contributes these file-browser arguments to the RNA signature.
/// They remain intentionally uncurated: `operator_request` supplies `filepath`, while the
/// remaining browser state is owned by Blender's file browser rather than the importer config.
const PLY_IMPORT_FILE_BROWSER_KEYS: &[&str] = &[
    "filepath",
    "directory",
    "files",
    "check_existing",
    "filter_blender",
    "filter_backup",
    "filter_image",
    "filter_movie",
    "filter_python",
    "filter_font",
    "filter_sound",
    "filter_text",
    "filter_archive",
    "filter_btx",
    "filter_alembic",
    "filter_usd",
    "filter_obj",
    "filter_volume",
    "filter_folder",
    "filter_blenlib",
    "filemode",
    "display_type",
    "sort_method",
    "filter_glob",
];

const PLY_IMPORT_SEMANTIC_KEYS: &[&str] = &[
    "global_scale",
    "use_scene_unit",
    "forward_axis",
    "up_axis",
    "merge_verts",
    "import_colors",
    "import_attributes",
];

// ---------------------------------------------------------------------------------------------
// Pinned-schema projection (python3 stdlib json -> TSV -> Rust)
// ---------------------------------------------------------------------------------------------

/// Dumb projector: loads the pinned RNA dump and prints TSV facts. All assertions live in
/// Rust; python only reshapes committed data (the `blr_sys` drift-tooling convention).
const PROJECTOR: &str = r#"
import ast, json, sys
src = json.load(open(sys.argv[1]))
wanted = set(sys.argv[2:])
types = src["types"]
ops = src["operators"]
for name in sorted(types):
    print("TYPE\t%s" % name)
for prop in types["Context"].get("properties", []):
    print("CTXPROP\t%s" % prop["identifier"])
print("OPCOUNT\t%d" % len(ops))
for key in sorted(ops):
    op = ops[key]
    dotted = "%s.%s" % (op["module"], key.split("_OT_", 1)[1])
    print("OP\t%s" % dotted)
    if dotted not in wanted:
        continue
    for arg in op.get("args", []):
        flag = "1" if arg.get("is_enum_flag") else "0"
        print("ARG\t%s\t%s\t%s\t%s" % (dotted, arg["identifier"], arg.get("type"), flag))
        print("DEFAULT\t%s\t%s\t%s" % (dotted, arg["identifier"], arg.get("default_str") or ""))
        for item in arg.get("enum_items") or []:
            print("ENUM\t%s\t%s\t%s" % (dotted, arg["identifier"], item[0]))
        if arg["identifier"] == "filter_glob":
            try:
                default = ast.literal_eval(arg.get("default_str") or "")
            except (SyntaxError, ValueError):
                default = None
            if isinstance(default, str):
                for pat in default.split(";"):
                    pat = pat.strip()
                    if pat.startswith("*."):
                        print("GLOB\t%s\t%s" % (dotted, pat[2:].lower()))
"#;

#[derive(Debug, Default)]
struct ArgInfo {
    ty: String,
    is_flag: bool,
    default_str: String,
    tokens: BTreeSet<String>,
}

#[derive(Debug, Default)]
struct Projection {
    /// Every RNA type name in the pinned schema.
    types: BTreeSet<String>,
    /// Static RNA `Context` property identifiers (the generated, non-manifest surface).
    ctx_props: BTreeSet<String>,
    /// Every operator as `module.name`.
    ops: BTreeSet<String>,
    /// Total operator count as reported by the schema.
    op_count: usize,
    /// Argument schemas for the curated operators only: dotted -> identifier -> info.
    args: BTreeMap<String, BTreeMap<String, ArgInfo>>,
    /// `filter_glob` default extensions for the curated operators: dotted -> extensions.
    globs: BTreeMap<String, BTreeSet<String>>,
}

fn schema_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../blr_sys/schema/rna_5_2.json")
}

/// The interpreter that runs [`PROJECTOR`].
///
/// `PYO3_PYTHON` first, because the Blender container deliberately ships no `python3` on `PATH` —
/// it embeds Blender's bundled CPython at `/opt/python` and points `PYO3_PYTHON` at it, so a
/// hardcoded `python3` cannot spawn there and every projection-backed gate dies inside the image.
/// The projector only needs stdlib `json` and `ast`, so any 3.x satisfies it; `python3` remains the
/// fallback for ordinary host runs.
fn python_interpreter() -> std::ffi::OsString {
    std::env::var_os("PYO3_PYTHON").unwrap_or_else(|| std::ffi::OsString::from("python3"))
}

fn projection() -> &'static Projection {
    static PROJECTION: OnceLock<Projection> = OnceLock::new();
    PROJECTION.get_or_init(|| {
        let wanted: BTreeSet<String> = curated_io()
            .iter()
            .filter_map(|io| io.operator.as_ref().ok())
            .map(|id| format!("{}.{}", id.module(), id.name()))
            .collect();
        let schema = schema_path();
        assert!(
            schema.is_file(),
            "pinned schema {} is missing; the parity gate has no evidence to check against",
            schema.display()
        );
        let out = Command::new(python_interpreter())
            .arg("-c")
            .arg(PROJECTOR)
            .arg(&schema)
            .args(&wanted)
            .output()
            .unwrap_or_else(|error| {
                panic!(
                    "failed to spawn {:?} to project the pinned RNA schema: {error}",
                    python_interpreter()
                )
            });
        assert!(
            out.status.success(),
            "schema projector failed on {}:\n{}",
            schema.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).expect("schema projector emitted non-UTF-8");

        let mut projection = Projection::default();
        for line in text.lines() {
            let mut cols = line.split('\t');
            let tag = cols.next().unwrap_or_default();
            let mut col = || {
                cols.next()
                    .unwrap_or_else(|| panic!("malformed projector line: {line}"))
            };
            match tag {
                "TYPE" => {
                    projection.types.insert(col().to_string());
                }
                "CTXPROP" => {
                    projection.ctx_props.insert(col().to_string());
                }
                "OPCOUNT" => {
                    projection.op_count = col().parse().expect("OPCOUNT must be an integer");
                }
                "OP" => {
                    projection.ops.insert(col().to_string());
                }
                "ARG" => {
                    let (op, ident) = (col().to_string(), col().to_string());
                    let (ty, flag) = (col().to_string(), col() == "1");
                    let info = projection
                        .args
                        .entry(op)
                        .or_default()
                        .entry(ident)
                        .or_default();
                    info.ty = ty;
                    info.is_flag = flag;
                }
                "DEFAULT" => {
                    let (op, ident, default_str) =
                        (col().to_string(), col().to_string(), col().to_string());
                    projection
                        .args
                        .entry(op)
                        .or_default()
                        .entry(ident)
                        .or_default()
                        .default_str = default_str;
                }
                "ENUM" => {
                    let (op, ident, token) =
                        (col().to_string(), col().to_string(), col().to_string());
                    projection
                        .args
                        .entry(op)
                        .or_default()
                        .entry(ident)
                        .or_default()
                        .tokens
                        .insert(token);
                }
                "GLOB" => {
                    let (op, ext) = (col().to_string(), col().to_string());
                    projection.globs.entry(op).or_default().insert(ext);
                }
                other => panic!("unknown projector tag `{other}` in line: {line}"),
            }
        }

        // Anti-vacuity floors: a broken projection must not green-light the gates.
        assert!(
            projection.types.len() > 1000,
            "schema projection looks empty ({} types)",
            projection.types.len()
        );
        assert!(
            projection.ops.len() > 2000 && projection.ops.len() == projection.op_count,
            "schema projection lost operators ({} of {})",
            projection.ops.len(),
            projection.op_count
        );
        assert!(
            projection.ctx_props.len() >= 15,
            "schema projection lost Context properties ({})",
            projection.ctx_props.len()
        );
        projection
    })
}

// ---------------------------------------------------------------------------------------------
// Curated inventory (committed test-side parity manifest; never public API)
// ---------------------------------------------------------------------------------------------

struct CuratedIo {
    rust_type: &'static str,
    operator: Result<OperatorId, BlError>,
    arguments: OperatorArguments,
    extensions: &'static [&'static str],
}

/// Every importer/exporter, captured through the real trait surface at its shipped defaults.
/// `import_export_inventory_is_complete` proves this list covers every `BlendImport`/
/// `BlendExport` impl in the sources, so a new format cannot dodge the parity gate.
fn curated_io() -> Vec<CuratedIo> {
    // `BlendImport` and `BlendExport` expose the same probe surface (`operator`,
    // `operator_arguments`, `EXTENSIONS`); each type implements exactly one of them,
    // so a single macro arm resolves unambiguously for both families.
    macro_rules! curated {
        ($ty:ty) => {
            CuratedIo {
                rust_type: stringify!($ty),
                operator: <$ty>::default().operator(),
                arguments: <$ty>::default().operator_arguments(),
                extensions: <$ty>::EXTENSIONS,
            }
        };
    }
    vec![
        curated!(AbcImporter),
        curated!(DaeImporter),
        curated!(FbxImporter),
        curated!(GltfImporter),
        curated!(ObjImporter),
        curated!(PlyImporter),
        curated!(StlImporter),
        curated!(SvgImporter),
        curated!(UsdImporter),
        curated!(X3dImporter),
        curated!(AbcExporter),
        curated!(DaeExporter),
        curated!(FbxExporter),
        curated!(GltfExporter),
        curated!(ObjExporter),
        curated!(PlyExporter),
        curated!(StlExporter),
        curated!(UsdExporter),
        curated!(X3dExporter),
    ]
}

// ---------------------------------------------------------------------------------------------
// Source scanning (syn; the `tracing_contract.rs` tradition)
// ---------------------------------------------------------------------------------------------

fn parse_source(rel: &str) -> syn::File {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel);
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
    syn::parse_file(&text)
        .unwrap_or_else(|error| panic!("failed to parse {}: {error}", path.display()))
}

struct CtxMember {
    key: String,
    /// Element type for `ctx_opt!`/`ctx_vec!`; `None` for the raw-handle `ctx_stub!`.
    element_type: Option<String>,
}

/// `(fn_name, ElementType, "key")` — the `ctx_opt!`/`ctx_vec!` argument shape.
struct TypedCtxArgs {
    _fn_name: syn::Ident,
    _comma1: syn::token::Comma,
    ty: syn::Type,
    _comma2: syn::token::Comma,
    key: syn::LitStr,
    _trailing: Option<syn::token::Comma>,
}

impl syn::parse::Parse for TypedCtxArgs {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        Ok(Self {
            _fn_name: input.parse()?,
            _comma1: input.parse()?,
            ty: input.parse()?,
            _comma2: input.parse()?,
            key: input.parse()?,
            _trailing: input.parse()?,
        })
    }
}

/// `(fn_name, "key")` — the `ctx_stub!` argument shape.
struct StubCtxArgs {
    _fn_name: syn::Ident,
    _comma: syn::token::Comma,
    key: syn::LitStr,
    _trailing: Option<syn::token::Comma>,
}

impl syn::parse::Parse for StubCtxArgs {
    fn parse(input: syn::parse::ParseStream) -> syn::Result<Self> {
        Ok(Self {
            _fn_name: input.parse()?,
            _comma: input.parse()?,
            key: input.parse()?,
            _trailing: input.parse()?,
        })
    }
}

fn type_ident(ty: &syn::Type) -> String {
    match ty {
        syn::Type::Path(path) => path
            .path
            .segments
            .last()
            .map(|segment| segment.ident.to_string())
            .unwrap_or_default(),
        // `syn`'s `Debug` impls sit behind `extra-traits`, which this crate does not
        // enable; the shape name is enough to locate the offending declaration.
        _ => panic!("unexpected non-path type in a scanned declaration"),
    }
}

/// Extract every `ctx_opt!`/`ctx_vec!`/`ctx_stub!` invocation from the manifest source.
fn context_members() -> Vec<CtxMember> {
    let file = parse_source("src/bpy/context_manifest.rs");
    let mut members = Vec::new();
    for item in &file.items {
        let syn::Item::Macro(item_macro) = item else {
            continue;
        };
        let Some(name) = item_macro.mac.path.get_ident().map(ToString::to_string) else {
            continue;
        };
        match name.as_str() {
            "ctx_opt" | "ctx_vec" => {
                let args: TypedCtxArgs = syn::parse2(item_macro.mac.tokens.clone())
                    .unwrap_or_else(|error| panic!("malformed {name}! invocation: {error}"));
                members.push(CtxMember {
                    key: args.key.value(),
                    element_type: Some(type_ident(&args.ty)),
                });
            }
            "ctx_stub" => {
                let args: StubCtxArgs = syn::parse2(item_macro.mac.tokens.clone())
                    .unwrap_or_else(|error| panic!("malformed ctx_stub! invocation: {error}"));
                members.push(CtxMember {
                    key: args.key.value(),
                    element_type: None,
                });
            }
            _ => {}
        }
    }
    members
}

/// Collect the self-type idents of every top-level `impl <Trait> for <Type>` in `rel`.
/// Only top-level items are scanned, which excludes the `#[cfg(test)] mod tests` fixtures.
/// Every `.rs` file under the given crate-relative directory, recursively.
fn source_files(rel_dir: &str) -> Vec<String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut pending = vec![root.join(rel_dir)];
    let mut found = Vec::new();
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).expect("readable source dir") {
            let path = entry.expect("readable source entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                found.push(
                    path.strip_prefix(root)
                        .expect("source path under crate root")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    found.sort();
    found
}

fn trait_impl_types(rel: &str, trait_name: &str) -> BTreeSet<String> {
    let file = parse_source(rel);
    let mut found = BTreeSet::new();
    for item in &file.items {
        let syn::Item::Impl(item_impl) = item else {
            continue;
        };
        let Some((_, path, _)) = &item_impl.trait_ else {
            continue;
        };
        if path
            .segments
            .last()
            .map(|segment| segment.ident == trait_name)
            != Some(true)
        {
            continue;
        }
        found.insert(type_ident(&item_impl.self_ty));
    }
    found
}

// ---------------------------------------------------------------------------------------------
// Gates
// ---------------------------------------------------------------------------------------------

/// The curated inventory above must cover every `BlendImport`/`BlendExport` impl in the
/// sources — a newly added format that skips the parity gate is itself a failure.
#[test]
fn import_export_inventory_is_complete() {
    // The traits are unsealed and public, so an impl anywhere in the crate must be
    // caught — walk every source file, not just import.rs/export.rs.
    let mut in_source = BTreeSet::new();
    for rel in source_files("src") {
        in_source.extend(trait_impl_types(&rel, "BlendImport"));
        in_source.extend(trait_impl_types(&rel, "BlendExport"));
    }
    let in_inventory: BTreeSet<String> = curated_io()
        .iter()
        .map(|io| io.rust_type.to_string())
        .collect();
    assert!(
        in_source.len() >= 19,
        "importer/exporter source scan looks broken (found only {in_source:?})"
    );
    assert_eq!(
        in_source, in_inventory,
        "curated_io() must list exactly the BlendImport/BlendExport impls in src/import.rs + \
         src/export.rs; update the inventory (and this parity gate's expectations) together \
         with the format set"
    );
}

/// Context-manifest parity: curated dynamic members vs the pinned schema's `Context` type.
///
/// The ~98 members are dynamic (absent from RNA `Context` by design), so the schema-checkable
/// directions are: element types must be real schema types, member keys must be unique, and no
/// member may shadow a static RNA `Context` property (those belong to the generated binding).
/// Static-property coverage is reported informationally, never failed — the manifest is a
/// deliberate keep-set of the dynamic surface only.
#[test]
fn context_manifest_matches_pinned_schema() {
    let projection = projection();
    let members = context_members();
    assert!(
        members.len() >= 90,
        "context manifest scan looks broken: found only {} ctx_* invocations",
        members.len()
    );

    let mut violations = Vec::new();
    let mut seen = BTreeSet::new();
    for member in &members {
        if !seen.insert(member.key.clone()) {
            violations.push(format!("duplicate curated context member `{}`", member.key));
        }
        if let Some(element) = &member.element_type
            && !projection.types.contains(element)
        {
            violations.push(format!(
                "context member `{}` is typed to `{element}`, which is not a type in the \
                     pinned schema (stale element type)",
                member.key
            ));
        }
        if projection.ctx_props.contains(&member.key)
            && !CONTEXT_RNA_OVERLAP_EXCEPTIONS.contains(&member.key.as_str())
        {
            violations.push(format!(
                "context member `{}` is a static RNA Context property in the pinned schema; \
                 the manifest curates only dynamic members (static properties ship through the \
                 generated binding). Remove it or record it in CONTEXT_RNA_OVERLAP_EXCEPTIONS \
                 with a reason",
                member.key
            ));
        }
    }
    assert!(
        violations.is_empty(),
        "context manifest diverged from the pinned schema:\n  - {}",
        violations.join("\n  - ")
    );

    // Informational coverage (keep-set direction; never a failure).
    println!(
        "context parity: {} curated dynamic members; {} static RNA Context properties are \
         deliberately not curated (generated binding covers them)",
        members.len(),
        projection.ctx_props.len()
    );
}

/// Import/export operator parity: every curated operator identity, argument key, and baked
/// value must be valid against the pinned schema's operator inventory.
#[test]
fn import_export_operators_match_pinned_schema() {
    let projection = projection();
    let mut violations = Vec::new();
    let mut curated_ops = BTreeSet::new();
    let mut dynamic_enum_skips = 0usize;

    for io in curated_io() {
        let expected_unsupported = EXPECTED_UNSUPPORTED.contains(&io.rust_type);
        let operator = match io.operator {
            Err(_) if expected_unsupported => continue,
            Err(error) => {
                violations.push(format!(
                    "{}: operator() unexpectedly errors ({error}); if the format lost its \
                     Blender 5.2 operator, record it in EXPECTED_UNSUPPORTED",
                    io.rust_type
                ));
                continue;
            }
            Ok(operator) if expected_unsupported => {
                violations.push(format!(
                    "{}: listed in EXPECTED_UNSUPPORTED but operator() returns `{}.{}`; \
                     remove the stale exception",
                    io.rust_type,
                    operator.module(),
                    operator.name()
                ));
                continue;
            }
            Ok(operator) => operator,
        };

        let dotted = format!("{}.{}", operator.module(), operator.name());
        if !projection.ops.contains(&dotted) {
            violations.push(format!(
                "{}: operator `{dotted}` does not exist in the pinned schema (stale operator id)",
                io.rust_type
            ));
            continue;
        }
        curated_ops.insert(dotted.clone());

        let schema_args = projection
            .args
            .get(&dotted)
            .unwrap_or_else(|| panic!("projector produced no args for curated op {dotted}"));

        // `operator_request()` always appends `filepath`; the operator must accept it.
        if !schema_args.contains_key("filepath") {
            violations.push(format!(
                "{}: operator `{dotted}` has no `filepath` argument, but operator_request() \
                 always sends one",
                io.rust_type
            ));
        }

        for (key, value) in io.arguments.iter() {
            let Some(arg) = schema_args.get(key) else {
                violations.push(format!(
                    "{}: `{dotted}` has no argument `{key}` in the pinned schema (stale \
                     argument key)",
                    io.rust_type
                ));
                continue;
            };
            let excepted =
                |token: &str| ENUM_TOKEN_EXCEPTIONS.contains(&(dotted.as_str(), key, token));
            match (arg.ty.as_str(), value) {
                ("boolean", OperatorValue::Bool(_))
                | ("int", OperatorValue::Signed(_) | OperatorValue::Unsigned(_))
                | ("float", OperatorValue::Float(_))
                | ("string", OperatorValue::String(_) | OperatorValue::Path(_)) => {}
                ("enum", OperatorValue::String(token)) if !arg.is_flag => {
                    if arg.tokens.is_empty() {
                        // Dynamic callback enum: the pinned dump carries no items, so there
                        // is no evidence to check the token against.
                        dynamic_enum_skips += 1;
                    } else if !arg.tokens.contains(token) && !excepted(token) {
                        violations.push(format!(
                            "{}: `{dotted}` argument `{key}` default token `{token}` is not \
                             one of the schema's enum items {:?}",
                            io.rust_type, arg.tokens
                        ));
                    }
                }
                ("enum", OperatorValue::StringSet(tokens)) if arg.is_flag => {
                    if arg.tokens.is_empty() {
                        dynamic_enum_skips += 1;
                    } else {
                        for token in tokens {
                            if !arg.tokens.contains(token) && !excepted(token) {
                                violations.push(format!(
                                    "{}: `{dotted}` flag argument `{key}` token `{token}` is \
                                     not one of the schema's enum items {:?}",
                                    io.rust_type, arg.tokens
                                ));
                            }
                        }
                    }
                }
                (schema_ty, value) => {
                    violations.push(format!(
                        "{}: `{dotted}` argument `{key}` is `{schema_ty}` in the schema but \
                         blr sends {value:?} (wire-type mismatch)",
                        io.rust_type
                    ));
                }
            }
        }

        // Informational keep-set coverage for this operator.
        println!(
            "operator parity: {dotted}: {} of {} schema arguments curated",
            io.arguments.len(),
            schema_args.len()
        );
    }

    assert!(
        violations.is_empty(),
        "import/export curation diverged from the pinned schema:\n  - {}",
        violations.join("\n  - ")
    );
    println!(
        "operator parity: {} curated operators of {} in the pinned schema (the rest stay \
         reachable dynamically via bpy.ops); {} dynamic-enum defaults skipped (no pinned \
         enum items)",
        curated_ops.len(),
        projection.op_count,
        dynamic_enum_skips
    );
}

fn schema_default_value(arg: &ArgInfo) -> OperatorValue {
    match arg.ty.as_str() {
        "boolean" => match arg.default_str.as_str() {
            "True" => OperatorValue::Bool(true),
            "False" => OperatorValue::Bool(false),
            other => panic!("unexpected boolean default {other:?}"),
        },
        "float" => OperatorValue::Float(arg.default_str.parse::<f64>().unwrap_or_else(|error| {
            panic!("invalid float default {:?}: {error}", arg.default_str)
        })),
        "enum" => OperatorValue::String(
            arg.default_str
                .strip_prefix('\'')
                .and_then(|value| value.strip_suffix('\''))
                .unwrap_or_else(|| panic!("unexpected enum default {:?}", arg.default_str))
                .to_owned(),
        ),
        other => panic!("unexpected PLY default type {other:?}"),
    }
}

/// PLY keeps 24 file-browser arguments in Blender's RNA operator signature, while the importer
/// implementation curates exactly seven semantic controls. The complete 31-key schema partition,
/// semantic defaults, wire names, and enum token sets are checked against pinned Blender 5.2 RNA.
#[test]
fn ply_importer_matches_pinned_blender_52_options() {
    let projection = projection();
    let io = curated_io()
        .into_iter()
        .find(|io| io.rust_type == "PlyImporter")
        .expect("PlyImporter must stay in the curated inventory");
    let operator = io
        .operator
        .as_ref()
        .expect("PlyImporter has a Blender 5.2 operator");
    let dotted = format!("{}.{}", operator.module(), operator.name());
    let schema_args = projection
        .args
        .get(&dotted)
        .expect("schema projection must contain wm.ply_import arguments");
    let expected_keys = PLY_IMPORT_SEMANTIC_KEYS;

    let expected_schema_keys: BTreeSet<&str> = PLY_IMPORT_FILE_BROWSER_KEYS
        .iter()
        .copied()
        .chain(PLY_IMPORT_SEMANTIC_KEYS.iter().copied())
        .collect();
    assert_eq!(PLY_IMPORT_FILE_BROWSER_KEYS.len(), 24);
    assert_eq!(PLY_IMPORT_SEMANTIC_KEYS.len(), 7);
    assert_eq!(expected_schema_keys.len(), 31);
    assert_eq!(schema_args.len(), expected_schema_keys.len());
    assert_eq!(
        schema_args
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>(),
        expected_schema_keys,
        "wm.ply_import schema keys must retain the exact 24-key file-browser and 7-key semantic partition"
    );

    let browser_keys: BTreeSet<&str> = PLY_IMPORT_FILE_BROWSER_KEYS.iter().copied().collect();
    let semantic_keys: BTreeSet<&str> = PLY_IMPORT_SEMANTIC_KEYS.iter().copied().collect();
    assert!(
        browser_keys.is_disjoint(&semantic_keys),
        "PLY schema key partition must not classify one key as both browser and semantic"
    );

    assert_eq!(
        io.arguments
            .iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>(),
        expected_keys
    );
    assert_eq!(io.arguments.len(), semantic_keys.len());
    assert!(
        io.arguments
            .iter()
            .all(|(name, _)| semantic_keys.contains(name)),
        "PLY importer operator arguments must not expose inherited file-browser state"
    );
    assert_eq!(
        PlyImporter::builder()
            .build()
            .expect("PlyImporter builder defaults must be valid")
            .operator_arguments(),
        io.arguments,
        "PlyImporter::builder() must preserve the same pinned defaults as Default"
    );

    for (key, expected_type) in [
        ("global_scale", "float"),
        ("use_scene_unit", "boolean"),
        ("forward_axis", "enum"),
        ("up_axis", "enum"),
        ("merge_verts", "boolean"),
        ("import_colors", "enum"),
        ("import_attributes", "boolean"),
    ] {
        let arg = schema_args
            .get(key)
            .unwrap_or_else(|| panic!("{dotted} is missing supported argument `{key}`"));
        assert_eq!(arg.ty, expected_type, "schema type for {dotted}.{key}");
        let expected = schema_default_value(arg);
        assert_eq!(
            io.arguments.get(key),
            Some(&expected),
            "PlyImporter default for {key} must match {dotted}.{key}"
        );
    }

    let axis_tokens: BTreeSet<String> = [
        DirectionXYZ::PosX,
        DirectionXYZ::PosY,
        DirectionXYZ::PosZ,
        DirectionXYZ::NegX,
        DirectionXYZ::NegY,
        DirectionXYZ::NegZ,
    ]
    .into_iter()
    .map(|axis| AxisEnum(axis).0.as_axis_enum().to_owned())
    .collect();
    for key in ["forward_axis", "up_axis"] {
        assert_eq!(
            schema_args[key].tokens, axis_tokens,
            "schema tokens for {dotted}.{key}"
        );
    }

    let color_tokens: BTreeSet<String> = [
        PlyImportColors::None,
        PlyImportColors::Srgb,
        PlyImportColors::Linear,
    ]
    .into_iter()
    .map(|color| color.to_string())
    .collect();
    assert_eq!(schema_args["import_colors"].tokens, color_tokens);
    for token in &color_tokens {
        assert_eq!(
            PlyImportColors::try_from(token.as_str())
                .expect("every schema color token must be accepted")
                .to_string(),
            *token
        );
    }
}

/// glTF and USD keep their enum-valued public fields as strings for compatibility with the
/// hand-written operator configs. Pin the complete token sets to RNA and exercise both builder
/// validation and the direct struct-literal request path so stale values cannot reach Blender.
#[test]
fn gltf_and_usd_enum_strings_match_pinned_schema_and_validate() {
    let projection = projection();
    let contracts = [
        (
            "export_scene.gltf",
            "export_import_convert_lighting_mode",
            GLTF_LIGHTING_TOKENS,
        ),
        ("export_scene.gltf", "ui_tab", GLTF_UI_TOKENS),
        (
            "export_scene.gltf",
            "export_image_format",
            GLTF_IMAGE_TOKENS,
        ),
        (
            "export_scene.gltf",
            "export_materials",
            GLTF_MATERIAL_TOKENS,
        ),
        (
            "export_scene.gltf",
            "export_vertex_color",
            GLTF_VERTEX_COLOR_TOKENS,
        ),
        (
            "export_scene.gltf",
            "export_animation_mode",
            GLTF_ANIMATION_TOKENS,
        ),
        (
            "export_scene.gltf",
            "export_negative_frame",
            GLTF_NEGATIVE_FRAME_TOKENS,
        ),
        ("wm.usd_export", "evaluation_mode", USD_EVALUATION_TOKENS),
        ("wm.usd_export", "export_textures_mode", USD_TEXTURE_TOKENS),
    ];

    for (operator, argument, expected_tokens) in contracts {
        let actual = &projection.args[operator][argument].tokens;
        let expected_tokens: BTreeSet<String> = expected_tokens
            .iter()
            .map(|token| (*token).to_owned())
            .collect();
        assert_eq!(
            actual, &expected_tokens,
            "pinned schema tokens for {operator}.{argument}"
        );
    }

    let gltf_defaults = GltfExporter::default().operator_arguments();
    assert_eq!(
        gltf_defaults.get("export_import_convert_lighting_mode"),
        Some(&OperatorValue::String("SPEC".to_owned()))
    );
    assert_eq!(
        gltf_defaults.get("ui_tab"),
        Some(&OperatorValue::String("GENERAL".to_owned()))
    );
    assert_eq!(
        gltf_defaults.get("export_image_format"),
        Some(&OperatorValue::String("AUTO".to_owned()))
    );
    assert_eq!(
        gltf_defaults.get("export_materials"),
        Some(&OperatorValue::String("EXPORT".to_owned()))
    );
    assert_eq!(
        gltf_defaults.get("export_vertex_color"),
        Some(&OperatorValue::String("MATERIAL".to_owned()))
    );
    assert_eq!(
        gltf_defaults.get("export_animation_mode"),
        Some(&OperatorValue::String("ACTIONS".to_owned()))
    );
    assert_eq!(
        gltf_defaults.get("export_negative_frame"),
        Some(&OperatorValue::String("SLIDE".to_owned()))
    );
    let usd_defaults = UsdExporter::default().operator_arguments();
    assert_eq!(
        usd_defaults.get("evaluation_mode"),
        Some(&OperatorValue::String("RENDER".to_owned()))
    );
    assert_eq!(
        usd_defaults.get("export_textures_mode"),
        Some(&OperatorValue::String("NEW".to_owned()))
    );

    for token in GLTF_LIGHTING_TOKENS.iter().copied() {
        assert!(
            GltfExporter::builder()
                .export_import_convert_lighting_mode(token)
                .build()
                .is_ok(),
            "glTF lighting token {token} must build"
        );
    }
    for token in GLTF_UI_TOKENS.iter().copied() {
        assert!(
            GltfExporter::builder().ui_tab(token).build().is_ok(),
            "glTF UI token {token} must build"
        );
    }
    for token in GLTF_IMAGE_TOKENS.iter().copied() {
        assert!(
            GltfExporter::builder()
                .export_image_format(token)
                .build()
                .is_ok(),
            "glTF image token {token} must build"
        );
    }
    for token in GLTF_MATERIAL_TOKENS.iter().copied() {
        assert!(
            GltfExporter::builder()
                .export_materials(token)
                .build()
                .is_ok(),
            "glTF material token {token} must build"
        );
    }
    for token in GLTF_VERTEX_COLOR_TOKENS.iter().copied() {
        assert!(
            GltfExporter::builder()
                .export_vertex_color(token)
                .build()
                .is_ok(),
            "glTF vertex-color token {token} must build"
        );
    }
    for token in GLTF_ANIMATION_TOKENS.iter().copied() {
        assert!(
            GltfExporter::builder()
                .export_animation_mode(token)
                .build()
                .is_ok(),
            "glTF animation token {token} must build"
        );
    }
    for token in ["SLIDE", "CROP"] {
        assert!(
            GltfExporter::builder()
                .export_negative_frame(token)
                .build()
                .is_ok(),
            "glTF negative-frame token {token} must build"
        );
    }
    for token in ["RENDER", "VIEWPORT"] {
        assert!(
            UsdExporter::builder()
                .evaluation_mode(token)
                .build()
                .is_ok(),
            "USD evaluation token {token} must build"
        );
    }
    for token in ["KEEP", "PRESERVE", "NEW"] {
        assert!(
            UsdExporter::builder()
                .export_textures_mode(token)
                .build()
                .is_ok(),
            "USD texture token {token} must build"
        );
    }

    for token in ["PNG", "CLIP"] {
        let image_or_negative = if token == "PNG" {
            GltfExporter {
                export_image_format: token.to_owned(),
                ..GltfExporter::default()
            }
            .operator_request("scene.glb")
        } else {
            GltfExporter {
                export_negative_frame: token.to_owned(),
                ..GltfExporter::default()
            }
            .operator_request("scene.glb")
        };
        assert!(
            image_or_negative.is_err(),
            "stale glTF token {token} must be rejected before dispatch"
        );
    }
    for token in ["COPY", "REFERENCE"] {
        let request = UsdExporter {
            export_textures_mode: token.to_owned(),
            ..UsdExporter::default()
        }
        .operator_request("scene.usd");
        assert!(
            request.is_err(),
            "stale USD texture token {token} must be rejected before dispatch"
        );
    }
    assert!(
        GltfExporter::builder()
            .export_image_format("PNG")
            .build()
            .is_err()
    );
    assert!(
        GltfExporter::builder()
            .export_negative_frame("CLIP")
            .build()
            .is_err()
    );
    assert!(
        UsdExporter::builder()
            .export_textures_mode("COPY")
            .build()
            .is_err()
    );
    assert!(
        UsdExporter::builder()
            .export_textures_mode("REFERENCE")
            .build()
            .is_err()
    );
}

/// Extension-family parity: every curated extension must appear in its operator's
/// `filter_glob` default, unless recorded as a deliberate capability-true divergence.
#[test]
fn import_export_extensions_match_pinned_schema() {
    let projection = projection();
    let mut violations = Vec::new();
    let mut uncurated: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();

    for io in curated_io() {
        let Ok(operator) = &io.operator else {
            continue; // formats without a Blender 5.2 operator carry no schema glob evidence
        };
        let dotted = format!("{}.{}", operator.module(), operator.name());
        let Some(glob) = projection.globs.get(&dotted) else {
            println!("extension parity: {dotted} has no filter_glob default; skipped");
            continue;
        };
        for extension in io.extensions {
            let lowered = extension.to_ascii_lowercase();
            if !glob.contains(&lowered)
                && !EXTENSION_GLOB_EXCEPTIONS.contains(&(dotted.as_str(), lowered.as_str()))
            {
                violations.push(format!(
                    "{}: extension `{extension}` is not in `{dotted}`'s filter_glob default \
                     {glob:?}; fix the curation or record a capability-true divergence in \
                     EXTENSION_GLOB_EXCEPTIONS",
                    io.rust_type
                ));
            }
        }
        let curated: BTreeSet<String> = io
            .extensions
            .iter()
            .map(|extension| extension.to_ascii_lowercase())
            .collect();
        for extension in glob.difference(&curated) {
            uncurated
                .entry(dotted.clone())
                .or_default()
                .insert(extension.clone());
        }
    }

    assert!(
        violations.is_empty(),
        "curated extensions diverged from the pinned schema:\n  - {}",
        violations.join("\n  - ")
    );
    // Informational keep-set direction: glob extensions blr deliberately does not route
    // (e.g. `.mtl` is a companion file consumed by an OBJ import, never imported alone).
    for (dotted, extensions) in uncurated {
        println!("extension parity: {dotted}: schema glob also lists uncurated {extensions:?}");
    }
}

// ---------------------------------------------------------------------------------------------
// Dynamic operator identities
// ---------------------------------------------------------------------------------------------

/// Every literal `bpy.ops` identity written in the hand layer, as `module.name` -> source files.
///
/// Two shapes carry them: the direct dispatch helpers (`ops_call`/`ops_call_neutral`, whose second
/// and third arguments are the module and operator) and `OperatorId::new`, whose two arguments are
/// the same pair. Call sites that pass variables instead of literals — the generic creation helper,
/// the production executor, and the `ops_call` wrapper itself — forward identities that were
/// already literal somewhere else, so they need no separate check.
fn literal_operator_ids() -> BTreeMap<String, BTreeSet<String>> {
    #[derive(Default)]
    struct Collector {
        file: String,
        found: BTreeMap<String, BTreeSet<String>>,
    }

    fn string_literal(expr: &syn::Expr) -> Option<String> {
        match expr {
            syn::Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(value),
                ..
            }) => Some(value.value()),
            _ => None,
        }
    }

    fn is_test_gated(attrs: &[syn::Attribute]) -> bool {
        attrs.iter().any(|attr| {
            attr.path().is_ident("cfg")
                && attr
                    .parse_args::<syn::Path>()
                    .is_ok_and(|path| path.is_ident("test"))
        })
    }

    impl<'ast> syn::visit::Visit<'ast> for Collector {
        fn visit_item_mod(&mut self, item: &'ast syn::ItemMod) {
            // Test modules install fake `bpy.ops` operators (`test.finished`,
            // `wm.scripted_import`, ...) that deliberately do not exist in Blender. Only
            // production dispatch is under contract here.
            if is_test_gated(&item.attrs) {
                return;
            }
            syn::visit::visit_item_mod(self, item);
        }

        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            if let syn::Expr::Path(path) = call.func.as_ref() {
                let segments: Vec<String> = path
                    .path
                    .segments
                    .iter()
                    .map(|segment| segment.ident.to_string())
                    .collect();
                let last = segments.last().map(String::as_str).unwrap_or_default();
                let pair = match (last, segments.len()) {
                    ("ops_call" | "ops_call_neutral", _) => {
                        call.args.iter().nth(1).zip(call.args.iter().nth(2))
                    }
                    ("new", 2) if segments[0] == "OperatorId" => {
                        call.args.first().zip(call.args.iter().nth(1))
                    }
                    _ => None,
                };
                if let Some((module, name)) = pair
                    && let (Some(module), Some(name)) =
                        (string_literal(module), string_literal(name))
                {
                    self.found
                        .entry(format!("{module}.{name}"))
                        .or_default()
                        .insert(self.file.clone());
                }
            }
            syn::visit::visit_expr_call(self, call);
        }
    }

    let mut collector = Collector::default();
    for relative in source_files("src") {
        let file = parse_source(&relative);
        collector.file = relative;
        syn::visit::Visit::visit_file(&mut collector, &file);
    }
    collector.found
}

/// Guards the operator identities the generated surface deliberately does not carry.
///
/// Operators are omitted from the binding on purpose, so a typo, a rename, or an operator Blender
/// removed cannot be caught by the compiler — only by running it against Blender, and only for the
/// paths a live test happens to exercise. Discovery checked these identities once, by hand, in
/// 2026-08; this pins the check permanently against the same pinned dump that drives codegen.
#[test]
fn dynamic_operator_identities_exist_in_the_pinned_schema() {
    let found = literal_operator_ids();
    assert!(
        found.len() >= 20,
        "found only {} literal operator identities; the scanner probably stopped matching the \
         call shapes it is supposed to cover",
        found.len()
    );

    let known = &projection().ops;
    let missing: Vec<String> = found
        .iter()
        .filter(|(dotted, _)| !known.contains(*dotted))
        .map(|(dotted, files)| {
            format!(
                "{dotted} (used in {})",
                files.iter().cloned().collect::<Vec<_>>().join(", ")
            )
        })
        .collect();

    assert!(
        missing.is_empty(),
        "operator identities absent from the pinned schema ({} operators):\n  - {}",
        projection().op_count,
        missing.join("\n  - ")
    );
    println!(
        "dynamic operator parity: {} literal identities, all present in the pinned schema",
        found.len()
    );
}
