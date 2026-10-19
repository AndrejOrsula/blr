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
//! - every field key carries a cardinality class ([`FIELD_CLASSES`]); untrusted diagnostic text
//!   is never emitted as a tracing field.
//!
//! Test code must not emit crate tracing: `#[cfg(test)]` modules are excluded from the
//! inventory but a raw-text cross-check still counts macro tokens, so an event added in a
//! test module fails the completeness check instead of hiding.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
};

use syn::{
    Attribute, ItemMod, Macro,
    parse::{Parse, ParseStream},
    visit::{self, Visit},
};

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
        "bpy/mod.rs",
        Kind::Span,
        "debug",
        "blr.bpy.operator",
        &["bpy_module", "bpy_operator", "keyword_count"],
        1,
    ),
    row(
        "bpy/mod.rs",
        Kind::Event,
        "debug",
        "dispatching bpy operator",
        &[],
        1,
    ),
    row(
        "bpy/mod.rs",
        Kind::Event,
        "warn",
        "bpy operator failed",
        &["status=error", "category"],
        1,
    ),
    row(
        "bpy/mod.rs",
        Kind::Event,
        "warn",
        "bpy operator returned malformed status",
        &["status=error", "category=outcome"],
        1,
    ),
    row(
        "bpy/mod.rs",
        Kind::Event,
        "debug",
        "bpy operator returned parsed status",
        &["statuses"],
        1,
    ),
    row(
        "bpy/mod.rs",
        Kind::Event,
        "warn",
        "bpy operator status rejected",
        &["statuses", "status=error", "category=outcome"],
        1,
    ),
    row(
        "bpy/mod.rs",
        Kind::Event,
        "debug",
        "bpy operator completed",
        &["statuses"],
        1,
    ),
    // --- bmesh operators and bmesh cleanup (failure owner) ---
    row(
        "bmesh/mod.rs",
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
        "bmesh/mod.rs",
        Kind::Event,
        "debug",
        "bmesh operator returned geometry",
        &["output_verts", "output_edges", "output_faces"],
        1,
    ),
    row(
        "bmesh/mod.rs",
        Kind::Event,
        "debug",
        "bmesh operator completed",
        &[],
        1,
    ),
    row(
        "bmesh/mod.rs",
        Kind::Event,
        "warn",
        "bmesh operator failed",
        &["status=error", "category"],
        1,
    ),
    row(
        "bmesh/mod.rs",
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
        "bmesh/mod.rs",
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
        "bmesh/mod.rs",
        Kind::Event,
        "warn",
        "bmesh cleanup skipped because Python was unavailable",
        &["resource=bmesh", "operation=free", "bmesh_id", "generation"],
        1,
    ),
    row(
        "bmesh/mod.rs",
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
        "bmesh/mod.rs",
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
    // --- library loading (bpy::ops-free load path; cleanup warnings owned by utils/pyx.rs) ---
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
    // --- production operator executor (failures owned by bpy::ops_call_neutral) ---
    row(
        "runtime/blender.rs",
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
        "utils/pyx.rs",
        Kind::Event,
        "warn",
        "cleanup failed after primary operation failed; preserving both errors",
        &["primary_category", "cleanup_category"],
        1,
    ),
    row(
        "utils/pyx.rs",
        Kind::Event,
        "warn",
        "cleanup failed; cleanup error returned",
        &["cleanup_category"],
        1,
    ),
    // --- project lifecycle (bpy::ops_call owns operator warnings; see project.rs) ---
    row(
        "project.rs",
        Kind::Event,
        "info",
        "project lifecycle operation completed",
        &[],
        1,
    ),
    row(
        "project.rs",
        Kind::Event,
        "debug",
        "project lifecycle operation failed",
        &["status=error", "category"],
        1,
    ),
    row(
        "project.rs",
        Kind::Span,
        "info",
        "blr.project.lifecycle",
        &["operation=empty"],
        1,
    ),
    row(
        "project.rs",
        Kind::Span,
        "info",
        "blr.project.lifecycle",
        &["operation=open", "file_name"],
        1,
    ),
    row(
        "project.rs",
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
/// seam emits the single warning (`project.rs`/`library.rs` therefore log outcomes at
/// debug/info only).
const FAILURE_OWNERS: &[(&str, &str)] = &[
    ("bpy/mod.rs", "dynamic bpy operator dispatch failures"),
    ("bmesh/mod.rs", "bmesh operator failures and bmesh cleanup"),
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
    ("runtime/session.rs", "permanent session invalidation"),
    ("utils/pyx.rs", "combined primary/cleanup diagnostics"),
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
/// macro *tokens* in test code and are excluded from both the syn inventory and the raw-text
/// completeness scan.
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

struct Inventory<'a> {
    relative_file: &'a Path,
    sites: Vec<Site>,
    violations: Vec<String>,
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
            // Unqualified or re-exported tracing-shaped macros would evade the raw-text
            // completeness scan; require the fully qualified form.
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

impl<'ast> Visit<'ast> for Inventory<'_> {
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        // Test modules host capture assertions, never production emission; the raw-text scan
        // in `tracing_surface_matches_contract` still fails if one starts emitting.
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
            .collect::<std::io::Result<Vec<_>>>()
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
    let mut sites = Vec::new();
    let mut violations = Vec::new();

    for source in rust_sources(&source_root) {
        let relative = source
            .strip_prefix(&source_root)
            .expect("source below root")
            .to_path_buf();
        let relative_name = relative.to_string_lossy().replace('\\', "/");
        let text = fs::read_to_string(&source)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", source.display()));

        if TEST_ONLY_FILES.contains(&relative_name.as_str()) {
            continue;
        }

        let syntax = syn::parse_file(&text)
            .unwrap_or_else(|error| panic!("failed to parse {}: {error}", source.display()));
        let mut inventory = Inventory {
            relative_file: &relative,
            sites: Vec::new(),
            violations: Vec::new(),
        };
        inventory.visit_file(&syntax);

        // Raw-text completeness cross-check: every textual tracing macro call must have been
        // inventoried (protects against calls hidden in macro_rules bodies or test modules).
        let textual: usize = ALL_TRACING_MACROS
            .iter()
            .map(|name| text.matches(&format!("tracing::{name}!")).count())
            .sum();
        let parsed = inventory.sites.len();
        if textual != parsed {
            violations.push(format!(
                "{relative_name}: {textual} textual `tracing::<macro>!` occurrence(s) but \
                 {parsed} inventoried site(s); tracing macros must appear only in production \
                 code positions this test can parse (not in test modules or macro_rules \
                 bodies)",
            ));
        }

        sites.extend(inventory.sites);
        violations.extend(inventory.violations);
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
    assert!(is_bounded_category_value(&category_value(
        "category = error.tracing_category(), \"operation failed\""
    )));
    assert!(is_bounded_category_value(&category_value(
        "panic_category = panic_payload_category(payload), \"cleanup panicked\""
    )));
    assert!(is_bounded_category_value(&category_value(
        "category = \"outcome\", \"operation failed\""
    )));
}

#[test]
fn validation_pair_tracing_category_is_stable_and_redacted() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let error_source = fs::read_to_string(source_root.join("utils/error.rs"))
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
    // test-gated (a non-test `test_tracing` could emit tracing this file never sees).
    let utils_mod = fs::read_to_string(manifest_dir.join("src/utils/mod.rs"))
        .expect("utils module list must be readable");
    assert!(
        utils_mod.contains("#[cfg(test)]\npub(crate) mod test_tracing;"),
        "utils::test_tracing must stay #[cfg(test)]-gated; it is exempt from the tracing \
         inventory"
    );
}
