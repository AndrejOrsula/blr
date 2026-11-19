//! Static guard for the crate's tracing contract.
//!
//! In the tradition of `session_coverage.rs`, this test parses every Rust source file under
//! `crates/blr/src` with `syn`, inventories every `tracing::` macro call in production code,
//! and asserts the whole surface against the single contract table below:
//!
//! - span/event identities are string literals pinned in [`CONTRACT`] (spans by their name,
//!   events by their `message` literal), with the exact field-key list per site;
//! - warn-level events exist only in registered failure-owner seams ([`FAILURE_OWNERS`]);
//!   `error!` (and `trace!`) levels are not part of the contract at all;
//! - path-valued data enters fields only through the sanctioned redaction helper
//!   (`utils::observability::redacted_path`) under the `file_name` key; raw
//!   `Path::display()`/`to_string_lossy()` values are rejected everywhere;
//! - `#[instrument]` stays forbidden (the `tracing` `attributes` feature is off), so this
//!   file-level inventory stays complete;
//! - every field key carries a cardinality class ([`FIELD_CLASSES`]) and every field value has
//!   an expression shape admitted by that class; untrusted diagnostic text is never emitted as a
//!   tracing field;
//! - category helpers used for category fields return `&'static str` from string-literal
//!   branches only.
//!
//! Test code must not emit crate tracing: `#[cfg(test)]` modules are excluded from the
//! inventory but a token-level cross-check still counts every qualified `tracing::<macro>!`
//! invocation, including those in test modules and `macro_rules!` bodies, so an event added
//! there fails the completeness check instead of hiding. The same scan rejects every other way
//! to reach a tracing macro (imports, `as` aliases, glob imports, crate renames and paths built
//! from macro metavariables), because an alias call is not textually a `tracing::` call.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::{fs, io};
use syn::ext::IdentExt;
use syn::parse::{Parse, ParseStream, Parser};
use syn::token::{Brace, Bracket, Paren};
use syn::visit::Visit;
use syn::{Attribute, ItemMod, Macro, visit};

// ---------------------------------------------------------------------------------------------
// Contract table
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Span,
    Event,
}

/// One pinned span/event shape. `fields` entries are `"key"` or `"key=literal"` when the value
/// is a string literal in the source (bounded-enum values pinned exactly).
struct ContractRow {
    file: &'static str,
    kind: Kind,
    level: &'static str,
    name: &'static str,
    fields: &'static [&'static str],
    sites: usize,
}

const fn row(
    file: &'static str,
    kind: Kind,
    level: &'static str,
    name: &'static str,
    fields: &'static [&'static str],
    sites: usize,
) -> ContractRow {
    ContractRow {
        file,
        kind,
        level,
        name,
        fields,
        sites,
    }
}

/// The complete tracing surface of `crates/blr/src` (production code).
const CONTRACT: &[ContractRow] = &[
    // --- dynamic bpy operator dispatch (failure owner: operator failures) ---
    row(
        "runtime/operator.rs",
        Kind::Span,
        "debug",
        "blr.bpy.operator",
        &["bpy_module", "bpy_operator", "keyword_count"],
        1,
    ),
    row(
        "runtime/operator.rs",
        Kind::Event,
        "debug",
        "dispatching bpy operator",
        &[],
        1,
    ),
    row(
        "runtime/operator.rs",
        Kind::Event,
        "warn",
        "bpy operator failed",
        &["status=error", "category"],
        1,
    ),
    row(
        "runtime/operator.rs",
        Kind::Event,
        "warn",
        "bpy operator returned malformed status",
        &["status=error", "category=outcome"],
        1,
    ),
    row(
        "runtime/operator.rs",
        Kind::Event,
        "debug",
        "bpy operator returned parsed status",
        &["statuses"],
        1,
    ),
    row(
        "runtime/operator.rs",
        Kind::Event,
        "warn",
        "bpy operator status rejected",
        &["statuses", "status=error", "category=outcome"],
        1,
    ),
    row(
        "runtime/operator.rs",
        Kind::Event,
        "debug",
        "bpy operator completed",
        &["statuses"],
        1,
    ),
    // --- bmesh operators and bmesh cleanup (failure owner) ---
    row(
        "bmesh/owned.rs",
        Kind::Span,
        "debug",
        "blr.bmesh.operator",
        &[
            "bmesh_operator",
            "returns_geometry",
            "keyword_count",
            "input_verts",
            "input_edges",
            "input_faces",
            "generation",
        ],
        2,
    ),
    row(
        "bmesh/owned.rs",
        Kind::Event,
        "debug",
        "bmesh operator returned geometry",
        &["output_verts", "output_edges", "output_faces"],
        1,
    ),
    row(
        "bmesh/owned.rs",
        Kind::Event,
        "debug",
        "bmesh operator completed",
        &[],
        1,
    ),
    row(
        "bmesh/owned.rs",
        Kind::Event,
        "warn",
        "bmesh operator failed",
        &["status=error", "category"],
        1,
    ),
    row(
        "bmesh/owned.rs",
        Kind::Event,
        "warn",
        "bmesh cleanup skipped on the wrong thread",
        &[
            "resource=bmesh",
            "operation=free",
            "bmesh_id",
            "generation",
            "current_thread",
            "owner_thread",
        ],
        1,
    ),
    row(
        "bmesh/owned.rs",
        Kind::Event,
        "warn",
        "bmesh cleanup skipped after runtime invalidation",
        &[
            "resource=bmesh",
            "operation=free",
            "bmesh_id",
            "generation",
            "category",
        ],
        1,
    ),
    row(
        "bmesh/owned.rs",
        Kind::Event,
        "warn",
        "bmesh cleanup failed; error ignored",
        &[
            "resource=bmesh",
            "operation=free",
            "bmesh_id",
            "generation",
            "category=python",
        ],
        1,
    ),
    row(
        "bmesh/owned.rs",
        Kind::Event,
        "warn",
        "bmesh cleanup skipped because Python was unavailable",
        &["resource=bmesh", "operation=free", "bmesh_id", "generation"],
        1,
    ),
    row(
        "bmesh/owned.rs",
        Kind::Event,
        "warn",
        "bmesh cleanup panicked; error ignored",
        &[
            "resource=bmesh",
            "operation=free",
            "bmesh_id",
            "generation",
            "panic_category",
        ],
        1,
    ),
    row(
        "bmesh/owned.rs",
        Kind::Event,
        "warn",
        "bmesh cleanup failed after callback panic",
        &[
            "resource=bmesh",
            "operation=free",
            "bmesh_id",
            "generation",
            "category",
        ],
        1,
    ),
    // --- library loading (bpy::ops-free load path; cleanup warnings owned by foundation/python_helpers.rs) ---
    row(
        "library.rs",
        Kind::Span,
        "info",
        "blr.library.load",
        &["file_name", "data_kind", "link", "requested_count"],
        1,
    ),
    row(
        "library.rs",
        Kind::Event,
        "info",
        "library load completed",
        &["loaded_count"],
        1,
    ),
    row(
        "library.rs",
        Kind::Event,
        "debug",
        "library load failed",
        &["status=error", "category"],
        1,
    ),
    // --- asset import/export (failures owned by the executor seam) ---
    row(
        "import.rs",
        Kind::Span,
        "info",
        "blr.asset.import",
        &["bpy_module", "bpy_operator"],
        1,
    ),
    row(
        "import.rs",
        Kind::Event,
        "info",
        "asset import completed",
        &["statuses"],
        1,
    ),
    row(
        "export.rs",
        Kind::Span,
        "info",
        "blr.asset.export",
        &["bpy_module", "bpy_operator"],
        1,
    ),
    row(
        "export.rs",
        Kind::Event,
        "info",
        "asset export completed",
        &["statuses"],
        1,
    ),
    // --- evaluated-mesh lifecycle cleanup (failure owner) ---
    row(
        "types/objects/mesh_geometry.rs",
        Kind::Event,
        "warn",
        "evaluated mesh dropped from the wrong thread; Python cleanup skipped",
        &[
            "resource=evaluated_mesh",
            "operation=drop",
            "owner_thread",
            "current_thread",
        ],
        1,
    ),
    row(
        "types/objects/mesh_geometry.rs",
        Kind::Event,
        "debug",
        "evaluated mesh cleared during Drop",
        &["resource=evaluated_mesh", "operation=drop"],
        1,
    ),
    row(
        "types/objects/mesh_geometry.rs",
        Kind::Event,
        "warn",
        "evaluated mesh cleanup failed during Drop",
        &[
            "resource=evaluated_mesh",
            "operation=drop",
            "category=python",
        ],
        1,
    ),
    row(
        "types/objects/mesh_geometry.rs",
        Kind::Event,
        "warn",
        "evaluated mesh dropped after runtime invalidation; Python cleanup skipped",
        &[
            "resource=evaluated_mesh",
            "operation=drop",
            "cleanup_category",
        ],
        1,
    ),
    row(
        "types/objects/mesh_geometry.rs",
        Kind::Event,
        "warn",
        "Python was unavailable; evaluated mesh cleanup was skipped",
        &["resource=evaluated_mesh", "operation=drop"],
        1,
    ),
    row(
        "types/objects/object/modifiers.rs",
        Kind::Event,
        "warn",
        "evaluated mesh cleanup failed after callback panic",
        &["resource=evaluated_mesh", "operation=close", "category"],
        1,
    ),
    // --- temporary context override lifecycle (failure owner: override cleanup) ---
    row(
        "types/temp_override.rs",
        Kind::Span,
        "debug",
        "blr.context.override",
        &[
            "resource=temp_override",
            "operation=enter",
            "override_count",
        ],
        1,
    ),
    row(
        "types/temp_override.rs",
        Kind::Event,
        "debug",
        "entering temporary context override",
        &[],
        1,
    ),
    row(
        "types/temp_override.rs",
        Kind::Event,
        "debug",
        "temporary context override entered",
        &[],
        1,
    ),
    row(
        "types/temp_override.rs",
        Kind::Event,
        "debug",
        "temporary context override exited",
        &["resource=temp_override", "operation=exit"],
        1,
    ),
    row(
        "types/temp_override.rs",
        Kind::Event,
        "warn",
        "temporary context override dropped from the wrong thread; Python cleanup skipped",
        &[
            "resource=temp_override",
            "operation=drop",
            "owner_thread",
            "current_thread",
        ],
        1,
    ),
    row(
        "types/temp_override.rs",
        Kind::Event,
        "debug",
        "temporary context override exited during Drop",
        &["resource=temp_override", "operation=drop"],
        1,
    ),
    row(
        "types/temp_override.rs",
        Kind::Event,
        "warn",
        "temporary context override cleanup failed during Drop",
        &["resource=temp_override", "operation=drop", "category"],
        1,
    ),
    row(
        "types/temp_override.rs",
        Kind::Event,
        "warn",
        "Python was unavailable; temporary context override cleanup was skipped",
        &["resource=temp_override", "operation=drop"],
        1,
    ),
    // --- production operator executor (failures owned by runtime::ops_call_neutral) ---
    row(
        "runtime/blender_operator_executor.rs",
        Kind::Span,
        "info",
        "blr.operator.execute",
        &[
            "backend=blender",
            "bpy_module",
            "bpy_operator",
            "argument_count",
        ],
        1,
    ),
    // --- session lifecycle (failure owner: invalidation) ---
    row(
        "runtime/session.rs",
        Kind::Event,
        "debug",
        "blender session owner claimed",
        &["owner_thread"],
        1,
    ),
    row(
        "runtime/session.rs",
        Kind::Event,
        "info",
        "blender session activated",
        &[],
        1,
    ),
    row(
        "runtime/session.rs",
        Kind::Event,
        "debug",
        "blender session compatibility rejected",
        &["status=error", "category"],
        1,
    ),
    row(
        "runtime/session.rs",
        Kind::Event,
        "debug",
        "blender session python attachment failed",
        &[],
        2,
    ),
    row(
        "runtime/session.rs",
        Kind::Event,
        "warn",
        "blender session invalidated",
        &[],
        1,
    ),
    row(
        "runtime/session.rs",
        Kind::Event,
        "debug",
        "blender session released",
        &["session_state"],
        1,
    ),
    // --- guarded-cleanup combinator (failure owner: cleanup diagnostics) ---
    row(
        "foundation/python_helpers.rs",
        Kind::Event,
        "warn",
        "cleanup failed after primary operation failed; preserving both errors",
        &["primary_category", "cleanup_category"],
        1,
    ),
    row(
        "foundation/python_helpers.rs",
        Kind::Event,
        "warn",
        "cleanup failed; cleanup error returned",
        &["cleanup_category"],
        1,
    ),
    // Dispatch-blocked operator cleanup is owned by each physics wrapper so the outcome remains
    // Blocked while a failed override close still reports both bounded error categories.
    row(
        "types/objects/physics/particles.rs",
        Kind::Event,
        "warn",
        "cleanup failed after primary operation failed; preserving both errors",
        &["primary_category", "cleanup_category"],
        1,
    ),
    row(
        "types/objects/physics/rigid_body.rs",
        Kind::Event,
        "warn",
        "cleanup failed after primary operation failed; preserving both errors",
        &["primary_category", "cleanup_category"],
        1,
    ),
    // --- project lifecycle (bpy::ops_call owns operator warnings; see project/blend_project.rs) ---
    row(
        "project/blend_project.rs",
        Kind::Event,
        "info",
        "project lifecycle operation completed",
        &[],
        1,
    ),
    row(
        "project/blend_project.rs",
        Kind::Event,
        "debug",
        "project lifecycle operation failed",
        &["status=error", "category"],
        1,
    ),
    row(
        "project/blend_project.rs",
        Kind::Span,
        "info",
        "blr.project.lifecycle",
        &["operation=empty"],
        1,
    ),
    row(
        "project/blend_project.rs",
        Kind::Span,
        "info",
        "blr.project.lifecycle",
        &["operation=open", "file_name"],
        1,
    ),
    row(
        "project/blend_project.rs",
        Kind::Span,
        "info",
        "blr.project.lifecycle",
        &["operation=save", "file_name"],
        1,
    ),
    // --- mutation rollback runner (failure owner: rollback-action failures) ---
    row(
        "utils/transaction.rs",
        Kind::Event,
        "debug",
        "mutation rollback started",
        &[
            "operation",
            "completed_steps",
            "irreversible_steps",
            "rollback_action_count",
            "primary_category",
        ],
        1,
    ),
    row(
        "utils/transaction.rs",
        Kind::Event,
        "warn",
        "rollback actions skipped because Blender runtime is not live",
        &[
            "operation",
            "rollback_action_index",
            "skipped_rollback_action_count",
            "cleanup_category",
        ],
        1,
    ),
    row(
        "utils/transaction.rs",
        Kind::Event,
        "warn",
        "rollback actions skipped because the Blender document changed",
        &[
            "operation",
            "rollback_action_index",
            "skipped_rollback_action_count",
            "cleanup_category",
        ],
        1,
    ),
    row(
        "utils/transaction.rs",
        Kind::Event,
        "warn",
        "rollback action failed",
        &["operation", "rollback_action_index", "cleanup_category"],
        1,
    ),
    row(
        "utils/transaction.rs",
        Kind::Event,
        "debug",
        "mutation rollback completed",
        &["operation", "failed_rollback_count"],
        1,
    ),
];

/// Files registered as failure-owner seams: the only files allowed to contain warn-level
/// events. Everything else reports failures through returned errors while the deepest owning
/// seam emits the single warning (`project/blend_project.rs`/`library.rs` therefore log outcomes at
/// debug/info only).
const FAILURE_OWNERS: &[(&str, &str)] = &[
    (
        "runtime/operator.rs",
        "dynamic bpy operator dispatch failures",
    ),
    (
        "bmesh/owned.rs",
        "bmesh operator failures and bmesh cleanup",
    ),
    (
        "types/objects/mesh_geometry.rs",
        "evaluated-mesh cleanup failures",
    ),
    (
        "types/objects/object/modifiers.rs",
        "evaluated-mesh cleanup after a callback panic",
    ),
    (
        "types/temp_override.rs",
        "temporary context override cleanup failures",
    ),
    (
        "types/objects/physics/particles.rs",
        "blocked particle dispatch paired with override-close failure",
    ),
    (
        "types/objects/physics/rigid_body.rs",
        "blocked rigid-body dispatch paired with override-close failure",
    ),
    ("runtime/session.rs", "permanent session invalidation"),
    (
        "foundation/python_helpers.rs",
        "combined primary/cleanup diagnostics",
    ),
    ("utils/transaction.rs", "rollback-action failures"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldClass {
    /// Values drawn from a finite set (static literals, Blender operator identifiers,
    /// parsed status enums, boolean flags).
    BoundedEnum,
    /// Numeric counts and opaque numeric identifiers (element counts, generations,
    /// thread ids).
    BoundedCount,
    /// Path-derived values produced exclusively by `utils::observability::redacted_path`.
    RedactedPath,
}

/// Global key -> cardinality-class map. A key means the same thing at every site.
const FIELD_CLASSES: &[(&str, FieldClass)] = &[
    ("argument_count", FieldClass::BoundedCount),
    ("backend", FieldClass::BoundedEnum),
    ("bmesh_id", FieldClass::BoundedCount),
    ("bmesh_operator", FieldClass::BoundedEnum),
    ("bpy_module", FieldClass::BoundedEnum),
    ("bpy_operator", FieldClass::BoundedEnum),
    ("category", FieldClass::BoundedEnum),
    ("cleanup_category", FieldClass::BoundedEnum),
    ("completed_steps", FieldClass::BoundedCount),
    ("current_thread", FieldClass::BoundedCount),
    ("data_kind", FieldClass::BoundedEnum),
    ("failed_rollback_count", FieldClass::BoundedCount),
    ("file_name", FieldClass::RedactedPath),
    ("generation", FieldClass::BoundedCount),
    ("input_edges", FieldClass::BoundedCount),
    ("input_faces", FieldClass::BoundedCount),
    ("input_verts", FieldClass::BoundedCount),
    ("irreversible_steps", FieldClass::BoundedCount),
    ("keyword_count", FieldClass::BoundedCount),
    ("link", FieldClass::BoundedEnum),
    ("loaded_count", FieldClass::BoundedCount),
    ("operation", FieldClass::BoundedEnum),
    ("output_edges", FieldClass::BoundedCount),
    ("output_faces", FieldClass::BoundedCount),
    ("output_verts", FieldClass::BoundedCount),
    ("override_count", FieldClass::BoundedCount),
    ("owner_thread", FieldClass::BoundedCount),
    ("panic_category", FieldClass::BoundedEnum),
    ("primary_category", FieldClass::BoundedEnum),
    ("requested_count", FieldClass::BoundedCount),
    ("resource", FieldClass::BoundedEnum),
    ("returns_geometry", FieldClass::BoundedEnum),
    ("rollback_action_count", FieldClass::BoundedCount),
    ("rollback_action_index", FieldClass::BoundedCount),
    ("session_state", FieldClass::BoundedEnum),
    ("skipped_rollback_action_count", FieldClass::BoundedCount),
    ("statuses", FieldClass::BoundedEnum),
    ("status", FieldClass::BoundedEnum),
];

/// Untrusted diagnostic payloads are never tracing fields; log stable categories instead.
const FORBIDDEN_DIAGNOSTIC_KEYS: &[&str] = &["cleanup_error", "error", "panic", "primary_error"];

/// Category fields must use a static value or a helper whose name marks its bounded result.
/// This catches raw error/panic payload expressions without pinning the contract to a list of
/// every production helper implementation.
const CATEGORY_FIELD_KEYS: &[&str] = &[
    "category",
    "cleanup_category",
    "panic_category",
    "primary_category",
];

/// Field keys that must never appear: raw path keys are replaced by the redacted `file_name`.
const FORBIDDEN_FIELD_KEYS: &[&str] = &["file_path", "filename", "filepath", "path"];

/// Entirely `#[cfg(test)]`-gated files that host the capture harness; they contain tracing
/// macro *tokens* in test code and are excluded from both the syn inventory and the token-level
/// completeness count. The token-level alias rules still apply to them.
const TEST_ONLY_FILES: &[&str] = &["utils/test_tracing.rs"];

// ---------------------------------------------------------------------------------------------
// Macro-body grammar
// ---------------------------------------------------------------------------------------------

struct ParsedField {
    key: String,
    value: Option<syn::Expr>,
    literal: Option<String>,
}

enum BodyItem {
    Literal(String),
    Directive(String),
    Field(ParsedField),
}

struct MacroBody {
    items: Vec<BodyItem>,
}

impl Parse for MacroBody {
    fn parse(input: ParseStream<'_>) -> syn::Result<Self> {
        let mut items = Vec::new();
        while !input.is_empty() {
            if input.peek(syn::LitStr) {
                let literal: syn::LitStr = input.parse()?;
                items.push(BodyItem::Literal(literal.value()));
            } else if input.peek(syn::Ident)
                && input.peek2(syn::Token![:])
                && !input.peek2(syn::Token![::])
            {
                // `name:` / `target:` / `parent:` metadata overrides.
                let ident: syn::Ident = input.parse()?;
                input.parse::<syn::Token![:]>()?;
                let _value: syn::Expr = input.parse()?;
                items.push(BodyItem::Directive(ident.to_string()));
            } else {
                // Optional shorthand sigil (`%ident` / `?ident`).
                if input.peek(syn::Token![%]) {
                    input.parse::<syn::Token![%]>()?;
                } else if input.peek(syn::Token![?]) {
                    input.parse::<syn::Token![?]>()?;
                }
                let mut key = input.parse::<syn::Ident>()?.to_string();
                while input.peek(syn::Token![.]) {
                    input.parse::<syn::Token![.]>()?;
                    key.push('.');
                    key.push_str(&input.parse::<syn::Ident>()?.to_string());
                }
                let mut value = None;
                let mut literal = None;
                if input.peek(syn::Token![=]) {
                    input.parse::<syn::Token![=]>()?;
                    if input.peek(syn::Token![%]) {
                        input.parse::<syn::Token![%]>()?;
                    } else if input.peek(syn::Token![?]) {
                        input.parse::<syn::Token![?]>()?;
                    }
                    let expr: syn::Expr = input.parse()?;
                    if let syn::Expr::Lit(lit) = &expr
                        && let syn::Lit::Str(text) = &lit.lit
                    {
                        literal = Some(text.value());
                    }
                    value = Some(expr);
                }
                items.push(BodyItem::Field(ParsedField {
                    key,
                    value,
                    literal,
                }));
            }
            if !input.is_empty() {
                input.parse::<syn::Token![,]>()?;
            }
        }
        Ok(Self { items })
    }
}

// ---------------------------------------------------------------------------------------------
// Source inventory
// ---------------------------------------------------------------------------------------------

const EVENT_MACROS: &[(&str, &str)] = &[
    ("trace", "trace"),
    ("debug", "debug"),
    ("info", "info"),
    ("warn", "warn"),
    ("error", "error"),
];

const SPAN_MACROS: &[(&str, &str)] = &[
    ("trace_span", "trace"),
    ("debug_span", "debug"),
    ("info_span", "info"),
    ("warn_span", "warn"),
    ("error_span", "error"),
];

/// Every tracing macro name, including the level-generic forms that the contract forbids.
const ALL_TRACING_MACROS: &[&str] = &[
    "trace",
    "debug",
    "info",
    "warn",
    "error",
    "trace_span",
    "debug_span",
    "info_span",
    "warn_span",
    "error_span",
    "event",
    "span",
];

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Site {
    file: String,
    kind: Kind,
    level: String,
    name: String,
    /// `"key"` or `"key=literal"` entries, in declaration order.
    fields: Vec<String>,
}

#[derive(Default)]
struct ValueExprScan {
    calls_redacted_path: bool,
    forbidden_calls: Vec<String>,
}

impl<'ast> Visit<'ast> for ValueExprScan {
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let method = node.method.to_string();
        if method == "display" || method == "to_string_lossy" {
            self.forbidden_calls.push(method);
        }
        visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = node.func.as_ref()
            && path
                .path
                .segments
                .last()
                .is_some_and(|segment| segment.ident == "redacted_path")
        {
            self.calls_redacted_path = true;
        }
        visit::visit_expr_call(self, node);
    }
}

fn is_test_only(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        if !attribute.path().is_ident("cfg") {
            return false;
        }

        let mut test = false;
        let _ = attribute.parse_nested_meta(|meta| {
            test |= meta.path.is_ident("test");
            Ok(())
        });
        test
    })
}

struct Inventory<'path> {
    relative_file: &'path Path,
    sites: Vec<Site>,
    violations: Vec<String>,
    /// `(file, key, helper)` for every category field produced by a category helper call.
    category_helpers: Vec<(String, String, String)>,
}

impl Inventory<'_> {
    fn file(&self) -> String {
        self.relative_file.to_string_lossy().replace('\\', "/")
    }

    fn violation(&mut self, message: &str) {
        self.violations.push(format!("{}: {message}", self.file()));
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one visitor applies every tracing macro rule to a call site in order"
    )]
    fn record_macro(&mut self, node: &Macro) {
        let segments: Vec<String> = node
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();
        let last = match segments.last() {
            Some(last) => last.as_str(),
            None => return,
        };
        if !ALL_TRACING_MACROS.contains(&last) {
            return;
        }
        if segments.len() != 2 || segments[0] != "tracing" {
            // Unqualified or re-exported tracing-shaped macros would evade the token-level
            // completeness count; require the fully qualified form.
            self.violation(&format!(
                "macro `{}!` looks like a tracing macro but is not written as `tracing::{last}!`",
                segments.join("::"),
            ));
            return;
        }
        if last == "event" || last == "span" {
            self.violation(&format!(
                "`tracing::{last}!` is forbidden; use the level-named macros so the level is \
                 statically pinned",
            ));
            return;
        }

        let (kind, level) = if let Some((_, level)) = SPAN_MACROS
            .iter()
            .find(|(macro_name, _)| *macro_name == last)
        {
            (Kind::Span, *level)
        } else if let Some((_, level)) = EVENT_MACROS
            .iter()
            .find(|(macro_name, _)| *macro_name == last)
        {
            (Kind::Event, *level)
        } else {
            unreachable!("macro name {last} was matched against ALL_TRACING_MACROS");
        };

        let body: MacroBody = match syn::parse2(node.tokens.clone()) {
            Ok(body) => body,
            Err(error) => {
                self.violation(&format!(
                    "failed to parse the body of `tracing::{last}!`: {error}",
                ));
                return;
            }
        };

        let mut name = None;
        let mut fields = Vec::new();
        for (index, item) in body.items.iter().enumerate() {
            match item {
                BodyItem::Directive(directive) => {
                    self.violation(&format!(
                        "`tracing::{last}!` uses the `{directive}:` override; span/event \
                         identity must stay implicit (name literal + module target)",
                    ));
                }
                BodyItem::Literal(literal) => {
                    let position_ok = match kind {
                        Kind::Span => index == 0,
                        Kind::Event => index == body.items.len() - 1,
                    };
                    if !position_ok || name.is_some() {
                        self.violation(&format!(
                            "`tracing::{last}!` has a stray string literal {literal:?}; spans \
                             take one leading name literal and events one trailing message \
                             literal",
                        ));
                        continue;
                    }
                    if literal.contains('{') || literal.contains('}') {
                        self.violation(&format!(
                            "literal {literal:?} in `tracing::{last}!` uses format \
                             interpolation; names/messages must be plain stable literals",
                        ));
                    }
                    name = Some(literal.clone());
                }
                BodyItem::Field(field) => {
                    if FORBIDDEN_FIELD_KEYS.contains(&field.key.as_str()) {
                        self.violation(&format!(
                            "field key `{}` is forbidden; record paths as \
                             `file_name = %redacted_path(..)`",
                            field.key,
                        ));
                    }
                    if let Some(value) = &field.value {
                        let mut scan = ValueExprScan::default();
                        scan.visit_expr(value);
                        for call in scan.forbidden_calls {
                            self.violation(&format!(
                                "field `{}` renders a value via `{call}()`; path-like data \
                                 must go through `redacted_path` and other values through \
                                 plain Display/Debug",
                                field.key,
                            ));
                        }
                        if field.key == "file_name" && !scan.calls_redacted_path {
                            self.violation(
                                "field `file_name` must be produced by the sanctioned \
                                 `redacted_path` helper",
                            );
                        }
                    } else if field.key == "file_name" {
                        self.violation(
                            "field `file_name` must be produced by the sanctioned \
                             `redacted_path` helper (shorthand capture is not allowed)",
                        );
                    }
                    if CATEGORY_FIELD_KEYS.contains(&field.key.as_str())
                        && !field.value.as_ref().is_some_and(is_bounded_category_value)
                    {
                        self.violation(&format!(
                            "field `{}` must use a static string or a category helper; raw \
                             diagnostic values are forbidden",
                            field.key,
                        ));
                    }
                    self.check_value_class(field);
                    match &field.literal {
                        Some(literal) => fields.push(format!("{}={literal}", field.key)),
                        None => fields.push(field.key.clone()),
                    }
                }
            }
        }

        let Some(name) = name else {
            self.violation(&format!(
                "`tracing::{last}!` has no {} literal",
                match kind {
                    Kind::Span => "span-name",
                    Kind::Event => "message",
                },
            ));
            return;
        };
        if kind == Kind::Span && !name.starts_with("blr.") {
            self.violation(&format!(
                "span name {name:?} must live in the `blr.` namespace",
            ));
        }

        self.sites.push(Site {
            file: self.file(),
            kind,
            level: level.to_owned(),
            name,
            fields,
        });
    }
}

impl Inventory<'_> {
    /// Checks one field value against its key's cardinality class ([`FIELD_CLASSES`]). Values
    /// are syntax, so each class admits only expression shapes that cannot carry unbounded text
    /// or path data; a binding or field is trusted to hold what its key names.
    fn check_value_class(&mut self, field: &ParsedField) {
        let Some(class) = field_class(&field.key) else {
            self.violation(&format!(
                "field key `{}` has no cardinality class in FIELD_CLASSES",
                field.key,
            ));
            return;
        };
        // A shorthand capture records the same-named binding; `file_name` shorthand is rejected
        // by the redaction check.
        let Some(value) = &field.value else {
            return;
        };
        let mut scan = ValueExprScan::default();
        scan.visit_expr(value);
        if class != FieldClass::RedactedPath && scan.calls_redacted_path {
            self.violation(&format!(
                "field `{}` is {class:?} but carries a redacted path; path-derived values belong \
                 only under `file_name`",
                field.key,
            ));
        }
        let expected = match class {
            FieldClass::RedactedPath => (scan.calls_redacted_path && !is_redacted_path_call(value))
                .then_some("exactly one `redacted_path(..)` call"),
            FieldClass::BoundedCount => (!is_count_value(value)).then_some(
                "an integer literal, a binding or field, or a `.len()`/`.count()` result",
            ),
            FieldClass::BoundedEnum => {
                // The category check above owns the shape of category keys.
                let category_key = CATEGORY_FIELD_KEYS.contains(&field.key.as_str());
                let admitted = if category_key {
                    is_bounded_category_value(value)
                } else {
                    is_bounded_enum_value(value)
                };
                // Category helpers are resolved against their definitions after the scan.
                if admitted
                    && let Some(helper) = category_helper_name(strip_value(value))
                    && is_category_helper_name(&helper)
                {
                    self.category_helpers
                        .push((self.file(), field.key.clone(), helper));
                }
                (!category_key && !admitted).then_some(
                    "a string or Boolean literal, a binding or field, an accessor in \
                     BOUNDED_ENUM_ACCESSORS, a category helper or a newtype wrapper over those",
                )
            }
        };
        if let Some(expected) = expected {
            self.violation(&format!(
                "field `{}` value is outside its {class:?} value class; expected {expected}",
                field.key,
            ));
        }
    }
}

impl<'ast> Visit<'ast> for Inventory<'_> {
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        // Test modules host capture assertions, never production emission; the token-level
        // scan in `scan_sources` still fails if one starts emitting.
        if !is_test_only(&node.attrs) {
            visit::visit_item_mod(self, node);
        }
    }

    fn visit_macro(&mut self, node: &'ast Macro) {
        self.record_macro(node);
        visit::visit_macro(self, node);
    }

    fn visit_attribute(&mut self, node: &'ast Attribute) {
        if node
            .path()
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "instrument")
        {
            self.violation(
                "#[instrument] is forbidden: the tracing `attributes` feature stays off so \
                 this macro inventory stays complete",
            );
        }
        visit::visit_attribute(self, node);
    }
}

fn rust_sources(root: &Path) -> Vec<PathBuf> {
    fn visit_dir(directory: &Path, output: &mut Vec<PathBuf>) {
        let mut entries = fs::read_dir(directory)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", directory.display()))
            .collect::<io::Result<Vec<_>>>()
            .expect("failed to enumerate Rust source directory");
        entries.sort_unstable_by_key(fs::DirEntry::path);
        for entry in entries {
            let path = entry.path();
            if path.is_dir() {
                visit_dir(&path, output);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                output.push(path);
            }
        }
    }

    let mut output = Vec::new();
    visit_dir(root, &mut output);
    output
}

fn collect_sites() -> (Vec<Site>, Vec<String>) {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files = rust_sources(&source_root)
        .into_iter()
        .map(|source| {
            let relative = source
                .strip_prefix(&source_root)
                .expect("source below root")
                .to_string_lossy()
                .replace('\\', "/");
            let text = fs::read_to_string(&source)
                .unwrap_or_else(|error| panic!("failed to read {}: {error}", source.display()));
            (relative, text)
        })
        .collect::<Vec<_>>();
    scan_sources(&files)
}

/// Inventories the tracing sites of `(path relative to src, source text)` pairs and reports
/// every contract violation that does not need the contract table.
fn scan_sources(files: &[(String, String)]) -> (Vec<Site>, Vec<String>) {
    let mut sites = Vec::new();
    let mut violations = Vec::new();
    let mut helper_uses = Vec::new();
    let mut helpers = CategoryHelperDefinitions::default();

    for (relative_name, text) in files {
        // Token-level completeness cross-check over the whole file, test modules and
        // `macro_rules!` bodies included. Comments are not tokens; doc text is a literal.
        let tokens = (|input: ParseStream<'_>| {
            let mut tokens = Vec::new();
            flatten_tokens(input, &mut tokens)?;
            Ok(tokens)
        })
        .parse_str(text)
        .unwrap_or_else(|error| panic!("failed to tokenize {relative_name}: {error}"));
        let (invocations, token_violations) = scan_tracing_tokens(&tokens);
        violations.extend(
            token_violations
                .into_iter()
                .map(|violation| format!("{relative_name}: {violation}")),
        );

        if TEST_ONLY_FILES.contains(&relative_name.as_str()) {
            continue;
        }

        let syntax = syn::parse_file(text)
            .unwrap_or_else(|error| panic!("failed to parse {relative_name}: {error}"));
        let mut inventory = Inventory {
            relative_file: Path::new(relative_name),
            sites: Vec::new(),
            violations: Vec::new(),
            category_helpers: Vec::new(),
        };
        inventory.visit_file(&syntax);
        helpers.visit_file(&syntax);

        let parsed = inventory.sites.len();
        if invocations != parsed {
            violations.push(format!(
                "{relative_name}: {invocations} `tracing::<macro>!` invocation(s) but {parsed} \
                 inventoried site(s); tracing macros must appear only in production code \
                 positions this test can parse (not in test modules or macro_rules bodies)",
            ));
        }

        sites.extend(inventory.sites);
        violations.extend(inventory.violations);
        helper_uses.extend(inventory.category_helpers);
    }

    for (file, key, helper) in helper_uses {
        for problem in helpers.problems(&helper) {
            violations.push(format!(
                "{file}: field `{key}` uses category helper `{helper}`: {problem}; category \
                 values must come from a bounded set",
            ));
        }
    }

    (sites, violations)
}

fn site_key(site: &Site) -> (String, Kind, String, String, Vec<String>) {
    (
        site.file.clone(),
        site.kind,
        site.level.clone(),
        site.name.clone(),
        site.fields.clone(),
    )
}

fn field_key(field: &str) -> &str {
    field.split_once('=').map_or(field, |(key, _)| key)
}

fn is_bounded_category_value(value: &syn::Expr) -> bool {
    match value {
        syn::Expr::Lit(literal) => matches!(literal.lit, syn::Lit::Str(_)),
        syn::Expr::MethodCall(call) => call.method == "tracing_category" && call.args.is_empty(),
        syn::Expr::Call(call) => {
            matches!(call.func.as_ref(), syn::Expr::Path(path)
            if path.path.segments.last().is_some_and(|segment| {
                segment.ident.to_string().ends_with("_category")
            }))
        }
        _ => false,
    }
}

/// Zero-argument accessors whose results are bounded identifiers or status sets.
const BOUNDED_ENUM_ACCESSORS: &[&str] = &["module", "name", "statuses"];

fn field_class(key: &str) -> Option<FieldClass> {
    FIELD_CLASSES
        .iter()
        .find(|(candidate, _)| *candidate == key)
        .map(|(_, class)| *class)
}

fn strip_value(mut value: &syn::Expr) -> &syn::Expr {
    loop {
        value = match value {
            syn::Expr::Paren(inner) => &inner.expr,
            syn::Expr::Reference(inner) => &inner.expr,
            syn::Expr::Group(inner) => &inner.expr,
            _ => return value,
        };
    }
}

fn is_binding(value: &syn::Expr) -> bool {
    match value {
        syn::Expr::Path(path) => path.qself.is_none(),
        syn::Expr::Field(_) => true,
        _ => false,
    }
}

fn is_count_value(value: &syn::Expr) -> bool {
    match strip_value(value) {
        syn::Expr::Lit(literal) => matches!(literal.lit, syn::Lit::Int(_)),
        syn::Expr::MethodCall(call) => {
            call.args.is_empty() && (call.method == "len" || call.method == "count")
        }
        value => is_binding(value),
    }
}

fn is_bounded_enum_value(value: &syn::Expr) -> bool {
    match strip_value(value) {
        syn::Expr::Lit(literal) => matches!(literal.lit, syn::Lit::Str(_) | syn::Lit::Bool(_)),
        syn::Expr::MethodCall(call) => {
            call.args.is_empty()
                && (call.method == "tracing_category"
                    || BOUNDED_ENUM_ACCESSORS.contains(&call.method.to_string().as_str()))
        }
        syn::Expr::Call(call) => {
            let syn::Expr::Path(path) = call.func.as_ref() else {
                return false;
            };
            path.path.segments.last().is_some_and(|segment| {
                let name = segment.ident.to_string();
                name.ends_with("_category")
                    || (name.starts_with(|first: char| first.is_ascii_uppercase())
                        && call.args.iter().all(is_bounded_enum_value))
            })
        }
        value => is_binding(value),
    }
}

fn is_redacted_path_call(value: &syn::Expr) -> bool {
    matches!(strip_value(value), syn::Expr::Call(call)
        if matches!(call.func.as_ref(), syn::Expr::Path(path)
            if path.path.segments.last().is_some_and(|segment| segment.ident == "redacted_path")))
}

/// The method or function a value calls, if any; [`is_category_helper_name`] selects helpers.
fn category_helper_name(value: &syn::Expr) -> Option<String> {
    match value {
        syn::Expr::MethodCall(call) => Some(call.method.to_string()),
        syn::Expr::Call(call) => match call.func.as_ref() {
            syn::Expr::Path(path) => path
                .path
                .segments
                .last()
                .map(|segment| segment.ident.to_string()),
            _ => None,
        },
        _ => None,
    }
}

fn is_category_helper_name(name: &str) -> bool {
    name == "tracing_category" || name.ends_with("_category")
}

/// One production definition of a category helper.
struct CategoryHelperShape {
    /// `None` if it returns `&'static str` from string-literal or delegating branches only,
    /// otherwise what it does instead.
    problem: Option<&'static str>,
    /// Category helpers its branches delegate to.
    delegates: Vec<String>,
}

/// Production definitions of category helpers (`tracing_category` or `*_category`).
#[derive(Default)]
struct CategoryHelperDefinitions {
    found: BTreeMap<String, Vec<CategoryHelperShape>>,
}

impl CategoryHelperDefinitions {
    fn record(&mut self, signature: &syn::Signature, block: &syn::Block) {
        let name = signature.ident.to_string();
        if !is_category_helper_name(&name) {
            return;
        }
        let mut delegates = Vec::new();
        let problem = if !returns_static_str(&signature.output) {
            Some("does not return `&'static str`")
        } else if !is_literal_only_block(block, &mut delegates) {
            Some("does not produce its result only from string-literal branches")
        } else {
            None
        };
        self.found
            .entry(name)
            .or_default()
            .push(CategoryHelperShape { problem, delegates });
    }

    /// Checks every definition reachable from `helper` through delegation; a name without a
    /// definition or a definition with another result shape is reported.
    fn problems(&self, helper: &str) -> Vec<String> {
        let mut problems = Vec::new();
        let mut pending = vec![helper.to_owned()];
        let mut seen = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if !seen.insert(name.clone()) {
                continue;
            }
            let Some(definitions) = self.found.get(&name) else {
                problems.push(format!("`{name}` has no definition outside test code"));
                continue;
            };
            for definition in definitions {
                if let Some(problem) = definition.problem {
                    problems.push(format!("a definition of `{name}` {problem}"));
                }
                pending.extend(definition.delegates.iter().cloned());
            }
        }
        problems
    }
}

impl<'ast> Visit<'ast> for CategoryHelperDefinitions {
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        if !is_test_only(&node.attrs) {
            visit::visit_item_mod(self, node);
        }
    }

    fn visit_item_fn(&mut self, node: &'ast syn::ItemFn) {
        self.record(&node.sig, &node.block);
        visit::visit_item_fn(self, node);
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        self.record(&node.sig, &node.block);
        visit::visit_impl_item_fn(self, node);
    }
}

fn returns_static_str(output: &syn::ReturnType) -> bool {
    let syn::ReturnType::Type(_, ty) = output else {
        return false;
    };
    let syn::Type::Reference(reference) = ty.as_ref() else {
        return false;
    };
    reference.mutability.is_none()
        && reference
            .lifetime
            .as_ref()
            .is_some_and(|lifetime| lifetime.ident == "static")
        && matches!(reference.elem.as_ref(), syn::Type::Path(path)
            if path.qself.is_none() && path.path.is_ident("str"))
}

fn is_literal_only_block(block: &syn::Block, delegates: &mut Vec<String>) -> bool {
    matches!(block.stmts.as_slice(), [syn::Stmt::Expr(tail, None)]
        if is_literal_only_expr(tail, delegates))
}

/// Whether every value `expression` can produce is a string literal: literals, delegations to
/// another category helper (recorded in `delegates`), or `if`/`match` trees of those.
fn is_literal_only_expr(expression: &syn::Expr, delegates: &mut Vec<String>) -> bool {
    match expression {
        syn::Expr::Lit(literal) => matches!(literal.lit, syn::Lit::Str(_)),
        syn::Expr::Paren(inner) => is_literal_only_expr(&inner.expr, delegates),
        syn::Expr::Block(inner) => is_literal_only_block(&inner.block, delegates),
        syn::Expr::If(branch) => {
            is_literal_only_block(&branch.then_branch, delegates)
                && branch
                    .else_branch
                    .as_ref()
                    .is_some_and(|(_, otherwise)| is_literal_only_expr(otherwise, delegates))
        }
        syn::Expr::Match(choice) => choice
            .arms
            .iter()
            .all(|arm| is_literal_only_expr(&arm.body, delegates)),
        syn::Expr::MethodCall(call)
            if call.method == "tracing_category" && call.args.is_empty() =>
        {
            delegates.push(call.method.to_string());
            true
        }
        syn::Expr::Call(_) => match category_helper_name(expression) {
            Some(name) if is_category_helper_name(&name) => {
                delegates.push(name);
                true
            }
            _ => false,
        },
        _ => false,
    }
}

// ---------------------------------------------------------------------------------------------
// Token-level completeness and alias scan
// ---------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
enum Token {
    Ident(String),
    Punct(char),
    /// Opens a group with the given delimiter (`{`, `(` or `[`).
    Open(char),
    Close,
    /// A literal or lifetime.
    Other,
}

fn flatten_tokens(input: ParseStream<'_>, output: &mut Vec<Token>) -> syn::Result<()> {
    while !input.is_empty() {
        let content;
        let delimiter = if input.peek(Brace) {
            syn::braced!(content in input);
            '{'
        } else if input.peek(Paren) {
            syn::parenthesized!(content in input);
            '('
        } else if input.peek(Bracket) {
            syn::bracketed!(content in input);
            '['
        } else {
            if input.peek(syn::Ident::peek_any) {
                let ident = syn::Ident::parse_any(input)?.unraw();
                output.push(Token::Ident(ident.to_string()));
            } else if input.peek(syn::Lifetime) {
                input.parse::<syn::Lifetime>()?;
                output.push(Token::Other);
            } else if input.peek(syn::Lit) {
                input.parse::<syn::Lit>()?;
                output.push(Token::Other);
            } else {
                let punct = input.step(|cursor| {
                    cursor
                        .punct()
                        .ok_or_else(|| cursor.error("expected a punctuation token"))
                })?;
                output.push(Token::Punct(punct.as_char()));
            }
            continue;
        };
        output.push(Token::Open(delimiter));
        flatten_tokens(&content, output)?;
        output.push(Token::Close);
    }
    Ok(())
}

fn is_path_separator(tokens: &[Token], index: usize) -> bool {
    matches!(
        (tokens.get(index), tokens.get(index + 1)),
        (Some(Token::Punct(':')), Some(Token::Punct(':')))
    )
}

fn is_ident(token: Option<&Token>, expected: &str) -> bool {
    matches!(token, Some(Token::Ident(ident)) if ident == expected)
}

fn is_tracing_macro(token: Option<&Token>) -> Option<&str> {
    match token {
        Some(Token::Ident(ident)) if ALL_TRACING_MACROS.contains(&ident.as_str()) => {
            Some(ident.as_str())
        }
        _ => None,
    }
}

/// Counts qualified `tracing::<macro>!` invocations in a whole file and reports every other way
/// the file names a tracing macro or the `tracing` crate, since an alias call is invisible to a
/// count of qualified invocations.
fn scan_tracing_tokens(tokens: &[Token]) -> (usize, Vec<String>) {
    let mut invocations = 0;
    let mut violations = Vec::new();
    for index in 0..tokens.len() {
        if !is_ident(tokens.get(index), "tracing")
            || (index > 0 && tokens[index - 1] == Token::Punct('.'))
        {
            continue;
        }
        if is_ident(tokens.get(index + 1), "as") {
            violations.push(
                "renames the `tracing` crate; alias paths escape the tracing inventory".to_owned(),
            );
            continue;
        }
        if !is_path_separator(tokens, index + 1) {
            continue;
        }
        let item = index + 3;
        if let Some(name) = is_tracing_macro(tokens.get(item)) {
            if tokens.get(item + 1) == Some(&Token::Punct('!')) {
                invocations += 1;
            } else if !is_path_separator(tokens, item + 1) {
                // `tracing::span::Id` is a module path; anything else imports the macro.
                violations.push(format!(
                    "names the tracing macro `tracing::{name}` without invoking it; imports and \
                     aliases hide call sites from the tracing inventory",
                ));
            }
            continue;
        }
        match tokens.get(item) {
            Some(Token::Ident(_)) => {}
            Some(Token::Open('{')) => violations.extend(scan_tracing_use_group(tokens, item)),
            Some(Token::Punct('*')) => violations.push(
                "glob-imports the tracing macros; unqualified calls escape the tracing inventory"
                    .to_owned(),
            ),
            Some(Token::Punct('$')) => violations.push(
                "builds a `tracing::` path from a macro_rules metavariable; the expanded call \
                 escapes the tracing inventory"
                    .to_owned(),
            ),
            _ => violations.push("uses an unrecognized `tracing::` path form".to_owned()),
        }
    }
    (invocations, violations)
}

/// Checks the items directly inside the `tracing::{...}` use group opened at `open`.
fn scan_tracing_use_group(tokens: &[Token], open: usize) -> Vec<String> {
    let mut violations = Vec::new();
    let mut depth = 0usize;
    let mut item_start = true;
    let mut index = open + 1;
    while let Some(token) = tokens.get(index) {
        let starts_item = depth == 0 && item_start;
        item_start = false;
        match token {
            Token::Open(_) => {
                if starts_item {
                    violations.extend(scan_tracing_use_group(tokens, index));
                }
                depth += 1;
            }
            Token::Close if depth == 0 => break,
            Token::Close => depth -= 1,
            Token::Punct(',') if depth == 0 => item_start = true,
            _ if !starts_item => {}
            Token::Punct('*') => violations.push(
                "glob-imports the tracing macros; unqualified calls escape the tracing inventory"
                    .to_owned(),
            ),
            Token::Punct('$') => violations
                .push("builds a `tracing::` use path from a macro_rules metavariable".to_owned()),
            Token::Ident(ident) if ident == "self" && is_ident(tokens.get(index + 1), "as") => {
                violations.push(
                    "renames the `tracing` crate; alias paths escape the tracing inventory"
                        .to_owned(),
                );
            }
            Token::Ident(ident)
                if ALL_TRACING_MACROS.contains(&ident.as_str())
                    && !is_path_separator(tokens, index + 1) =>
            {
                violations.push(format!(
                    "imports the tracing macro `{ident}` from a `tracing::{{..}}` group; imports \
                     and aliases hide call sites from the tracing inventory",
                ));
            }
            _ => {}
        }
        index += 1;
    }
    violations
}

// ---------------------------------------------------------------------------------------------
// Assertions
// ---------------------------------------------------------------------------------------------

#[test]
fn tracing_surface_matches_contract() {
    let (sites, violations) = collect_sites();
    assert!(
        violations.is_empty(),
        "tracing contract violations:\n{}",
        violations.join("\n")
    );

    let mut observed: BTreeMap<(String, Kind, String, String, Vec<String>), usize> =
        BTreeMap::new();
    for site in &sites {
        *observed.entry(site_key(site)).or_default() += 1;
    }
    let mut expected: BTreeMap<(String, Kind, String, String, Vec<String>), usize> =
        BTreeMap::new();
    for contract_row in CONTRACT {
        let key = (
            contract_row.file.to_owned(),
            contract_row.kind,
            contract_row.level.to_owned(),
            contract_row.name.to_owned(),
            contract_row
                .fields
                .iter()
                .map(|field| (*field).to_owned())
                .collect(),
        );
        let previous = expected.insert(key, contract_row.sites);
        assert!(
            previous.is_none(),
            "duplicate contract row for {} {:?}",
            contract_row.file,
            contract_row.name
        );
    }

    let mut differences = Vec::new();
    for (key, count) in &observed {
        match expected.get(key) {
            Some(expected_count) if expected_count == count => {}
            Some(expected_count) => differences.push(format!(
                "site count mismatch for {key:?}: source has {count}, contract expects \
                 {expected_count}",
            )),
            None => differences.push(format!("source site not in contract table: {key:?}")),
        }
    }
    for key in expected.keys() {
        if !observed.contains_key(key) {
            differences.push(format!(
                "contract row with no matching source site: {key:?}"
            ));
        }
    }
    assert!(
        differences.is_empty(),
        "tracing surface diverged from the contract table:\n{}",
        differences.join("\n")
    );
}

#[test]
fn category_fields_reject_raw_values_and_accept_bounded_categories() {
    fn category_value(source: &str) -> syn::Expr {
        let body: MacroBody = syn::parse_str(source).expect("fixture macro body must parse");
        body.items
            .into_iter()
            .find_map(|item| match item {
                BodyItem::Field(field) if CATEGORY_FIELD_KEYS.contains(&field.key.as_str()) => {
                    field.value
                }
                _ => None,
            })
            .expect("fixture must contain a category field value")
    }

    assert!(
        !is_bounded_category_value(&category_value("category = %error, \"operation failed\"")),
        "raw error payload under a bounded category key must be rejected"
    );
    assert!(
        is_bounded_category_value(&category_value(
            "category = error.tracing_category(), \"operation failed\""
        )),
        "tracing category method values must be accepted"
    );
    assert!(
        is_bounded_category_value(&category_value(
            "panic_category = panic_payload_category(payload), \"cleanup panicked\""
        )),
        "panic payload category values must be accepted"
    );
    assert!(
        is_bounded_category_value(&category_value(
            "category = \"outcome\", \"operation failed\""
        )),
        "bounded category string literals must be accepted"
    );
}

/// Violations that [`scan_sources`] reports for one fixture file.
fn fixture_violations(source: &str) -> Vec<String> {
    scan_sources(&[("fixture.rs".to_owned(), source.to_owned())]).1
}

fn assert_fixture_rejected(source: &str, expected: &str) {
    let violations = fixture_violations(source);
    assert!(
        violations
            .iter()
            .any(|violation| violation.contains(expected)),
        "fixture must be rejected with {expected:?}:\n{source}\ngot: {violations:#?}"
    );
}

#[test]
fn field_values_must_stay_in_their_cardinality_class() {
    let accepted = r#"
        impl BlError {
            fn tracing_category(&self) -> &'static str {
                match self {
                    Self::Io(_) => "io",
                    _ => "value",
                }
            }
        }
        fn emit(items: &[u8], operator: &Op, error: &BlError, path: &Path, generation: u64) {
            let _span = tracing::info_span!(
                "blr.fixture",
                backend = "blender",
                bpy_operator = operator.name(),
                argument_count = items.len(),
                returns_geometry = true,
                generation,
            );
            tracing::warn!(
                statuses = ?TracingStatuses(operator.statuses()),
                category = error.tracing_category(),
                file_name = %redacted_path(path),
                rollback_action_index = 3,
                "fixture failed"
            );
        }
    "#;
    assert_eq!(fixture_violations(accepted), Vec::<String>::new());

    for (source, expected) in [
        (
            r#"fn f() { tracing::debug!(argument_count = "many", "m"); }"#,
            "`argument_count` value is outside its BoundedCount value class",
        ),
        (
            r#"fn f(e: &E) { tracing::debug!(generation = e.to_string(), "m"); }"#,
            "`generation` value is outside its BoundedCount value class",
        ),
        (
            r#"fn f(items: &[u8]) { tracing::debug!(backend = items.len(), "m"); }"#,
            "`backend` value is outside its BoundedEnum value class",
        ),
        (
            r#"fn f(name: &str) { tracing::debug!(bpy_operator = %format!("{name}"), "m"); }"#,
            "`bpy_operator` value is outside its BoundedEnum value class",
        ),
        (
            r#"fn f(e: &E) { tracing::debug!(status = %e.to_string(), "m"); }"#,
            "`status` value is outside its BoundedEnum value class",
        ),
        (
            r#"fn f(p: &Path) { tracing::debug!(operation = %redacted_path(p), "m"); }"#,
            "`operation` is BoundedEnum but carries a redacted path",
        ),
        (
            r#"fn f(p: &Path) { tracing::debug!(file_name = redacted_path(p).len(), "m"); }"#,
            "`file_name` value is outside its RedactedPath value class",
        ),
        (
            r#"fn f() { tracing::debug!(unclassified = 1, "m"); }"#,
            "field key `unclassified` has no cardinality class",
        ),
    ] {
        assert_fixture_rejected(source, expected);
    }
}

#[test]
fn category_helpers_must_return_static_literal_categories() {
    let call = "fn f(e: &E) { tracing::warn!(category = error_category(e), \"m\"); }\n";
    let accepted = format!(
        "{call}fn error_category(e: &E) -> &'static str {{ if e.io() {{ \"io\" }} else {{ \
         \"other\" }} }}"
    );
    assert_eq!(fixture_violations(&accepted), Vec::<String>::new());

    let delegating = format!(
        "{call}fn error_category(e: &E) -> &'static str {{ match e {{ E::Inner(inner) => \
         inner.tracing_category(), E::Io => \"io\" }} }}\n"
    );
    assert_eq!(
        fixture_violations(&format!(
            "{delegating}impl Inner {{ fn tracing_category(&self) -> &'static str {{ \"inner\" }} }}"
        )),
        Vec::<String>::new()
    );

    assert_fixture_rejected(call, "`error_category` has no definition outside test code");
    assert_fixture_rejected(
        "fn f(e: &E) { tracing::debug!(status = status_category(e), \"m\"); }\n\
         fn status_category(e: &E) -> String { e.to_string() }",
        "a definition of `status_category` does not return `&'static str`",
    );
    assert_fixture_rejected(
        &delegating,
        "`tracing_category` has no definition outside test code",
    );
    assert_fixture_rejected(
        &format!(
            "{delegating}impl Inner {{ fn tracing_category(&self) -> String {{ self.0.clone() }} }}"
        ),
        "a definition of `tracing_category` does not return `&'static str`",
    );
    assert_fixture_rejected(
        &format!(
            "{call}#[cfg(test)]\nmod tests {{ fn error_category(_: &E) -> &'static str {{ \"io\" }} }}"
        ),
        "`error_category` has no definition outside test code",
    );
    assert_fixture_rejected(
        &format!("{call}fn error_category(e: &E) -> String {{ e.to_string() }}"),
        "does not return `&'static str`",
    );
    assert_fixture_rejected(
        &format!(
            "{call}fn error_category(e: &E) -> &'static str {{ \
             Box::leak(e.to_string().into_boxed_str()) }}"
        ),
        "does not produce its result only from string-literal branches",
    );
    assert_fixture_rejected(
        &format!(
            "{call}fn error_category(e: &E) -> &'static str {{ match e {{ E::Io => \"io\", \
             E::Other(text) => text }} }}"
        ),
        "does not produce its result only from string-literal branches",
    );
}

#[test]
fn tracing_macro_aliases_and_hidden_calls_are_rejected() {
    let accepted = r#"
        use tracing::Level;
        use tracing::{Event, field::{Field, Visit}, span::{Attributes, Id}};
        fn f() { tracing::debug!("visible"); }
        #[cfg(test)]
        mod tests {
            use tracing::Level;
            fn t(_: &tracing::span::Id, _: &tracing::Metadata<'_>) {}
        }
    "#;
    assert_eq!(fixture_violations(accepted), Vec::<String>::new());

    for (source, expected) in [
        (
            "use tracing::debug as dbg;\nfn f() { dbg!(\"hidden\"); }",
            "names the tracing macro `tracing::debug` without invoking it",
        ),
        (
            "use tracing::{Level, event as ev};\nfn f() { ev!(Level::DEBUG, \"hidden\"); }",
            "imports the tracing macro `event`",
        ),
        (
            "use tracing::{span};\nfn f() { let _s = span!(Level::INFO, \"blr.hidden\"); }",
            "imports the tracing macro `span`",
        ),
        (
            "fn f() { tracing::event!(tracing::Level::DEBUG, \"hidden\"); }",
            "`tracing::event!` is forbidden",
        ),
        (
            "#[cfg(test)]\nmod tests {\n    use tracing::debug;\n    fn t() { debug!(\"hidden\"); }\n}",
            "names the tracing macro `tracing::debug` without invoking it",
        ),
        (
            "use tracing::*;\nfn f() { info!(\"hidden\"); }",
            "glob-imports the tracing macros",
        ),
        (
            "use tracing as trace_crate;\nfn f() { trace_crate::info!(\"hidden\"); }",
            "renames the `tracing` crate",
        ),
        (
            "extern crate tracing as trace_crate;",
            "renames the `tracing` crate",
        ),
        (
            "use tracing::{self as trace_crate};",
            "renames the `tracing` crate",
        ),
        (
            "macro_rules! emit { ($level:ident) => { tracing::$level!(\"hidden\") }; }",
            "from a macro_rules metavariable",
        ),
        (
            "macro_rules! emit { () => { tracing::info!(\"hidden\") }; }",
            "1 `tracing::<macro>!` invocation(s) but 0 inventoried site(s)",
        ),
        (
            "#[cfg(test)]\nmod tests {\n    fn t() { tracing :: debug ! (\"hidden\"); }\n}",
            "1 `tracing::<macro>!` invocation(s) but 0 inventoried site(s)",
        ),
    ] {
        assert_fixture_rejected(source, expected);
    }
}

#[test]
fn validation_pair_tracing_category_is_stable_and_redacted() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let error_source = fs::read_to_string(source_root.join("foundation/error.rs"))
        .expect("error implementation must be readable");
    let syntax = syn::parse_file(&error_source).expect("error implementation must parse");

    let label = syntax
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Impl(item) => Some(item),
            _ => None,
        })
        .flat_map(|item| item.items.iter())
        .filter_map(|item| match item {
            syn::ImplItem::Fn(method) if method.sig.ident == "tracing_category" => Some(method),
            _ => None,
        })
        .flat_map(|method| method.block.stmts.iter())
        .find_map(|statement| {
            let syn::Stmt::Expr(syn::Expr::Match(expression), _) = statement else {
                return None;
            };
            expression.arms.iter().find_map(|arm| {
                let syn::Pat::Struct(pattern) = &arm.pat else {
                    return None;
                };
                if pattern.path.segments.last()?.ident != "PrimaryAndValidation" {
                    return None;
                }
                let syn::Expr::Lit(expression) = arm.body.as_ref() else {
                    return None;
                };
                let syn::Lit::Str(label) = &expression.lit else {
                    return None;
                };
                Some(label.value())
            })
        })
        .expect("validation-pair category must be a static match arm");

    assert_eq!(label, "primary_and_validation");
}

#[test]
fn warn_levels_exist_only_in_registered_failure_owner_seams() {
    // Self-consistency of the table (the previous test proves table == source).
    let owner_files: BTreeSet<&str> = FAILURE_OWNERS.iter().map(|(file, _)| *file).collect();
    let mut files_with_warns = BTreeSet::new();
    for contract_row in CONTRACT {
        assert!(
            matches!(contract_row.level, "debug" | "info" | "warn"),
            "level {:?} at {} {:?} is outside the contract's level set",
            contract_row.level,
            contract_row.file,
            contract_row.name
        );
        if contract_row.level == "warn" {
            assert_eq!(
                contract_row.kind,
                Kind::Event,
                "warn level is reserved for failure events, not spans: {} {:?}",
                contract_row.file,
                contract_row.name
            );
            assert!(
                owner_files.contains(contract_row.file),
                "{} contains the warn event {:?} but is not a registered failure owner",
                contract_row.file,
                contract_row.name
            );
            files_with_warns.insert(contract_row.file);
        }
    }
    for (file, reason) in FAILURE_OWNERS {
        assert!(
            files_with_warns.contains(file),
            "failure owner {file} ({reason}) has no warn event; remove the stale registration"
        );
    }
}

#[test]
fn every_field_is_classified_and_untrusted_diagnostic_text_is_forbidden() {
    let classes: BTreeMap<&str, FieldClass> = FIELD_CLASSES.iter().copied().collect();
    assert_eq!(
        classes.len(),
        FIELD_CLASSES.len(),
        "duplicate key in FIELD_CLASSES"
    );

    let mut used_keys = BTreeSet::new();
    for contract_row in CONTRACT {
        for field in contract_row.fields {
            let key = field_key(field);
            used_keys.insert(key);
            let class = classes.get(key).unwrap_or_else(|| {
                panic!(
                    "field key `{key}` at {} {:?} has no cardinality class",
                    contract_row.file, contract_row.name
                )
            });
            assert!(
                !FORBIDDEN_DIAGNOSTIC_KEYS.contains(&key),
                "untrusted error text field `{key}` at {} {:?}; use a bounded category",
                contract_row.file,
                contract_row.name
            );
            if *class == FieldClass::RedactedPath {
                assert_eq!(
                    key, "file_name",
                    "redacted-path values are recorded under the `file_name` key only"
                );
            }
        }
    }
    for (key, _) in FIELD_CLASSES {
        assert!(
            used_keys.contains(key),
            "FIELD_CLASSES entry `{key}` is stale; no contract row uses it"
        );
    }
}

#[test]
fn event_messages_have_one_level_and_field_shape() {
    let mut shapes: BTreeMap<&str, (&str, &[&str])> = BTreeMap::new();
    for contract_row in CONTRACT {
        if contract_row.kind != Kind::Event {
            continue;
        }
        match shapes.get(contract_row.name) {
            None => {
                shapes.insert(contract_row.name, (contract_row.level, contract_row.fields));
            }
            Some((level, fields)) => {
                assert_eq!(
                    (*level, *fields),
                    (contract_row.level, contract_row.fields),
                    "event message {:?} must map to exactly one level and field shape",
                    contract_row.name
                );
            }
        }
    }
}

#[test]
fn span_names_are_namespaced_and_unique_per_file() {
    let mut span_files: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for contract_row in CONTRACT {
        if contract_row.kind != Kind::Span {
            continue;
        }
        assert!(
            contract_row.name.starts_with("blr."),
            "span name {:?} must live in the `blr.` namespace",
            contract_row.name
        );
        span_files
            .entry(contract_row.name)
            .or_default()
            .insert(contract_row.file);
    }
    for (name, files) in span_files {
        assert_eq!(
            files.len(),
            1,
            "span name {name:?} is emitted from multiple files: {files:?}"
        );
    }
}

#[test]
fn tracing_dependency_stays_attribute_free_and_subscriberless() {
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_manifest = fs::read_to_string(manifest_dir.join("../../Cargo.toml"))
        .expect("workspace manifest must be readable");
    let tracing_line = workspace_manifest
        .lines()
        .find(|line| line.trim_start().starts_with("tracing = "))
        .expect("workspace manifest must declare the tracing dependency");
    assert!(
        tracing_line.contains("default-features = false"),
        "tracing must stay minimal (default-features = false): {tracing_line}"
    );
    assert!(
        !tracing_line.contains("attributes"),
        "the tracing `attributes` feature must stay off so `#[instrument]` cannot bypass the \
         macro inventory: {tracing_line}"
    );

    let crate_manifest = fs::read_to_string(manifest_dir.join("Cargo.toml"))
        .expect("crate manifest must be readable");
    assert!(
        !crate_manifest.contains("tracing-subscriber"),
        "the capture harness is dependency-free by design; do not add tracing-subscriber"
    );

    // The inventory exemption for the capture harness is sound only while the module stays
    // test-gated (a non-test `test_tracing` could emit tracing this file never sees). The harness's
    // routing, nested-capture, and unwind-reset behavior is covered by its behavioral unit tests;
    // this contract owns production tracing inventory and the test-only boundary.
    let utils_mod = fs::read_to_string(manifest_dir.join("src/utils/mod.rs"))
        .expect("utils module list must be readable");
    assert!(
        utils_mod.contains("#[cfg(test)]\npub(crate) mod test_tracing;"),
        "utils::test_tracing must stay #[cfg(test)]-gated; it is exempt from the tracing \
         inventory"
    );
}
