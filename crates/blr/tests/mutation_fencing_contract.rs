//! Static guard for the mutation-plan and evaluated-mesh fencing seams.
//!
//! In the `session_coverage.rs` tradition, this test parses every production Rust source under
//! `crates/blr/src` with `syn`, skipping `#[cfg(test)]` items, and inventories every identifier
//! and string literal, including those inside macro bodies:
//!
//! - evaluated-mesh reservations are invalidated only through the fenced dispatch helper in
//!   `types/objects/mesh_geometry.rs`, which invalidates before and after a call that can run
//!   Python; an after-only (or before-only) invalidation outside that file is rejected;
//! - `evaluated_depsgraph_get` is dispatched only by `crate::bpy::evaluated_depsgraph_get`, which
//!   fences the call;
//! - a `RollbackRunner` is built only inside `utils/transaction.rs`, so every mutation plan runs
//!   under `transaction::run`'s unwind containment, and its constructor stays private there.

use std::{
    fs,
    path::{Path, PathBuf},
};

use syn::{
    Attribute, ImplItem, Item, Macro,
    ext::IdentExt,
    parse::{ParseStream, Parser},
    visit::{self, Visit},
};

const FENCE_OWNER: &str = "types/objects/mesh_geometry.rs";
const DEPSGRAPH_OWNER: &str = "bpy/context.rs";
const TRANSACTION_OWNER: &str = "utils/transaction.rs";

/// Unfenced evaluated-mesh invalidation entry points; only [`FENCE_OWNER`] may name them.
const UNFENCED_INVALIDATIONS: &[&str] = &[
    "invalidate_after_dispatch",
    "invalidate_before_dispatch",
    "invalidate_all_evaluated_mesh_slots",
];

fn is_test_only(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        if attribute.path().is_ident("test") {
            return true;
        }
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

fn item_attributes(item: &Item) -> &[Attribute] {
    match item {
        Item::Const(item) => &item.attrs,
        Item::Enum(item) => &item.attrs,
        Item::ExternCrate(item) => &item.attrs,
        Item::Fn(item) => &item.attrs,
        Item::ForeignMod(item) => &item.attrs,
        Item::Impl(item) => &item.attrs,
        Item::Macro(item) => &item.attrs,
        Item::Mod(item) => &item.attrs,
        Item::Static(item) => &item.attrs,
        Item::Struct(item) => &item.attrs,
        Item::Trait(item) => &item.attrs,
        Item::TraitAlias(item) => &item.attrs,
        Item::Type(item) => &item.attrs,
        Item::Union(item) => &item.attrs,
        Item::Use(item) => &item.attrs,
        _ => &[],
    }
}

/// Identifiers, string literals and method-call names found in production code.
#[derive(Debug, Default)]
struct ProductionNames {
    identifiers: Vec<String>,
    strings: Vec<String>,
    method_calls: Vec<String>,
    /// `RollbackRunner::new` path calls, counted from parsed syntax and macro tokens alike.
    runner_constructions: usize,
}

impl ProductionNames {
    fn flatten(&mut self, input: ParseStream<'_>) -> syn::Result<()> {
        let mut previous: Vec<String> = Vec::new();
        while !input.is_empty() {
            let content;
            if input.peek(syn::token::Brace) {
                syn::braced!(content in input);
            } else if input.peek(syn::token::Paren) {
                syn::parenthesized!(content in input);
                // `.name(` inside a macro body is a method call.
                if let [.., dot, name] = previous.as_slice()
                    && dot == "."
                {
                    self.method_calls.push(name.clone());
                }
            } else if input.peek(syn::token::Bracket) {
                syn::bracketed!(content in input);
            } else {
                if input.peek(syn::Ident::peek_any) {
                    let ident = syn::Ident::parse_any(input)?.unraw().to_string();
                    if ident == "new"
                        && let [.., runner, first, second] = previous.as_slice()
                        && runner == "RollbackRunner"
                        && first == ":"
                        && second == ":"
                    {
                        self.runner_constructions += 1;
                    }
                    self.identifiers.push(ident.clone());
                    previous.push(ident);
                } else if input.peek(syn::Lifetime) {
                    input.parse::<syn::Lifetime>()?;
                    previous.push(String::new());
                } else if input.peek(syn::Lit) {
                    if let syn::Lit::Str(literal) = input.parse::<syn::Lit>()? {
                        self.strings.push(literal.value());
                    }
                    previous.push(String::new());
                } else {
                    let punct = input.step(|cursor| {
                        cursor
                            .punct()
                            .ok_or_else(|| cursor.error("expected a punctuation token"))
                    })?;
                    previous.push(punct.as_char().to_string());
                }
                continue;
            }
            previous.push(String::new());
            self.flatten(&content)?;
        }
        Ok(())
    }
}

impl<'ast> Visit<'ast> for ProductionNames {
    fn visit_item(&mut self, node: &'ast Item) {
        if !is_test_only(item_attributes(node)) {
            visit::visit_item(self, node);
        }
    }

    fn visit_impl_item(&mut self, node: &'ast ImplItem) {
        let attributes = match node {
            ImplItem::Const(item) => &item.attrs[..],
            ImplItem::Fn(item) => &item.attrs[..],
            ImplItem::Type(item) => &item.attrs[..],
            ImplItem::Macro(item) => &item.attrs[..],
            _ => &[],
        };
        if !is_test_only(attributes) {
            visit::visit_impl_item(self, node);
        }
    }

    fn visit_ident(&mut self, node: &'ast syn::Ident) {
        self.identifiers.push(node.unraw().to_string());
    }

    fn visit_lit_str(&mut self, node: &'ast syn::LitStr) {
        self.strings.push(node.value());
    }

    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        self.method_calls.push(node.method.unraw().to_string());
        visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_path(&mut self, node: &'ast syn::ExprPath) {
        let segments: Vec<_> = node
            .path
            .segments
            .iter()
            .map(|segment| segment.ident.to_string())
            .collect();
        if let [.., runner, new] = segments.as_slice()
            && runner == "RollbackRunner"
            && new == "new"
        {
            self.runner_constructions += 1;
        }
        visit::visit_expr_path(self, node);
    }

    fn visit_macro(&mut self, node: &'ast Macro) {
        let tokens = node.tokens.clone();
        (|input: ParseStream<'_>| self.flatten(input))
            .parse2(tokens)
            .unwrap_or_else(|error| panic!("failed to flatten macro tokens: {error}"));
        visit::visit_macro(self, node);
    }
}

fn production_names(source: &str) -> ProductionNames {
    let syntax = syn::parse_file(source).expect("source must parse");
    let mut names = ProductionNames::default();
    names.visit_file(&syntax);
    names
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

/// Every production source file, as a `/`-separated path below `src` and its names.
fn production_sources() -> Vec<(String, ProductionNames)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    rust_sources(&root)
        .into_iter()
        .map(|path| {
            let relative = path
                .strip_prefix(&root)
                .expect("source below root")
                .components()
                .map(|component| component.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let source = fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
            (relative, production_names(&source))
        })
        .collect()
}

fn fencing_violations(relative: &str, names: &ProductionNames) -> Vec<String> {
    let mut violations = Vec::new();
    if relative != FENCE_OWNER {
        for name in UNFENCED_INVALIDATIONS {
            let count = names
                .identifiers
                .iter()
                .filter(|ident| ident == name)
                .count();
            if count > 0 {
                violations.push(format!(
                    "{relative} names `{name}` {count} time(s); route the dispatch through \
                     `mesh_geometry::fenced`, which invalidates before and after the call"
                ));
            }
        }
    }
    if relative != DEPSGRAPH_OWNER {
        let literals = names
            .strings
            .iter()
            .filter(|value| *value == "evaluated_depsgraph_get")
            .count();
        let calls = names
            .method_calls
            .iter()
            .filter(|method| *method == "evaluated_depsgraph_get")
            .count();
        if literals + calls > 0 {
            violations.push(format!(
                "{relative} dispatches `evaluated_depsgraph_get` directly {} time(s); use \
                 `crate::bpy::evaluated_depsgraph_get`, which fences the evaluation",
                literals + calls
            ));
        }
    }
    violations
}

#[test]
fn evaluated_mesh_invalidation_is_fenced_at_every_dispatch() {
    let mut violations = Vec::new();
    let mut fenced_calls = 0;
    for (relative, names) in production_sources() {
        fenced_calls += names
            .identifiers
            .iter()
            .filter(|ident| *ident == "fenced")
            .count();
        violations.extend(fencing_violations(&relative, &names));
    }
    assert!(
        violations.is_empty(),
        "unfenced evaluated-mesh invalidation:\n{}",
        violations.join("\n")
    );
    assert!(
        fenced_calls >= 100,
        "the fenced helper must cover the dispatch sites; found only {fenced_calls} uses"
    );
}

#[test]
fn rollback_runner_is_built_only_by_transaction_run() {
    let mut violations = Vec::new();
    for (relative, names) in production_sources() {
        if relative != TRANSACTION_OWNER && names.runner_constructions > 0 {
            violations.push(format!(
                "{relative} builds RollbackRunner directly {} time(s); use transaction::run",
                names.runner_constructions
            ));
        }
    }
    assert!(
        violations.is_empty(),
        "mutation plans outside transaction::run:\n{}",
        violations.join("\n")
    );

    let transaction = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src")
        .join(TRANSACTION_OWNER);
    let source = fs::read_to_string(&transaction)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", transaction.display()));
    let syntax = syn::parse_file(&source).expect("transaction source must parse");
    let constructor = syntax
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Impl(item)
                if matches!(&*item.self_ty, syn::Type::Path(path)
                    if path.path.segments.last().is_some_and(|segment| segment.ident == "RollbackRunner")) =>
            {
                Some(item)
            }
            _ => None,
        })
        .flat_map(|item| item.items.iter())
        .find_map(|item| match item {
            ImplItem::Fn(function) if function.sig.ident == "new" => Some(function),
            _ => None,
        })
        .expect("RollbackRunner::new must remain the runner's only constructor");
    assert!(
        matches!(constructor.vis, syn::Visibility::Inherited),
        "RollbackRunner::new must stay private to utils/transaction.rs"
    );
}

#[test]
fn contract_scanner_sees_macro_bodies_and_skips_test_items() {
    let names = production_names(
        r#"
macro_rules! dispatch {
    () => {
        crate::types::objects::mesh_geometry::invalidate_after_dispatch(call());
        context.call_method0(intern!(py, "evaluated_depsgraph_get"));
        let runner = RollbackRunner::new("macro");
    };
}
fn production() {
    context.evaluated_depsgraph_get(py);
    let runner = crate::utils::transaction::RollbackRunner::new("direct");
}
#[cfg(test)]
mod tests {
    fn hidden() {
        invalidate_all_evaluated_mesh_slots();
        RollbackRunner::new("test");
    }
}
"#,
    );
    assert_eq!(names.runner_constructions, 2);
    let violations = fencing_violations("types/sample.rs", &names);
    assert_eq!(violations.len(), 2, "{violations:?}");
    assert!(violations[0].contains("`invalidate_after_dispatch` 1 time(s)"));
    assert!(violations[1].contains("directly 2 time(s)"));
    let owner = fencing_violations(FENCE_OWNER, &production_names("fn f() { fenced(|| ()); }"));
    assert_eq!(owner, Vec::<String>::new());
}
