//! Static guard for the mutation-plan and evaluated-mesh fencing seams.
//!
//! In the `session_coverage.rs` tradition, this test parses production Rust sources under
//! `crates/blr/src` with `syn`, skipping `#[cfg(test)]` items and external test-only module leaves.
//! It inventories identifiers and string literals, including those inside macro bodies, while
//! fence coverage itself counts ordinary call expressions and calls through wrappers whose bodies
//! are verified to delegate to the canonical fence. One inspected macro invocation expands the
//! same fenced constructor for four concrete tree types; it is inventoried separately below.
//!
//! - evaluated-mesh reservations are invalidated only through the fenced dispatch helper in
//!   `runtime/invalidation.rs` (re-exported by `types/objects/mesh_geometry.rs`, which owns the
//!   reservation registry), which invalidates before and after a call that can run Python; an
//!   after-only (or before-only) invalidation outside those two files is rejected, and each
//!   audited `dispatch_and_invalidate` wrapper must directly delegate to that fence;
//! - `evaluated_depsgraph_get` is dispatched only by `crate::bpy::evaluated_depsgraph_get`, which
//!   fences the call;
//! - a `RollbackRunner` is built only inside `utils/transaction.rs`, so every mutation plan runs
//!   under `transaction::run`'s unwind containment, and its constructor stays private there.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use std::{env, io, process};
use syn::ext::IdentExt;
use syn::parse::{ParseStream, Parser};
use syn::punctuated::Punctuated;
use syn::token::{Brace, Bracket, Paren};
use syn::visit::{self, Visit};
use syn::{Attribute, ImplItem, Item, Macro};

/// The runtime fence and the evaluated-mesh registry it invalidates through a registered hook.
const FENCE_OWNERS: &[&str] = &["runtime/invalidation.rs", "types/objects/mesh_geometry.rs"];
const DEPSGRAPH_OWNER: &str = "bpy/context.rs";
const TRANSACTION_OWNER: &str = "utils/transaction.rs";
const FENCE_WRAPPER_OWNERS: &[(&str, usize)] = &[
    ("types/collection.rs", 7),
    ("types/curve.rs", 13),
    ("types/scene/scene_ext.rs", 2),
    ("types/shading_transaction.rs", 2),
];
const FENCE_MACRO_EXPANSIONS: &[(&str, &str, usize)] =
    &[("types/nodes/tree.rs", "impl_node_tree_new", 4)];

/// Unfenced evaluated-mesh invalidation entry points; only [`FENCE_OWNERS`] may name them.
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
        let syn::Meta::List(list) = &attribute.meta else {
            return false;
        };
        let predicates = Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
            .parse2(list.tokens.clone())
            .unwrap_or_default();
        predicates.len() == 1 && cfg_requires_test(&predicates[0])
    })
}

/// Whether a cfg predicate can only enable the item when compiling tests.
fn cfg_requires_test(meta: &syn::Meta) -> bool {
    match meta {
        syn::Meta::Path(path) => path.is_ident("test"),
        syn::Meta::List(list) if list.path.is_ident("all") => {
            let predicates = Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
                .parse2(list.tokens.clone())
                .unwrap_or_default();
            predicates.iter().any(cfg_requires_test)
        }
        syn::Meta::List(list) if list.path.is_ident("any") => {
            let predicates = Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
                .parse2(list.tokens.clone())
                .unwrap_or_default();
            !predicates.is_empty() && predicates.iter().all(cfg_requires_test)
        }
        syn::Meta::List(list) if list.path.is_ident("not") => false,
        _ => false,
    }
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
    /// Callee paths of parsed function-call expressions, excluding mere identifiers/references.
    call_paths: Vec<Vec<String>>,
    /// Bare function paths supplied as arguments, such as a verified fence callback.
    path_arguments: Vec<Vec<String>>,
    /// Fence/helper identifiers appearing inside macro token bodies; AST call counting excludes them.
    macro_fence_identifiers: Vec<String>,
    /// `RollbackRunner::new` path calls, counted from parsed syntax and macro tokens alike.
    runner_constructions: usize,
}

impl ProductionNames {
    fn flatten(&mut self, input: ParseStream<'_>) -> syn::Result<()> {
        let mut previous: Vec<String> = Vec::new();
        while !input.is_empty() {
            let content;
            if input.peek(Brace) {
                syn::braced!(content in input);
            } else if input.peek(Paren) {
                syn::parenthesized!(content in input);
                // `.name(` inside a macro body is a method call.
                if let [.., dot, name] = previous.as_slice()
                    && dot == "."
                {
                    self.method_calls.push(name.clone());
                }
            } else if input.peek(Bracket) {
                syn::bracketed!(content in input);
            } else {
                if input.peek(syn::Ident::peek_any) {
                    let ident = syn::Ident::parse_any(input)?.unraw().to_string();
                    if matches!(
                        ident.as_str(),
                        "fenced" | "fenced_outcome" | "dispatch_and_invalidate"
                    ) {
                        self.macro_fence_identifiers.push(ident.clone());
                    }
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

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = &*node.func {
            self.call_paths.push(
                path.path
                    .segments
                    .iter()
                    .map(|segment| segment.ident.unraw().to_string())
                    .collect(),
            );
        }
        self.path_arguments
            .extend(node.args.iter().filter_map(|argument| {
                let syn::Expr::Path(path) = argument else {
                    return None;
                };
                Some(
                    path.path
                        .segments
                        .iter()
                        .map(|segment| segment.ident.unraw().to_string())
                        .collect(),
                )
            }));
        visit::visit_expr_call(self, node);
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

fn module_directory(module_file: &Path) -> PathBuf {
    let parent = module_file.parent().expect("module file has a parent");
    let file_name = module_file.file_name().and_then(|name| name.to_str());
    if file_name == Some("mod.rs") || matches!(file_name, Some("lib.rs" | "main.rs")) {
        parent.to_owned()
    } else {
        parent.join(
            module_file
                .file_stem()
                .expect("Rust module file has a stem"),
        )
    }
}

fn external_module_path(directory: &Path, module: &syn::ItemMod) -> Option<PathBuf> {
    let explicit_path = module.attrs.iter().find_map(|attribute| {
        if !attribute.path().is_ident("path") {
            return None;
        }
        match &attribute.meta {
            syn::Meta::NameValue(value) => match &value.value {
                syn::Expr::Lit(expression) => match &expression.lit {
                    syn::Lit::Str(path) => Some(path.value()),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        }
    });
    if let Some(path) = explicit_path {
        let path = directory.join(path);
        return path.is_file().then_some(path);
    }
    let name = module.ident.to_string();
    [
        directory.join(format!("{name}.rs")),
        directory.join(&name).join("mod.rs"),
    ]
    .into_iter()
    .find(|path| path.is_file())
}

fn collect_test_only_modules(
    items: &[Item],
    directory: &Path,
    inherited_test_only: bool,
    excluded: &mut Vec<PathBuf>,
) {
    for item in items {
        let Item::Mod(module) = item else {
            continue;
        };
        let test_only = inherited_test_only || is_test_only(&module.attrs);
        if test_only
            && module.content.is_none()
            && let Some(path) = external_module_path(directory, module)
        {
            excluded.push(path);
        }
        if let Some((_, children)) = &module.content {
            collect_test_only_modules(
                children,
                &directory.join(module.ident.to_string()),
                test_only,
                excluded,
            );
        }
    }
}

fn test_only_module_files(root: &Path, sources: &[PathBuf]) -> Vec<PathBuf> {
    let mut excluded = Vec::new();
    for source in sources {
        let contents = fs::read_to_string(source)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", source.display()));
        let syntax = syn::parse_file(&contents).expect("source must parse");
        collect_test_only_modules(
            &syntax.items,
            &module_directory(source),
            false,
            &mut excluded,
        );
    }
    excluded
        .into_iter()
        .map(|path| {
            path.strip_prefix(root)
                .expect("module below source root")
                .to_owned()
        })
        .collect()
}

/// Every production source file, as a `/`-separated path below `src` and its names.
fn production_sources_from(root: &Path) -> Vec<(String, ProductionNames)> {
    let paths = rust_sources(root);
    let test_only = test_only_module_files(root, &paths);
    paths
        .into_iter()
        .map(|path| {
            let relative = path
                .strip_prefix(root)
                .expect("source below root")
                .components()
                .map(|component| component.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let source = fs::read_to_string(&path)
                .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
            (relative, production_names(&source))
        })
        .filter(|(relative, _)| !test_only.iter().any(|path| path == Path::new(relative)))
        .collect()
}

fn production_sources() -> Vec<(String, ProductionNames)> {
    production_sources_from(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"))
}

/// Whether `tree` imports the module at `module` (for example `crate::runtime`) under its own name.
fn use_tree_imports_module(tree: &syn::UseTree, module: &[&str], prefix: &mut Vec<String>) -> bool {
    let names_module =
        |prefix: &[String]| prefix.iter().map(String::as_str).eq(module.iter().copied());
    match tree {
        syn::UseTree::Path(path) => {
            prefix.push(path.ident.to_string());
            let imports = use_tree_imports_module(&path.tree, module, prefix);
            prefix.pop();
            imports
        }
        syn::UseTree::Name(name) => {
            prefix.push(name.ident.to_string());
            let imports = names_module(prefix);
            prefix.pop();
            imports
        }
        syn::UseTree::Rename(rename) => {
            prefix.push(rename.ident.to_string());
            let imports =
                names_module(prefix) && module.last().is_some_and(|last| rename.rename == last);
            prefix.pop();
            imports
        }
        syn::UseTree::Group(group) => group
            .items
            .iter()
            .any(|item| use_tree_imports_module(item, module, prefix)),
        syn::UseTree::Glob(_) => false,
    }
}

/// The two modules that own the canonical fences, as imported by their callers.
const FENCE_MODULES: [&[&str]; 2] = [
    &["crate", "runtime"],
    &["crate", "types", "objects", "mesh_geometry"],
];

/// Which fence modules a file imports at its top level, in `FENCE_MODULES` order.
#[derive(Clone, Copy, Debug)]
struct FenceImports {
    runtime: bool,
    mesh_geometry: bool,
}

fn fence_module_imports(syntax: &syn::File) -> FenceImports {
    let imports = |module: &[&str]| {
        syntax.items.iter().any(|item| {
            let Item::Use(item) = item else {
                return false;
            };
            use_tree_imports_module(&item.tree, module, &mut Vec::new())
        })
    };
    FenceImports {
        runtime: imports(FENCE_MODULES[0]),
        mesh_geometry: imports(FENCE_MODULES[1]),
    }
}

/// A fence call is canonical when it names `fenced` or `fenced_outcome` through its full
/// `crate::` path, or through the owning module's last segment when the file imports that module.
fn canonical_fence_path(path: &[String], imports: FenceImports) -> bool {
    let Some((fence, module)) = path.split_last() else {
        return false;
    };
    if !matches!(fence.as_str(), "fenced" | "fenced_outcome") {
        return false;
    }
    let module: Vec<&str> = module.iter().map(String::as_str).collect();
    let imported = [imports.runtime, imports.mesh_geometry];
    FENCE_MODULES.iter().zip(imported).any(|(owner, imported)| {
        module == *owner || (imported && module == owner[owner.len() - 1..])
    })
}

fn canonical_fence_wrapper(function: &syn::ItemFn, imports: FenceImports) -> bool {
    let [statement] = function.block.stmts.as_slice() else {
        return false;
    };
    let syn::Stmt::Expr(syn::Expr::Call(call), None) = statement else {
        return false;
    };
    let syn::Expr::Path(path) = &*call.func else {
        return false;
    };
    let segments: Vec<_> = path
        .path
        .segments
        .iter()
        .map(|segment| segment.ident.to_string())
        .collect();
    canonical_fence_path(&segments, imports)
        && call.args.len() == 1
        && matches!(call.args.first(), Some(syn::Expr::Path(argument))
            if argument.path.is_ident("dispatch"))
}

fn fencing_site_count(names: &ProductionNames, source: &str) -> (usize, usize, usize) {
    let syntax = syn::parse_file(source).expect("source must parse");
    let imports = fence_module_imports(&syntax);
    let direct = names
        .call_paths
        .iter()
        .filter(|path| canonical_fence_path(path, imports))
        .count();
    let wrapper_names: Vec<_> = syntax
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Fn(function)
                if !is_test_only(&function.attrs)
                    && function.sig.ident == "dispatch_and_invalidate"
                    && canonical_fence_wrapper(function, imports) =>
            {
                Some(function.sig.ident.to_string())
            }
            _ => None,
        })
        .collect();
    let delegated = wrapper_names.len();
    let wrapper_invocations = names
        .call_paths
        .iter()
        .filter(|path| {
            path.len() == 1
                && path[0] == "dispatch_and_invalidate"
                && wrapper_names
                    .iter()
                    .any(|wrapper| wrapper == "dispatch_and_invalidate")
        })
        .count();
    let wrapper_callbacks = names
        .path_arguments
        .iter()
        .filter(|path| {
            path.len() == 1
                && path[0] == "dispatch_and_invalidate"
                && wrapper_names
                    .iter()
                    .any(|wrapper| wrapper == "dispatch_and_invalidate")
        })
        .count();
    let wrapper_calls = wrapper_invocations + wrapper_callbacks;
    (
        direct.saturating_sub(delegated) + wrapper_calls,
        delegated,
        wrapper_calls,
    )
}

fn fenced_macro_expansion_count(source: &str, macro_name: &str) -> usize {
    let syntax = syn::parse_file(source).expect("source must parse");
    syntax
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Macro(item) if item.ident.is_none() && item.mac.path.is_ident(macro_name) => {
                Some(
                    Punctuated::<syn::Path, syn::Token![,]>::parse_terminated
                        .parse2(item.mac.tokens.clone())
                        .expect("the inventoried macro arguments must remain paths")
                        .len(),
                )
            }
            _ => None,
        })
        .sum()
}

/// The inventoried node-tree macro must place its mutation call inside both dispatch closures.
/// Keep this proof deliberately specific to the one supported production macro shape.
fn macro_wraps_node_tree_mutation(item: &syn::ItemMacro) -> bool {
    let tokens = item.mac.tokens.to_string();
    tokens.matches("fenced_outcome").count() == 1
        && tokens.contains(
            "runner . irreversible_dispatch (|| { crate :: types :: objects :: mesh_geometry :: fenced_outcome (|| { node_groups . call_method1",
        )
}

fn macro_wraps_named_node_tree_mutation(source: &str, macro_name: &str) -> bool {
    let syntax = syn::parse_file(source).expect("source must parse");
    syntax.items.iter().any(|item| {
        matches!(item, Item::Macro(item) if item.ident.as_ref().is_some_and(|ident| ident == macro_name) && macro_wraps_node_tree_mutation(item))
    })
}

fn fencing_violations(relative: &str, names: &ProductionNames) -> Vec<String> {
    let mut violations = Vec::new();
    if !FENCE_OWNERS.contains(&relative) {
        for name in UNFENCED_INVALIDATIONS {
            let count = names
                .identifiers
                .iter()
                .filter(|ident| ident == name)
                .count();
            if count > 0 {
                violations.push(format!(
                    "{relative} names `{name}` {count} time(s); route the dispatch through \
                     `crate::runtime::fenced` (or its `mesh_geometry::fenced` re-export), which \
                     invalidates before and after the call"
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
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let sources = production_sources_from(&root);
    let mut fenced_sites = 0;
    let mut verified_wrappers = 0;
    let mut wrapper_calls = 0;
    let mut macro_expansions = 0;
    let mut unexpected_macro_fences = Vec::new();
    let mut missing_wrappers: Vec<_> = FENCE_WRAPPER_OWNERS
        .iter()
        .map(|(owner, _)| *owner)
        .collect();
    for (relative, names) in &sources {
        let source = fs::read_to_string(root.join(relative))
            .unwrap_or_else(|error| panic!("failed to read {relative}: {error}"));
        let (sites, wrappers, calls) = fencing_site_count(names, &source);
        fenced_sites += sites;
        verified_wrappers += wrappers;
        wrapper_calls += calls;
        let expected_macro = FENCE_MACRO_EXPANSIONS
            .iter()
            .find(|(owner, _, _)| *owner == relative.as_str());
        if let Some((_, macro_name, expected_expansions)) = expected_macro {
            assert_eq!(
                names.macro_fence_identifiers,
                ["fenced_outcome"],
                "{relative} must retain only the inventoried fenced macro body"
            );
            assert!(
                macro_wraps_named_node_tree_mutation(&source, macro_name),
                "{relative} must wrap the node_groups.call_method1 mutation in the fenced dispatch closures"
            );
            let expansions = fenced_macro_expansion_count(&source, macro_name);
            assert_eq!(expansions, *expected_expansions);
            macro_expansions += expansions;
        } else {
            unexpected_macro_fences.extend(
                names
                    .macro_fence_identifiers
                    .iter()
                    .map(|name| format!("{relative}: `{name}`")),
            );
        }
        if let Some((_, expected_calls)) = FENCE_WRAPPER_OWNERS
            .iter()
            .find(|(owner, _)| *owner == relative.as_str())
        {
            assert_eq!(
                wrappers, 1,
                "{relative} must retain one dispatch_and_invalidate wrapper that delegates directly to mesh_geometry::fenced or fenced_outcome"
            );
            assert_eq!(
                calls, *expected_calls,
                "{relative} must retain the audited direct and callback uses of its verified fence wrapper"
            );
            missing_wrappers.retain(|owner| *owner != relative.as_str());
        }
        violations.extend(fencing_violations(relative, names));
    }
    assert!(
        violations.is_empty(),
        "unfenced evaluated-mesh invalidation:\n{}",
        violations.join("\n")
    );
    assert!(
        verified_wrappers == FENCE_WRAPPER_OWNERS.len(),
        "the four audited dispatch wrappers must delegate directly to mesh_geometry::fenced or fenced_outcome; found {verified_wrappers} verified wrappers"
    );
    assert!(
        missing_wrappers.is_empty(),
        "missing canonical dispatch wrappers in: {}",
        missing_wrappers.join(", ")
    );
    assert!(
        unexpected_macro_fences.is_empty(),
        "fence identifiers in unreviewed macro bodies: {}",
        unexpected_macro_fences.join(", ")
    );
    assert!(
        wrapper_calls
            == FENCE_WRAPPER_OWNERS
                .iter()
                .map(|(_, expected_calls)| expected_calls)
                .sum::<usize>(),
        "verified fence wrappers must account for the audited 7 collection, 13 curve, 2 scene callback/dispatch, and 2 shader dispatch uses; found {wrapper_calls}"
    );
    assert!(
        fenced_sites + macro_expansions >= 100,
        "fenced dispatch coverage counts direct call expressions, verified wrapper uses, and {macro_expansions} audited node-tree macro expansions; found {} sites",
        fenced_sites + macro_expansions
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
    assert!(
        violations[0].contains("`invalidate_after_dispatch` 1 time(s)"),
        "the invalidation violation should name the unfenced entry point"
    );
    assert!(
        violations[1].contains("directly 2 time(s)"),
        "the depsgraph violation should count both direct dispatches"
    );
    for owner in FENCE_OWNERS {
        let violations = fencing_violations(
            owner,
            &production_names("fn f() { invalidate_after_dispatch(fenced(|| ())); }"),
        );
        assert_eq!(violations, Vec::<String>::new());
    }
}

#[test]
fn module_qualified_fences_count_only_through_canonical_imports() {
    let valid = r"
fn dispatch_and_invalidate(dispatch: impl FnOnce() -> Result<(), ()>) -> Result<(), ()> {
    crate::types::objects::mesh_geometry::fenced(dispatch)
}
fn run() {
    dispatch_and_invalidate(|| Ok(()));
}
";
    let module_wrapper = valid.replace(
        "crate::types::objects::mesh_geometry::fenced(",
        "mesh_geometry::fenced(",
    );
    let imported = format!("use crate::types::objects::mesh_geometry;\n{module_wrapper}");
    let names = production_names(&imported);
    assert_eq!(
        fencing_site_count(&names, &imported),
        (1, 1, 1),
        "a module-qualified fence counts when the file imports the canonical module"
    );
    let names = production_names(&module_wrapper);
    assert_eq!(
        fencing_site_count(&names, &module_wrapper),
        (0, 0, 0),
        "a module-qualified fence without the canonical import must not count"
    );
    let runtime_wrapper = valid.replace(
        "crate::types::objects::mesh_geometry::fenced(",
        "runtime::fenced(",
    );
    let imported = format!("use crate::runtime;\n{runtime_wrapper}");
    let names = production_names(&imported);
    assert_eq!(
        fencing_site_count(&names, &imported),
        (1, 1, 1),
        "`runtime::fenced` counts when the file imports `crate::runtime`"
    );
    let misimported = format!("use other::runtime;\n{runtime_wrapper}");
    let names = production_names(&misimported);
    assert_eq!(
        fencing_site_count(&names, &misimported),
        (0, 0, 0),
        "a `runtime` module imported from elsewhere must not count"
    );
}

#[test]
fn fencing_coverage_counts_calls_and_only_verified_wrappers() {
    let valid = r"
fn dispatch_and_invalidate(dispatch: impl FnOnce() -> Result<(), ()>) -> Result<(), ()> {
    crate::types::objects::mesh_geometry::fenced(dispatch)
}
fn run() {
    dispatch_and_invalidate(|| Ok(()));
}
";
    let names = production_names(valid);
    assert_eq!(fencing_site_count(&names, valid), (1, 1, 1));

    let outcome_wrapper = valid.replace("mesh_geometry::fenced(", "mesh_geometry::fenced_outcome(");
    let names = production_names(&outcome_wrapper);
    assert_eq!(
        fencing_site_count(&names, &outcome_wrapper),
        (1, 1, 1),
        "the outcome-preserving fence seam must count through the same verified wrapper"
    );

    let missing_fence = r"
fn dispatch_and_invalidate(dispatch: impl FnOnce() -> Result<(), ()>) -> Result<(), ()> {
    dispatch()
}
fn run() {
    dispatch_and_invalidate(|| Ok(()));
}
";
    let names = production_names(missing_fence);
    assert_eq!(
        fencing_site_count(&names, missing_fence),
        (0, 0, 0),
        "an unfenced wrapper must not contribute coverage"
    );

    let unrelated_names = r"
fn dispatch_and_invalidate(dispatch: impl FnOnce() -> Result<(), ()>) -> Result<(), ()> {
    other::mesh_geometry::fenced(dispatch)
}
fn run() {
    other::dispatch_and_invalidate(|| Ok(()));
}
";
    let names = production_names(unrelated_names);
    assert_eq!(
        fencing_site_count(&names, unrelated_names),
        (0, 0, 0),
        "unrelated namespace suffixes must not satisfy either canonical path"
    );

    let qualified_wrapper_use = valid.replace(
        "dispatch_and_invalidate(|| Ok(()))",
        "other::dispatch_and_invalidate(|| Ok(()))",
    );
    let names = production_names(&qualified_wrapper_use);
    assert_eq!(
        fencing_site_count(&names, &qualified_wrapper_use),
        (0, 1, 0),
        "a qualified lookalike must not count as a call through the local wrapper"
    );

    let test_only_wrapper = r"
#[cfg(test)]
fn dispatch_and_invalidate(dispatch: impl FnOnce() -> Result<(), ()>) -> Result<(), ()> {
    crate::types::objects::mesh_geometry::fenced(dispatch)
}
#[cfg(not(test))]
fn dispatch_and_invalidate(dispatch: impl FnOnce() -> Result<(), ()>) -> Result<(), ()> {
    dispatch()
}
fn run() { dispatch_and_invalidate(|| Ok(())); }
";
    let names = production_names(test_only_wrapper);
    assert_eq!(
        fencing_site_count(&names, test_only_wrapper),
        (0, 0, 0),
        "a cfg(test) fence wrapper must not verify its production counterpart"
    );
}

#[test]
fn fenced_macro_oracle_requires_the_fence_to_wrap_the_mutation_call() {
    let valid = r#"
macro_rules! impl_node_tree_new {
    () => { runner.irreversible_dispatch(|| {
        crate::types::objects::mesh_geometry::fenced_outcome(|| {
            node_groups.call_method1(intern!(py, "new"), (name,))
        })
    }) };
}
"#;
    assert!(
        macro_wraps_named_node_tree_mutation(valid, "impl_node_tree_new"),
        "the named mutation should be wrapped by the evaluated-mesh fence"
    );

    let unrelated_reference = r#"
macro_rules! impl_node_tree_new {
    () => {{
        let _fence = crate::types::objects::mesh_geometry::fenced_outcome;
        node_groups.call_method1(intern!(py, "new"), (name,))
    }};
}
"#;
    assert!(
        !macro_wraps_named_node_tree_mutation(unrelated_reference, "impl_node_tree_new"),
        "a fence reference outside the mutation call should not satisfy the oracle"
    );
}

#[test]
fn external_cfg_test_modules_are_excluded_from_production_sources() {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock must be after the Unix epoch")
        .as_nanos();
    let root = env::temp_dir().join(format!("blr-mutation-fencing-{}-{nonce}", process::id()));
    fs::create_dir_all(&root).expect("fixture source root must be created");
    fs::write(
        root.join("lib.rs"),
        "#[cfg(all(test, feature = \"fixture\"))] mod tests;\nmod production;\nmod inline { #[cfg(test)] mod nested_tests; }\n#[cfg(test)] mod test_parent { mod support; }\n",
    )
    .expect("fixture crate root must be written");
    fs::write(
        root.join("tests.rs"),
        "fn test_only() { crate::types::objects::mesh_geometry::fenced(|| Ok(())); }\n",
    )
    .expect("external test module must be written");
    fs::write(
        root.join("production.rs"),
        "fn production() { crate::types::objects::mesh_geometry::fenced(|| Ok(())); }\n",
    )
    .expect("production module must be written");
    fs::create_dir_all(root.join("inline")).expect("inline module directory must be created");
    fs::write(
        root.join("inline/nested_tests.rs"),
        "fn test_only() { crate::types::objects::mesh_geometry::fenced(|| Ok(())); }\n",
    )
    .expect("nested external test module must be written");
    fs::create_dir_all(root.join("test_parent"))
        .expect("inherited test module directory must be created");
    fs::write(
        root.join("test_parent/support.rs"),
        "fn test_only() { crate::types::objects::mesh_geometry::fenced(|| Ok(())); }\n",
    )
    .expect("inherited external test module must be written");

    let sources = production_sources_from(&root);
    let paths: Vec<_> = sources.iter().map(|(path, _)| path.as_str()).collect();
    assert!(
        paths.contains(&"production.rs"),
        "the production module should remain in the source scan"
    );
    assert!(
        !paths.contains(&"tests.rs"),
        "the external cfg(test) module should be excluded from the source scan"
    );
    assert!(
        !paths.contains(&"inline/nested_tests.rs"),
        "the nested external cfg(test) module should be excluded from the source scan"
    );
    assert!(
        !paths.contains(&"test_parent/support.rs"),
        "the inherited external cfg(test) module should be excluded from the source scan"
    );
    let production = sources
        .iter()
        .find(|(path, _)| path == "production.rs")
        .expect("production module must remain in the scan");
    assert_eq!(
        production
            .1
            .call_paths
            .iter()
            .filter(|path| path.ends_with(&["mesh_geometry".to_owned(), "fenced".to_owned()]))
            .count(),
        1
    );

    fs::remove_dir_all(&root).expect("fixture source root must be removed");
}
