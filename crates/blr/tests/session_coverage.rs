//! Static guard for the P0 safe/raw Blender-session boundary.

use std::{
    fs,
    path::{Path, PathBuf},
};

use syn::{
    visit::{self, Visit},
    Attribute, Expr, ExprCall, FnArg, ImplItem, ItemFn, ItemImpl, ItemMod, ItemTrait, ReturnType,
    Signature, TraitItem, Type, TypePath, Visibility,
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
        RuntimePolicyCall::PythonAttach => file.starts_with("bpy/") || file == "runtime/session.rs",
        RuntimePolicyCall::PythonInitialize => {
            file.starts_with("bpy/") || file == "runtime/session.rs"
        }
        RuntimePolicyCall::PythonTryAttach => {
            file.starts_with("bpy/")
                || matches!(
                    file.as_ref(),
                    "runtime/session.rs"
                        | "bmesh/mod.rs"
                        | "types/temp_override.rs"
                        | "types/objects/mesh_geometry.rs"
                )
        }
        RuntimePolicyCall::ClaimOwner => {
            matches!(
                file.as_ref(),
                "runtime/session.rs" | "utils/thread_safety.rs"
            )
        }
        RuntimePolicyCall::AttachedCompatibilityCheck => false,
    }
}

struct PublicSurfaceVisitor<'a> {
    relative_file: &'a Path,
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
            if let ImplItem::Fn(method) = item {
                if is_public(&method.vis) {
                    self.check(&method.sig);
                }
            }
        }
        visit::visit_item_impl(self, node);
    }
}

fn rust_sources(root: &Path) -> Vec<PathBuf> {
    fn visit_dir(directory: &Path, output: &mut Vec<PathBuf>) {
        let mut entries = fs::read_dir(directory)
            .unwrap_or_else(|error| panic!("failed to read {}: {error}", directory.display()))
            .collect::<std::io::Result<Vec<_>>>()
            .expect("failed to enumerate Rust source directory");
        entries.sort_unstable_by_key(|entry| entry.path());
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

#[test]
fn public_hand_layer_has_no_implicit_raw_python_entry() {
    let source_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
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
        call_finder.visit_file(&syntax);
        for call in call_finder.found {
            if !runtime_policy_call_allowed(relative, call) {
                violations.push(format!(
                    "{} calls {} outside its explicit runtime-policy boundary",
                    relative.display(),
                    call.label(),
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "session coverage violations:\n{}",
        violations.join("\n")
    );
}
