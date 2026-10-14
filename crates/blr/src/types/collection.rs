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
//! let session = BlenderSession::initialize().unwrap();
//! let _blend = BlendProject::empty(&session).unwrap();
//! session
//!     .with_python(|access| {
//!         let props = Collection::new(access, "Props")?;
//!         props.link_to_scene(access)?;
//!         let cube = Object::new_mesh_primitive_cube(
//!             access,
//!             1.0,
//!             true,
//!             [0.0; 3],
//!             [0.0; 3],
//!             [1.0; 3],
//!         )?;
//!         props.link_object(access, &cube)?;
//!         let _instance = Object::new_collection_instance(access, &props, [3.0, 0.0, 0.0])?;
//!         Ok(())
//!     })
//!     .unwrap();
//! ```
use blr_sys::bpy::types::{
    Collection, IDMethods, LayerCollection, LayerCollectionMethods, Object, ViewLayer,
    ViewLayerMethods,
};
use blr_sys::{PyObjectBase, PyTypeMarker};
use pyo3::{intern, prelude::*};

use crate::utils::{
    pyx::{get_opt, rna_pointer, scene_master_collection},
    transaction,
};
use crate::{error::BlError, result::Result, runtime::SessionAccess};

/// Tests membership by Blender RNA identity. Python wrappers are recreated during collection
/// iteration, and names are not unique enough to prove that the requested ID is present.
#[cfg(test)]
fn contains_rna_identity(collection: &Bound<'_, PyAny>, requested_pointer: usize) -> Result<bool> {
    for candidate in collection.try_iter()? {
        let candidate = candidate?;
        if rna_pointer(&candidate)? == requested_pointer {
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
        if rna_pointer(&candidate)? == requested_pointer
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

/// Recursively collects **every** `LayerCollection` node whose `.collection` is `target` into
/// `out`. Read-only: it does not mutate the tree, so the collection is a clean pass before any
/// `.exclude` write.
///
/// A single collection can be linked at several positions in the view-layer tree (a collection may
/// be a child of more than one parent), and each position is a distinct `LayerCollection` with its
/// own `.exclude`. Stopping at the first match — as this once did — would leave the collection
/// still included through the other branches, so the whole tree is walked.
fn collect_layer_nodes(
    access: SessionAccess<'_, '_>,
    node: &LayerCollection,
    target: &Collection,
    out: &mut Vec<LayerCollection>,
) -> Result<()> {
    let py = access.raw_python();
    if node.collection(py)?.bind(py).eq(target.bind(py))? {
        out.push(node.clone_ref(py));
    }
    for child in node.children(py)?.iter(py)? {
        collect_layer_nodes(access, &child, target, out)?;
    }
    Ok(())
}

/// Ergonomic collection management for the generated [`Collection`] newtype.
pub trait CollectionExt: Sized {
    /// Creates a new, empty collection named `name` (`bpy.data.collections.new`). The
    /// collection is NOT yet linked into any scene — call [`link_to_scene`](Self::link_to_scene)
    /// or `parent.link_child(&it)` to make it visible.
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Self>;

    /// Returns the collection named `name`, or `None` if there is none such
    /// (`bpy.data.collections.get`).
    fn try_from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Self>>;
    /// Links `obj` into this collection (`self.objects.link(obj)`) and synchronizes the active
    /// view layer after the link so current-view-layer membership reads observe it immediately.
    /// A post-link synchronization failure is reported as [`BlError::PartialMutation`]. Direct
    /// raw Python collection mutation remains an escape tier and does not trigger this sync.
    fn link_object(&self, access: SessionAccess<'_, '_>, obj: &Object) -> Result<()>;
    /// Unlinks `obj` from this collection (`self.objects.unlink(obj)`).
    ///
    /// Membership is proved by RNA identity before dispatch, so a wrong-collection/no-op request
    /// does not invalidate state. After dispatch, the exact membership postcondition is checked;
    /// an error or failed readback is reported as [`BlError::PartialMutation`]. The affected
    /// receiver-mode snapshots and every evaluated-mesh reservation are invalidated because a
    /// dependency-graph resync does not promise evaluated-pointer stability. Direct raw Python
    /// collection mutation remains an escape tier and is not observed automatically.
    fn unlink_object(&self, access: SessionAccess<'_, '_>, obj: &Object) -> Result<()>;
    /// Nests `child` under this collection (`self.children.link(child)`).
    fn link_child(&self, access: SessionAccess<'_, '_>, child: &Collection) -> Result<()>;
    /// Un-nests `child` from this collection (`self.children.unlink(child)`).
    ///
    /// Membership is proved before dispatch and the exact postcondition is checked afterwards;
    /// an error or failed readback is reported as [`BlError::PartialMutation`]. Any object below
    /// `child` may leave the active view layer, so all deferred mode snapshots and evaluated-mesh
    /// reservations are invalidated after dispatch.
    fn unlink_child(&self, access: SessionAccess<'_, '_>, child: &Collection) -> Result<()>;
    /// Links this collection into the active scene's master collection so it is visible. The
    /// graph mutation poisons outstanding evaluated-mesh reservations after dispatch.
    fn link_to_scene(&self, access: SessionAccess<'_, '_>) -> Result<()>;
    /// Sets whether this collection is excluded from `view_layer`, on **every** node where it
    /// appears in that view layer's tree — a collection linked under several parents has one
    /// independent exclusion per position, and all are set. Errors with [`BlError::ValueError`] if
    /// the collection is not in that view layer's tree at all (link it into the scene first).
    /// After each setter attempt, deferred mode snapshots are discarded because excluding a
    /// collection can remove saved objects from the active view layer. Evaluated-mesh reservations
    /// are also invalidated because the view-layer resync does not promise evaluated-pointer
    /// stability.
    fn set_excluded(
        &self,
        access: SessionAccess<'_, '_>,
        view_layer: &ViewLayer,
        excluded: bool,
    ) -> Result<()>;
}

impl CollectionExt for Collection {
    fn new(access: SessionAccess<'_, '_>, name: &str) -> Result<Collection> {
        let py = access.raw_python();
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "collections"))?
            .call_method1(intern!(py, "new"), (name,))?
            .extract()?)
    }

    fn try_from_name(access: SessionAccess<'_, '_>, name: &str) -> Result<Option<Collection>> {
        let py = access.raw_python();
        let collections = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "collections"))?;
        get_opt(&collections, py, name)
    }

    fn link_object(&self, access: SessionAccess<'_, '_>, obj: &Object) -> Result<()> {
        let py = access.raw_python();
        let objects = self.bind(py).getattr(intern!(py, "objects"))?;
        let requested_pointer = rna_pointer(obj.bind(py).as_any())?;
        let requested_uid = obj.session_uid(py)?;
        if contains_rna_identity_and_uid(&objects, requested_pointer, requested_uid)? {
            return Err(duplicate_membership_error("object"));
        }

        // Collection links are dependency-graph mutations. Blender does not promise evaluated
        // object pointer stability across the resync, so the reservation cache is poisoned at the
        // attempted-link boundary, including when Blender reports an error after mutating.

        transaction::run("collection.objects.link", |runner| {
            let link_result = runner.irreversible_step(|| {
                let result = objects.call_method1(intern!(py, "link"), (obj.bind(py),));
                crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)
                    .map(|_| ())
                    .map_err(Into::into)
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
            if let Some(view_layer) = crate::bpy::context::view_layer(py)? {
                runner
                    .irreversible_step(|| view_layer.update(py).map(|_| ()).map_err(Into::into))?;
            }
            Ok(())
        })
    }

    fn unlink_object(&self, access: SessionAccess<'_, '_>, obj: &Object) -> Result<()> {
        let py = access.raw_python();
        let objects = self.bind(py).getattr(intern!(py, "objects"))?;
        let requested_pointer = rna_pointer(obj.bind(py).as_any())?;
        let document_epoch = crate::runtime::current_document_epoch()?;
        let session_uid = obj.session_uid(py)?;
        // Prove membership before invalidating any deferred state. A wrong collection or a
        // no-op request must leave unrelated snapshots and reservations untouched.
        if !contains_rna_identity_and_uid(&objects, requested_pointer, session_uid)? {
            return Err(membership_error("object", "unlink"));
        }

        // `unlink` is irreversible from this API's perspective: Blender can remove the object
        // before reporting a Python error. The exact postcondition keeps a successful return
        // truthful and turns a readback failure into structural PartialMutation.
        let result = transaction::run("collection.objects.unlink", |runner| {
            let unlink_result = runner.irreversible_step(|| {
                let result = objects.call_method1(intern!(py, "unlink"), (obj.bind(py),));
                crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)
                    .map(|_| ())
                    .map_err(Into::into)
            });
            crate::types::objects::object::invalidate_mode_context_identity(
                document_epoch,
                session_uid,
            );
            unlink_result?;
            if contains_rna_identity_and_uid(&objects, requested_pointer, session_uid)? {
                return Err(BlError::ValueError(
                    "collection.objects.unlink reported success but the object remains".to_owned(),
                ));
            }
            Ok(())
        });

        // Dispatch was attempted after the membership preflight, regardless of whether Blender
        // returned success. Use the identity captured above; do not query a possibly invalidated
        // wrapper while consuming stale mode state. Any dependency-graph mutation also poisons
        // every evaluated reservation because descendant pointer stability is not guaranteed.
        result
    }

    fn link_child(&self, access: SessionAccess<'_, '_>, child: &Collection) -> Result<()> {
        let py = access.raw_python();
        let children = self.bind(py).getattr(intern!(py, "children"))?;
        let requested_pointer = rna_pointer(child.bind(py).as_any())?;
        let requested_uid = child.session_uid(py)?;
        if contains_rna_identity_and_uid(&children, requested_pointer, requested_uid)? {
            return Err(duplicate_membership_error("child collection"));
        }

        transaction::run("collection.children.link", |runner| {
            let link_result = runner.irreversible_step(|| {
                let result = children.call_method1(intern!(py, "link"), (child.bind(py),));
                crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)
                    .map(|_| ())
                    .map_err(Into::into)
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
        let py = access.raw_python();
        let children = self.bind(py).getattr(intern!(py, "children"))?;
        let requested_pointer = rna_pointer(child.bind(py).as_any())?;
        let requested_uid = child.session_uid(py)?;
        // The preflight is intentionally before every cache mutation. A wrong parent collection
        // must be an ordinary no-op error.
        if !contains_rna_identity_and_uid(&children, requested_pointer, requested_uid)? {
            return Err(membership_error("child collection", "unlink"));
        }

        transaction::run("collection.children.unlink", |runner| {
            let unlink_result = runner.irreversible_step(|| {
                let result = children.call_method1(intern!(py, "unlink"), (child.bind(py),));
                crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)
                    .map(|_| ())
                    .map_err(Into::into)
            });
            crate::types::objects::object::clear_mode_contexts_only();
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
        let py = access.raw_python();
        let children = scene_master_collection(py)?.getattr(intern!(py, "children"))?;
        let requested_pointer = rna_pointer(self.bind(py).as_any())?;
        let requested_uid = self.session_uid(py)?;
        if contains_rna_identity_and_uid(&children, requested_pointer, requested_uid)? {
            return Err(duplicate_membership_error("collection"));
        }

        transaction::run("collection.scene.link", |runner| {
            let link_result = runner.irreversible_step(|| {
                let result = children.call_method1(intern!(py, "link"), (self.bind(py),));
                crate::types::objects::mesh_geometry::invalidate_after_dispatch(result)
                    .map(|_| ())
                    .map_err(Into::into)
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
        let py = access.raw_python();
        let root = view_layer.layer_collection(py)?;
        // Two-phase: collect every matching node read-only first, then write. Writing `.exclude`
        // triggers a Blender view-layer resync, so mutating mid-traversal could invalidate the
        // `.children` iterator; a clean collect pass avoids that.
        let mut nodes = Vec::new();
        collect_layer_nodes(access, &root, self, &mut nodes)?;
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
                let setter_result = runner.irreversible_step(|| {
                    let result = node
                        .bind(py)
                        .setattr(intern!(py, "exclude"), excluded)
                        .map_err(Into::into);
                    crate::types::objects::mesh_geometry::invalidate_all_evaluated_mesh_slots();
                    result
                });
                crate::types::objects::object::clear_mode_contexts_only();
                setter_result?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{contains_rna_identity, contains_rna_identity_and_uid};
    use pyo3::{prelude::*, types::PyDict};
    use std::ffi::CString;

    #[test]
    fn collection_membership_uses_rna_identity_not_name() -> crate::result::Result<()> {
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
                .ok_or_else(|| crate::error::BlError::ValueError("members missing".to_owned()))?;
            assert!(contains_rna_identity(&members, 22)?);
            assert!(!contains_rna_identity(&members, 33)?);
            Ok(())
        })
    }

    #[test]
    fn collection_membership_rejects_pointer_reuse_with_a_different_uid()
    -> crate::result::Result<()> {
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
                .ok_or_else(|| crate::error::BlError::ValueError("members missing".to_owned()))?;
            assert!(contains_rna_identity_and_uid(&members, 11, 101)?);
            assert!(!contains_rna_identity_and_uid(&members, 11, 202)?);
            Ok(())
        })
    }
}
