//! Static guard for the P0 safe/raw Blender-session boundary.

use std::fs;
use std::path::{Path, PathBuf};

use std::collections::BTreeMap;
use std::{io, mem};
use syn::visit::{self, Visit};
use syn::{
    Attribute, Expr, ExprCall, ExprMethodCall, FnArg, ImplItem, Item, ItemFn, ItemImpl, ItemMod,
    ItemTrait, Macro, Pat, ReturnType, Signature, Stmt, TraitItem, Type, TypePath, Visibility,
};

#[derive(Default)]
struct PythonTypeFinder {
    found: bool,
}

#[derive(Clone, Copy, Debug)]
enum RuntimePolicyCall {
    PythonAttach,
    PythonInitialize,
    PythonTryAttach,
    ClaimOwner,
    AttachedCompatibilityCheck,
}

impl RuntimePolicyCall {
    const fn label(self) -> &'static str {
        match self {
            Self::PythonAttach => "Python::attach",
            Self::PythonInitialize => "Python::initialize",
            Self::PythonTryAttach => "Python::try_attach",
            Self::ClaimOwner => "thread_safety::claim_owner",
            Self::AttachedCompatibilityCheck => "verify_bpy_requirements_attached",
        }
    }
}

#[derive(Default)]
struct RuntimePolicyCallFinder {
    found: Vec<RuntimePolicyCall>,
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

fn is_explicit_test_module_source(source_root: &Path, relative_file: &Path) -> bool {
    let Some(module_name) = relative_file.file_stem().and_then(|stem| stem.to_str()) else {
        return false;
    };
    let Some(parent) = relative_file.parent() else {
        return false;
    };

    let declaration_sources = [
        source_root.join(parent).with_extension("rs"),
        source_root.join(parent).join("mod.rs"),
    ];
    let existing_sources: Vec<PathBuf> = declaration_sources
        .into_iter()
        .filter(|source| source.is_file())
        .collect();
    let [declaration_source] = existing_sources.as_slice() else {
        return false;
    };
    let Ok(text) = fs::read_to_string(declaration_source) else {
        return false;
    };
    let Ok(syntax) = syn::parse_file(&text) else {
        return false;
    };
    let declarations: Vec<&ItemMod> = syntax
        .items
        .iter()
        .filter_map(|item| match item {
            Item::Mod(module) if module.ident == module_name => Some(module),
            _ => None,
        })
        .collect();
    let [module] = declarations.as_slice() else {
        return false;
    };
    module.content.is_none()
        && !module.attrs.iter().any(|attribute| {
            attribute.path().is_ident("path") || attribute.path().is_ident("cfg_attr")
        })
        && is_test_only(&module.attrs)
}

impl<'ast> Visit<'ast> for RuntimePolicyCallFinder {
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        if !is_test_only(&node.attrs) {
            visit::visit_item_mod(self, node);
        }
    }

    fn visit_expr_call(&mut self, node: &'ast ExprCall) {
        if let Expr::Path(path) = node.func.as_ref() {
            let names = path
                .path
                .segments
                .iter()
                .map(|segment| segment.ident.to_string())
                .collect::<Vec<_>>();
            let last = names.last().map(String::as_str);
            let parent = names.iter().rev().nth(1).map(String::as_str);
            let call = match (parent, last) {
                (Some("Python"), Some("attach")) => Some(RuntimePolicyCall::PythonAttach),
                (Some("Python"), Some("initialize")) => Some(RuntimePolicyCall::PythonInitialize),
                (Some("Python"), Some("try_attach")) => Some(RuntimePolicyCall::PythonTryAttach),
                (_, Some("claim_owner")) => Some(RuntimePolicyCall::ClaimOwner),
                (_, Some("verify_bpy_requirements_attached")) => {
                    Some(RuntimePolicyCall::AttachedCompatibilityCheck)
                }
                _ => None,
            };
            if let Some(call) = call {
                self.found.push(call);
            }
        }
        visit::visit_expr_call(self, node);
    }
}

impl<'ast> Visit<'ast> for PythonTypeFinder {
    fn visit_type_path(&mut self, node: &'ast TypePath) {
        if node
            .path
            .segments
            .last()
            .is_some_and(|segment| segment.ident == "Python")
        {
            self.found = true;
        }
        visit::visit_type_path(self, node);
    }
}

fn type_mentions_python(ty: &Type) -> bool {
    let mut finder = PythonTypeFinder::default();
    finder.visit_type(ty);
    finder.found
}

fn signature_mentions_python(signature: &Signature) -> bool {
    let input_mentions_python = signature.inputs.iter().any(|input| match input {
        FnArg::Receiver(_) => false,
        FnArg::Typed(argument) => type_mentions_python(&argument.ty),
    });
    let output_mentions_python = match &signature.output {
        ReturnType::Default => false,
        ReturnType::Type(_, ty) => type_mentions_python(ty),
    };
    input_mentions_python || output_mentions_python
}

fn is_public(visibility: &Visibility) -> bool {
    matches!(visibility, Visibility::Public(_))
}

fn raw_python_signature_allowed(relative_file: &Path, name: &str) -> bool {
    let file = relative_file.to_string_lossy();
    file.starts_with("bpy/")
        || name.contains("raw")
        || (file == "runtime/session.rs" && matches!(name, "from_attached" | "access"))
}

fn runtime_policy_call_allowed(relative_file: &Path, call: RuntimePolicyCall) -> bool {
    let file = relative_file.to_string_lossy();
    match call {
        RuntimePolicyCall::PythonAttach => {
            file.starts_with("bpy/")
                || matches!(file.as_ref(), "runtime/session.rs" | "foundation/error.rs")
        }
        RuntimePolicyCall::PythonInitialize => {
            file.starts_with("bpy/") || file == "runtime/session.rs"
        }
        RuntimePolicyCall::PythonTryAttach => {
            file.starts_with("bpy/")
                || matches!(
                    file.as_ref(),
                    "runtime/session.rs"
                        | "bmesh/owned.rs"
                        | "types/temp_override.rs"
                        | "types/objects/mesh_geometry.rs"
                )
        }
        RuntimePolicyCall::ClaimOwner => {
            matches!(
                file.as_ref(),
                "runtime/session.rs" | "foundation/thread_safety.rs"
            )
        }
        RuntimePolicyCall::AttachedCompatibilityCheck => false,
    }
}

#[derive(Default)]
struct RawPythonScope {
    raw_calls: usize,
    clone_ref_calls: usize,
    raw_calls_in_clone_ref_argument: usize,
    raw_calls_in_adjacent_clone_binding: usize,
}

#[derive(Default)]
struct RawPythonCallFinder {
    scope: String,
    scopes: BTreeMap<String, RawPythonScope>,
}

fn raw_python_token_count(tokens: &str) -> usize {
    tokens
        .split(|character: char| !(character == '_' || character.is_alphanumeric()))
        .filter(|token| *token == "raw_python")
        .count()
}

fn is_raw_python_call(expression: &Expr) -> bool {
    matches!(expression, Expr::MethodCall(call) if call.method == "raw_python" && call.args.is_empty())
}

#[derive(Default)]
struct CloneRefBindingUseFinder {
    binding: String,
    uses: usize,
}

impl<'ast> Visit<'ast> for CloneRefBindingUseFinder {
    fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
        if node.method == "clone_ref"
            && node.args.len() == 1
            && matches!(node.args.first(), Some(Expr::Path(path)) if path.path.is_ident(&self.binding))
        {
            self.uses += 1;
        }
        visit::visit_expr_method_call(self, node);
    }
}

fn adjacent_raw_python_clone_binding(statements: &[Stmt]) -> usize {
    statements
        .windows(2)
        .filter_map(|pair| {
            let Stmt::Local(binding) = &pair[0] else {
                return None;
            };
            let Pat::Ident(binding_name) = &binding.pat else {
                return None;
            };
            let Some(initializer) = &binding.init else {
                return None;
            };
            if !is_raw_python_call(&initializer.expr) {
                return None;
            }
            let Stmt::Expr(next_expression, _) = &pair[1] else {
                return None;
            };
            let mut uses = CloneRefBindingUseFinder {
                binding: binding_name.ident.to_string(),
                uses: 0,
            };
            uses.visit_expr(next_expression);
            (uses.uses == 1).then_some(1)
        })
        .sum()
}

impl RawPythonCallFinder {
    fn in_scope(&mut self, scope: String, visit: impl FnOnce(&mut Self)) {
        let previous = mem::replace(&mut self.scope, scope);
        visit(self);
        self.scope = previous;
    }
}

impl<'ast> Visit<'ast> for RawPythonCallFinder {
    fn visit_block(&mut self, node: &'ast syn::Block) {
        self.scopes
            .entry(self.scope.clone())
            .or_default()
            .raw_calls_in_adjacent_clone_binding += adjacent_raw_python_clone_binding(&node.stmts);
        visit::visit_block(self, node);
    }

    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        self.in_scope(node.sig.ident.to_string(), |finder| {
            visit::visit_item_fn(finder, node);
        });
    }

    fn visit_impl_item_fn(&mut self, node: &'ast syn::ImplItemFn) {
        self.in_scope(node.sig.ident.to_string(), |finder| {
            visit::visit_impl_item_fn(finder, node);
        });
    }

    fn visit_trait_item_fn(&mut self, node: &'ast syn::TraitItemFn) {
        self.in_scope(node.sig.ident.to_string(), |finder| {
            visit::visit_trait_item_fn(finder, node);
        });
    }

    fn visit_expr_method_call(&mut self, node: &'ast ExprMethodCall) {
        let scope = self.scopes.entry(self.scope.clone()).or_default();
        if node.method == "raw_python" {
            scope.raw_calls += 1;
        }
        if node.method == "clone_ref" {
            scope.clone_ref_calls += 1;
            scope.raw_calls_in_clone_ref_argument += node
                .args
                .iter()
                .filter(|argument| is_raw_python_call(argument))
                .count();
        }
        visit::visit_expr_method_call(self, node);
    }

    fn visit_macro(&mut self, node: &'ast Macro) {
        let raw_tokens = raw_python_token_count(&node.tokens.to_string());
        if raw_tokens > 0 {
            self.scopes.entry(self.scope.clone()).or_default().raw_calls += raw_tokens;
        }
        visit::visit_macro(self, node);
    }
}

#[derive(Clone, Copy)]
enum RawPythonAllowance {
    Probe,
    Test,
    CloneRef { clone_calls: usize },
}

fn raw_python_scope_allowed(file: &Path, scope: &str) -> Option<RawPythonAllowance> {
    let file = file.to_string_lossy();
    match (file.as_ref(), scope) {
        ("bmesh/owned.rs", "clone_handles")
        | ("types/shading_transaction.rs", "clone_image" | "clone_node" | "target") => {
            Some(RawPythonAllowance::CloneRef { clone_calls: 1 })
        }
        ("perf.rs", "production_f32_read") => Some(RawPythonAllowance::Probe),
        ("runtime/session.rs", "reentrant_load_post_fail_invalidates_with_python_success") => {
            Some(RawPythonAllowance::Test)
        }
        (
            "types/objects/scene_recipe.rs",
            "rollback_preserves_mesh_shared_with_a_foreign_object_and_poisons_runtime"
            | "epoch_change_before_rollback_preserves_new_document_and_invalidates_runtime",
        ) => Some(RawPythonAllowance::Test),
        _ => None,
    }
}

fn raw_python_violations(relative_file: &Path, source: &str) -> Vec<String> {
    let syntax = syn::parse_file(source).expect("raw-Python fixture must parse");
    let mut finder = RawPythonCallFinder::default();
    finder.visit_file(&syntax);
    finder
        .scopes
        .into_iter()
        .filter_map(|(scope_name, calls)| {
            if calls.raw_calls == 0 {
                return None;
            }
            match raw_python_scope_allowed(relative_file, &scope_name) {
                Some(RawPythonAllowance::CloneRef { clone_calls })
                    if calls.raw_calls == 1
                        && calls.clone_ref_calls == clone_calls
                        && calls.raw_calls_in_clone_ref_argument
                            + calls.raw_calls_in_adjacent_clone_binding
                            == 1 => None,
                Some(RawPythonAllowance::CloneRef { clone_calls }) => Some(format!(
                    "{}::{scope_name} raw_python clone exception requires one raw call directly in one of {clone_calls} clone_ref arguments or in an adjacent binding; found {}, {} clone_ref call(s), {} direct argument(s), and {} adjacent binding(s)",
                    relative_file.display(), calls.raw_calls, calls.clone_ref_calls,
                    calls.raw_calls_in_clone_ref_argument,
                    calls.raw_calls_in_adjacent_clone_binding,
                )),
                Some(RawPythonAllowance::Probe | RawPythonAllowance::Test)
                    if calls.raw_calls == 1 && calls.clone_ref_calls == 0 => None,
                Some(RawPythonAllowance::Probe | RawPythonAllowance::Test) => Some(format!(
                    "{}::{scope_name} raw/probe/test scope requires one raw call and no clone_ref calls; found {} and {}",
                    relative_file.display(), calls.raw_calls, calls.clone_ref_calls,
                )),
                None => Some(format!(
                    "{}::{scope_name} executes raw_python outside a named raw/probe/test or exact clone_ref scope",
                    relative_file.display(),
                )),
            }
        })
        .collect()
}

fn raw_python_doc_example_allowed(file: &Path) -> bool {
    matches!(
        file.to_string_lossy().as_ref(),
        "runtime/session.rs"
            | "types/nodes/closure.rs"
            | "types/nodes/repeat.rs"
            | "types/nodes/simulation.rs"
            | "types/nodes/tree.rs"
            | "types/objects/mesh_geometry.rs"
            | "types/objects/pose_bone.rs"
            | "types/objects/shape_key.rs"
            | "types/objects/physics/mod.rs"
    )
}

fn raw_python_documentation_violations(relative_file: &Path, source: &str) -> Vec<String> {
    source
        .lines()
        .enumerate()
        .filter_map(|(line_number, line)| {
            let trimmed = line.trim_start();
            (trimmed.starts_with("//")
                && line.contains("raw_python()")
                && !raw_python_doc_example_allowed(relative_file))
            .then(|| {
                format!(
                    "{}:{} contains an unlisted raw_python documentation example",
                    relative_file.display(),
                    line_number + 1,
                )
            })
        })
        .collect()
}

struct PublicSurfaceVisitor<'path> {
    relative_file: &'path Path,
    violations: Vec<String>,
}

impl PublicSurfaceVisitor<'_> {
    fn check(&mut self, signature: &Signature) {
        let name = signature.ident.to_string();
        if signature_mentions_python(signature)
            && !raw_python_signature_allowed(self.relative_file, &name)
        {
            self.violations.push(format!(
                "{}::{name} exposes raw Python without an explicit raw/session boundary",
                self.relative_file.display()
            ));
        }
    }
}

impl<'ast> Visit<'ast> for PublicSurfaceVisitor<'_> {
    fn visit_item_fn(&mut self, node: &'ast ItemFn) {
        if is_public(&node.vis) {
            self.check(&node.sig);
        }
        visit::visit_item_fn(self, node);
    }

    fn visit_item_trait(&mut self, node: &'ast ItemTrait) {
        if is_public(&node.vis) {
            for item in &node.items {
                if let TraitItem::Fn(method) = item {
                    self.check(&method.sig);
                }
            }
        }
        visit::visit_item_trait(self, node);
    }

    fn visit_item_impl(&mut self, node: &'ast ItemImpl) {
        for item in &node.items {
            if let ImplItem::Fn(method) = item
                && is_public(&method.vis)
            {
                self.check(&method.sig);
            }
        }
        visit::visit_item_impl(self, node);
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

fn assert_explicit_test_module_source_fixtures() {
    let fixture = tempfile::tempdir().expect("module ownership fixture directory");
    let fixture_root = fixture.path().join("src");
    let relative_test_file = Path::new("types/nodes/items/tests.rs");
    let parent_file = fixture_root.join("types/nodes/items.rs");
    let directory_parent_file = fixture_root.join("types/nodes/items/mod.rs");
    fs::create_dir_all(parent_file.parent().expect("parent source directory"))
        .expect("create parent source directory");
    fs::write(&parent_file, "#[cfg(test)] mod tests;\n")
        .expect("write explicit test module declaration");
    assert!(
        is_explicit_test_module_source(&fixture_root, relative_test_file),
        "test-gated module declaration must establish test source ownership"
    );
    fs::write(
        &parent_file,
        "#[cfg(test)] mod tests;\n#[cfg(not(test))] mod tests;\n",
    )
    .expect("write mutually exclusive same-name module declarations");
    assert!(
        !is_explicit_test_module_source(&fixture_root, relative_test_file),
        "a production declaration with the same module name must prevent test ownership",
    );
    fs::write(
        &parent_file,
        "#[cfg_attr(not(test), cfg(test))] mod tests;\n",
    )
    .expect("write cfg_attr test module declaration");
    assert!(
        !is_explicit_test_module_source(&fixture_root, relative_test_file),
        "cfg_attr must not establish explicit test ownership",
    );
    fs::write(&parent_file, "mod tests;\n").expect("write ungated module declaration");
    assert!(
        !is_explicit_test_module_source(&fixture_root, relative_test_file),
        "ungated module declaration must not establish test source ownership"
    );
    fs::write(
        &parent_file,
        r#"#[cfg(test)] #[path = "redirected.rs"] mod tests;
"#,
    )
    .expect("write redirected test module declaration");
    assert!(
        !is_explicit_test_module_source(&fixture_root, relative_test_file),
        "redirected test module path must not establish ownership of this source"
    );
    fs::create_dir_all(
        directory_parent_file
            .parent()
            .expect("directory module source directory"),
    )
    .expect("create directory module source directory");
    fs::write(&parent_file, "#[cfg(test)] mod tests;\n").expect("restore test module declaration");
    fs::write(&directory_parent_file, "mod tests;\n")
        .expect("write competing parent module source");
    assert!(
        !is_explicit_test_module_source(&fixture_root, relative_test_file),
        "competing directory module source must prevent test source ownership"
    );
}

#[test]
fn public_hand_layer_has_no_implicit_raw_python_entry() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    assert!(
        is_explicit_test_module_source(&source_root, Path::new("types/nodes/items/tests.rs"),),
        "the explicit test module source must be recognized"
    );
    assert!(
        !is_explicit_test_module_source(&source_root, Path::new("types/nodes/items/key.rs"),),
        "a production source must not be recognized as a test module"
    );

    assert_explicit_test_module_source_fixtures();
    let mut violations = Vec::new();

    for source in rust_sources(&source_root) {
        let relative = source
            .strip_prefix(&source_root)
            .expect("source below root");
        let text = fs::read_to_string(&source)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", source.display()));
        let syntax = syn::parse_file(&text)
            .unwrap_or_else(|error| panic!("failed to parse {}: {error}", source.display()));
        let mut visitor = PublicSurfaceVisitor {
            relative_file: relative,
            violations: Vec::new(),
        };
        visitor.visit_file(&syntax);
        violations.extend(visitor.violations);

        let mut call_finder = RuntimePolicyCallFinder::default();
        if !is_explicit_test_module_source(&source_root, relative) {
            call_finder.visit_file(&syntax);
        }
        for call in call_finder.found {
            if !runtime_policy_call_allowed(relative, call) {
                violations.push(format!(
                    "{} calls {} outside its explicit runtime-policy boundary",
                    relative.display(),
                    call.label(),
                ));
            }
        }
        violations.extend(raw_python_violations(relative, &text));
        violations.extend(raw_python_documentation_violations(relative, &text));
    }

    assert!(
        violations.is_empty(),
        "session coverage violations:\n{}",
        violations.join("\n")
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn raw_python_guard_scans_macro_bodies_and_accepts_only_exact_probe_or_clone_scopes() {
    let macro_body = r"
        fn arbitrary_scope() {
            macro_rules! leak {
                () => { raw_python };
            }
            leak!();
        }
    ";
    assert!(
        raw_python_violations(Path::new("sample.rs"), macro_body)
            .iter()
            .any(|violation| violation.contains("arbitrary_scope")),
        "a raw_python token inside a macro body must count as executable"
    );

    let negative_fixture = "fn arbitrary_scope() { access.raw_python(); }";
    assert!(
        !raw_python_violations(Path::new("sample.rs"), negative_fixture).is_empty(),
        "an unlisted raw_python call must be rejected"
    );

    let clone_fixture = r"
        impl Backend {
            fn clone_image(&self, image: &Image) -> Image {
                image.clone_ref(self.access.raw_python())
            }
        }
    ";
    assert_eq!(
        raw_python_violations(Path::new("types/shading_transaction.rs"), clone_fixture),
        Vec::<String>::new()
    );

    let adjacent_binding_fixture = r"
        fn clone_handles(access: Access, handles: Handles) -> Vec<Handle> {
            let py = access.raw_python();
            handles.iter().map(|handle| handle.clone_ref(py)).collect()
        }
    ";
    assert_eq!(
        raw_python_violations(Path::new("bmesh/owned.rs"), adjacent_binding_fixture),
        Vec::<String>::new()
    );

    let altered_clone_fixture = r"
        impl Backend {
            fn clone_image(&self, image: &Image) -> Image {
                let _unchecked = self.access.raw_python();
                image.clone_ref(self.access.raw_python())
            }
        }
    ";
    assert!(
        !raw_python_violations(
            Path::new("types/shading_transaction.rs"),
            altered_clone_fixture
        )
        .is_empty(),
        "clone_ref exceptions must admit exactly one raw token call"
    );

    let unrelated_raw_and_clone = r"
        impl Backend {
            fn clone_image(&self, image: &Image) -> Image {
                let _unchecked = self.access.raw_python();
                image.clone_ref(self.py)
            }
        }
    ";
    assert!(
        !raw_python_violations(
            Path::new("types/shading_transaction.rs"),
            unrelated_raw_and_clone
        )
        .is_empty(),
        "a clone_ref elsewhere in scope must not justify a raw_python call"
    );

    let separated_binding_fixture = r"
        fn verts(access: Access, handles: Handles) -> Geometry {
            let py = access.raw_python();
            let unrelated = 1;
            Geometry {
                verts: handles.iter().map(|handle| handle.clone_ref(py)).collect(),
            }
        }
    ";
    assert!(
        !raw_python_violations(Path::new("bmesh/owned.rs"), separated_binding_fixture).is_empty(),
        "a separated clone_ref use must not justify a raw_python binding"
    );

    let mismatched_binding_fixture = r"
        fn verts(access: Access, handles: Handles) -> Geometry {
            let py = access.raw_python();
            Geometry {
                verts: handles.iter().map(|handle| handle.clone_ref(other_py)).collect(),
            }
        }
    ";
    assert!(
        !raw_python_violations(Path::new("bmesh/owned.rs"), mismatched_binding_fixture).is_empty(),
        "a clone_ref use of another binding must not justify raw_python"
    );

    let probe_fixture = "fn production_f32_read(access: Access) { read(access.raw_python()); }";
    assert_eq!(
        raw_python_violations(Path::new("perf.rs"), probe_fixture),
        Vec::<String>::new()
    );
    assert_eq!(
        raw_python_documentation_violations(
            Path::new("types/nodes/closure.rs"),
            "/// Example: access.raw_python()\n"
        ),
        Vec::<String>::new()
    );
    assert_ne!(
        raw_python_documentation_violations(
            Path::new("sample.rs"),
            "/// Example: access.raw_python()\n"
        ),
        Vec::<String>::new()
    );
}

#[test]
fn retained_runtime_guard_rejects_terminal_invalidation() {
    let session = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/runtime/session.rs");
    let source = fs::read_to_string(&session)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", session.display()));
    let syntax = syn::parse_file(&source).expect("session source must parse");
    let process_runtime = syntax.items.iter().find_map(|item| match item {
        Item::Struct(item) if item.ident == "ProcessRuntime" => Some(item),
        _ => None,
    });
    assert!(
        process_runtime.is_some(),
        "process runtime type must remain present"
    );
    assert!(
        source.contains("fn ensure_live(&self) -> BlResult<()>"),
        "the runtime liveness guard must remain defined"
    );
    assert!(
        source.contains("self.state() != SessionState::Active"),
        "the runtime liveness guard must reject inactive sessions"
    );
    assert!(
        source.contains("self.session.runtime.process.ensure_live()"),
        "session access must check process liveness"
    );
    assert!(
        source.contains("self.ensure_live()?;\n        Ok(self.py)"),
        "python access must check liveness before returning the interpreter"
    );
    assert!(
        source.contains("pub(crate) fn ensure_live_if_initialized() -> BlResult<()>"),
        "initialized runtime liveness checks must remain available"
    );
    assert!(
        source.contains(
            "runtime::session::tests::retained_runtime_guard_rejects_terminal_invalidation"
        ),
        "the retained runtime regression test must remain referenced"
    );
}
