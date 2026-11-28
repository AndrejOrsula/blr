//! Live reproductions for rollback and identity hardening against the real Blender 5.2 runtime:
//! view-layer creation that adds more than one layer, retained node-item handles across
//! Blender's reuse of a removed node's address, and the node-factory probe showing that
//! `nodes.new` never raises after inserting a node. The invalid-runtime mode snapshot
//! is reproduced by a live unit test in `types::objects::object::context`, because its evidence
//! is crate-private cache state.
//!
//! Blender's own operators never create two view layers, so this test wraps the real operator with an
//! injected `bpy.ops.scene` attribute that calls it twice. Every test is `#[ignore]`d because it
//! needs the embedded `bpy`; run with `bash scripts/run_live_tests.sh --only rollback_hardening`.

mod common;

#[cfg(test)]
mod tests {
    use crate::common;
    use blr::prelude::{
        BlError, BlResult, BlendProject, BlenderSession, NodeTreeExt, NodeTreeNewExt, PyObjectBase,
        SocketItemType, bpy,
    };
    use blr::raw::blr_sys::bpy::types::NodeTreeMethods;
    use blr::types::{GeometryNodeTree, Node, NodeCombineBundle, ViewLayer};
    use pyo3::prelude::{PyModule, PyResult, Python};
    use pyo3::types::PyAnyMethods;

    /// Restores injected Blender state when dropped, so a failed `?` or assertion still removes
    /// it; `finish` restores eagerly and reports the restoration error.
    struct Restore<F: FnOnce() -> PyResult<()>>(Option<F>);

    impl<F: FnOnce() -> PyResult<()>> Restore<F> {
        fn new(restore: F) -> Self {
            Self(Some(restore))
        }

        fn finish(mut self) -> PyResult<()> {
            self.0.take().map_or(Ok(()), |restore| restore())
        }
    }

    impl<F: FnOnce() -> PyResult<()>> Drop for Restore<F> {
        fn drop(&mut self) {
            if let Some(restore) = self.0.take() {
                // Already unwinding or returning an earlier error, which is the one to report.
                let _ = restore();
            }
        }
    }

    fn view_layer_pointers(py: Python<'_>) -> BlResult<Vec<usize>> {
        use blr::prelude::SceneMethods;
        let scene = bpy::context::scene(py)?.expect("factory scene");
        scene
            .view_layers(py)?
            .iter(py)?
            .into_iter()
            .map(|layer| common::rna_pointer(layer.bind(py).as_any()))
            .collect()
    }

    fn active_view_layer_pointer(py: Python<'_>) -> BlResult<usize> {
        let active = bpy::context::view_layer(py)?.expect("active view layer");
        common::rna_pointer(active.bind(py).as_any())
    }

    fn node_count(py: Python<'_>, tree: &GeometryNodeTree) -> BlResult<usize> {
        Ok(tree.nodes(py)?.len(py)?)
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone in an isolated Blender process"]
    fn view_layer_multi_create_removes_every_new_layer() -> BlResult<()> {
        use blr::prelude::ViewLayerExt;
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let layers_before = view_layer_pointers(py)?;
            let active_before = active_view_layer_pointer(py)?;

            // `bpy.ops` resolves sub-modules through a module `__getattr__`, so a module
            // attribute shadows `bpy.ops.scene` until it is deleted again.
            let injection = PyModule::from_code(
                py,
                c"import bpy
real = bpy.ops.scene
calls = []

def view_layer_add(**kwargs):
    calls.append(kwargs.get('type'))
    first = real.view_layer_add(**kwargs)
    if first != {'FINISHED'}:
        return first
    return real.view_layer_add(**kwargs)
",
                c"blr_view_layer_multi_create.py",
                c"blr_view_layer_multi_create",
            )?;
            let ops = py.import("bpy")?.getattr("ops")?;
            ops.setattr("scene", &injection)?;
            let injected = Restore::new(|| ops.delattr("scene"));
            let result = ViewLayer::try_new(access);
            injected.finish()?;

            let calls: Vec<String> = injection.getattr("calls")?.extract()?;
            assert_eq!(
                calls,
                ["NEW"],
                "the injected operator must run exactly once"
            );
            let error = result.expect_err("a two-layer operator delta must fail");
            let BlError::PartialMutation {
                operation,
                completed_steps,
                source,
            } = &error
            else {
                panic!(
                    "removing both new layers must succeed and keep the partial primary: {error:?}"
                );
            };
            assert_eq!(*operation, "create view layer");
            assert_eq!(*completed_steps, 2, "operator and identity scan completed");
            assert!(
                source.to_string().contains("created 2 new view layers"),
                "{source}"
            );
            assert_eq!(
                view_layer_pointers(py)?,
                layers_before,
                "every layer the operator added must be removed"
            );
            assert_eq!(active_view_layer_pointer(py)?, active_before);

            // The un-injected operator still creates exactly one active layer afterwards.
            let created = ViewLayer::try_new(access)?;
            assert_eq!(view_layer_pointers(py)?.len(), layers_before.len() + 1);
            assert_eq!(
                active_view_layer_pointer(py)?,
                common::rna_pointer(created.bind(py).as_any())?
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone in an isolated Blender process"]
    fn removed_node_item_handles_reject_an_address_reusing_replacement() -> BlResult<()> {
        use blr::prelude::NodeCombineBundleExt;
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::try_new(access, "NodeAddressReuse")?;

            let original = tree.add_node::<NodeCombineBundle>(access)?;
            original.add_bundle_item(access, SocketItemType::Float, "original")?;
            let retained = original.bundle_items(access)?;
            let retained_key = retained.get(access, 0)?.expect("original item");
            assert_eq!(retained_key.name(access)?, "original");
            let original_pointer = common::rna_pointer(original.bind(py))?;

            tree.remove_node(access, &Node::from(original))?;
            assert!(
                retained_key.name(access).is_err(),
                "removal invalidates issued keys"
            );

            // Blender 5.2 hands the freed node's address to the next node of the same type in
            // the same tree; that address is the only locator a node-item handle has.
            let replacement = tree.add_node::<NodeCombineBundle>(access)?;
            assert_eq!(
                common::rna_pointer(replacement.bind(py))?,
                original_pointer,
                "precondition: Blender reuses the removed node's address"
            );
            replacement.add_bundle_item(access, SocketItemType::Boolean, "replacement")?;

            let length = retained.len(access);
            assert!(
                matches!(&length, Err(BlError::ValueError(message)) if message.contains("removed")),
                "a removed node's collection must not read the replacement: {length:?}"
            );
            let key = retained.get(access, 0);
            assert!(
                matches!(&key, Err(BlError::ValueError(message)) if message.contains("removed")),
                "a removed node's collection must not issue keys for the replacement: {key:?}"
            );
            let stale = retained_key.name(access);
            assert!(
                matches!(&stale, Err(BlError::ValueError(message)) if message.contains("removed")),
                "{stale:?}"
            );
            assert!(
                retained_key.set_name(access, "hijacked").is_err(),
                "stale node-item key cannot rename replacement"
            );

            // A collection fetched from the live replacement starts its own generation.
            let fresh = replacement.bundle_items(access)?;
            assert_eq!(fresh.len(access)?, 1);
            let fresh_key = fresh.get(access, 0)?.expect("replacement item");
            assert_eq!(fresh_key.name(access)?, "replacement");
            assert_eq!(fresh_key.socket_type(access)?, SocketItemType::Boolean);
            Ok(())
        })
    }

    /// `add_node` relies on this behavior: `nodes.new` is an irreversible step whose
    /// error path registers no inverse, which is sound only while every `nodes.new` error precedes
    /// insertion. Blender 5.2 rejects unknown and wrong-family types before inserting, and reports
    /// (but does not raise) an exception from a Python node's `init` after inserting.
    #[test]
    #[ignore = "requires a live bpy runtime; run alone in an isolated Blender process"]
    fn node_factory_errors_precede_insertion() -> BlResult<()> {
        use blr::raw::blr_sys::bpy::types::NodeMethods;
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::try_new(access, "NodeFactoryErrors")?;
            let registration = PyModule::from_code(
                py,
                c"import bpy
inits = []

class BlrRaisingInitNode(bpy.types.Node):
    bl_idname = 'BlrRaisingInitNode'
    bl_label = 'Raising Init'

    @classmethod
    def poll(cls, tree):
        return True

    def init(self, context):
        inits.append(self.name)
        raise RuntimeError('injected node init failure after insertion')

def register():
    bpy.utils.register_class(BlrRaisingInitNode)

def unregister():
    bpy.utils.unregister_class(BlrRaisingInitNode)
",
                c"blr_node_factory_errors.py",
                c"blr_node_factory_errors",
            )?;

            for (bl_idname, message) in [
                ("BlrNoSuchNode", "undefined"),
                ("ShaderNodeBsdfPrincipled", "Cannot add node"),
            ] {
                let before = node_count(py, &tree)?;
                let error = tree
                    .add_node_by_name(access, bl_idname)
                    .expect_err("an invalid node type must fail");
                let BlError::PartialMutation {
                    operation,
                    completed_steps,
                    source,
                } = &error
                else {
                    panic!("a dispatched nodes.new error is a partial mutation: {error:?}");
                };
                assert_eq!(*operation, "add node");
                assert_eq!(*completed_steps, 0);
                assert!(matches!(source.as_ref(), BlError::PyError(_)), "{source:?}");
                assert!(source.to_string().contains(message), "{source}");
                assert_eq!(
                    node_count(py, &tree)?,
                    before,
                    "{bl_idname} raised after inserting a node"
                );
            }

            registration.getattr("register")?.call0()?;
            let registered = Restore::new(|| registration.getattr("unregister")?.call0().map(drop));
            let before = node_count(py, &tree)?;
            let node = tree
                .add_node_by_name(access, "BlrRaisingInitNode")
                .expect("a Python init failure is reported, not raised");
            assert_eq!(node_count(py, &tree)?, before + 1);
            let inits: Vec<String> = registration.getattr("inits")?.extract()?;
            assert_eq!(
                inits,
                [node.name(py)?],
                "init ran once, on the returned node"
            );
            tree.remove_node(access, &node)?;
            registered.finish()?;
            Ok(())
        })
    }
}
