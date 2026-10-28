//! Stable node item keys and checked collection mutations.

use super::identity::{
    CollectionGeneration, CollectionIdentity, ItemCapability, NodeLocator,
    capture_collection_identity, collection_generation, collection_item_identities,
    collection_item_index, exact_created_item, item_identity, item_pointer, reacquire_node,
    remove_created_item, retired_node_error, validate_item_collection, validate_item_creation,
    validate_item_kind,
};
use super::{ItemKind, SocketItemType, StructureType};
use crate::error::BlError;
use crate::result::Result;
use crate::runtime;
use crate::runtime::SessionAccess;
use crate::types::SimulationStateItem_attribute_domain;
use crate::utils::python_helpers;
use crate::utils::transaction;
use pyo3::intern;
use pyo3::prelude::*;
use std::sync::Arc;

/// Opaque, generation-checked identity for one dynamic node item.
///
/// The collection, generation, and index are private by design. Property operations validate
/// all three identity components before re-fetching the current item, so stale keys fail without
/// touching a dangling Blender item pointer.
#[derive(Debug)]
pub struct NodeItemKey {
    pub(super) owner_tree: Py<PyAny>,
    pub(super) locator: NodeLocator,
    pub(super) collection_identity: CollectionIdentity,
    pub(super) generation: u64,
    pub(super) state: Arc<CollectionGeneration>,
    pub(super) index: usize,
    pub(super) kind: ItemKind,
}

/// Dispatches one item-property write and poisons evaluated-mesh reservations before any
/// post-dispatch readback. A Python setter can report an error after committing, so callers must
/// classify that error against the old value before deciding whether it is ordinary or partial.
pub(super) fn dispatch_item_property<F>(set: F) -> Result<()>
where
    F: FnOnce() -> Result<()>,
{
    crate::types::objects::mesh_geometry::ensure_evaluated_mesh_registry_healthy()?;
    crate::types::objects::mesh_geometry::fenced(set)
}

pub(super) fn register_item_property_rollback<'a, Restore, VerifyRestore>(
    runner: &mut transaction::RollbackRunner<'a>,
    operation: &'static str,
    integrity: impl Fn() -> Result<()> + Copy + 'a,
    restore: Restore,
    verify_restore: VerifyRestore,
) where
    Restore: FnOnce() -> Result<()> + 'a,
    VerifyRestore: FnOnce() -> Result<bool> + 'a,
{
    runner.register_rollback(move || {
        let primary = dispatch_item_property(restore);
        python_helpers::finish_with_cleanup(primary, integrity())?;
        if verify_restore()? {
            Ok(())
        } else {
            Err(BlError::ValueError(format!(
                "{operation} rollback readback mismatch"
            )))
        }
    });
}

/// Applies one item-property write with a guarded exact restore.
///
/// The setter is dispatched once. An error is ordinary only when the old value is still observed;
/// any changed or unreadable state is reported as [`BlError::PartialMutation`] and gets the
/// registered restore attempt. A successful setter is also read back before it is reported as
/// committed. Both the forward and restore dispatches invalidate evaluated-mesh reservations.
pub(super) fn set_item_property<'a, Set, IsOld, IsNew, Restore, VerifyRestore>(
    operation: &'static str,
    integrity: impl Fn() -> Result<()> + Copy,
    set: Set,
    is_old: IsOld,
    is_new: IsNew,
    restore: Restore,
    verify_restore: VerifyRestore,
) -> Result<()>
where
    Set: FnOnce() -> Result<()> + 'a,
    IsOld: FnOnce() -> Result<bool> + 'a,
    IsNew: FnOnce() -> Result<bool> + 'a,
    Restore: FnOnce() -> Result<()> + 'a,
    VerifyRestore: FnOnce() -> Result<bool> + 'a,
{
    transaction::run(operation, |runner| {
        let primary = dispatch_item_property(set);
        if let Err(integrity) = integrity() {
            return python_helpers::finish_with_cleanup(primary, Err(integrity));
        }
        match primary {
            Ok(()) => {
                register_item_property_rollback(
                    runner,
                    operation,
                    integrity,
                    restore,
                    verify_restore,
                );
                let requested_value = match is_new() {
                    Ok(requested_value) => requested_value,
                    Err(source) => {
                        return Err(BlError::PartialMutation {
                            operation,
                            completed_steps: 1,
                            source: Box::new(source),
                        });
                    }
                };
                if !requested_value {
                    return Err(BlError::PartialMutation {
                        operation,
                        completed_steps: 1,
                        source: Box::new(BlError::ValueError(format!(
                            "{operation} postcondition readback mismatch"
                        ))),
                    });
                }
                Ok(())
            }
            Err(source) => match is_old() {
                Ok(true) => Err(source),
                Ok(false) => {
                    register_item_property_rollback(
                        runner,
                        operation,
                        integrity,
                        restore,
                        verify_restore,
                    );
                    Err(BlError::PartialMutation {
                        operation,
                        completed_steps: 0,
                        source: Box::new(source),
                    })
                }
                Err(observation) => {
                    register_item_property_rollback(
                        runner,
                        operation,
                        integrity,
                        restore,
                        verify_restore,
                    );
                    Err(BlError::PartialMutation {
                        operation,
                        completed_steps: 0,
                        source: Box::new(BlError::PrimaryAndCleanup {
                            primary: Box::new(source),
                            cleanup: Box::new(observation),
                        }),
                    })
                }
            },
        }
    })
}

/// Writes one item attribute through [`set_item_property`].
///
/// The previous value is read before dispatch. Every readback extracts the attribute again and
/// compares it with the previous or requested value; restore writes the previous value back.
pub(super) fn set_item_attribute<'py, T>(
    item: &Bound<'py, PyAny>,
    integrity: impl Fn() -> Result<()> + Copy,
    attribute: &Bound<'py, pyo3::types::PyString>,
    operation: &'static str,
    requested: &T,
) -> Result<()>
where
    T: for<'a> FromPyObject<'a, 'py> + IntoPyObject<'py> + Clone + PartialEq,
{
    // `T::Error` is only bound `Into<PyErr>`, so conversions route through `PyErr`.
    let previous: T = item
        .getattr(attribute)?
        .extract()
        .map_err(Into::<PyErr>::into)?;
    let reads = |expected: &T| -> Result<bool> {
        let actual = item
            .getattr(attribute)?
            .extract::<T>()
            .map_err(Into::<PyErr>::into)?;
        Ok(actual == *expected)
    };
    set_item_property(
        operation,
        integrity,
        || {
            item.setattr(attribute, requested.clone())?;
            Ok(())
        },
        || reads(&previous),
        || reads(requested),
        || {
            item.setattr(attribute, previous.clone())?;
            Ok(())
        },
        || reads(&previous),
    )
}

impl NodeItemKey {
    pub(super) fn supports(&self, capability: ItemCapability) -> Result<()> {
        if self.kind.supports(capability) {
            Ok(())
        } else {
            Err(BlError::ValueError(format!(
                "node item key does not support {capability:?}"
            )))
        }
    }

    pub(super) fn validate_collection(
        &self,
        collection_identity: &CollectionIdentity,
        expected_kind: Option<ItemKind>,
    ) -> Result<()> {
        if expected_kind.is_some_and(|kind| kind != self.kind) {
            return Err(BlError::TypeError(
                "node item key belongs to a different item family".into(),
            ));
        }
        if collection_identity != &self.collection_identity {
            return Err(BlError::ValueError(
                "node item key belongs to a different collection".into(),
            ));
        }
        // Checked before the map lookup, which would otherwise replace the retired entry.
        if self.state.is_retired() {
            return Err(retired_node_error("node item key"));
        }

        let current_state = collection_generation(collection_identity)?;
        if !Arc::ptr_eq(&current_state, &self.state) {
            return Err(BlError::ValueError(
                "node item key belongs to a collection with different generation state".into(),
            ));
        }
        let current_generation = current_state.current();
        if current_generation != self.generation {
            return Err(BlError::ValueError(format!(
                "stale node item key: collection generation is {current_generation}, key generation is {}",
                self.generation
            )));
        }
        Ok(())
    }

    pub(super) fn validate_before_python(
        &self,
        actual_epoch: u64,
        capability: ItemCapability,
    ) -> Result<()> {
        self.supports(capability)?;
        if actual_epoch != self.collection_identity.node.epoch {
            return Err(BlError::StaleDocument {
                expected_epoch: self.collection_identity.node.epoch,
                actual_epoch: Some(actual_epoch),
            });
        }
        self.validate_collection(&self.collection_identity, None)?;
        Ok(())
    }

    pub(super) fn item_at_epoch<'py>(
        &self,
        py: Python<'py>,
        capability: ItemCapability,
        actual_epoch: u64,
    ) -> Result<Bound<'py, PyAny>> {
        self.validate_before_python(actual_epoch, capability)?;
        let tree = self.owner_tree.bind(py);
        let tree_session_uid: i64 = tree.getattr(intern!(py, "session_uid"))?.extract()?;
        if tree_session_uid != self.collection_identity.node.owner_session_uid {
            return Err(BlError::ValueError(
                "node item key owner tree identity changed".into(),
            ));
        }
        let node = reacquire_node(tree, &self.locator)?;
        validate_item_kind(&node, self.collection_identity.attribute.name(), self.kind)?;
        let collection = node.getattr(self.collection_identity.attribute.name())?;
        Ok(collection.get_item(self.index)?)
    }

    pub(super) fn item<'py>(
        &self,
        py: Python<'py>,
        capability: ItemCapability,
    ) -> Result<Bound<'py, PyAny>> {
        // Both checks are deliberately outside Python. They reject keys retained across a
        // document transition or collection mutation before touching any retained handle.
        let epoch = runtime::current_document_epoch()?;
        self.item_at_epoch(py, capability, epoch)
    }

    /// Reads the item's name after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support names, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the item are propagated.
    pub fn name(&self, access: SessionAccess<'_, '_>) -> Result<String> {
        let py = access.checked_python()?;
        Ok(self
            .item(py, ItemCapability::Name)?
            .getattr(intern!(py, "name"))?
            .extract()?)
    }

    /// Changes the item's name after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support names, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the current name are propagated. Blender rejecting the write while the
    /// old value is still observed returns that error unchanged; a changed or unreadable state
    /// after a failed write, or a readback mismatch after a successful one, is reported as
    /// [`BlError::PartialMutation`] after the previous value is restored, or as
    /// [`BlError::PrimaryAndCleanup`] if restoration fails.
    pub fn set_name(&self, access: SessionAccess<'_, '_>, name: &str) -> Result<()> {
        let py = access.checked_python()?;
        let item = self.item(py, ItemCapability::Name)?;
        set_item_attribute(
            &item,
            || access.ensure_live(),
            intern!(py, "name"),
            "set node item name",
            &name.to_owned(),
        )
    }

    /// Reads the item's shared socket type after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support socket types, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. An unknown
    /// socket-type token is also a [`BlError::ValueError`]. Python errors from reading the item are
    /// propagated.
    pub fn socket_type(&self, access: SessionAccess<'_, '_>) -> Result<SocketItemType> {
        let py = access.checked_python()?;
        let item = self.item(py, ItemCapability::SocketType)?;
        let token: String = item.getattr(intern!(py, "socket_type"))?.extract()?;
        SocketItemType::from_token(&token)
            .ok_or_else(|| BlError::ValueError(format!("unknown node item socket type '{token}'")))
    }

    /// Changes the item's socket type after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support socket types, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the current socket type are propagated. Blender rejecting the write
    /// while the old value is still observed returns that error unchanged; a changed or unreadable
    /// state after a failed write, or a readback mismatch after a successful one, is reported as
    /// [`BlError::PartialMutation`] after the previous value is restored, or as
    /// [`BlError::PrimaryAndCleanup`] if restoration fails.
    pub fn set_socket_type(
        &self,
        access: SessionAccess<'_, '_>,
        socket_type: SocketItemType,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let item = self.item(py, ItemCapability::SocketType)?;
        set_item_attribute(
            &item,
            || access.ensure_live(),
            intern!(py, "socket_type"),
            "set node item socket type",
            &socket_type.token().to_owned(),
        )
    }

    /// Reads the item's shared structure type after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support structure types, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. An unknown
    /// structure-type token is also a [`BlError::ValueError`]. Python errors from reading the item
    /// are propagated.
    pub fn structure_type(&self, access: SessionAccess<'_, '_>) -> Result<StructureType> {
        let py = access.checked_python()?;
        let item = self.item(py, ItemCapability::StructureType)?;
        let token: String = item.getattr(intern!(py, "structure_type"))?.extract()?;
        StructureType::from_token(&token).ok_or_else(|| {
            BlError::ValueError(format!("unknown node item structure type '{token}'"))
        })
    }

    /// Changes the item's structure type after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support structure types, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the current structure type are propagated. Blender rejecting the write
    /// while the old value is still observed returns that error unchanged; a changed or unreadable
    /// state after a failed write, or a readback mismatch after a successful one, is reported as
    /// [`BlError::PartialMutation`] after the previous value is restored, or as
    /// [`BlError::PrimaryAndCleanup`] if restoration fails.
    pub fn set_structure_type(
        &self,
        access: SessionAccess<'_, '_>,
        structure_type: StructureType,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let item = self.item(py, ItemCapability::StructureType)?;
        set_item_attribute(
            &item,
            || access.ensure_live(),
            intern!(py, "structure_type"),
            "set node item structure type",
            &structure_type.token().to_owned(),
        )
    }

    /// Reads a simulation item's attribute domain after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support attribute domains, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the item or extracting the domain are propagated.
    pub fn attribute_domain(
        &self,
        access: SessionAccess<'_, '_>,
    ) -> Result<SimulationStateItem_attribute_domain> {
        let py = access.checked_python()?;
        Ok(self
            .item(py, ItemCapability::AttributeDomain)?
            .getattr(intern!(py, "attribute_domain"))?
            .extract()?)
    }

    /// Changes a simulation item's attribute domain after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support attribute domains, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the current domain are propagated. Blender rejecting the write while the
    /// old value is still observed returns that error unchanged; a changed or unreadable state
    /// after a failed write, or a readback mismatch after a successful one, is reported as
    /// [`BlError::PartialMutation`] after the previous value is restored, or as
    /// [`BlError::PrimaryAndCleanup`] if restoration fails.
    pub fn set_attribute_domain(
        &self,
        access: SessionAccess<'_, '_>,
        domain: &SimulationStateItem_attribute_domain,
    ) -> Result<()> {
        let py = access.checked_python()?;
        let item = self.item(py, ItemCapability::AttributeDomain)?;
        set_item_attribute(
            &item,
            || access.ensure_live(),
            intern!(py, "attribute_domain"),
            "set node item attribute domain",
            domain,
        )
    }

    /// Reads the list item's Blender identifier after validating the key.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if no document is ready or the key was issued for an
    /// earlier document, [`BlError::ValueError`] if the key is stale, belongs to a different
    /// collection, does not support identifiers, or its owner tree or node is gone, and
    /// [`BlError::TypeError`] if the live node no longer matches the key's item family. Python
    /// errors from reading the item are propagated.
    pub fn identifier(&self, access: SessionAccess<'_, '_>) -> Result<i64> {
        let py = access.checked_python()?;
        Ok(self
            .item(py, ItemCapability::Identifier)?
            .getattr(intern!(py, "identifier"))?
            .extract()?)
    }
}
/// Adds an item to a node's item collection (`node.<attr>.new(socket_type, name)`), duck-typed on
/// the bound collection attribute.
pub(crate) fn items_new(
    access: SessionAccess<'_, '_>,
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    socket_type: SocketItemType,
    name: &str,
    kind: ItemKind,
) -> Result<NodeItemKey> {
    let (collection_identity, locator, owner_tree) = capture_collection_identity(node, attr, kind)?;
    let state = collection_generation(&collection_identity)?;

    let collection = node.getattr(attr)?;
    let before = collection_item_identities(&collection)?;
    crate::types::objects::mesh_geometry::ensure_evaluated_mesh_registry_healthy()?;
    transaction::run("add node item", |runner| {
        // All read-only collection inspection and mesh-registry health checks above are
        // preflight. Preserve held keys when validation fails, then invalidate them after the
        // potentially mutating dispatch even if Blender reports an error.
        let generation = state.bump()?;
        let created = runner.irreversible_dispatch(|| {
            // `new` is a graph mutation even when Blender reports an error after committing it.
            crate::types::objects::mesh_geometry::fenced_outcome(|| {
                collection.call_method1(intern!(py, "new"), (socket_type.token(), name))
            })
            .map_attempted(|result| {
                python_helpers::finish_with_cleanup(result, access.ensure_live())
            })
        })?;
        if created.is_none() {
            return Err(BlError::ValueError(
                "node item collection new() returned no item".to_string(),
            ));
        }

        // Arm the exact inverse immediately after Blender returned a non-None handle. Every
        // pointer, iteration, socket-type, and index readback below is fallible, and none may
        // strand the newly-created item before cleanup has a guarded handle to it.
        let rollback_collection = collection.clone();
        let rollback_item = created.clone().unbind();
        let rollback_expected = before.clone();
        runner.register_rollback(move || {
            remove_created_item(
                &rollback_collection,
                &rollback_item,
                &rollback_expected,
                || access.ensure_live(),
            )
        });

        let returned_pointer = runner.non_restorable_step(|| item_pointer(&created))?;
        let returned_identity = runner.non_restorable_step(|| item_identity(&created))?;
        let after = runner.non_restorable_step(|| collection_item_identities(&collection))?;
        runner.non_restorable_step(|| {
            validate_item_creation(&before, &after, &returned_identity)?;
            // The stable descriptor proves the collection change; the returned RNA pointer is an
            // additional immediate-handle check that the exact object from `new()` is present.
            exact_created_item(
                &collection,
                &before,
                &returned_identity,
                Some(returned_pointer),
            )?;
            Ok(())
        })?;

        let index = runner.non_restorable_step(|| {
            let actual_socket_type: String =
                created.getattr(intern!(py, "socket_type"))?.extract()?;
            if actual_socket_type != socket_type.token() {
                return Err(BlError::ValueError(format!(
                    "node item new() changed socket type (expected {}, got {actual_socket_type})",
                    socket_type.token()
                )));
            }
            collection_item_index(&collection, &created)
        })?;

        Ok(NodeItemKey {
            owner_tree,
            locator,
            collection_identity,
            generation,
            state,
            index,
            kind,
        })
    })
}

/// Removes an item from a node's item collection (`node.<attr>.remove(item)`).
pub(crate) fn items_remove(
    access: SessionAccess<'_, '_>,
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    item: &NodeItemKey,
    kind: ItemKind,
) -> Result<()> {
    // Reject an epoch/generation-stale key before inspecting the caller's node or item
    // collection. The second validation below still binds the current node identity so a key
    // cannot be applied to a same-shaped foreign collection.
    let actual_epoch = runtime::current_document_epoch()?;
    if actual_epoch != item.collection_identity.node.epoch {
        return Err(BlError::StaleDocument {
            expected_epoch: item.collection_identity.node.epoch,
            actual_epoch: Some(actual_epoch),
        });
    }
    item.validate_collection(&item.collection_identity, Some(kind))?;
    let (collection_identity, locator, _owner_tree) =
        capture_collection_identity(node, attr, kind)?;
    item.validate_collection(&collection_identity, Some(kind))?;
    if locator != item.locator {
        return Err(BlError::ValueError(
            "node item key RNA type witness changed".into(),
        ));
    }
    let collection = node.getattr(attr)?;
    let before = collection_item_identities(&collection)?;
    let current_item = collection.get_item(item.index)?;
    let mut expected = before;
    expected.remove(item.index);
    let state = collection_generation(&collection_identity)?;
    crate::types::objects::mesh_geometry::ensure_evaluated_mesh_registry_healthy()?;
    state.bump()?;
    transaction::run("remove node item", |runner| {
        runner.irreversible_dispatch(|| {
            crate::types::objects::mesh_geometry::fenced_outcome(|| {
                collection.call_method1(intern!(py, "remove"), (current_item,))
            })
            .map_attempted(|result| {
                python_helpers::finish_with_cleanup(result, access.ensure_live())
            })
        })?;
        let after = runner.non_restorable_step(|| collection_item_identities(&collection))?;
        runner.non_restorable_step(|| validate_item_collection(&expected, &after, "remove"))
    })
}

/// Clears a node's item collection (`node.<attr>.clear()`).
pub(crate) fn items_clear(
    access: SessionAccess<'_, '_>,
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    kind: ItemKind,
) -> Result<()> {
    let (collection_identity, _locator, _owner_tree) =
        capture_collection_identity(node, attr, kind)?;
    let collection = node.getattr(attr)?;
    let state = collection_generation(&collection_identity)?;
    crate::types::objects::mesh_geometry::ensure_evaluated_mesh_registry_healthy()?;
    state.bump()?;
    transaction::run("clear node items", |runner| {
        runner.irreversible_dispatch(|| {
            crate::types::objects::mesh_geometry::fenced_outcome(|| {
                collection.call_method0(intern!(py, "clear"))
            })
            .map_attempted(|result| {
                python_helpers::finish_with_cleanup(result, access.ensure_live())
            })
        })?;
        let after = runner.non_restorable_step(|| collection_item_identities(&collection))?;
        runner.non_restorable_step(|| validate_item_collection(&[], &after, "clear"))
    })
}

/// Reorders a node's item collection (`node.<attr>.move(from_index, to_index)`).
pub(crate) fn items_move(
    access: SessionAccess<'_, '_>,
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    from_index: usize,
    to_index: usize,
    kind: ItemKind,
) -> Result<()> {
    let from_index = checked_i64_index(from_index, "from_index")?;
    let to_index = checked_i64_index(to_index, "to_index")?;
    let (collection_identity, _locator, _owner_tree) =
        capture_collection_identity(node, attr, kind)?;
    let collection = node.getattr(attr)?;
    let before = collection_item_identities(&collection)?;
    let from_index_usize = usize::try_from(from_index).map_err(|_| {
        BlError::ValueError(format!(
            "from_index {from_index} is invalid for this collection"
        ))
    })?;
    let to_index_usize = usize::try_from(to_index).map_err(|_| {
        BlError::ValueError(format!(
            "to_index {to_index} is invalid for this collection"
        ))
    })?;
    if from_index_usize >= before.len() || to_index_usize >= before.len() {
        return Err(BlError::ValueError(format!(
            "node item move indices ({from_index}, {to_index}) exceed collection length {}",
            before.len()
        )));
    }
    let mut expected = before;
    let moved = expected.remove(from_index_usize);
    expected.insert(to_index_usize, moved);
    let state = collection_generation(&collection_identity)?;
    crate::types::objects::mesh_geometry::ensure_evaluated_mesh_registry_healthy()?;
    state.bump()?;
    transaction::run("move node item", |runner| {
        runner.irreversible_dispatch(|| {
            crate::types::objects::mesh_geometry::fenced_outcome(|| {
                collection.call_method1(intern!(py, "move"), (from_index, to_index))
            })
            .map_attempted(|result| {
                python_helpers::finish_with_cleanup(result, access.ensure_live())
            })
        })?;
        let after = runner.non_restorable_step(|| collection_item_identities(&collection))?;
        runner.non_restorable_step(|| validate_item_collection(&expected, &after, "move"))
    })
}

/// Removes the item at `index` from a node's item collection (fetches a fresh handle via
/// `node.<attr>[index]` and passes it to `remove` — the safe idiom when no live handle for
/// the item exists; see the module docs on handle validity).
pub(crate) fn items_remove_at(
    access: SessionAccess<'_, '_>,
    node: &Bound<'_, PyAny>,
    py: Python<'_>,
    attr: &str,
    index: usize,
    kind: ItemKind,
) -> Result<()> {
    let (collection_identity, _locator, _owner_tree) =
        capture_collection_identity(node, attr, kind)?;
    let collection = node.getattr(attr)?;
    let before = collection_item_identities(&collection)?;
    let item = collection.get_item(index)?;
    let mut expected = before;
    expected.remove(index);
    let state = collection_generation(&collection_identity)?;
    crate::types::objects::mesh_geometry::ensure_evaluated_mesh_registry_healthy()?;
    state.bump()?;
    transaction::run("remove node item", |runner| {
        runner.irreversible_dispatch(|| {
            crate::types::objects::mesh_geometry::fenced_outcome(|| {
                collection.call_method1(intern!(py, "remove"), (item,))
            })
            .map_attempted(|result| {
                python_helpers::finish_with_cleanup(result, access.ensure_live())
            })
        })?;
        let after = runner.non_restorable_step(|| collection_item_identities(&collection))?;
        runner.non_restorable_step(|| validate_item_collection(&expected, &after, "remove"))
    })
}

pub(super) fn checked_i64_index(index: usize, label: &str) -> Result<i64> {
    i64::try_from(index).map_err(|_| {
        BlError::ValueError(format!(
            "{label} {index} does not fit in Blender's i64 index"
        ))
    })
}
