//! Runtime integration for the nested-node-group slice: instance a reusable group inside another
//! tree via the type-safe `add_group`, and confirm the instance exposes the sub-group interface.
//!
//! `#[ignore]`d because it needs a live embedded `bpy`; run with
//! `bash scripts/run_live_tests.sh --only node_group` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::blr_sys::PyObjectBase;
    use blr::blr_sys::bpy::types::{
        GeometryNodeExtrudeMesh, GeometryNodeGroup, NodeGroupInput, NodeGroupOutput, NodeMethods,
        NodeSocketColor, NodeTreeMethods, ShaderNodeGroup,
    };
    use blr::prelude::{
        BlError, BlResult, BlendProject, BlenderSession, NodeExt, NodeTreeExt,
        NodeTreeInterfaceExt, NodeTreeNewExt,
    };
    use blr::{GeometryNodeTree, NodeSocketFloat, ShaderNodeTree};
    use pyo3::Python;
    use pyo3::types::PyAnyMethods;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn nested_geometry_and_shader_groups() -> BlResult<()> {
        use blr::blr_sys::bpy::types::NodeSocketFloatMethods;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;

            // Reusable sub-group: Geometry in/out + a Scale float input driving an extrude.
            let sub = GeometryNodeTree::try_new(access, "Sub")?;
            let interface = sub.interface(py)?.expect("node tree interface");
            interface.add_geometry_io(access)?;
            interface.add_input::<NodeSocketFloat>(access, "Scale")?;
            let sub_in = sub.add_node::<NodeGroupInput>(access)?;
            let sub_out = sub.add_node::<NodeGroupOutput>(access)?;
            let extrude = sub.add_node::<GeometryNodeExtrudeMesh>(access)?;
            sub.link(access, &sub_in, "Geometry", &extrude, "Mesh")?;
            sub.link(access, &sub_in, "Scale", &extrude, "Offset Scale")?;
            sub.link(access, &extrude, "Mesh", &sub_out, "Geometry")?;

            // Main tree instances the sub-group (type-safe: &GeometryNodeTree required).
            let main = GeometryNodeTree::try_new(access, "Main")?;
            let main_interface = main.interface(py)?.expect("node tree interface");
            main_interface.add_geometry_io(access)?;
            let main_in = main.add_node::<NodeGroupInput>(access)?;
            let main_out = main.add_node::<NodeGroupOutput>(access)?;
            let group = main.add_group::<GeometryNodeGroup>(access, &sub)?;

            // The instance exposes the sub-group interface sockets by name.
            group.input(access, "Geometry")?;
            group.output(access, "Geometry")?;
            // Set the exposed Scale default, then wire the instance into the main graph.
            group.set_input(access, "Scale", 2.5)?;
            let scale_back: f64 = group
                .input(access, "Scale")?
                .downcast::<NodeSocketFloat>(py)?
                .default_value(py)?;
            assert!(
                (scale_back - 2.5).abs() < 1e-6,
                "exposed Scale default round-trip (got {scale_back})"
            );
            main.link(access, &main_in, "Geometry", &group, "Geometry")?;
            main.link(access, &group, "Geometry", &main_out, "Geometry")?;

            // Shader group instance: exposes its own interface too.
            let shader_sub = ShaderNodeTree::try_new(access, "ShaderSub")?;
            let shader_interface = shader_sub.interface(py)?.expect("node tree interface");
            shader_interface.add_input::<NodeSocketFloat>(access, "Fac")?;
            shader_interface.add_output::<NodeSocketColor>(access, "Color")?;
            let shader_main = ShaderNodeTree::try_new(access, "ShaderMain")?;
            let shader_group = shader_main.add_group::<ShaderNodeGroup>(access, &shader_sub)?;
            shader_group.input(access, "Fac")?;
            shader_group.output(access, "Color")?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario reads clearest as one sequence"
    )]
    fn typed_collection_iteration_matches_len() -> BlResult<()> {
        // Typed read surface: NodeTree.nodes as PyCollection<Node> — len, indexed get, and
        // iteration must agree, and elements must be usable as real Nodes. Backs
        // `NodeTreeExt::find_node`.
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::try_new(access, "Typed")?;
            let group_in = tree.add_node::<NodeGroupInput>(access)?;
            let group_out = tree.add_node::<NodeGroupOutput>(access)?;

            assert_node_collection_iteration(py, &tree)?;

            // Optional lookup distinguishes absence without converting it to an error. Required
            // lookup retains its detailed diagnostic for callers that need a node.
            let found = tree.find_node(access, group_in.name(py)?.as_str())?;
            assert!(found.bind(py).eq(group_in.bind(py))?, "find_node by name");
            let optional = tree
                .try_find_node(access, group_in.name(py)?.as_str())?
                .expect("named node is present");
            assert!(
                optional.bind(py).eq(group_in.bind(py))?,
                "optional lookup returns the named node"
            );
            assert!(
                tree.try_find_node(access, "Nope")?.is_none(),
                "missing node name returns absence"
            );
            let input_name = group_in.name(py)?;
            let output_name = group_out.name(py)?;
            match tree.find_node(access, "Nope") {
                Err(BlError::ValueError(message)) => {
                    assert!(
                        message.contains("available"),
                        "missing-name error lists available nodes"
                    );
                    assert!(
                        message.contains(input_name.as_str()),
                        "missing-name error includes input node"
                    );
                    assert!(
                        message.contains(output_name.as_str()),
                        "missing-name error includes output node"
                    );
                }
                other => panic!("expected detailed missing-name error, got {other:?}"),
            }

            // Applying the same find-or-create edit twice creates one node and then reuses it.
            let idempotent = GeometryNodeTree::try_new(access, "Idempotent")?;
            let ensure_input = || -> BlResult<NodeGroupInput> {
                match idempotent.try_find_node_of::<NodeGroupInput>(access)? {
                    Some(node) => Ok(node),
                    None => idempotent.add_node::<NodeGroupInput>(access),
                }
            };
            let first = ensure_input()?;
            let first_count = idempotent.nodes(py)?.len(py)?;
            let second = ensure_input()?;
            assert!(
                first.bind(py).eq(second.bind(py))?,
                "repeated find-or-create reuses the same node"
            );
            assert_eq!(first_count, 1, "first find-or-create adds one node");
            assert_eq!(
                idempotent.nodes(py)?.len(py)?,
                first_count,
                "second find-or-create does not add a node"
            );
            assert!(
                tree.try_find_node_of::<NodeGroupOutput>(access)?.is_some(),
                "tree contains a NodeGroupOutput"
            );
            assert!(
                tree.try_find_node_of::<GeometryNodeExtrudeMesh>(access)?
                    .is_none(),
                "tree has no GeometryNodeExtrudeMesh"
            );
            let input_type: String = group_in.bind(py).getattr("type")?.extract()?;
            let output_type: String = group_out.bind(py).getattr("type")?.extract()?;
            match tree.find_node_of::<GeometryNodeExtrudeMesh>(access) {
                Err(BlError::ValueError(message)) => {
                    assert!(
                        message.contains("present node types"),
                        "missing-type error lists the present node types"
                    );
                    assert!(
                        message.contains(input_type.as_str()),
                        "missing-type error includes input type {input_type}"
                    );
                    assert!(
                        message.contains(output_type.as_str()),
                        "missing-type error includes output type {output_type}"
                    );
                }
                other => panic!("expected detailed missing-type error, got {other:?}"),
            }

            // A removed RNA tree causes Blender's generated getter to fail. Both optional
            // lookup forms must preserve that Python error instead of reporting absence.
            let removed = GeometryNodeTree::try_new(access, "RemovedLookupTree")?;
            let node_groups = py.import("bpy")?.getattr("data")?.getattr("node_groups")?;
            node_groups.call_method1("remove", (&removed,))?;
            assert!(
                matches!(
                    removed.try_find_node(access, "Missing"),
                    Err(BlError::PyError(_))
                ),
                "name lookup preserves the removed tree Python error"
            );
            assert!(
                matches!(
                    removed.try_find_node_of::<NodeGroupInput>(access),
                    Err(BlError::PyError(_))
                ),
                "type lookup preserves the removed tree Python error"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn deprecated_node_tree_new_creates_the_named_group() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;

            #[expect(deprecated, reason = "pins the forwarder kept for migrating callers")]
            let tree = GeometryNodeTree::new(access, "DeprecatedNew")?;
            assert_eq!(
                tree.bind(py).getattr("name")?.extract::<String>()?,
                "DeprecatedNew",
                "the forwarder names the group it creates"
            );
            let node_groups = py.import("bpy")?.getattr("data")?.getattr("node_groups")?;
            assert!(
                node_groups
                    .call_method1("get", ("DeprecatedNew",))?
                    .is(tree.bind(py)),
                "the forwarder adds the group to bpy.data.node_groups"
            );
            Ok(())
        })
    }

    fn assert_node_collection_iteration(py: Python<'_>, tree: &GeometryNodeTree) -> BlResult<()> {
        let nodes = tree.nodes(py)?;
        let n = nodes.len(py)?;
        assert_eq!(n, 2, "tree has exactly the two added nodes");
        assert!(!nodes.is_empty(py)?, "node collection is nonempty");
        let mut seen = 0usize;
        for node in nodes.iter(py)? {
            let _name = node.name(py)?; // element is a live typed Node
            seen += 1;
        }
        assert_eq!(seen, n, "iteration visits exactly len() elements");
        assert!(
            nodes.get(py, n)?.is_none(),
            "out-of-range indexing is Ok(None)"
        );
        Ok(())
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn typed_socket_lookup_matches_input_output() -> BlResult<()> {
        // Typed read surface: Node.inputs/outputs as PyCollection<NodeSocket> — backs
        // `NodeExt::{input,input_at,output,output_at}`.
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let sub = GeometryNodeTree::try_new(access, "SocketTyped")?;
            let interface = sub.interface(py)?.expect("node tree interface");
            interface.add_geometry_io(access)?;
            interface.add_input::<NodeSocketFloat>(access, "Scale")?;
            let main = GeometryNodeTree::try_new(access, "SocketTypedMain")?;
            let group = main.add_group::<GeometryNodeGroup>(access, &sub)?;

            let inputs = group.inputs(py)?;
            assert!(
                !inputs.is_empty(py)?,
                "group input socket collection is nonempty"
            );
            let first = inputs.get(py, 0)?.expect("first input socket");
            assert!(
                group.input_at(access, 0)?.bind(py).eq(first.bind(py))?,
                "input_at(0) matches PyCollection::get(0)"
            );

            // The converted helper still finds sockets by name and reports the same failure
            // shape as before the conversion.
            group.input(access, "Geometry")?;
            group.output(access, "Geometry")?;
            assert!(
                matches!(group.input(access, "Nope"), Err(BlError::ValueError(_))),
                "input() on a missing name is a ValueError"
            );
            assert!(
                matches!(group.output(access, "Nope"), Err(BlError::ValueError(_))),
                "output() on a missing name is a ValueError"
            );
            Ok(())
        })
    }
}
