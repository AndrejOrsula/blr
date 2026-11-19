//! The `Debug` claim for nine hand-layer types (`CHANGELOG.md`, blr 0.2.0, Added): formatting
//! shows only plain Rust state and never calls Python or affects cleanup.
//!
//! Only `BmGeom::default()` can be constructed by a host process. The other eight are created
//! from a live `SessionAccess`, which needs an initialized Blender session, so the claim is
//! checked in two ways:
//!
//! - at run time, `BmGeom` formats while the embedded interpreter has never been initialized
//!   (the workspace builds `pyo3` without `auto-initialize`, so nothing in this process can
//!   attach), and formatting twice yields the same text;
//! - statically, every `Debug` implementation reachable from the nine types is parsed from
//!   `src/` with `syn`. A hand-written `fmt` may only drive a struct or tuple formatter and
//!   format literals, fields whose types obey the same rule, or state queries. A state query
//!   (`len`/`is_empty`/`is_none`/`is_some`), wherever it appears in the body, must be applied
//!   to a `self` field declared as `Option`, `Vec`, `String`, `BTreeMap` or `BTreeSet`, whose
//!   inherent method never runs element code. A derived implementation may only contain such
//!   types, standard containers and scalars, `PhantomData`, or `pyo3::Py<T>`, whose `Debug`
//!   prints only the object pointer (pyo3 0.30). Any other call, macro or type fails closed.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use blr::raw::pyo3::Python;
use blr::runtime::BlenderOperatorExecutor;
use blr::types::nodes::{NodeItemCollection, NodeItemKey};
use blr::{BMesh, BMeshScope, BmGeom, EvaluatedMesh, SessionAccess, TempOverride};
use std::{io, slice};
use syn::visit::Visit;
use syn::{
    Attribute, Expr, ImplItem, ImplItemFn, ItemEnum, ItemImpl, ItemMod, ItemStruct, Type, visit,
};

/// The types the changelog names, in its order.
const CLAIMED_TYPES: &[&str] = &[
    "BMesh",
    "BmGeom",
    "BMeshScope",
    "BlenderOperatorExecutor",
    "SessionAccess",
    "NodeItemCollection",
    "NodeItemKey",
    "EvaluatedMesh",
    "TempOverride",
];

/// Formatter-builder methods a hand-written `fmt` may call.
const FORMATTER_METHODS: &[&str] = &[
    "debug_struct",
    "debug_tuple",
    "field",
    "finish",
    "finish_non_exhaustive",
];

/// Plain state queries a hand-written `fmt` may apply to a standard-container field.
const STATE_METHODS: &[&str] = &["is_empty", "is_none", "is_some", "len"];

/// Declared field types on which [`STATE_METHODS`] resolve to the container's own inherent
/// method, which reads only the container and never runs element code. Smart pointers and locks
/// are excluded: a method call on `Box`, `Rc` or `Arc` auto-derefs to the element (for example
/// `Bound::len`, which calls Python).
const STATE_RECEIVER_TYPES: &[&str] = &["BTreeMap", "BTreeSet", "Option", "String", "Vec"];

/// Types whose `Debug` never formats a type argument and never touches Python. `Py<T>` formats
/// as `Py(<pointer>)` in pyo3 0.30; `PhantomData<T>` prints its type name.
const OPAQUE_TYPES: &[&str] = &["PhantomData", "Py"];

/// Scalar and standard leaf types.
const LEAF_TYPES: &[&str] = &[
    "AtomicBool",
    "AtomicU64",
    "AtomicUsize",
    "ThreadId",
    "bool",
    "char",
    "f32",
    "f64",
    "i8",
    "i16",
    "i32",
    "i64",
    "i128",
    "isize",
    "str",
    "u8",
    "u16",
    "u32",
    "u64",
    "u128",
    "usize",
];

/// Standard containers whose `Debug` formats only their contents.
const CONTAINER_TYPES: &[&str] = &[
    "Arc", "BTreeMap", "BTreeSet", "Box", "Cell", "Mutex", "Option", "Rc", "RefCell", "RwLock",
    "String", "Vec",
];

// ---------------------------------------------------------------------------------------------
// Run time
// ---------------------------------------------------------------------------------------------

fn python_was_never_initialized() -> bool {
    // `try_attach` never initializes the interpreter; it returns `None` when it is uninitialized.
    Python::try_attach(|_| ()).is_none()
}

#[test]
fn claimed_types_implement_debug() {
    use std::fmt::Debug;

    fn assert_debug<T: Debug + ?Sized>() {}

    assert_debug::<BMesh>();
    assert_debug::<BmGeom>();
    assert_debug::<BMeshScope<'static>>();
    assert_debug::<BlenderOperatorExecutor<'static, 'static>>();
    assert_debug::<SessionAccess<'static, 'static>>();
    assert_debug::<NodeItemCollection>();
    assert_debug::<NodeItemKey>();
    assert_debug::<EvaluatedMesh>();
    assert_debug::<TempOverride>();
}

#[test]
fn bm_geom_formats_without_initializing_python() {
    assert!(
        python_was_never_initialized(),
        "this test binary must never initialize Python"
    );

    let geometry = BmGeom::default();
    let formatted = format!("{geometry:?}");
    assert_eq!(
        formatted,
        "BmGeom { owner_id: 0, generation: 0, verts: 0, edges: 0, faces: 0, .. }"
    );
    assert_eq!(
        format!("{geometry:?}"),
        formatted,
        "formatting must not change state"
    );

    assert!(
        python_was_never_initialized(),
        "formatting must not initialize Python"
    );
}

// ---------------------------------------------------------------------------------------------
// Source model
// ---------------------------------------------------------------------------------------------

struct Definition {
    derives_debug: bool,
    /// `(field name, type)`; tuple and enum-variant fields have no name.
    fields: Vec<(Option<String>, Type)>,
}

/// Non-test type definitions and hand-written `Debug::fmt` bodies, keyed by type name.
#[derive(Default)]
struct Sources {
    definitions: BTreeMap<String, Vec<Definition>>,
    manual: BTreeMap<String, Vec<ImplItemFn>>,
}

fn is_test_only(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        let mut test = false;
        if attribute.path().is_ident("cfg") {
            let _ = attribute.parse_nested_meta(|meta| {
                test |= meta.path.is_ident("test");
                Ok(())
            });
        }
        test
    })
}

fn derives_debug(attributes: &[Attribute]) -> bool {
    attributes.iter().any(|attribute| {
        let mut debug = false;
        if attribute.path().is_ident("derive") {
            let _ = attribute.parse_nested_meta(|meta| {
                debug |= meta
                    .path
                    .segments
                    .last()
                    .is_some_and(|segment| segment.ident == "Debug");
                Ok(())
            });
        }
        debug
    })
}

fn fields_of(fields: &syn::Fields) -> impl Iterator<Item = (Option<String>, Type)> + '_ {
    fields.iter().map(|field| {
        (
            field.ident.as_ref().map(ToString::to_string),
            field.ty.clone(),
        )
    })
}

fn strip_type_references(mut ty: &Type) -> &Type {
    loop {
        ty = match ty {
            Type::Reference(inner) => &inner.elem,
            Type::Paren(inner) => &inner.elem,
            Type::Group(inner) => &inner.elem,
            _ => return ty,
        };
    }
}

fn last_type_segment(ty: &Type) -> Option<&syn::PathSegment> {
    match ty {
        Type::Path(path) if path.qself.is_none() => path.path.segments.last(),
        _ => None,
    }
}

impl<'ast> Visit<'ast> for Sources {
    fn visit_item_mod(&mut self, node: &'ast ItemMod) {
        if !is_test_only(&node.attrs) {
            visit::visit_item_mod(self, node);
        }
    }

    fn visit_item_struct(&mut self, node: &'ast ItemStruct) {
        self.definitions
            .entry(node.ident.to_string())
            .or_default()
            .push(Definition {
                derives_debug: derives_debug(&node.attrs),
                fields: fields_of(&node.fields).collect(),
            });
        visit::visit_item_struct(self, node);
    }

    fn visit_item_enum(&mut self, node: &'ast ItemEnum) {
        self.definitions
            .entry(node.ident.to_string())
            .or_default()
            .push(Definition {
                derives_debug: derives_debug(&node.attrs),
                fields: node
                    .variants
                    .iter()
                    .flat_map(|variant| fields_of(&variant.fields))
                    .map(|(_, ty)| (None, ty))
                    .collect(),
            });
        visit::visit_item_enum(self, node);
    }

    fn visit_item_impl(&mut self, node: &'ast ItemImpl) {
        let implements_debug = node.trait_.as_ref().is_some_and(|(path, _)| {
            path.segments
                .last()
                .is_some_and(|segment| segment.ident == "Debug")
        });
        if implements_debug && let Some(segment) = last_type_segment(&node.self_ty) {
            for item in &node.items {
                if let ImplItem::Fn(function) = item
                    && function.sig.ident == "fmt"
                {
                    self.manual
                        .entry(segment.ident.to_string())
                        .or_default()
                        .push(function.clone());
                }
            }
        }
        visit::visit_item_impl(self, node);
    }
}

fn parse_sources(files: &[String]) -> Sources {
    let mut sources = Sources::default();
    for text in files {
        let syntax = syn::parse_file(text).expect("source fixture must parse");
        sources.visit_file(&syntax);
    }
    sources
}

fn crate_sources() -> Vec<String> {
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

    let mut paths = Vec::new();
    visit_dir(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut paths,
    );
    paths
        .iter()
        .map(|path| {
            fs::read_to_string(path)
                .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()))
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Checker
// ---------------------------------------------------------------------------------------------

/// Calls, macros and formatted values in one hand-written `fmt` body.
#[derive(Default)]
struct FmtBody<'ast> {
    disallowed: Vec<String>,
    formatted: Vec<&'ast Expr>,
    /// Every [`STATE_METHODS`] call, wherever it appears in the body.
    state_queries: Vec<&'ast syn::ExprMethodCall>,
}

impl<'ast> Visit<'ast> for FmtBody<'ast> {
    fn visit_expr_method_call(&mut self, node: &'ast syn::ExprMethodCall) {
        let method = node.method.to_string();
        if method == "field"
            && let Some(value) = node.args.last()
        {
            self.formatted.push(value);
        }
        if STATE_METHODS.contains(&method.as_str()) {
            self.state_queries.push(node);
        } else if !FORMATTER_METHODS.contains(&method.as_str()) {
            self.disallowed.push(format!("calls method `{method}`"));
        }
        visit::visit_expr_method_call(self, node);
    }

    fn visit_expr_call(&mut self, node: &'ast syn::ExprCall) {
        self.disallowed.push("calls a function".to_owned());
        visit::visit_expr_call(self, node);
    }

    fn visit_expr_closure(&mut self, node: &'ast syn::ExprClosure) {
        self.disallowed.push("defines a closure".to_owned());
        visit::visit_expr_closure(self, node);
    }

    fn visit_expr_unsafe(&mut self, node: &'ast syn::ExprUnsafe) {
        self.disallowed.push("uses an unsafe block".to_owned());
        visit::visit_expr_unsafe(self, node);
    }

    fn visit_macro(&mut self, node: &'ast syn::Macro) {
        let name = node
            .path
            .segments
            .last()
            .map_or_else(String::new, |segment| segment.ident.to_string());
        self.disallowed.push(format!("invokes macro `{name}!`"));
        visit::visit_macro(self, node);
    }
}

fn strip(mut expression: &Expr) -> &Expr {
    loop {
        expression = match expression {
            Expr::Paren(inner) => &inner.expr,
            Expr::Reference(inner) => &inner.expr,
            Expr::Group(inner) => &inner.expr,
            _ => return expression,
        };
    }
}

/// The field name of `self.<field>`.
fn self_field(expression: &Expr) -> Option<String> {
    let Expr::Field(field) = strip(expression) else {
        return None;
    };
    let Expr::Path(base) = strip(&field.base) else {
        return None;
    };
    match (&field.member, base.path.is_ident("self")) {
        (syn::Member::Named(name), true) => Some(name.to_string()),
        _ => None,
    }
}

struct Checker<'sources> {
    sources: &'sources Sources,
    checked: BTreeSet<String>,
    problems: Vec<String>,
}

impl<'sources> Checker<'sources> {
    fn field_type(&self, owner: &str, field: &str) -> Option<&'sources Type> {
        let sources: &'sources Sources = self.sources;
        sources
            .definitions
            .get(owner)?
            .iter()
            .flat_map(|definition| &definition.fields)
            .find(|(name, _)| name.as_deref() == Some(field))
            .map(|(_, ty)| ty)
    }

    fn check_named(&mut self, name: &str, via: &str) {
        if !self.checked.insert(name.to_owned()) {
            return;
        }
        let sources: &'sources Sources = self.sources;
        let manual = sources.manual.get(name);
        for function in manual.into_iter().flatten() {
            self.check_manual(name, function);
        }
        let definitions = sources.definitions.get(name);
        if manual.is_none()
            && definitions.is_none_or(|definitions| {
                definitions
                    .iter()
                    .any(|definition| !definition.derives_debug)
            })
        {
            self.problems.push(format!(
                "`{name}` (reached from {via}) has no derived or hand-written Debug \
                 implementation in src",
            ));
            return;
        }
        let derived = definitions
            .into_iter()
            .flatten()
            .filter(|definition| definition.derives_debug)
            .flat_map(|definition| definition.fields.iter().map(|(_, ty)| ty))
            .collect::<Vec<_>>();
        for ty in derived {
            self.check_type(name, ty);
        }
    }

    fn check_manual(&mut self, owner: &str, function: &'sources ImplItemFn) {
        let mut body = FmtBody::default();
        body.visit_block(&function.block);
        for problem in body.disallowed {
            self.problems
                .push(format!("hand-written `Debug` for `{owner}` {problem}"));
        }
        for call in body.state_queries {
            let receiver = self_field(&call.receiver)
                .and_then(|field| self.field_type(owner, &field))
                .map(strip_type_references)
                .and_then(last_type_segment);
            if !call.args.is_empty()
                || !receiver.is_some_and(|segment| {
                    STATE_RECEIVER_TYPES.contains(&segment.ident.to_string().as_str())
                })
            {
                self.problems.push(format!(
                    "hand-written `Debug` for `{owner}` calls `{}` on a receiver other than a \
                     `self` field declared as one of {STATE_RECEIVER_TYPES:?}",
                    call.method,
                ));
            }
        }
        for value in body.formatted {
            if matches!(strip(value), Expr::Lit(_)) {
                continue;
            }
            if let Some(field) = self_field(value) {
                match self.field_type(owner, &field) {
                    Some(ty) => self.check_type(owner, ty),
                    None => self.problems.push(format!(
                        "hand-written `Debug` for `{owner}` formats unknown field `{field}`",
                    )),
                }
                continue;
            }
            // State-query receivers are checked above, wherever the query appears.
            if let Expr::MethodCall(call) = strip(value)
                && STATE_METHODS.contains(&call.method.to_string().as_str())
            {
                continue;
            }
            self.problems.push(format!(
                "hand-written `Debug` for `{owner}` formats a value other than a literal, a \
                 field, or a state query",
            ));
        }
    }

    fn check_type(&mut self, owner: &str, ty: &Type) {
        match ty {
            Type::Reference(inner) => self.check_type(owner, &inner.elem),
            Type::Paren(inner) => self.check_type(owner, &inner.elem),
            Type::Group(inner) => self.check_type(owner, &inner.elem),
            Type::Array(inner) => self.check_type(owner, &inner.elem),
            Type::Slice(inner) => self.check_type(owner, &inner.elem),
            Type::Tuple(tuple) => {
                for element in &tuple.elems {
                    self.check_type(owner, element);
                }
            }
            _ => {
                let Some(segment) = last_type_segment(ty) else {
                    self.problems.push(format!(
                        "`{owner}` has a field type form this check cannot classify",
                    ));
                    return;
                };
                let name = segment.ident.to_string();
                if OPAQUE_TYPES.contains(&name.as_str()) || LEAF_TYPES.contains(&name.as_str()) {
                    return;
                }
                if CONTAINER_TYPES.contains(&name.as_str()) {
                    if let syn::PathArguments::AngleBracketed(arguments) = &segment.arguments {
                        for argument in &arguments.args {
                            if let syn::GenericArgument::Type(inner) = argument {
                                self.check_type(owner, inner);
                            }
                        }
                    }
                    return;
                }
                if self.sources.definitions.contains_key(&name)
                    || self.sources.manual.contains_key(&name)
                {
                    self.check_named(&name, owner);
                    return;
                }
                self.problems.push(format!(
                    "`{owner}` formats `{name}`, which is not known to format without Python",
                ));
            }
        }
    }
}

/// Problems with the `Debug` implementations reachable from `roots`, and the types checked.
fn debug_problems(files: &[String], roots: &[&str]) -> (Vec<String>, BTreeSet<String>) {
    let sources = parse_sources(files);
    let mut checker = Checker {
        sources: &sources,
        checked: BTreeSet::new(),
        problems: Vec::new(),
    };
    for root in roots {
        checker.check_named(root, "the changelog claim");
    }
    (checker.problems, checker.checked)
}

#[test]
fn claimed_debug_implementations_format_only_plain_rust_state() {
    let (problems, checked) = debug_problems(&crate_sources(), CLAIMED_TYPES);
    assert!(
        problems.is_empty(),
        "Debug implementations may reach Python or cleanup:\n{}",
        problems.join("\n")
    );
    for name in CLAIMED_TYPES {
        assert!(checked.contains(*name), "`{name}` was not checked");
    }
    // The walk must reach the session state behind `SessionAccess` and the node identities
    // behind the item handles, not stop at the nine roots.
    for name in ["BlenderSession", "ProcessRuntime", "CollectionIdentity"] {
        assert!(checked.contains(name), "`{name}` was not reached");
    }
}

#[test]
fn debug_checker_accepts_plain_state_formatting() {
    let accepted = r#"
        pub struct Handle {
            obj: Option<Py<PyAny>>,
            items: Vec<Py<PyAny>>,
            id: u64,
            state: State,
        }
        #[derive(Debug)]
        struct State {
            epoch: u64,
            owner: ThreadId,
            cell: Arc<Mutex<Option<(u64, String)>>>,
            kind: Kind,
        }
        #[derive(Clone, Copy, Debug)]
        enum Kind {
            Ready { epoch: u64 },
            Closed,
        }
        impl std::fmt::Debug for Handle {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct("Handle")
                    .field("id", &self.id)
                    .field("closed", &self.obj.is_none())
                    .field("items", &self.items.len())
                    .field("state", &self.state)
                    .finish_non_exhaustive()
            }
        }
        #[derive(Debug)]
        pub struct Scope<'handle> {
            handle: &'handle mut Handle,
            raw: Py<PyAny>,
            _marker: PhantomData<Rc<()>>,
        }
    "#;
    let (problems, _) = debug_problems(&[accepted.to_owned()], &["Handle", "Scope"]);
    assert_eq!(problems, Vec::<String>::new());
}

#[test]
fn debug_checker_rejects_python_access_cleanup_and_unknown_types() {
    let handle = "pub struct Handle { obj: Py<PyAny>, list: Bound<'static, PyList>, boxed: \
                  Box<Bound<'static, PyList>>, items: Vec<u64> }";
    let manual = |body: &str| {
        format!(
            "{handle}\nimpl fmt::Debug for Handle {{ fn fmt(&self, f: &mut fmt::Formatter<'_>) \
             -> fmt::Result {{ {body} }} }}"
        )
    };
    for (source, expected) in [
        (
            manual(
                "Python::attach(|py| f.debug_struct(\"Handle\").field(\"repr\", \
                 &self.obj.bind(py).repr()).finish())",
            ),
            "calls method `repr`",
        ),
        (
            manual("f.debug_struct(\"Handle\").field(\"closed\", &self.close()).finish()"),
            "calls method `close`",
        ),
        (
            manual("write!(f, \"{:?}\", self.obj)"),
            "invokes macro `write!`",
        ),
        (
            manual("f.debug_struct(\"Handle\").field(\"items\", &self.list.len()).finish()"),
            "calls `len` on a receiver other than a `self` field",
        ),
        (
            manual("let _ = self.obj.is_some(); f.debug_struct(\"Handle\").finish()"),
            "calls `is_some` on a receiver other than a `self` field",
        ),
        (
            manual(
                "f.debug_struct(\"Handle\").field(\"closed\", &(self.list.is_none() && \
                 self.items.is_empty())).finish()",
            ),
            "calls `is_none` on a receiver other than a `self` field",
        ),
        (
            manual("f.debug_struct(\"Handle\").field(\"n\", &self.boxed.len()).finish()"),
            "calls `len` on a receiver other than a `self` field",
        ),
        (
            manual(
                "let items = &self.items; f.debug_struct(\"Handle\").field(\"n\", \
                 &items.len()).finish()",
            ),
            "calls `len` on a receiver other than a `self` field",
        ),
        (
            manual("f.debug_struct(\"Handle\").field(\"list\", &self.list).finish()"),
            "formats `Bound`, which is not known to format without Python",
        ),
        (
            "#[derive(Debug)] pub struct Handle { obj: Bound<'static, PyAny> }".to_owned(),
            "formats `Bound`, which is not known to format without Python",
        ),
        (
            "#[derive(Debug)] pub struct Handle { inner: Inner }\nstruct Inner { id: u64 }"
                .to_owned(),
            "`Inner` (reached from Handle) has no derived or hand-written Debug",
        ),
        (
            "#[cfg(test)]\nmod tests { #[derive(Debug)] pub struct Handle { id: u64 } }".to_owned(),
            "`Handle` (reached from the changelog claim) has no derived or hand-written Debug",
        ),
    ] {
        let (problems, _) = debug_problems(slice::from_ref(&source), &["Handle"]);
        assert!(
            problems.iter().any(|problem| problem.contains(expected)),
            "fixture must be rejected with {expected:?}:\n{source}\ngot: {problems:#?}"
        );
    }
}
