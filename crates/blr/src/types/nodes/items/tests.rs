//! Node item validity, rollback, and vocabulary tests.

use crate::error::BlError;
use crate::result::Result;
use crate::runtime;
use crate::utils::transaction;
use pyo3::intern;
use pyo3::prelude::{PyModule, Python};
use pyo3::types::{PyAnyMethods, PyDictMethods, PyListMethods};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::collection::NodeItemCollection;
use super::identity::{
    CollectionAttribute, CollectionGeneration, CollectionIdentity, ItemCapability, ItemKind,
    NodeIdentity, NodeLocator,
};
use super::item_types::{SocketItemType, StructureType};
use super::key::NodeItemKey;
use super::{collection, identity, key};
use crate::types::objects::mesh_geometry::EvaluatedMeshReservation;
use crate::utils::{test_child, test_tracing};
use blr_sys::bpy::types::{
    GeometryNodeClosureToListItem_socket_type, GeometryNodeClosureToListItem_structure_type,
    NodeClosureInputItem_socket_type, NodeClosureInputItem_structure_type,
    NodeClosureOutputItem_socket_type, NodeClosureOutputItem_structure_type,
    NodeCombineBundleItem_socket_type, NodeCombineBundleItem_structure_type,
    NodeEvaluateClosureInputItem_socket_type, NodeEvaluateClosureInputItem_structure_type,
    NodeEvaluateClosureOutputItem_socket_type, NodeEvaluateClosureOutputItem_structure_type,
    NodeGetBundleItem_socket_type, NodeGetBundleItem_structure_type,
    NodeSeparateBundleItem_socket_type, NodeSeparateBundleItem_structure_type,
    NodeStoreBundleItem_socket_type, NodeStoreBundleItem_structure_type, RepeatItem_socket_type,
    SimulationStateItem_socket_type,
};
use pyo3::types::{PyDict, PyList};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::AtomicUsize;
use std::{env, thread};

/// Pins [`SocketItemType`] to the generated schema: every variant must convert to each of the
/// eleven generated enums such that `as_py_name` equals our token. A regeneration that adds,
/// removes, or renames a variant fails here (host-only, no bpy needed).
#[test]
fn socket_item_type_tokens_match_generated_enums() {
    macro_rules! check {
            ($($generated:path),+ $(,)?) => {$(
                for v in SocketItemType::ALL {
                    let g: $generated = v.into();
                    assert_eq!(g.as_py_name(), v.token(), "{v:?} vs {}", stringify!($generated));
                    assert_eq!(SocketItemType::from(g), v, "{v:?} round-trip");
                }
            )+};
        }
    check!(
        GeometryNodeClosureToListItem_socket_type,
        NodeClosureInputItem_socket_type,
        NodeClosureOutputItem_socket_type,
        NodeCombineBundleItem_socket_type,
        NodeEvaluateClosureInputItem_socket_type,
        NodeEvaluateClosureOutputItem_socket_type,
        NodeGetBundleItem_socket_type,
        NodeSeparateBundleItem_socket_type,
        NodeStoreBundleItem_socket_type,
        RepeatItem_socket_type,
        SimulationStateItem_socket_type,
    );
}

/// Same drift pin for [`StructureType`] against the nine generated structure enums.
#[test]
fn structure_type_tokens_match_generated_enums() {
    macro_rules! check {
            ($($generated:path),+ $(,)?) => {$(
                for v in StructureType::ALL {
                    let g: $generated = v.into();
                    assert_eq!(g.as_py_name(), v.token(), "{v:?} vs {}", stringify!($generated));
                    assert_eq!(StructureType::from(g), v, "{v:?} round-trip");
                }
            )+};
        }
    check!(
        GeometryNodeClosureToListItem_structure_type,
        NodeClosureInputItem_structure_type,
        NodeClosureOutputItem_structure_type,
        NodeCombineBundleItem_structure_type,
        NodeEvaluateClosureInputItem_structure_type,
        NodeEvaluateClosureOutputItem_structure_type,
        NodeGetBundleItem_structure_type,
        NodeSeparateBundleItem_structure_type,
        NodeStoreBundleItem_structure_type,
    );
}

fn run_in_fresh_test_process(test_name: &str, child_marker: &str) -> bool {
    if env::var_os(child_marker).is_some() {
        return true;
    }

    test_child::run_exact_child(test_name, child_marker, "1");
    false
}

#[test]
fn cached_node_locator_avoids_repeated_tree_scans() -> Result<()> {
    Python::initialize();
    Python::attach(|py| -> Result<()> {
        let module = PyModule::from_code(
            py,
            c"class RNA:\n    identifier = 'NodeType'\nclass Node:\n    def __init__(self, pointer, calls):\n        self.pointer = pointer\n        self.calls = calls\n        self.bl_rna = RNA()\n    def as_pointer(self):\n        self.calls[0] += 1\n        return self.pointer\nclass Tree:\n    def __init__(self, nodes):\n        self.nodes = nodes\n",
            c"indexed_node_lookup.py",
            c"indexed_node_lookup",
        )?;
        let calls = PyList::new(py, [0])?;
        let node_type = module.getattr(intern!(py, "Node"))?;
        let nodes = PyList::empty(py);
        for pointer in 0..512_u64 {
            nodes.append(node_type.call1((pointer, &calls))?)?;
        }
        let tree = module.getattr(intern!(py, "Tree"))?.call1((nodes,))?;
        let locator = NodeLocator {
            node_pointer: 511,
            rna_identifier: "NodeType".into(),
            index_hint: Arc::new(AtomicUsize::new(usize::MAX)),
        };

        let (index, _) = identity::locate_node(&tree, &locator)?;
        assert_eq!(index, 511);
        let first_scan_calls = calls.get_item(0)?.extract::<usize>()?;
        assert_eq!(first_scan_calls, 512);
        identity::locate_node(&tree, &locator)?;
        assert_eq!(
            calls.get_item(0)?.extract::<usize>()?,
            first_scan_calls + 1,
            "repeated key lookup should inspect the indexed node only"
        );
        Ok(())
    })
}

#[test]
fn collection_generation_sweeps_are_amortized() {
    const SIZE: usize = 4096;
    if !run_in_fresh_test_process(
        "types::nodes::items::tests::collection_generation_sweeps_are_amortized",
        "BLR_NODE_ITEM_SWEEP_COUNTER_CHILD",
    ) {
        return;
    }

    let mut handles = Vec::with_capacity(SIZE);
    for pointer in 0..SIZE {
        handles.push(
            identity::collection_generation(&CollectionIdentity {
                node: NodeIdentity {
                    epoch: 400,
                    owner_session_uid: 401,
                    node_pointer: pointer as u64,
                },
                attribute: CollectionAttribute::Bundle,
            })
            .expect("generation cache available"),
        );
    }
    let cache = identity::COLLECTION_GENERATIONS
        .get()
        .expect("prior collection lookups initialize the generation cache")
        .lock()
        .expect("the isolated sweep test keeps the generation cache unpoisoned");
    let scan_budget = SIZE * 13;
    assert!(
        cache.sweep_scans < scan_budget,
        "{} scans exceeded {scan_budget}",
        cache.sweep_scans
    );
    assert_eq!(cache.generations.len(), SIZE);
    drop(cache);
    drop(handles);
}

#[test]
fn collection_is_empty_reports_state_and_stale_access() -> Result<()> {
    const CHILD: &str = "BLR_NODE_ITEM_IS_EMPTY_CHILD";
    if !run_in_fresh_test_process(
        "types::nodes::items::tests::collection_is_empty_reports_state_and_stale_access",
        CHILD,
    ) {
        return Ok(());
    }

    Python::initialize();
    Python::attach(|py| -> Result<()> {
        use std::ffi::CString;

        let fake_bpy = CString::new(concat!(
            "import sys, types\n",
            "fake_bpy = types.SimpleNamespace()\n",
            "fake_bpy.app = types.SimpleNamespace()\n",
            "fake_bpy.app.version = (5, 2, 2)\n",
            "fake_bpy.app.handlers = types.SimpleNamespace()\n",
            "fake_bpy.app.handlers.load_pre = []\n",
            "fake_bpy.app.handlers.load_post = []\n",
            "fake_bpy.app.handlers.load_post_fail = []\n",
            "def persistent(callback):\n",
            "    callback._bpy_persistent = None\n",
            "    return callback\n",
            "fake_bpy.app.handlers.persistent = persistent\n",
            "fake_bpy.data = types.SimpleNamespace()\n",
            "fake_bpy.ops = types.SimpleNamespace()\n",
            "fake_bpy.ops.wm = types.SimpleNamespace()\n",
            "sys.modules['bpy'] = fake_bpy\n",
        ))
        .expect("fake bpy source has no interior NUL");
        py.run(fake_bpy.as_c_str(), None, None)?;

        let session = runtime::BlenderSession::from_attached(py)?;
        let globals = PyDict::new(py);
        py.run(
                c"import types\ntree = types.SimpleNamespace(session_uid=41, nodes=[])\nnode = types.SimpleNamespace(id_data=tree, as_pointer=lambda: 42, bl_rna=types.SimpleNamespace(identifier='NodeCombineBundle'), bundle_items=[])\ntree.nodes.append(node)\n",
                Some(&globals),
                None,
            )?;
        let node = globals
            .get_item("node")?
            .ok_or_else(|| BlError::ValueError("test node was not created".into()))?;
        let collection =
            NodeItemCollection::from_node(&node, "bundle_items", ItemKind::NodeCombineBundle)?;
        let access = session.access(py)?;

        assert!(collection.is_empty(access)?, "new collection starts empty");
        node.getattr("bundle_items")?
            .call_method1("append", (py.None(),))?;
        assert_eq!(collection.len(access)?, 1);
        assert!(
            !collection.is_empty(access)?,
            "appended item makes collection nonempty"
        );

        let handlers = py.import("bpy")?.getattr("app")?.getattr("handlers")?;
        handlers.getattr("load_pre")?.get_item(0)?.call0()?;
        handlers.getattr("load_post")?.get_item(0)?.call0()?;
        assert!(
            matches!(
                collection.is_empty(access),
                Err(BlError::StaleDocument { .. })
            ),
            "document transition makes collection stale"
        );
        Ok(())
    })?;
    Ok(())
}

#[test]
fn poisoned_generation_cache_fails_closed() -> Result<()> {
    const CHILD: &str = "BLR_NODE_ITEM_CACHE_POISON_CHILD";
    if !run_in_fresh_test_process(
        "types::nodes::items::tests::poisoned_generation_cache_fails_closed",
        CHILD,
    ) {
        return Ok(());
    }

    Python::initialize();
    Python::attach(|py| -> Result<()> {
        use std::ffi::CString;

        let fake_bpy = CString::new(concat!(
            "import sys, types\n",
            "fake_bpy = types.SimpleNamespace()\n",
            "fake_bpy.app = types.SimpleNamespace()\n",
            "fake_bpy.app.version = (5, 2, 2)\n",
            "fake_bpy.app.handlers = types.SimpleNamespace()\n",
            "fake_bpy.app.handlers.load_pre = []\n",
            "fake_bpy.app.handlers.load_post = []\n",
            "fake_bpy.app.handlers.load_post_fail = []\n",
            "def persistent(callback):\n",
            "    callback._bpy_persistent = None\n",
            "    return callback\n",
            "fake_bpy.app.handlers.persistent = persistent\n",
            "fake_bpy.data = types.SimpleNamespace()\n",
            "fake_bpy.ops = types.SimpleNamespace()\n",
            "fake_bpy.ops.wm = types.SimpleNamespace()\n",
            "sys.modules['bpy'] = fake_bpy\n",
        ))
        .expect("fake bpy source has no interior NUL");
        py.run(fake_bpy.as_c_str(), None, None)?;
        let session = runtime::BlenderSession::from_attached(py)?;
        assert_eq!(session.current_document_epoch()?, 1);

        let identity = CollectionIdentity {
            node: NodeIdentity {
                epoch: 1,
                owner_session_uid: 171,
                node_pointer: 172,
            },
            attribute: CollectionAttribute::Bundle,
        };
        let issued = identity::collection_generation(&identity)?;
        let cache = identity::COLLECTION_GENERATIONS
            .get()
            .expect("lookup initializes generation cache");
        let poisoner = thread::spawn(move || {
            let _guard = cache.lock().expect("cache starts unpoisoned");
            panic!("poison node item generation cache");
        });
        assert!(poisoner.join().is_err(), "poisoner thread panics");

        assert!(
            matches!(
                identity::collection_generation(&identity),
                Err(BlError::DependencyError(_))
            ),
            "poisoned cache rejects generation lookup"
        );
        assert!(
            matches!(
                identity::invalidate_node_generations(&identity.node),
                Err(BlError::DependencyError(_))
            ),
            "poisoned cache rejects node invalidation"
        );
        assert_eq!(issued.current(), 0, "poison must not mutate issued cells");
        assert!(
            matches!(
                session.current_document_epoch(),
                Err(BlError::DependencyError(_))
            ),
            "poisoned cache fails document epoch lookup"
        );
        Ok(())
    })?;
    Ok(())
}

#[test]
fn collection_generations_are_independent() {
    let first = CollectionGeneration::default();
    let second = CollectionGeneration::default();

    assert_eq!(first.current(), 0);
    assert_eq!(second.current(), 0);
    assert_eq!(
        first
            .bump()
            .expect("first generation increment should not overflow"),
        1
    );
    assert_eq!(first.current(), 1);
    assert_eq!(second.current(), 0);
    assert_eq!(
        second
            .bump()
            .expect("second generation increment should not overflow"),
        1
    );
    assert_eq!(first.current(), 1);
    assert_eq!(second.current(), 1);
}

#[test]
fn collection_generation_bumps_are_atomic_under_contention() {
    const THREADS: usize = 8;
    const BUMPS_PER_THREAD: usize = 1_000;
    let generation = CollectionGeneration::default();

    thread::scope(|scope| {
        for _ in 0..THREADS {
            scope.spawn(|| {
                for _ in 0..BUMPS_PER_THREAD {
                    generation
                        .bump()
                        .expect("bounded generation increment should not overflow");
                }
            });
        }
    });

    assert_eq!(generation.current(), (THREADS * BUMPS_PER_THREAD) as u64);
}

#[test]
fn collection_generation_overflow_does_not_mutate_state() {
    let generation = CollectionGeneration::default();
    generation.current.store(u64::MAX, Ordering::Relaxed);

    let error = generation
        .bump()
        .expect_err("maximum generation must overflow");

    assert!(
        error.to_string().contains("generation overflowed"),
        "overflow error reports generation exhaustion"
    );
    assert_eq!(generation.current(), u64::MAX);
}

#[test]
fn collection_identity_is_stable_per_node_and_attribute() {
    if !run_in_fresh_test_process(
        "types::nodes::items::tests::collection_identity_is_stable_per_node_and_attribute",
        "BLR_NODE_ITEM_COLLECTION_IDENTITY_CHILD",
    ) {
        return;
    }

    let node = NodeIdentity {
        epoch: 1,
        owner_session_uid: 7,
        node_pointer: 11,
    };
    let bundle = CollectionIdentity {
        node: node.clone(),
        attribute: CollectionAttribute::Bundle,
    };
    let same_bundle = CollectionIdentity {
        node: node.clone(),
        attribute: CollectionAttribute::Bundle,
    };
    let input = CollectionIdentity {
        node: node.clone(),
        attribute: CollectionAttribute::Input,
    };
    let other_node = NodeIdentity {
        node_pointer: 12,
        ..node.clone()
    };
    let other_owner = CollectionIdentity {
        node: other_node,
        attribute: CollectionAttribute::Bundle,
    };

    let bundle_generation =
        identity::collection_generation(&bundle).expect("generation cache available");
    let same_generation =
        identity::collection_generation(&same_bundle).expect("generation cache available");
    let input_generation =
        identity::collection_generation(&input).expect("generation cache available");
    let other_generation =
        identity::collection_generation(&other_owner).expect("generation cache available");

    assert!(
        Arc::ptr_eq(&bundle_generation, &same_generation),
        "same node and attribute share generation"
    );
    assert!(
        !Arc::ptr_eq(&bundle_generation, &input_generation),
        "different attribute has separate generation"
    );
    assert!(
        !Arc::ptr_eq(&bundle_generation, &other_generation),
        "different node has separate generation"
    );
    bundle_generation
        .bump()
        .expect("bundle generation increment should not overflow");
    assert_eq!(same_generation.current(), 1);
    assert_eq!(input_generation.current(), 0);
    assert_eq!(other_generation.current(), 0);
}

#[test]
fn dropped_collections_do_not_accumulate_generation_entries() {
    if !run_in_fresh_test_process(
        "types::nodes::items::tests::dropped_collections_do_not_accumulate_generation_entries",
        "BLR_NODE_ITEM_DROPPED_COLLECTIONS_CHILD",
    ) {
        return;
    }

    // Distinct synthetic owners, far from any real pointer, released before the next lookup.
    for owner in 0..64_usize {
        let identity = CollectionIdentity {
            node: NodeIdentity {
                epoch: 1,
                owner_session_uid: 7,
                node_pointer: (usize::MAX - 1_000 - owner) as u64,
            },
            attribute: CollectionAttribute::State,
        };
        drop(identity::collection_generation(&identity).expect("generation cache available"));
    }

    // A sweep is due after 64 misses, including the 64th distinct collection.
    let live = identity::collection_generation(&CollectionIdentity {
        node: NodeIdentity {
            epoch: 1,
            owner_session_uid: 7,
            node_pointer: (usize::MAX - 2_000) as u64,
        },
        attribute: CollectionAttribute::State,
    })
    .expect("generation cache available");
    let cache = identity::COLLECTION_GENERATIONS
        .get()
        .expect("the map exists after the lookups above")
        .lock()
        .expect("generation cache available");
    let dead = cache
        .generations
        .values()
        .filter(|weak| weak.strong_count() == 0)
        .count();

    assert_eq!(dead, 1, "the sweep left {dead} dead map entries");
    assert_eq!(cache.generations.len(), 2);
    assert_eq!(cache.by_node.len(), 2, "the node index follows the sweep");
    assert_eq!(live.current(), 0);
}

#[test]
fn generation_snapshot_becomes_stale_before_the_next_access() {
    let generation = CollectionGeneration::default();
    let snapshot = generation
        .bump()
        .expect("initial generation snapshot should not overflow");

    assert_eq!(snapshot, generation.current());
    generation
        .bump()
        .expect("next generation snapshot should not overflow");
    assert_ne!(snapshot, generation.current());
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the embedded Python fake node and child-process preflight read as one scenario"
)]
fn failed_item_creation_preflight_preserves_existing_keys() -> Result<()> {
    use std::ffi::CString;

    const CHILD: &str = "BLR_NODE_ITEM_PREFLIGHT_KEY_CHILD";
    if !run_in_fresh_test_process(
        "types::nodes::items::tests::failed_item_creation_preflight_preserves_existing_keys",
        CHILD,
    ) {
        return Ok(());
    }

    let _python = test_tracing::python_test_lock();
    Python::initialize();
    Python::attach(|py| -> Result<()> {
        let fake_bpy = CString::new(concat!(
            "import sys, types\n",
            "fake_bpy = types.SimpleNamespace()\n",
            "fake_bpy.app = types.SimpleNamespace()\n",
            "fake_bpy.app.version = (5, 2, 2)\n",
            "fake_bpy.app.handlers = types.SimpleNamespace()\n",
            "fake_bpy.app.handlers.load_pre = []\n",
            "fake_bpy.app.handlers.load_post = []\n",
            "fake_bpy.app.handlers.load_post_fail = []\n",
            "def persistent(callback):\n",
            "    callback._bpy_persistent = None\n",
            "    return callback\n",
            "fake_bpy.app.handlers.persistent = persistent\n",
            "fake_bpy.data = types.SimpleNamespace()\n",
            "fake_bpy.ops = types.SimpleNamespace()\n",
            "sys.modules['bpy'] = fake_bpy\n",
        ))
        .expect("fake bpy source has no interior NUL");
        py.run(fake_bpy.as_c_str(), None, None)?;

        let session = runtime::BlenderSession::from_attached(py)?;
        let access = session.access(py)?;
        let globals = PyDict::new(py);
        let node_source = CString::new(
            r"from types import SimpleNamespace
class FakeItem:
    def __init__(self):
        self.name = 'existing'
        self.socket_type = 'FLOAT'
        self.pointer = 303
        self.fail_name = False
    def __getattribute__(self, name):
        if name == 'name' and object.__getattribute__(self, 'fail_name'):
            raise RuntimeError('injected item identity preflight failure')
        return object.__getattribute__(self, name)
    def as_pointer(self):
        return self.pointer
class FakeCollection(list):
    def __init__(self):
        super().__init__([FakeItem()])
        self.new_calls = 0
    def new(self, socket_type, name):
        self.new_calls += 1
        item = FakeItem()
        item.name = name
        item.socket_type = socket_type
        item.pointer = 404
        self.append(item)
        return item
class FakeTree:
    session_uid = 202
class FakeNode:
    def __init__(self, tree):
        self.id_data = tree
        self.bl_rna = SimpleNamespace(identifier='NodeCombineBundle')
        self.bundle_items = FakeCollection()
    def as_pointer(self):
        return 101
tree = FakeTree()
node = FakeNode(tree)
tree.nodes = [node]
",
        )
        .expect("fake node source has no interior NUL");
        py.run(node_source.as_c_str(), Some(&globals), None)?;
        let node = globals
            .get_item("node")?
            .ok_or_else(|| BlError::ValueError("fake node was not created".into()))?;
        let collection =
            collection::items_collection(&node, "bundle_items", ItemKind::NodeCombineBundle)?;
        let key = collection
            .get(access, 0)?
            .ok_or_else(|| BlError::ValueError("fake item key was not created".into()))?;
        let item = node.getattr(intern!(py, "bundle_items"))?.get_item(0)?;
        item.setattr(intern!(py, "fail_name"), true)?;

        let result = key::items_new(
            access,
            &node,
            py,
            "bundle_items",
            SocketItemType::Float,
            "new",
            ItemKind::NodeCombineBundle,
        );
        assert!(
            result.is_err(),
            "injected snapshot read must fail preflight"
        );
        assert_eq!(
            node.getattr(intern!(py, "bundle_items"))?
                .getattr(intern!(py, "new_calls"))?
                .extract::<usize>()?,
            0,
            "preflight failure must not dispatch collection.new"
        );

        item.setattr(intern!(py, "fail_name"), false)?;
        assert_eq!(
            key.name(access)?,
            "existing",
            "read-only preflight failure must preserve existing keys"
        );
        Ok(())
    })
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "the embedded Python fake and every post-new failure position form one sweep"
)]
fn item_creation_arms_exact_cleanup_before_every_post_new_failure() -> Result<()> {
    use pyo3::types::PyDict;
    use std::ffi::CString;

    let _python = test_tracing::python_test_lock();
    Python::initialize();
    Python::attach(|py| -> Result<()> {
        let modes = [
            ("pointer", 2),
            ("iteration_after", 2),
            ("iteration_exact", 2),
            ("iteration_index", 2),
            ("wrong_type", 2),
            ("collateral", 4),
            ("preexisting_return", 3),
            ("none", 3),
        ];
        for (mode, expected_len) in modes {
            let globals = PyDict::new(py);
            let source = CString::new(format!(
                r"class FakeItem:
    def __init__(self, pointer, socket_type='Float', fail_pointer=False, name='item'):
        self.pointer = pointer
        self.socket_type = socket_type
        self.fail_pointer = fail_pointer
        self.name = name
    def as_pointer(self):
        if self.fail_pointer:
            raise RuntimeError('injected item pointer failure')
        return self.pointer

class FakeItems:
    def __init__(self):
        self.items = [FakeItem(1, name='one'), FakeItem(2, name='two')]
        self.mode = {mode:?}
        self.iteration = 0
    def __iter__(self):
        self.iteration += 1
        if self.mode == 'iteration_after' and self.iteration == 2:
            raise RuntimeError('injected collection iteration failure')
        if self.mode == 'iteration_exact' and self.iteration == 3:
            raise RuntimeError('injected collection iteration failure')
        if self.mode == 'iteration_index' and self.iteration == 4:
            raise RuntimeError('injected collection iteration failure')
        return iter(self.items)
    def new(self, socket_type, name):
        created = FakeItem(3, 'Int' if self.mode == 'wrong_type' else socket_type,
                           self.mode == 'pointer', name='created')
        self.items.append(created)
        if self.mode == 'collateral':
            self.items.append(FakeItem(4, name='collateral'))
        if self.mode == 'preexisting_return':
            return self.items[0]
        if self.mode == 'none':
            return None
        return created
    def remove(self, item):
        self.items.remove(item)

collection = FakeItems()
"
            ))
            .expect("fake item source has no interior NUL");
            py.run(source.as_c_str(), Some(&globals), None)?;
            let collection = globals
                .get_item("collection")?
                .ok_or_else(|| BlError::ValueError("fake item collection missing".into()))?;
            let before = identity::collection_item_identities(&collection)?;
            let result = transaction::run("fake add node item", |runner| {
                let created = runner.irreversible_step(|| {
                    let result = collection.call_method1(intern!(py, "new"), ("Float", "created"));
                    Ok(result?)
                })?;
                if created.is_none() {
                    return Err(BlError::ValueError(
                        "node item collection new() returned no item".into(),
                    ));
                }
                let rollback_collection = collection.clone();
                let rollback_item = created.clone().unbind();
                let rollback_expected = before.clone();
                runner.register_rollback(move || {
                    identity::remove_created_item(
                        &rollback_collection,
                        &rollback_item,
                        &rollback_expected,
                        || Ok(()),
                    )
                });

                let returned_pointer =
                    runner.non_restorable_step(|| identity::item_pointer(&created))?;
                let returned_identity =
                    runner.non_restorable_step(|| identity::item_identity(&created))?;
                let after = runner
                    .non_restorable_step(|| identity::collection_item_identities(&collection))?;
                runner.non_restorable_step(|| {
                    identity::validate_item_creation(&before, &after, &returned_identity)?;
                    identity::exact_created_item(
                        &collection,
                        &before,
                        &returned_identity,
                        Some(returned_pointer),
                    )?;
                    Ok(())
                })?;
                runner.non_restorable_step(|| {
                    let socket_type: String =
                        created.getattr(intern!(py, "socket_type"))?.extract()?;
                    if socket_type != "Float" {
                        return Err(BlError::ValueError(
                            "injected socket type readback mismatch".into(),
                        ));
                    }
                    identity::collection_item_index(&collection, &created).map(|_| ())
                })?;
                Ok(())
            });

            let Err(error) = result else {
                panic!("failure mode {mode} must fail");
            };
            assert_eq!(
                collection.getattr(intern!(py, "items"))?.len()?,
                expected_len,
                "failure mode {mode} left an unexpected item delta"
            );
            if expected_len == 2 {
                assert!(
                    contains_partial_mutation(&error),
                    "failure mode {mode} must preserve structural uncertainty"
                );
            }
        }
        Ok(())
    })
}

#[test]
fn stale_key_rejects_before_injected_python_item_access() {
    let _python = test_tracing::python_test_lock();
    Python::initialize();
    Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            py.run(
                c"calls = []\nclass Trap:\n    def __getattribute__(self, name):\n        calls.append(name)\n        return object.__getattribute__(self, name)\ntrap = Trap()\n",
                Some(&globals),
                None,
            )?;
            let owner_tree = globals
                .get_item("trap")?
                .ok_or_else(|| BlError::ValueError("test trap was not created".into()))?
                .unbind();
            let identity = NodeIdentity {
                epoch: 101,
                owner_session_uid: 102,
                node_pointer: 103,
            };
            let collection_identity = CollectionIdentity {
                node: identity.clone(),
                attribute: CollectionAttribute::Bundle,
            };
            let state = identity::collection_generation(&collection_identity).expect("generation cache available");
            let key = NodeItemKey {
                owner_tree,
                locator: NodeLocator {
                    node_pointer: identity.node_pointer,
                    rna_identifier: "NodeCombineBundle".into(),
                    index_hint: Arc::new(AtomicUsize::new(usize::MAX)),
                },
                collection_identity,
                generation: state.current(),
                state: Arc::clone(&state),
                index: 0,
                kind: ItemKind::NodeCombineBundle,
            };

            // A document transition is rejected before the generation lookup as well as before
            // any Python attribute access.
            assert!(key
                .item_at_epoch(py, ItemCapability::Name, identity.epoch + 1)
                .is_err(), "key rejects a different document epoch");
            let calls = globals
                .get_item("calls")?
                .ok_or_else(|| BlError::ValueError("test call counter was not created".into()))?;
            assert_eq!(calls.len()?, 0);

            // Simulate a safe collection mutation. The key retains its Arc, but its snapshot is
            // stale; `item_at_epoch` must return before even reading an attribute on the trap.
            state.bump()?;
            assert!(key
                .item_at_epoch(py, ItemCapability::Name, identity.epoch)
                .is_err(), "key rejects a stale generation");
            let calls = globals
                .get_item("calls")?
                .ok_or_else(|| BlError::ValueError("test call counter was not created".into()))?;
            assert_eq!(calls.len()?, 0);
            Ok(())
        })
        .expect("stale-key ordering test should run");
}

#[test]
fn stale_key_rejects_before_python_after_real_runtime_epoch_advance() {
    if !run_in_fresh_test_process(
        "types::nodes::items::tests::stale_key_rejects_before_python_after_real_runtime_epoch_advance",
        "BLR_NODE_ITEM_REAL_RUNTIME_STALE_KEY_CHILD",
    ) {
        return;
    }

    let _python = test_tracing::python_test_lock();
    Python::initialize();
    Python::attach(identity::stale_key_runtime_oracle_impl)
        .expect("real-runtime stale-key ordering test should run");
}

#[test]
fn stale_collection_rejects_before_injected_python_node_access() {
    let _python = test_tracing::python_test_lock();
    Python::initialize();
    Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            py.run(
                c"calls = []\nclass Trap:\n    def __getattribute__(self, name):\n        calls.append(name)\n        return object.__getattribute__(self, name)\ntrap = Trap()\n",
                Some(&globals),
                None,
            )?;
            let owner_tree = globals
                .get_item("trap")?
                .ok_or_else(|| BlError::ValueError("test trap was not created".into()))?
                .unbind();
            let identity = NodeIdentity {
                // No live document can legitimately use this sentinel epoch. The check still
                // fails closed if the process runtime is unavailable or transitioning.
                epoch: u64::MAX,
                owner_session_uid: 202,
                node_pointer: 203,
            };
            let collection_identity = CollectionIdentity {
                node: identity.clone(),
                attribute: CollectionAttribute::Bundle,
            };
            let generation = identity::collection_generation(&collection_identity).expect("generation cache available");
            let collection = NodeItemCollection {
                owner_tree,
                locator: NodeLocator {
                    node_pointer: identity.node_pointer,
                    rna_identifier: "NodeCombineBundle".into(),
                    index_hint: Arc::new(AtomicUsize::new(usize::MAX)),
                },
                collection_identity,
                generation,
                kind: ItemKind::NodeCombineBundle,
            };

            assert!(collection.node(py).is_err(), "stale collection rejects node access");
            let calls = globals
                .get_item("calls")?
                .ok_or_else(|| BlError::ValueError("test call counter was not created".into()))?;
            assert_eq!(calls.len()?, 0, "stale collection touched Python before epoch check");
            Ok(())
        })
        .expect("stale-collection ordering test should run");
}

fn all_item_family_cases() -> [(ItemKind, CollectionAttribute, &'static str); 9] {
    [
        (
            ItemKind::GeometryNodeClosureToList,
            CollectionAttribute::List,
            "GeometryNodeClosureToList",
        ),
        (
            ItemKind::NodeClosureInput,
            CollectionAttribute::Input,
            "NodeClosureOutput",
        ),
        (
            ItemKind::NodeClosureOutput,
            CollectionAttribute::Output,
            "NodeClosureOutput",
        ),
        (
            ItemKind::NodeCombineBundle,
            CollectionAttribute::Bundle,
            "NodeCombineBundle",
        ),
        (
            ItemKind::NodeEvaluateClosureInput,
            CollectionAttribute::Input,
            "NodeEvaluateClosure",
        ),
        (
            ItemKind::NodeEvaluateClosureOutput,
            CollectionAttribute::Output,
            "NodeEvaluateClosure",
        ),
        (
            ItemKind::NodeSeparateBundle,
            CollectionAttribute::Bundle,
            "NodeSeparateBundle",
        ),
        (
            ItemKind::Repeat,
            CollectionAttribute::Repeat,
            "GeometryNodeRepeatOutput",
        ),
        (
            ItemKind::SimulationState,
            CollectionAttribute::State,
            "GeometryNodeSimulationOutput",
        ),
    ]
}

#[test]
fn every_item_family_shares_generation_and_rejects_stale_before_python() {
    let _python = test_tracing::python_test_lock();
    Python::initialize();
    Python::attach(|py| -> Result<()> {
            let globals = PyDict::new(py);
            py.run(
                c"calls = []\nclass Trap:\n    def __getattribute__(self, name):\n        calls.append(name)\n        return object.__getattribute__(self, name)\ntrap = Trap()\n",
                Some(&globals),
                None,
            )?;
            let owner_tree = globals
                .get_item("trap")?
                .ok_or_else(|| BlError::ValueError("test trap was not created".into()))?
                .unbind();

            for (offset, (kind, attribute, rna_identifier)) in
                all_item_family_cases().into_iter().enumerate()
            {
                assert_eq!(kind.node_rna_identifier(), rna_identifier, "family {kind:?}");
                let identity = NodeIdentity {
                    epoch: 9_000 + offset as u64,
                    owner_session_uid: 10_000
                        + i64::try_from(offset).expect("matrix offset fits in i64"),
                    node_pointer: 11_000 + offset as u64,
                };
                let collection_identity = CollectionIdentity {
                    node: identity.clone(),
                    attribute,
                };
                let state = identity::collection_generation(&collection_identity).expect("generation cache available");
                let same_state = identity::collection_generation(&collection_identity).expect("generation cache available");
                assert!(Arc::ptr_eq(&state, &same_state), "family {kind:?}");
                let key = NodeItemKey {
                    owner_tree: owner_tree.clone_ref(py),
                    locator: NodeLocator {
                        node_pointer: identity.node_pointer,
                        rna_identifier: rna_identifier.to_string(),
                        index_hint: Arc::new(AtomicUsize::new(usize::MAX)),
                    },
                    collection_identity,
                    generation: state.current(),
                    state: Arc::clone(&state),
                    index: 0,
                    kind,
                };

                assert!(key
                    .item_at_epoch(py, ItemCapability::Name, identity.epoch + 1)
                    .is_err(), "item family rejects a different document epoch");
                let calls = globals
                    .get_item("calls")?
                    .ok_or_else(|| BlError::ValueError("test call counter was not created".into()))?;
                assert_eq!(calls.len()?, 0, "family {kind:?} touched Python before epoch check");

                state.bump()?;
                assert!(key
                    .item_at_epoch(py, ItemCapability::Name, identity.epoch)
                    .is_err(), "item family rejects a stale generation");
                let calls = globals
                    .get_item("calls")?
                    .ok_or_else(|| BlError::ValueError("test call counter was not created".into()))?;
                assert_eq!(calls.len()?, 0, "family {kind:?} touched Python before generation check");
            }
            Ok(())
        })
        .expect("item-family stale ordering test should run");
}

#[derive(Debug, Default, PartialEq, Eq)]
struct FakeItemCollection {
    items: Vec<u32>,
    step: usize,
    fail_at: usize,
}

fn fake_item_step(
    state: &mut FakeItemCollection,
    mutate: impl FnOnce(&mut Vec<u32>),
) -> Result<()> {
    let step = state.step;
    state.step += 1;
    mutate(&mut state.items);
    if step == state.fail_at {
        Err(BlError::ValueError(format!("fake item step {step} failed")))
    } else {
        Ok(())
    }
}

fn contains_partial_mutation(error: &BlError) -> bool {
    match error {
        BlError::PartialMutation { .. } => true,
        BlError::PrimaryAndCleanup { primary, cleanup } => {
            contains_partial_mutation(primary) || contains_partial_mutation(cleanup)
        }
        BlError::BuilderUninitializedFieldError(_)
        | BlError::DependencyError(_)
        | BlError::IoError(_)
        | BlError::PyError(_)
        | BlError::TypeError(_)
        | BlError::ResourceClosed { .. }
        | BlError::WrongOwner { .. }
        | BlError::StaleDocument { .. }
        | BlError::PrimaryAndValidation { .. }
        | BlError::OperatorOutcome(_)
        | BlError::OperatorAdapter(_)
        | BlError::ValueError(_) => false,
    }
}

#[test]
fn item_mutation_failure_at_each_step_is_exact_or_truthfully_partial() {
    // A successful `new` has an exact inverse registered before its fallible read-back. The
    // first failure has no returned identity and is therefore partial; the second restores
    // the exact item.
    for fail_at in 0..2 {
        let state = Rc::new(RefCell::new(FakeItemCollection {
            items: vec![1, 2],
            fail_at,
            ..FakeItemCollection::default()
        }));
        let result = transaction::run("fake add node item", |runner| {
            let state_for_new = Rc::clone(&state);
            let created = runner.irreversible_step(|| {
                let mut state = state_for_new.borrow_mut();
                fake_item_step(&mut state, |items| items.push(3)).map(|()| 3_u32)
            })?;
            let rollback_state = Rc::clone(&state);
            runner.register_rollback(move || {
                let mut state = rollback_state.borrow_mut();
                state.items.retain(|item| *item != created);
                Ok(())
            });
            let state_for_readback = Rc::clone(&state);
            runner.non_restorable_step(|| {
                let mut state = state_for_readback.borrow_mut();
                fake_item_step(&mut state, |_| {})
            })?;
            Ok(())
        });
        let error = result.expect_err("failure must fail");
        assert!(
            contains_partial_mutation(&error),
            "failed item mutation reports partial state"
        );
        if fail_at == 1 {
            assert_eq!(
                state.borrow().items,
                vec![1, 2],
                "new leaked at step {fail_at}"
            );
        } else {
            assert_eq!(state.borrow().items, vec![1, 2, 3]);
        }
    }

    // Remove, clear, and move have no reliable inverse after Blender reports an uncertain
    // mutation. Every failure is consequently surfaced as structural PartialMutation.
    for operation in ["remove", "clear", "move"] {
        for fail_at in 0..2 {
            let state = Rc::new(RefCell::new(FakeItemCollection {
                items: vec![1, 2, 3],
                fail_at,
                ..FakeItemCollection::default()
            }));
            let state_for_operation = Rc::clone(&state);
            let result = transaction::run("fake node item mutation", |runner| {
                runner.irreversible_step(|| {
                    let mut state = state_for_operation.borrow_mut();
                    fake_item_step(&mut state, |items| match operation {
                        "remove" => {
                            items.remove(1);
                        }
                        "clear" => items.clear(),
                        "move" => {
                            let item = items.remove(0);
                            items.push(item);
                        }
                        _ => unreachable!(),
                    })
                })?;
                runner.non_restorable_step(|| {
                    Err(BlError::ValueError("fake postcondition failed".to_string()))
                })?;
                Ok(())
            });
            let Err(error) = result else {
                panic!("{operation} failure at step {fail_at}");
            };
            assert!(
                contains_partial_mutation(&error),
                "{operation} failure at step {fail_at} was not partial"
            );
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PropertyFailure {
    Success,
    BeforeWrite,
    AfterWrite,
    AfterWriteReadbackError,
    ReadbackMismatch,
    ReadbackError,
    RestoreError,
    RestoreReadbackMismatch,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct FakeProperty {
    value: &'static str,
    restore_attempts: usize,
}

fn contains_error_text(error: &BlError, expected: &str) -> bool {
    match error {
        BlError::PrimaryAndCleanup { primary, cleanup } => {
            contains_error_text(primary, expected) || contains_error_text(cleanup, expected)
        }
        other @ (BlError::BuilderUninitializedFieldError(_)
        | BlError::DependencyError(_)
        | BlError::IoError(_)
        | BlError::PyError(_)
        | BlError::TypeError(_)
        | BlError::ResourceClosed { .. }
        | BlError::WrongOwner { .. }
        | BlError::StaleDocument { .. }
        | BlError::PrimaryAndValidation { .. }
        | BlError::PartialMutation { .. }
        | BlError::OperatorOutcome(_)
        | BlError::OperatorAdapter(_)
        | BlError::ValueError(_)) => other.to_string().contains(expected),
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "table-driven failure positions share one fake property and reservation setup"
)]
fn property_setter_failure_positions_preserve_state_and_invalidation_truth() {
    static NEXT_PROPERTY_RESERVATION: AtomicU64 = AtomicU64::new(1);

    use std::sync::atomic::AtomicU64;

    const CHILD: &str = "BLR_NODE_PROPERTY_RESERVATION_CHILD";
    if env::var_os(CHILD).is_none() {
        // Other session tests legitimately clear the process-wide reservation cache.
        // Keep this transaction's reservation assertions in a fresh process.
        test_child::run_exact_child(
            "types::nodes::items::tests::property_setter_failure_positions_preserve_state_and_invalidation_truth",
            CHILD,
            "1",
        );
        return;
    }

    let cases = [
        (PropertyFailure::Success, true, true),
        (PropertyFailure::BeforeWrite, false, true),
        (PropertyFailure::AfterWrite, false, true),
        (PropertyFailure::AfterWriteReadbackError, false, true),
        (PropertyFailure::ReadbackMismatch, false, true),
        (PropertyFailure::ReadbackError, false, true),
        (PropertyFailure::RestoreError, false, true),
        (PropertyFailure::RestoreReadbackMismatch, false, true),
    ];

    for (failure, should_succeed, should_invalidate) in cases {
        let state = Rc::new(RefCell::new(FakeProperty {
            value: "old",
            ..FakeProperty::default()
        }));
        let reservation_key = NEXT_PROPERTY_RESERVATION.fetch_add(1, Ordering::Relaxed);
        let reservation = EvaluatedMeshReservation::reserve(
            50,
            51,
            usize::try_from(reservation_key).expect("reservation key fits usize"),
        )
        .expect("property test reservation");

        let set_state = Rc::clone(&state);
        let read_old_state = Rc::clone(&state);
        let read_new_state = Rc::clone(&state);
        let restore_state = Rc::clone(&state);
        let verify_restore_state = Rc::clone(&state);
        let result = key::set_item_property(
            "fake node item property",
            || Ok(()),
            move || {
                let mut state = set_state.borrow_mut();
                if failure == PropertyFailure::BeforeWrite {
                    return Err(BlError::ValueError("setter failed before write".into()));
                }
                state.value = "new";
                if matches!(
                    failure,
                    PropertyFailure::AfterWrite
                        | PropertyFailure::AfterWriteReadbackError
                        | PropertyFailure::RestoreError
                ) {
                    Err(BlError::ValueError("setter failed after write".into()))
                } else {
                    Ok(())
                }
            },
            move || {
                if matches!(
                    failure,
                    PropertyFailure::ReadbackError | PropertyFailure::AfterWriteReadbackError
                ) {
                    return Err(BlError::ValueError("property readback failed".into()));
                }
                Ok(read_old_state.borrow().value == "old")
            },
            move || {
                if failure == PropertyFailure::ReadbackError {
                    return Err(BlError::ValueError("property readback failed".into()));
                }
                Ok(!matches!(
                    failure,
                    PropertyFailure::ReadbackMismatch | PropertyFailure::RestoreReadbackMismatch
                ) && read_new_state.borrow().value == "new")
            },
            move || {
                let mut state = restore_state.borrow_mut();
                state.restore_attempts += 1;
                if failure == PropertyFailure::RestoreError {
                    return Err(BlError::ValueError("property restore failed".into()));
                }
                state.value = "old";
                Ok(())
            },
            move || {
                Ok(failure != PropertyFailure::RestoreReadbackMismatch
                    && verify_restore_state.borrow().value == "old")
            },
        );

        assert_eq!(
            result.is_ok(),
            should_succeed,
            "failure position {failure:?}"
        );
        let state = state.borrow();
        match failure {
            PropertyFailure::Success => {
                assert_eq!(state.value, "new");
                assert_eq!(state.restore_attempts, 0);
            }
            PropertyFailure::BeforeWrite => {
                assert_eq!(state.value, "old");
                assert_eq!(state.restore_attempts, 0);
                assert!(
                    matches!(result, Err(BlError::ValueError(_))),
                    "pre-write failure preserves its value error"
                );
            }
            PropertyFailure::RestoreError => {
                assert_eq!(state.value, "new");
                assert_eq!(state.restore_attempts, 1);
                assert!(
                    matches!(result, Err(BlError::PrimaryAndCleanup { .. })),
                    "restore error pairs primary and cleanup failures"
                );
                assert!(
                    contains_error_text(
                        &result.expect_err("restore failure must fail"),
                        "property restore failed"
                    ),
                    "restore error is preserved in paired failure"
                );
            }
            PropertyFailure::RestoreReadbackMismatch => {
                assert_eq!(state.value, "old");
                assert_eq!(state.restore_attempts, 1);
                assert!(
                    matches!(result, Err(BlError::PrimaryAndCleanup { .. })),
                    "restore mismatch pairs primary and cleanup failures"
                );
                assert!(
                    contains_error_text(
                        &result.expect_err("restore readback failure must fail"),
                        "rollback readback mismatch"
                    ),
                    "restore readback mismatch is preserved in paired failure"
                );
            }
            _ => {
                assert_eq!(state.value, "old");
                assert_eq!(state.restore_attempts, 1);
                let error = result.expect_err("property failure must fail");
                assert!(
                    contains_partial_mutation(&error),
                    "property failure reports partial state"
                );
            }
        }
        drop(state);
        let Err(duplicate) = EvaluatedMeshReservation::reserve(
            50,
            51,
            usize::try_from(reservation_key).expect("reservation key fits usize"),
        ) else {
            panic!("the original reservation must still own the test key");
        };
        let duplicate_message = duplicate.to_string();
        if should_invalidate {
            assert!(
                duplicate_message.contains("invalidated by a dependency-graph change"),
                "failure position {failure:?} did not poison the reservation: {duplicate_message}"
            );
        } else {
            assert!(
                duplicate_message.contains("already has an outstanding"),
                "unexpected reservation state for failure position {failure:?}: {duplicate_message}"
            );
        }
        drop(reservation);
    }

    // A preflight rejection never dispatches the setter, so unrelated reservations survive.
    let preflight_key = NEXT_PROPERTY_RESERVATION.fetch_add(1, Ordering::Relaxed);
    let reservation = EvaluatedMeshReservation::reserve(
        50,
        51,
        usize::try_from(preflight_key).expect("reservation key fits usize"),
    )
    .expect("preflight reservation");
    let preflight: Result<()> = Err(BlError::ValueError("preflight rejected".into()));
    assert!(
        preflight.is_err(),
        "preflight rejection fails before reservation mutation"
    );
    let Err(duplicate) = EvaluatedMeshReservation::reserve(
        50,
        51,
        usize::try_from(preflight_key).expect("reservation key fits usize"),
    ) else {
        panic!("preflight reservation must still own its test key");
    };
    assert!(
        duplicate.to_string().contains("already has an outstanding"),
        "preflight preserves unrelated reservation"
    );
    drop(reservation);
}

#[test]
fn node_invalidation_bumps_every_collection_generation() {
    if !run_in_fresh_test_process(
        "types::nodes::items::tests::node_invalidation_bumps_every_collection_generation",
        "BLR_NODE_ITEM_NODE_INVALIDATION_CHILD",
    ) {
        return;
    }

    let node = NodeIdentity {
        epoch: 91,
        owner_session_uid: 92,
        node_pointer: 93,
    };
    let bundle = CollectionIdentity {
        node: node.clone(),
        attribute: CollectionAttribute::Bundle,
    };
    let input = CollectionIdentity {
        node: node.clone(),
        attribute: CollectionAttribute::Input,
    };
    let bundle_generation =
        identity::collection_generation(&bundle).expect("generation cache available");
    let input_generation =
        identity::collection_generation(&input).expect("generation cache available");

    identity::invalidate_node_generations(&node)
        .expect("node invalidation should advance generation");

    assert_eq!(bundle_generation.current(), 1);
    assert_eq!(input_generation.current(), 1);
}

#[test]
fn node_removal_retires_issued_cells_and_reissues_fresh_generations() {
    if !run_in_fresh_test_process(
        "types::nodes::items::tests::node_removal_retires_issued_cells_and_reissues_fresh_generations",
        "BLR_NODE_ITEM_NODE_RETIREMENT_CHILD",
    ) {
        return;
    }

    // Blender reuses a removed node's address for a same-type replacement in the same tree,
    // so the replacement's collections share every component of the removed node's identity.
    let node = NodeIdentity {
        epoch: 94,
        owner_session_uid: 95,
        node_pointer: 96,
    };
    let identity = CollectionIdentity {
        node: node.clone(),
        attribute: CollectionAttribute::Bundle,
    };
    let removed = identity::collection_generation(&identity).expect("generation cache available");
    let unrelated = identity::collection_generation(&CollectionIdentity {
        node: NodeIdentity {
            node_pointer: 97,
            ..node.clone()
        },
        attribute: CollectionAttribute::Bundle,
    })
    .expect("generation cache available");
    assert!(
        Arc::ptr_eq(
            &removed,
            &identity::collection_generation(&identity).expect("generation cache available")
        ),
        "repeated lookup returns the issued generation"
    );

    identity::invalidate_node_generations(&node)
        .expect("node invalidation should advance generation");
    assert!(
        removed.is_retired(),
        "node invalidation retires removed generation"
    );
    assert_eq!(removed.current(), 1);
    assert!(
        !unrelated.is_retired(),
        "node invalidation preserves unrelated generation"
    );
    assert_eq!(unrelated.current(), 0);

    // Repeated invalidation before a reissue still reaches the retired cell.
    identity::invalidate_node_generations(&node)
        .expect("node invalidation should advance generation");
    assert_eq!(removed.current(), 2);

    let replacement =
        identity::collection_generation(&identity).expect("generation cache available");
    assert!(
        !Arc::ptr_eq(&removed, &replacement),
        "replacement receives a fresh generation"
    );
    assert!(!replacement.is_retired(), "fresh generation is active");
    assert_eq!(replacement.current(), 0);
    assert!(
        Arc::ptr_eq(
            &replacement,
            &identity::collection_generation(&identity).expect("generation cache available")
        ),
        "replacement lookup reuses its fresh generation"
    );
    assert!(
        removed.is_retired(),
        "reissue must not revive the removed node's cell"
    );

    identity::invalidate_node_generations(&node)
        .expect("node invalidation should advance generation");
    assert!(
        replacement.is_retired(),
        "later node invalidation retires replacement generation"
    );
    assert_eq!(
        removed.current(),
        2,
        "a replaced cell is no longer in the map"
    );
}

#[cfg(target_pointer_width = "64")]
#[test]
fn collection_indices_use_checked_i64_conversion() {
    let past_i64 = usize::try_from(i64::MAX).expect("64-bit usize holds i64::MAX") + 1;
    assert!(
        key::checked_i64_index(past_i64, "from_index").is_err(),
        "index above i64 range is rejected"
    );
}

#[test]
fn node_invalidation_retires_all_collections_before_reporting_overflow() {
    if !run_in_fresh_test_process(
        "types::nodes::items::tests::node_invalidation_retires_all_collections_before_reporting_overflow",
        "BLR_NODE_ITEM_OVERFLOW_RETIREMENT_CHILD",
    ) {
        return;
    }
    let node = NodeIdentity {
        epoch: 501,
        owner_session_uid: 502,
        node_pointer: 503,
    };
    let overflow = identity::collection_generation(&CollectionIdentity {
        node: node.clone(),
        attribute: CollectionAttribute::Bundle,
    })
    .expect("generation cache available");
    let bumpable = identity::collection_generation(&CollectionIdentity {
        node: node.clone(),
        attribute: CollectionAttribute::Input,
    })
    .expect("generation cache available");
    overflow.current.store(u64::MAX, Ordering::Release);

    let error =
        identity::invalidate_node_generations(&node).expect_err("overflow must be reported");
    assert!(
        matches!(error, BlError::ValueError(message) if message.contains("overflowed")),
        "node invalidation reports generation overflow"
    );
    assert!(overflow.is_retired(), "overflowing generation is retired");
    assert!(
        bumpable.is_retired(),
        "other node generations retire after overflow"
    );
    assert_eq!(
        bumpable.current(),
        1,
        "other collections still bump after overflow"
    );
}
