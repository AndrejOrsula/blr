//! Collection-management ergonomics for the generated [`Collection`] newtype.
//!
//! Collections organize a Blender scene: named groups of objects, nested into a tree, each
//! toggleable per view layer. [`CollectionExt`] adds creation, object/child linking, scene
//! linking, and per-view-layer exclusion; [`crate::ObjectExt::new_collection_instance`]
//! instances a whole collection as one object.
//!
//! [`CollectionExt::new`] creates an *unlinked* datablock (like `bpy.data.collections.new`):
//! call [`link_to_scene`](CollectionExt::link_to_scene) to place it at the scene root, or
//! `parent.link_child(&it)` to nest it, before it becomes visible.
//!
//! # Example
//!
//! ```no_run
//! use blr::prelude::*;
//! use blr::{Collection, Object};
//!
//! fn main() -> blr::BlResult<()> {
//!     let session = BlenderSession::initialize()?;
//!     let _blend = BlendProject::empty(&session)?;
//!     session
//!         .with_python(|access| {
//!             let props = Collection::new(access, "Props")?;
//!             props.link_to_scene(access)?;
//!             let cube = Object::new_mesh_primitive_cube(
//!                 access,
//!                 1.0,
//!                 PrimitiveUvs::Generate,
//!                 [0.0; 3],
//!                 [0.0; 3],
//!                 [1.0; 3],
//!             )?;
//!             props.link_object(access, &cube)?;
//!             let _instance = Object::new_collection_instance(access, &props, [3.0, 0.0, 0.0])?;
//!             Ok(())
//!         })?;
//!     Ok(())
//! }
//! ```
use blr_sys::bpy::types::{Collection, IDMethods, LayerCollection, Object, ViewLayer};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, Python};
use pyo3::types::PyAnyMethods;

use crate::bpy::context;
use crate::error::BlError;
use crate::result::Result;
use crate::runtime;
use crate::runtime::SessionAccess;
use crate::types::objects::{mesh_geometry, object};
use crate::utils::transaction::DispatchOutcome;
use crate::utils::{python_helpers, transaction};
use std::{result, vec};

/// Tests membership by Blender RNA identity. Python wrappers are recreated during collection
/// iteration, and names are not unique enough to prove that the requested ID is present.
#[cfg(test)]
fn contains_rna_identity(collection: &Bound<'_, PyAny>, requested_pointer: usize) -> Result<bool> {
    for candidate in collection.try_iter()? {
        let candidate = candidate?;
        if python_helpers::rna_pointer(&candidate)? == requested_pointer {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Tests an ID collection by both RNA pointer and session UID. The pointer catches a wrapper for
/// the same live ID; the UID prevents a stale wrapper whose address was reused in the current
/// document from being mistaken for the requested object.
fn contains_rna_identity_and_uid(
    collection: &Bound<'_, PyAny>,
    requested_pointer: usize,
    requested_uid: i64,
) -> Result<bool> {
    let py = collection.py();
    for candidate in collection.try_iter()? {
        let candidate = candidate?;
        if python_helpers::rna_pointer(&candidate)? == requested_pointer
            && candidate
                .getattr(intern!(py, "session_uid"))?
                .extract::<i64>()?
                == requested_uid
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn membership_error(kind: &str, action: &str) -> BlError {
    BlError::ValueError(format!(
        "cannot {action} {kind}: it is not a member of this collection"
    ))
}

fn duplicate_membership_error(kind: &str) -> BlError {
    BlError::ValueError(format!(
        "cannot link {kind}: it is already a member of this collection"
    ))
}

fn dispatch_and_invalidate<T, E>(
    dispatch: impl FnOnce() -> result::Result<T, E>,
) -> DispatchOutcome<T>
where
    BlError: From<E>,
{
    mesh_geometry::fenced_outcome(dispatch)
}

/// Collects **every** `LayerCollection` node whose `.collection` is `target` into `out` using
/// explicit depth-first state. Read-only: it does not mutate the tree, so the collection is a
/// clean pass before any `.exclude` write.
///
/// A single collection can be linked at several positions in the view-layer tree (a collection may
/// be a child of more than one parent), and each position is a distinct `LayerCollection` with its
/// own `.exclude`. Stopping at the first match — as this once did — would leave the collection
/// still included through the other branches, so the whole tree is walked.
fn collect_layer_nodes(
    py: Python<'_>,
    node: &LayerCollection,
    target: &Collection,
    out: &mut Vec<LayerCollection>,
) -> Result<()> {
    use blr_sys::bpy::types::LayerCollectionMethods;

    struct Frame {
        // Keep each ancestor alive while its descendants are visited.
        _node: LayerCollection,
        children: vec::IntoIter<LayerCollection>,
    }

    fn enter_node(
        py: Python<'_>,
        node: LayerCollection,
        target: &Collection,
        out: &mut Vec<LayerCollection>,
        stack: &mut Vec<Frame>,
    ) -> Result<()> {
        if node.collection(py)?.bind(py).eq(target.bind(py))? {
            out.push(node.clone_ref(py));
        }
        // `iter` eagerly extracts every child. Keep that error boundary before descending.
        let children = node.children(py)?.iter(py)?.into_iter();
        stack.push(Frame {
            _node: node,
            children,
        });
        Ok(())
    }

    let mut stack = Vec::new();
    enter_node(py, node.clone_ref(py), target, out, &mut stack)?;
    loop {
        let child = stack.last_mut().and_then(|frame| frame.children.next());
        match child {
            Some(child) => enter_node(py, child, target, out, &mut stack)?,
            None if stack.pop().is_some() => {}
            None => break,
        }
    }
    Ok(())
}

/// Ergonomic collection management for the generated [`Collection`] newtype.
pub trait CollectionExt: Sized {
    /// Creates a new, empty collection named `name` (`bpy.data.collections.new`). The
    /// collection is NOT yet linked into any scene — call [`link_to_scene`](Self::link_to_scene)
    /// or `parent.link_child(&it)` to make it visible.
    ///
    /// # Errors
    ///
    /// Propagates the Python exception if `bpy.data.collections.new` raises or returns a value that
    /// is not a `Collection`.
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self>;

    /// Returns the collection named `name`, or `None` if there is none such
    /// (`bpy.data.collections.get`).
    ///
    /// # Errors
    ///
    /// Propagates the Python exception if the `bpy.data.collections` lookup raises or the found
    /// datablock is not a `Collection`.
    fn try_from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Self>>;
    /// Links `obj` into this collection (`self.objects.link(obj)`) and synchronizes the active
    /// view layer after the link so current-view-layer membership reads observe it immediately.
    /// A post-link synchronization failure is reported as [`BlError::PartialMutation`]. Direct
    /// raw Python collection mutation remains an escape tier and does not trigger this sync.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `obj` is already a member, and propagates Python
    /// exceptions from the identity preflight. Once the link is dispatched, a link error, an absent
    /// object on readback or a view-layer sync failure is reported as [`BlError::PartialMutation`].
    fn link_object(&self, access: SessionAccess<'_, '_>, obj: &Object) -> Result<()>;
    /// Unlinks `obj` from this collection (`self.objects.unlink(obj)`).
    ///
    /// Membership is proved by RNA identity before dispatch, so a wrong-collection/no-op request
    /// does not invalidate state. After dispatch, the exact membership postcondition is checked;
    /// an error or failed readback is reported as [`BlError::PartialMutation`]. The affected
    /// receiver-mode snapshots and every evaluated-mesh reservation are invalidated because a
    /// dependency-graph resync does not promise evaluated-pointer stability. Direct raw Python
    /// collection mutation remains an escape tier and is not observed automatically.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `obj` is not a member, and propagates errors from reading
    /// the document epoch or the identity preflight; none of these invalidate state. Once the
    /// unlink is dispatched, an unlink error or an object still present on readback is reported as
    /// [`BlError::PartialMutation`].
    fn unlink_object(&self, access: SessionAccess<'_, '_>, obj: &Object) -> Result<()>;
    /// Nests `child` under this collection (`self.children.link(child)`).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `child` is already nested here, and propagates Python
    /// exceptions from the identity preflight. Once the link is dispatched, a link error or an
    /// absent child on readback is reported as [`BlError::PartialMutation`].
    fn link_child(&self, access: SessionAccess<'_, '_>, child: &Collection) -> Result<()>;
    /// Un-nests `child` from this collection (`self.children.unlink(child)`).
    ///
    /// Membership is proved before dispatch and the exact postcondition is checked afterwards;
    /// an error or failed readback is reported as [`BlError::PartialMutation`]. Any object below
    /// `child` may leave the active view layer, so all deferred mode snapshots and evaluated-mesh
    /// reservations are invalidated after dispatch.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if `child` is not nested here, and propagates Python
    /// exceptions from the identity preflight. Once the unlink is dispatched, an unlink error or a
    /// child still present on readback is reported as [`BlError::PartialMutation`].
    fn unlink_child(&self, access: SessionAccess<'_, '_>, child: &Collection) -> Result<()>;
    /// Links this collection into the active scene's master collection so it is visible. The
    /// graph mutation poisons outstanding evaluated-mesh reservations after dispatch.
    ///
    /// # Errors
    ///
    /// Propagates the Python exception if the active scene's master collection cannot be read, and
    /// returns [`BlError::ValueError`] if this collection is already linked there. Once the link is
    /// dispatched, a link error or an absent collection on readback is reported as
    /// [`BlError::PartialMutation`].
    fn link_to_scene(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Sets whether this collection is excluded from `view_layer`, on **every** node where it
    /// appears in that view layer's tree — a collection linked under several parents has one
    /// independent exclusion per position, and all are set. Errors with [`BlError::ValueError`] if
    /// the collection is not in that view layer's tree at all (link it into the scene first).
    /// After each setter attempt, deferred mode snapshots are discarded because excluding a
    /// collection can remove saved objects from the active view layer. Evaluated-mesh reservations
    /// are also invalidated because the view-layer resync does not promise evaluated-pointer
    /// stability.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::ValueError`] if the collection is not in the view layer's tree, and
    /// propagates Python exceptions raised while walking that tree. A failed `exclude` assignment
    /// is reported as [`BlError::PartialMutation`] with the number of nodes already updated.
    fn set_excluded(
        &self,
        access: SessionAccess<'_, '_>,
        view_layer: &ViewLayer,
        excluded: bool,
    ) -> Result<()>;
}

impl CollectionExt for Collection {
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self> {
        let py = access.checked_python()?;
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "collections"))?
            .call_method1(intern!(py, "new"), (name,))?
            .extract()?)
    }

    fn try_from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Self>> {
        let py = access.checked_python()?;
        let collections = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "collections"))?;
        python_helpers::get_optional(&collections, py, name)
    }

    fn link_object(&self, access: SessionAccess<'_, '_>, obj: &Object) -> Result<()> {
        use blr_sys::bpy::types::ViewLayerMethods;

        let py = access.checked_python()?;
        let objects = self.bind(py).getattr(intern!(py, "objects"))?;
        let requested_pointer = python_helpers::rna_pointer(obj.bind(py).as_any())?;
        let requested_uid = obj.session_uid(py)?;
        if contains_rna_identity_and_uid(&objects, requested_pointer, requested_uid)? {
            return Err(duplicate_membership_error("object"));
        }

        // Collection links are dependency-graph mutations. Blender does not promise evaluated
        // object pointer stability across the resync, so the reservation cache is poisoned at the
        // attempted-link boundary, including when Blender reports an error after mutating.

        transaction::run("collection.objects.link", |runner| {
            let link_result = runner.irreversible_dispatch(|| {
                dispatch_and_invalidate(|| {
                    objects.call_method1(intern!(py, "link"), (obj.bind(py),))
                })
            });
            link_result?;
            if !contains_rna_identity_and_uid(&objects, requested_pointer, requested_uid)? {
                return Err(BlError::ValueError(
                    "collection.objects.link reported success but the object is absent".to_owned(),
                ));
            }

            // Blender may leave `view_layer.objects` stale after a direct collection link until
            // this explicit sync. Only the active layer is relevant to the safe context/mode
            // APIs, and a background context may legitimately have no layer to update.
            if let Some(view_layer) = context::view_layer(py)? {
                runner
                    .irreversible_dispatch(|| dispatch_and_invalidate(|| view_layer.update(py)))?;
            }
            Ok(())
        })
    }

    fn unlink_object(&self, access: SessionAccess<'_, '_>, obj: &Object) -> Result<()> {
        let py = access.checked_python()?;
        let objects = self.bind(py).getattr(intern!(py, "objects"))?;
        let requested_pointer = python_helpers::rna_pointer(obj.bind(py).as_any())?;
        let document_epoch = runtime::current_document_epoch()?;
        let session_uid = obj.session_uid(py)?;
        // Prove membership before invalidating any deferred state. A wrong collection or a
        // no-op request must leave unrelated snapshots and reservations untouched.
        if !contains_rna_identity_and_uid(&objects, requested_pointer, session_uid)? {
            return Err(membership_error("object", "unlink"));
        }

        // `unlink` is irreversible from this API's perspective: Blender can remove the object
        // before reporting a Python error. The exact postcondition keeps a successful return
        // truthful and turns a readback failure into structural PartialMutation.
        transaction::run("collection.objects.unlink", |runner| {
            let unlink_result = runner.irreversible_dispatch(|| {
                dispatch_and_invalidate(|| {
                    objects.call_method1(intern!(py, "unlink"), (obj.bind(py),))
                })
                .map_attempted(|result| {
                    python_helpers::finish_with_cleanup(
                        result.map(|_| ()),
                        object::invalidate_mode_context_identity(document_epoch, session_uid),
                    )
                })
            });
            // If dispatch was attempted, use the captured identity; do not query a possibly
            // invalidated wrapper while consuming stale mode state. The dispatch also invalidates
            // evaluated reservations because descendant pointers may change.
            unlink_result?;
            if contains_rna_identity_and_uid(&objects, requested_pointer, session_uid)? {
                return Err(BlError::ValueError(
                    "collection.objects.unlink reported success but the object remains".to_owned(),
                ));
            }
            Ok(())
        })
    }

    fn link_child(&self, access: SessionAccess<'_, '_>, child: &Collection) -> Result<()> {
        let py = access.checked_python()?;
        let children = self.bind(py).getattr(intern!(py, "children"))?;
        let requested_pointer = python_helpers::rna_pointer(child.bind(py).as_any())?;
        let requested_uid = child.session_uid(py)?;
        if contains_rna_identity_and_uid(&children, requested_pointer, requested_uid)? {
            return Err(duplicate_membership_error("child collection"));
        }

        transaction::run("collection.children.link", |runner| {
            let link_result = runner.irreversible_dispatch(|| {
                dispatch_and_invalidate(|| {
                    children.call_method1(intern!(py, "link"), (child.bind(py),))
                })
            });
            link_result?;
            if !contains_rna_identity_and_uid(&children, requested_pointer, requested_uid)? {
                return Err(BlError::ValueError(
                    "collection.children.link reported success but the child is absent".to_owned(),
                ));
            }
            Ok(())
        })
    }

    fn unlink_child(&self, access: SessionAccess<'_, '_>, child: &Collection) -> Result<()> {
        let py = access.checked_python()?;
        let children = self.bind(py).getattr(intern!(py, "children"))?;
        let requested_pointer = python_helpers::rna_pointer(child.bind(py).as_any())?;
        let requested_uid = child.session_uid(py)?;
        // The preflight is intentionally before every cache mutation. A wrong parent collection
        // must be an ordinary no-op error.
        if !contains_rna_identity_and_uid(&children, requested_pointer, requested_uid)? {
            return Err(membership_error("child collection", "unlink"));
        }

        transaction::run("collection.children.unlink", |runner| {
            let unlink_result = runner.irreversible_dispatch(|| {
                dispatch_and_invalidate(|| {
                    children.call_method1(intern!(py, "unlink"), (child.bind(py),))
                })
                .map_attempted(|result| {
                    python_helpers::finish_with_cleanup(
                        result.map(|_| ()),
                        object::clear_mode_contexts_only(),
                    )
                })
            });
            unlink_result?;
            if contains_rna_identity_and_uid(&children, requested_pointer, requested_uid)? {
                return Err(BlError::ValueError(
                    "collection.children.unlink reported success but the child remains".to_owned(),
                ));
            }
            Ok(())
        })
    }

    fn link_to_scene(&self, access: SessionAccess<'_, '_>) -> Result<()> {
        let py = access.checked_python()?;
        let children =
            python_helpers::scene_master_collection(py)?.getattr(intern!(py, "children"))?;
        let requested_pointer = python_helpers::rna_pointer(self.bind(py).as_any())?;
        let requested_uid = self.session_uid(py)?;
        if contains_rna_identity_and_uid(&children, requested_pointer, requested_uid)? {
            return Err(duplicate_membership_error("collection"));
        }

        transaction::run("collection.scene.link", |runner| {
            let link_result = runner.irreversible_dispatch(|| {
                dispatch_and_invalidate(|| {
                    children.call_method1(intern!(py, "link"), (self.bind(py),))
                })
            });
            link_result?;
            if !contains_rna_identity_and_uid(&children, requested_pointer, requested_uid)? {
                return Err(BlError::ValueError(
                    "scene collection link reported success but the collection is absent"
                        .to_owned(),
                ));
            }
            Ok(())
        })
    }

    fn set_excluded(
        &self,
        access: SessionAccess<'_, '_>,
        view_layer: &ViewLayer,
        excluded: bool,
    ) -> Result<()> {
        use blr_sys::bpy::types::ViewLayerMethods;

        let py = access.checked_python()?;
        let root = view_layer.layer_collection(py)?;
        // Two-phase: collect every matching node read-only first, then write. Writing `.exclude`
        // triggers a Blender view-layer resync, so mutating mid-traversal could invalidate the
        // `.children` iterator; a clean collect pass avoids that.
        let mut nodes = Vec::new();
        collect_layer_nodes(py, &root, self, &mut nodes)?;
        if nodes.is_empty() {
            let name: String = view_layer
                .bind(py)
                .getattr(intern!(py, "name"))?
                .extract()?;
            return Err(BlError::ValueError(format!(
                "collection not found in view layer {name:?} (link it into the scene first)"
            )));
        }
        // Setting `.exclude` triggers a view-layer/dependency-graph resync. Treat every setter
        // attempt as an irreversible boundary: Blender may have changed the graph before
        // reporting an exception, so invalidate before the next read or write and preserve the
        // completed-node count structurally.
        transaction::run("collection.set_excluded", |runner| {
            for node in &nodes {
                let setter_result = runner.irreversible_dispatch(|| {
                    let result = dispatch_and_invalidate(|| {
                        node.bind(py).setattr(intern!(py, "exclude"), excluded)
                    });
                    result.map_attempted(|result| {
                        python_helpers::finish_with_cleanup(
                            result,
                            object::clear_mode_contexts_only(),
                        )
                    })
                });
                setter_result?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Collection, LayerCollection, collect_layer_nodes, contains_rna_identity,
        contains_rna_identity_and_uid,
    };
    use crate::error::BlError;
    use crate::result;
    use crate::utils::test_child;
    use pyo3::exceptions::{PyAssertionError, PyKeyError, PyRuntimeError};
    use pyo3::prelude::{Bound, PyResult, Python};
    use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods};
    use std::env;
    use std::ffi::CString;

    fn fake_layer_collections(py: Python<'_>) -> PyResult<Bound<'_, PyDict>> {
        let globals = PyDict::new(py);
        py.run(
            CString::new(
                r"import sys, types
bpy = types.ModuleType('bpy')
bpy.__path__ = []
bpy_types = types.ModuleType('bpy.types')
visits = []
write_log = []
class FakeCollection: pass
class FakeLayerCollection:
    def __init__(self, name, collection, children=()):
        self.name, self._collection, self.children = name, collection, list(children)
        self.write_count = 0
        self._exclude = False
    @property
    def collection(self):
        visits.append(self.name)
        if self.name == 'descendant': raise RuntimeError('descendant reached')
        return self._collection
    @property
    def exclude(self): return self._exclude
    @exclude.setter
    def exclude(self, value):
        self.write_count += 1
        write_log.append(self.name)
        self._exclude = value
bpy_types.Collection = FakeCollection
bpy_types.LayerCollection = FakeLayerCollection
bpy.types = bpy_types
sys.modules['bpy'] = bpy
sys.modules['bpy.types'] = bpy_types
target = FakeCollection()
ordered = FakeLayerCollection('root', FakeCollection(), [
    FakeLayerCollection('left', target, [FakeLayerCollection('left-child', target)]),
    FakeLayerCollection('right', target),
])
deep = FakeLayerCollection('0', target)
for index in range(1, 10000):
    collection = target if index % 2500 == 0 else FakeCollection()
    deep = FakeLayerCollection(str(index), collection, [deep])
bad_tree = FakeLayerCollection('bad-root', target, [
    FakeLayerCollection('descendant', FakeCollection()), object(),
])
",
            )
            .expect("fake layer collection source has no interior NUL")
            .as_c_str(),
            Some(&globals),
            None,
        )?;
        Ok(globals)
    }

    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "three fake trees drive ordered, deep and eager-walk checks in one child process"
    )]
    fn layer_collection_walk_is_iterative_ordered_and_eager() -> result::Result<()> {
        use blr_sys::bpy::types::LayerCollectionMethods;

        const CHILD: &str = "BLR_COLLECTION_LAYER_WALK_CHILD";
        if env::var_os(CHILD).is_none() {
            let test_name =
                "types::collection::tests::layer_collection_walk_is_iterative_ordered_and_eager";
            test_child::run_exact_child(test_name, CHILD, "1");
            return Ok(());
        }

        Python::initialize();
        Python::attach(|py| {
            let sys = py.import("sys")?;
            let modules = sys.getattr("modules")?;
            let previous_bpy = modules.call_method1("get", ("bpy",))?;
            let previous_bpy_types = modules.call_method1("get", ("bpy.types",))?;
            let observed = (|| -> PyResult<_> {
                let globals = fake_layer_collections(py)?;
                let target: Collection = globals
                    .get_item("target")?
                    .ok_or_else(|| PyKeyError::new_err("target"))?
                    .extract()?;
                let ordered: LayerCollection = globals
                    .get_item("ordered")?
                    .ok_or_else(|| PyKeyError::new_err("ordered"))?
                    .extract()?;
                let mut nodes = Vec::new();
                collect_layer_nodes(py, &ordered, &target, &mut nodes)
                    .map_err(|error| PyRuntimeError::new_err(error.to_string()))?;
                let names = nodes
                    .iter()
                    .map(|node| node.name(py))
                    .collect::<PyResult<Vec<_>>>()?;

                let deep: LayerCollection = globals
                    .get_item("deep")?
                    .ok_or_else(|| PyKeyError::new_err("deep"))?
                    .extract()?;
                let mut deep_matches = Vec::new();
                collect_layer_nodes(py, &deep, &target, &mut deep_matches)
                    .map_err(|error| PyRuntimeError::new_err(error.to_string()))?;
                let deep_names = deep_matches
                    .iter()
                    .map(|node| node.name(py))
                    .collect::<PyResult<Vec<_>>>()?;

                let bad_tree: LayerCollection = globals
                    .get_item("bad_tree")?
                    .ok_or_else(|| PyKeyError::new_err("bad_tree"))?
                    .extract()?;
                globals
                    .get_item("visits")?
                    .ok_or_else(|| PyKeyError::new_err("visits"))?
                    .call_method0("clear")?;
                let mut partial = Vec::new();
                let error = match collect_layer_nodes(py, &bad_tree, &target, &mut partial) {
                    Ok(()) => {
                        return Err(PyAssertionError::new_err(
                            "invalid child extraction unexpectedly succeeded",
                        ));
                    }
                    Err(error) => error,
                };
                let visits = globals
                    .get_item("visits")?
                    .ok_or_else(|| PyKeyError::new_err("visits"))?
                    .extract::<Vec<String>>()?;
                let writes = globals
                    .get_item("write_log")?
                    .ok_or_else(|| PyKeyError::new_err("write_log"))?
                    .extract::<Vec<String>>()?;
                Ok((
                    names,
                    deep_names,
                    error.to_string(),
                    partial.len(),
                    visits,
                    writes,
                ))
            })();
            if previous_bpy.is_none() {
                modules.del_item("bpy")?;
            } else {
                modules.set_item("bpy", &previous_bpy)?;
            }
            if previous_bpy_types.is_none() {
                modules.del_item("bpy.types")?;
            } else {
                modules.set_item("bpy.types", &previous_bpy_types)?;
            }
            let (names, deep_names, error, partial_len, visits, writes) = observed?;
            assert_eq!(names, ["left", "left-child", "right"]);
            assert_eq!(deep_names, ["7500", "5000", "2500", "0"]);
            assert!(
                error.contains("expected Python instance"),
                "eager child extraction error should win, got: {error}"
            );
            assert_eq!(partial_len, 1, "keep the prior preorder match on failure");
            assert_eq!(
                visits,
                ["bad-root"],
                "descend after complete child extraction"
            );
            assert!(
                writes.is_empty(),
                "the read pass must not write exclusion state"
            );
            Ok(())
        })
    }

    #[test]
    fn collection_membership_uses_rna_identity_not_name() -> result::Result<()> {
        Python::initialize();
        Python::attach(|py| {
            let globals = PyDict::new(py);
            py.run(
                CString::new(
                    "class FakeId:\n    def __init__(self, pointer, name): self.pointer, self.name = pointer, name\n    def as_pointer(self): return self.pointer\nmembers = [FakeId(11, 'same'), FakeId(22, 'same')]\n",
                )
                .expect("fake collection source has no interior NUL")
                .as_c_str(),
                Some(&globals),
                None,
            )?;
            let members = globals
                .get_item("members")?
                .ok_or_else(|| BlError::ValueError("members missing".to_owned()))?;
            assert!(
                contains_rna_identity(&members, 22)?,
                "collection membership should match RNA identity"
            );
            assert!(
                !contains_rna_identity(&members, 33)?,
                "collection membership should reject a different RNA identity"
            );
            Ok(())
        })
    }

    #[test]
    fn collection_membership_rejects_pointer_reuse_with_a_different_uid() -> result::Result<()> {
        Python::initialize();
        Python::attach(|py| {
            let globals = PyDict::new(py);
            py.run(
                CString::new(
                    "class FakeId:\n    def __init__(self, pointer, uid): self.pointer, self.session_uid = pointer, uid\n    def as_pointer(self): return self.pointer\nmembers = [FakeId(11, 101)]\n",
                )
                .expect("fake collection source has no interior NUL")
                .as_c_str(),
                Some(&globals),
                None,
            )?;
            let members = globals
                .get_item("members")?
                .ok_or_else(|| BlError::ValueError("members missing".to_owned()))?;
            assert!(
                contains_rna_identity_and_uid(&members, 11, 101)?,
                "collection membership should match RNA identity and session UID"
            );
            assert!(
                !contains_rna_identity_and_uid(&members, 11, 202)?,
                "collection membership should reject a different session UID"
            );
            Ok(())
        })
    }
}
