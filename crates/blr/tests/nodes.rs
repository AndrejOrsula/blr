//! Runtime integration for the node core + geometry slice: build a geometry node group through
//! the typed API, drive it via a NODES modifier, and prove the evaluated geometry changes.
//!
//! Like the other runtime-proof tests these are `#[ignore]`d because they need a live embedded
//! `bpy`, which stays bound to one thread while libtest gives every `#[test]` a fresh one — so
//! run ONE test per process inside the bpy container:
//! `bash scripts/run_live_tests.sh --only nodes` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::blr_sys::bpy::types::{
        GeometryNodeBake, GeometryNodeExtrudeMesh, GeometryNodeExtrudeMesh_mode, GeometryNodeGroup,
        GeometryNodeSimulationInput, GeometryNodeSimulationOutput, NodeCombineBundle,
        NodeEvaluateClosure, NodeGroupInput, NodeGroupOutput, NodeMethods, NodeSeparateBundle,
        NodeSocketMethods, NodeTreeInterfaceMethods, NodeTreeInterfaceSocketMethods,
        NodeTreeMethods, NodesModifierMethods, ObjectMethods, Scene, ShaderNodeMath,
        ShaderNodeTexImage, ShaderNodeTree,
    };
    use blr::blr_sys::{PyObjectBase, PyTypeMarker};
    use blr::prelude::{
        BlError, BlResult, BlendProject, BlenderSession, GeometryNodeClosureToListExt,
        GeometryNodeRepeatOutputExt, GeometryNodeSimulationOutputExt, MeshGeometryExt,
        Modifier_type, ModifierExt, NodeClosureOutputExt, NodeCombineBundleExt,
        NodeEvaluateClosureExt, NodeExt, NodeItemCollection, NodeSeparateBundleExt,
        NodeTreeClosureExt, NodeTreeExt, NodeTreeInterfaceExt,
        NodeTreeInterfaceSocket_attribute_domain, NodeTreeInterfaceSocket_default_input,
        NodeTreeInterfaceSocketExt, NodeTreeNewExt, NodeTreeRepeatExt, NodeTreeSimulationExt,
        NodesModifier_bake_target, NodesModifierExt, Object, ObjectExt, ObjectPrimitivesExt,
        PrimitiveUvs, SceneExt, SessionAccess, SocketItemType, bpy,
    };
    use blr::raw::blr_sys::bpy::types::IDMethods;
    use blr::{
        GeometryNodeClosureToList, GeometryNodeTree, NodeSocketBool, NodeSocketFloat,
        NodeSocketGeometry, NodeSocketVector, NodeTreeInterface,
    };
    use pyo3::exceptions::{PyIndexError, PyValueError};
    use pyo3::types::{PyAnyMethods, PyDict};
    use pyo3::{Bound, IntoPyObject, PyAny, PyErr, PyResult, Python, intern};
    use std::ffi::CString;
    use std::fs;
    use std::path::Path;

    struct FailingPyConversion;

    impl<'py> IntoPyObject<'py> for FailingPyConversion {
        type Target = PyAny;
        type Output = Bound<'py, PyAny>;
        type Error = PyErr;

        fn into_pyobject(self, _py: Python<'py>) -> PyResult<Self::Output> {
            Err(PyValueError::new_err("intentional conversion failure"))
        }
    }

    /// Max Z over the object's evaluated mesh vertices (forces a `view_layer.update()` first).
    fn evaluated_max_z(py: Python<'_>, object: &Object) -> BlResult<f64> {
        let bpy = py.import(intern!(py, "bpy"))?;
        let context = bpy.getattr(intern!(py, "context"))?;
        context
            .getattr(intern!(py, "view_layer"))?
            .call_method0(intern!(py, "update"))?;
        let depsgraph = context.call_method0(intern!(py, "evaluated_depsgraph_get"))?;
        let evaluated = object
            .bind(py)
            .call_method1(intern!(py, "evaluated_get"), (&depsgraph,))?;
        let mesh = evaluated.call_method0(intern!(py, "to_mesh"))?;
        let mut max_z = f64::MIN;
        for vertex in mesh.getattr(intern!(py, "vertices"))?.try_iter()? {
            let z: f64 = vertex?.getattr(intern!(py, "co"))?.get_item(2)?.extract()?;
            max_z = max_z.max(z);
        }
        Ok(max_z)
    }

    /// Exact observable cache state for a test directory: relative paths and file bytes. Bake
    /// operators may nest entries under subdirectories, so a top-level directory count is not a
    /// sufficient postcondition for bake/delete tests.
    fn cache_state(root: &Path) -> BlResult<Vec<(String, Vec<u8>)>> {
        fn collect(
            root: &Path,
            directory: &Path,
            files: &mut Vec<(String, Vec<u8>)>,
        ) -> BlResult<()> {
            if !directory.exists() {
                return Ok(());
            }
            for entry in fs::read_dir(directory)? {
                let entry = entry?;
                let path = entry.path();
                if entry.file_type()?.is_dir() {
                    collect(root, &path, files)?;
                } else if entry.file_type()?.is_file() {
                    files.push((
                        path.strip_prefix(root)
                            .expect("cache path is under its root")
                            .to_string_lossy()
                            .into_owned(),
                        fs::read(path)?,
                    ));
                }
            }
            Ok(())
        }

        let mut files = Vec::new();
        collect(root, root, &mut files)?;
        files.sort_by(|left, right| left.0.cmp(&right.0));
        Ok(files)
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct NodeTreeState {
        nodes: usize,
        links: usize,
        interface_items: usize,
    }

    fn node_tree_state(
        py: Python<'_>,
        tree: &GeometryNodeTree,
        interface: &NodeTreeInterface,
    ) -> BlResult<NodeTreeState> {
        Ok(NodeTreeState {
            nodes: tree.nodes(py)?.len(py)?,
            links: tree.links(py)?.len(py)?,
            interface_items: interface.items_tree(py)?.len(py)?,
        })
    }

    fn node_pointer_state(py: Python<'_>, tree: &GeometryNodeTree) -> BlResult<Vec<u64>> {
        tree.nodes(py)?
            .iter(py)?
            .into_iter()
            .map(|node| {
                node.bind(py)
                    .call_method0(intern!(py, "as_pointer"))?
                    .extract()
                    .map_err(Into::into)
            })
            .collect()
    }

    /// Exact observable link identity and metadata, mirroring the production `LinkSnapshot`
    /// contract. RNA pointers avoid name-only aliasing; metadata catches collateral retagging.
    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
    struct LinkIdentity {
        pointer: u64,
        from: u64,
        to: u64,
        is_valid: bool,
        is_muted: bool,
        is_hidden: bool,
        multi_input_sort_id: i64,
    }

    fn link_identity_state(py: Python<'_>, tree: &GeometryNodeTree) -> BlResult<Vec<LinkIdentity>> {
        let mut links = Vec::new();
        for link in tree.links(py)?.bind(py).try_iter()? {
            let link = link?;
            let from = link
                .getattr(intern!(py, "from_socket"))?
                .call_method0(intern!(py, "as_pointer"))?
                .extract()?;
            let to = link
                .getattr(intern!(py, "to_socket"))?
                .call_method0(intern!(py, "as_pointer"))?
                .extract()?;
            let pointer = link.call_method0(intern!(py, "as_pointer"))?.extract()?;
            links.push(LinkIdentity {
                pointer,
                from,
                to,
                is_valid: link.getattr(intern!(py, "is_valid"))?.extract()?,
                is_muted: link.getattr(intern!(py, "is_muted"))?.extract()?,
                is_hidden: link.getattr(intern!(py, "is_hidden"))?.extract()?,
                multi_input_sort_id: link
                    .getattr(intern!(py, "multi_input_sort_id"))?
                    .extract()?,
            });
        }
        links.sort_unstable();
        Ok(links)
    }

    fn item_state(
        access: SessionAccess<'_, '_>,
        py: Python<'_>,
        tree: &GeometryNodeTree,
        interface: &NodeTreeInterface,
        items: &NodeItemCollection,
    ) -> BlResult<(NodeTreeState, usize)> {
        Ok((node_tree_state(py, tree, interface)?, items.len(access)?))
    }

    fn assert_item_failure<T>(
        label: &str,
        before: (NodeTreeState, usize),
        operation: impl FnOnce() -> BlResult<T>,
        after: impl FnOnce() -> BlResult<(NodeTreeState, usize)>,
    ) -> BlResult<()> {
        let Err(error) = operation() else {
            panic!("{label} must fail");
        };
        // `collection[usize::MAX]` is rejected by Python before the removal transaction starts.
        assert!(
            Python::attach(|py| matches!(
                &error,
                BlError::PyError(python) if python.is_instance_of::<PyIndexError>(py)
            )),
            "{label} must fail with the out-of-range IndexError before mutation: {error:?}"
        );
        assert_eq!(after()?, before, "{label} changed state");
        Ok(())
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn geometry_nodes_end_to_end() -> BlResult<()> {
        use blr::blr_sys::bpy::types::GeometryNodeExtrudeMeshMethods;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Snapshot every graph surface touched by the transactional builders.
            let node_groups = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "node_groups"))?;
            let node_group_count = node_groups.len()?;

            // Typed group build: geometry-first interface + a float parameter.
            let tree = GeometryNodeTree::try_new(access, "Extrude")?;
            assert_eq!(node_groups.len()?, node_group_count + 1);
            let interface = tree.group_interface(access)?.expect("node tree interface");
            let interface_count = interface.items_tree(py)?.len(py)?;
            let node_count = tree.nodes(py)?.len(py)?;
            let link_count = tree.links(py)?.len(py)?;
            interface.add_geometry_io(access)?;
            assert_eq!(interface.items_tree(py)?.len(py)?, interface_count + 2);
            assert_eq!(tree.nodes(py)?.len(py)?, node_count);
            assert_eq!(tree.links(py)?.len(py)?, link_count);
            let scale = interface.add_input::<NodeSocketFloat>(access, "Scale")?;
            assert_eq!(
                scale.identifier(py)?,
                "Socket_2",
                "identifier creation order"
            );

            let group_in = tree.add_node::<NodeGroupInput>(access)?;
            let group_out = tree.add_node::<NodeGroupOutput>(access)?;
            let extrude = tree.add_node::<GeometryNodeExtrudeMesh>(access)?;
            // Generated typed RNA prop, free after the typed add_node.
            extrude.set_mode(py, &GeometryNodeExtrudeMesh_mode::Faces)?;
            tree.link(access, &group_in, "Geometry", &extrude, "Mesh")?;
            tree.link(access, &group_in, "Scale", &extrude, "Offset Scale")?;
            tree.link(access, &extrude, "Mesh", &group_out, "Geometry")?;
            assert_eq!(tree.nodes(py)?.len(py)?, node_count + 3);
            assert_eq!(tree.links(py)?.len(py)?, link_count + 3);
            let input_name = group_in.name(py)?;
            assert!(
                tree.try_find_node(access, input_name.as_str())?
                    .expect("group input exists")
                    .bind(py)
                    .eq(group_in.bind(py))?,
                "name lookup preserves group input identity"
            );
            assert!(
                tree.try_find_node(access, "Missing")?.is_none(),
                "name lookup returns none for a missing node"
            );
            assert!(
                tree.try_find_node_of::<GeometryNodeExtrudeMesh>(access)?
                    .expect("extrude node exists")
                    .bind(py)
                    .eq(extrude.bind(py))?,
                "typed lookup preserves extrude node identity"
            );
            assert!(
                tree.try_find_node_of::<GeometryNodeBake>(access)?.is_none(),
                "typed lookup returns none when no bake node exists"
            );
            // Generic unlinked-default setter on a bool socket.
            extrude.set_input(access, "Individual", false)?;

            // Modifier wiring + input by interface NAME.
            let modifier_count = cube.modifiers(py)?.len(py)?;
            let modifier = cube.add_geometry_nodes(access, &tree)?;
            assert_eq!(cube.modifiers(py)?.len(py)?, modifier_count + 1);
            modifier.set_input(access, "Scale", 3.0)?;
            assert!(
                (modifier.input_value::<f64>(access, "Scale")? - 3.0).abs() < 1e-6,
                "modifier input round-trip"
            );
            // Same input via its Socket_N identifier.
            modifier.set_input(access, "Socket_2", 3.0)?;

            // Evaluated proof: with Individual=false (set above) the extrude is per-face, so
            // max_z = 0.5 (half-extent) + Scale/3 = 0.5 + 3.0/3 = 1.5. This value confirms BOTH
            // the Individual write (default is true -> would give 3.5) and the Scale=3.0 write landed.
            let max_z = evaluated_max_z(py, &cube)?;
            assert!(
                (max_z - 1.5).abs() < 1e-4,
                "evaluated max-Z after set_input (got {max_z})"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    #[expect(
        clippy::too_many_lines,
        reason = "linear live-Blender scenario reads clearest as one sequence"
    )]
    fn node_error_and_lookup_contracts() -> BlResult<()> {
        use blr::blr_sys::bpy::types::NodeSocketFloatMethods;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::try_new(access, "Contracts")?;

            // Wrong tree family and unknown bl_idname error at the bpy layer.
            assert!(
                tree.add_node::<ShaderNodeTexImage>(access).is_err(),
                "shader-only node in a geometry tree must fail"
            );
            assert!(
                tree.add_node_by_name(access, "GeometryNodeDoesNotExist")
                    .is_err(),
                "unknown node type must fail"
            );

            // Shared-family node + duplicate socket names: first-match vs index access.
            let math = tree.add_node::<ShaderNodeMath>(access)?;
            math.set_input(access, "Value", 1.0)?; // first "Value" input
            math.set_input_at(access, 1, 2.0)?; // second "Value" input
            let first: f64 = math
                .input_as::<NodeSocketFloat>(access, "Value")?
                .default_value(py)?;
            let second: f64 = math
                .input_at_as::<NodeSocketFloat>(access, 1)?
                .default_value(py)?;
            assert!((first - 1.0).abs() < 1e-6, "name lookup is first-match");
            assert!(
                (second - 2.0).abs() < 1e-6,
                "indexed setter reaches second input"
            );
            // Lookup and Rust-to-Python conversion failures are preflight; a dispatched Python
            // assignment invalidates held evaluated-mesh reservations even when Blender rejects it.
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [0.0; 3],
                [0.0; 3],
                [1.0; 3],
            )?;
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut held = cube.evaluated_mesh(access, &depsgraph)?;
            assert!(
                math.input_at_as::<NodeSocketVector>(access, 1).is_err(),
                "typed indexed lookup rejects the wrong socket type"
            );
            assert!(
                matches!(
                    math.input_at_as::<NodeSocketFloat>(access, usize::MAX),
                    Err(BlError::ValueError(_))
                ),
                "typed indexed lookup preserves out-of-range errors"
            );
            assert_ne!(held.positions(access)?, [] as [[f32; 3]; 0]);
            let out_of_range = math.set_input_at(access, usize::MAX, 4.0);
            assert!(
                matches!(out_of_range, Err(BlError::ValueError(_))),
                "out-of-range input update returns a value error"
            );
            assert_ne!(held.positions(access)?, [] as [[f32; 3]; 0]);
            assert!(
                math.set_input_at(access, 1, FailingPyConversion).is_err(),
                "indexed input update reports conversion failure"
            );
            assert_ne!(held.positions(access)?, [] as [[f32; 3]; 0]);
            assert!(
                math.set_input(access, "Value", FailingPyConversion)
                    .is_err(),
                "named input update reports conversion failure"
            );
            assert_ne!(held.positions(access)?, [] as [[f32; 3]; 0]);

            let invalid_value = math.set_input_at(access, 1, [1.0_f64, 2.0, 3.0]);
            assert!(
                invalid_value.is_err(),
                "Blender rejects a vector for a float socket"
            );
            assert!(
                matches!(
                    held.positions(access),
                    Err(BlError::ValueError(message)) if message.contains("invalidated")
                ),
                "failed input update invalidates the held evaluated mesh"
            );
            assert!(
                matches!(
                    held.close(access),
                    Err(BlError::ValueError(message)) if message.contains("cleanup is unavailable")
                ),
                "invalidated evaluated mesh cannot be closed safely"
            );

            // The old evaluated object's slot remains poisoned after dispatch invalidation and
            // its safe failed close. Use a different evaluated object to cover a successful write.
            let success_cube = Object::try_new_mesh_primitive_cube(
                access,
                2.0,
                PrimitiveUvs::Generate,
                [3.0, 0.0, 0.0],
                [0.0; 3],
                [1.0; 3],
            )?;
            let depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let mut held = success_cube.evaluated_mesh(access, &depsgraph)?;
            math.set_input_at(access, 1, 3.0)?;
            assert!(
                matches!(
                    held.positions(access),
                    Err(BlError::ValueError(message)) if message.contains("invalidated")
                ),
                "successful input update invalidates the held evaluated mesh"
            );
            assert!(
                matches!(
                    held.close(access),
                    Err(BlError::ValueError(message)) if message.contains("cleanup is unavailable")
                ),
                "invalidated evaluated mesh cannot be closed safely"
            );

            // output_at: positional output access matches the by-name lookup; out-of-range errors.
            assert_eq!(
                math.output_at(access, 0)?.name(py)?,
                math.output(access, "Value")?.name(py)?,
                "output_at(0) resolves the same socket as output(\"Value\")"
            );
            assert!(
                matches!(math.output_at(access, 99), Err(BlError::ValueError(_))),
                "out-of-range output index is a ValueError"
            );

            // link_sockets orientation guards: a reversed socket pair is rejected on each side.
            let value_in = math.input(access, "Value")?;
            let value_out = math.output(access, "Value")?;
            assert!(
                matches!(
                    tree.link_sockets(access, &value_in, &value_out),
                    Err(BlError::ValueError(_))
                ),
                "link source that is not an output socket is rejected"
            );
            assert!(
                matches!(
                    tree.link_sockets(access, &value_out, &value_out),
                    Err(BlError::ValueError(_))
                ),
                "link target that is not an input socket is rejected"
            );

            // find_node positive path: the tree returns (and types) the node named `name`.
            let math_name = math
                .bind(py)
                .getattr(intern!(py, "name"))?
                .extract::<String>()?;
            tree.find_node(access, &math_name)?
                .downcast::<ShaderNodeMath>(py)?;

            // Socket-name miss lists candidates as a ValueError.
            match math.input(access, "Nope") {
                Err(BlError::ValueError(msg)) => {
                    assert!(msg.contains("available"), "miss message lists candidates");
                }
                other => panic!("expected ValueError for unknown socket, got {other:?}"),
            }

            // find_node miss is a ValueError too.
            assert!(
                matches!(tree.find_node(access, "Nope"), Err(BlError::ValueError(_))),
                "missing named node returns a value error"
            );

            // Geometry-first guard: non-empty interface rejects add_geometry_io.
            let tree2 = GeometryNodeTree::try_new(access, "WrongOrder")?;
            tree2
                .group_interface(access)?
                .expect("node tree interface")
                .add_input::<NodeSocketFloat>(access, "Scale")?;
            assert!(
                matches!(
                    tree2
                        .group_interface(access)?
                        .expect("node tree interface")
                        .add_geometry_io(access),
                    Err(BlError::ValueError(_))
                ),
                "geometry sockets must be added before named interface sockets"
            );

            // as_nodes wrong-downcast contract.
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;
            assert!(
                cube.add_modifier(access, Modifier_type::Subsurf)?
                    .as_nodes(access)
                    .is_err(),
                "downcasting a SUBSURF modifier to NodesModifier must fail"
            );

            // Unknown modifier input key is a ValueError with candidates.
            let geometry_node_tree = GeometryNodeTree::try_new(access, "ForModifier")?;
            geometry_node_tree
                .group_interface(access)?
                .expect("node tree interface")
                .add_geometry_io(access)?;
            let modifier = cube.add_geometry_nodes(access, &geometry_node_tree)?;
            assert!(
                matches!(
                    modifier.set_input(access, "Nope", 1.0),
                    Err(BlError::ValueError(_))
                ),
                "unknown modifier input returns a value error"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn modifier_input_name_collision_uses_interface_identity() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            let tree = GeometryNodeTree::try_new(access, "ModifierNameCollision")?;
            let interface = tree.group_interface(access)?.expect("node tree interface");
            interface.add_geometry_io(access)?;
            let inherited_name = interface.add_input::<NodeSocketFloat>(access, "name")?;
            let identifier_collision =
                interface.add_input::<NodeSocketFloat>(access, &inherited_name.identifier(py)?)?;
            assert_eq!(inherited_name.identifier(py)?, "Socket_2");
            assert_eq!(identifier_collision.identifier(py)?, "Socket_3");

            let modifier = cube.add_geometry_nodes(access, &tree)?;

            // `properties.inputs.name` is an inherited PropertyGroup attribute. The interface
            // socket named `name` must win and receive the first value.
            modifier.set_input(access, "name", 2.0_f64)?;
            assert!(
                (modifier.input_value::<f64>(access, "name")? - 2.0).abs() < 1e-6,
                "interface-name lookup reads the first assigned value"
            );

            // A key matching one socket's identifier and another socket's name follows the same
            // interface-name-first rule; the second socket receives the write.
            modifier.set_input(access, "Socket_2", 3.0_f64)?;
            assert!(
                (modifier.input_value::<f64>(access, "Socket_2")? - 3.0).abs() < 1e-6,
                "interface-name lookup reads the colliding socket value"
            );

            let inputs = modifier
                .bind(py)
                .getattr(intern!(py, "properties"))?
                .getattr(intern!(py, "inputs"))?;
            assert!(
                (inputs
                    .getattr(inherited_name.identifier(py)?.as_str())?
                    .getattr(intern!(py, "value"))?
                    .extract::<f64>()?
                    - 2.0)
                    .abs()
                    < 1e-6,
                "identifier collision must not redirect the interface-name write"
            );
            assert!(
                (inputs
                    .getattr(identifier_collision.identifier(py)?.as_str())?
                    .getattr(intern!(py, "value"))?
                    .extract::<f64>()?
                    - 3.0)
                    .abs()
                    < 1e-6,
                "identifier collision stores the value on the matching socket"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    #[allow(
        clippy::float_cmp,
        reason = "a failed write must leave the stored value unchanged, so exact equality is the \
                  contract"
    )]
    fn modifier_attribute_inputs() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Geometry Nodes group: geometry-first + a Float "Density" input; add it as a NODES
            // modifier.
            let tree = GeometryNodeTree::try_new(access, "Attr")?;
            let interface = tree.group_interface(access)?.expect("node tree interface");
            interface.add_geometry_io(access)?;
            interface.add_input::<NodeSocketFloat>(access, "Density")?;
            let modifier = cube.add_geometry_nodes(access, &tree)?;

            // A fresh input starts in VALUE mode.
            assert!(
                !modifier.input_uses_attribute(access, "Density")?,
                "fresh input is in VALUE mode"
            );
            assert_eq!(modifier.input_attribute(access, "Density")?, None);

            // Drive the input from a named attribute.
            modifier.set_input_attribute(access, "Density", "my_density")?;
            assert!(
                modifier.input_uses_attribute(access, "Density")?,
                "set_input_attribute switches to ATTRIBUTE mode"
            );
            assert_eq!(
                modifier.input_attribute(access, "Density")?,
                Some("my_density".to_string()),
                "attribute name round-trips"
            );
            let value_before_failed_write = modifier.input_value::<f64>(access, "Density")?;

            // A value write that fails (a vector into a scalar Float input) must NOT leave the
            // mode flipped to VALUE: the input's ATTRIBUTE binding has to survive intact.
            let failed_write = modifier.set_input(access, "Density", [1.0_f64, 2.0, 3.0]);
            assert!(
                matches!(failed_write, Err(BlError::PartialMutation { .. })),
                "uncertain failing Blender setter must report PartialMutation: {failed_write:?}"
            );
            assert!(
                modifier.input_uses_attribute(access, "Density")?,
                "a failed set_input must restore ATTRIBUTE mode, not leave it flipped to VALUE"
            );
            assert_eq!(
                modifier.input_attribute(access, "Density")?,
                Some("my_density".to_string()),
                "the attribute binding must survive a failed value write"
            );
            assert_eq!(
                modifier.input_value::<f64>(access, "Density")?,
                value_before_failed_write,
                "the prior value must survive a failed write"
            );

            // set_input flips the input back to VALUE mode and the value takes effect.
            modifier.set_input(access, "Density", 1.5)?;
            assert!(
                !modifier.input_uses_attribute(access, "Density")?,
                "set_input resets to VALUE mode"
            );
            assert_eq!(
                modifier.input_attribute(access, "Density")?,
                None,
                "no attribute reported in VALUE mode"
            );
            assert!(
                (modifier.input_value::<f64>(access, "Density")? - 1.5).abs() < 1e-6,
                "value round-trip after mode reset"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires Blender 5.3.0; run alone in an isolated bpy process"]
    fn modifier_runtime_socket_contract_rejects_unsupported_modes_before_writes() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            let tree = GeometryNodeTree::try_new(access, "ModifierSocketContract")?;
            let interface = tree.group_interface(access)?.expect("node tree interface");
            interface.add_geometry_io(access)?;
            let bool_socket = interface.add_input::<NodeSocketBool>(access, "Enabled")?;
            let fallback_socket = interface.add_input::<NodeSocketGeometry>(access, "Fallback")?;
            let bool_identifier = bool_socket.identifier(py)?;
            let fallback_identifier = fallback_socket.identifier(py)?;
            let modifier = cube.add_geometry_nodes(access, &tree)?;
            py.import(intern!(py, "bpy"))?
                .getattr(intern!(py, "context"))?
                .getattr(intern!(py, "view_layer"))?
                .call_method0(intern!(py, "update"))?;

            let inputs = modifier
                .bind(py)
                .getattr(intern!(py, "properties"))?
                .getattr(intern!(py, "inputs"))?;
            let bool_item = inputs.getattr(bool_identifier.as_str())?;
            bool_item.setattr(intern!(py, "type"), "LAYER")?;
            bool_item.setattr(intern!(py, "attribute_name"), "mask")?;
            bool_item.setattr(intern!(py, "layer_name"), "layer")?;
            let before_bool = (
                bool_item.getattr(intern!(py, "value"))?.extract::<bool>()?,
                bool_item
                    .getattr(intern!(py, "type"))?
                    .extract::<String>()?,
                bool_item
                    .getattr(intern!(py, "attribute_name"))?
                    .extract::<String>()?,
                bool_item
                    .getattr(intern!(py, "layer_name"))?
                    .extract::<String>()?,
            );
            let bool_error = modifier.set_input(access, "Enabled", false);
            assert!(
                matches!(bool_error, Err(BlError::ValueError(_))),
                "Boolean LAYER must be rejected before writes: {bool_error:?}"
            );
            assert_eq!(
                (
                    bool_item.getattr(intern!(py, "value"))?.extract::<bool>()?,
                    bool_item
                        .getattr(intern!(py, "type"))?
                        .extract::<String>()?,
                    bool_item
                        .getattr(intern!(py, "attribute_name"))?
                        .extract::<String>()?,
                    bool_item
                        .getattr(intern!(py, "layer_name"))?
                        .extract::<String>()?,
                ),
                before_bool,
                "rejected Boolean LAYER call changed runtime fields"
            );

            let fallback_item = inputs.getattr(fallback_identifier.as_str())?;
            let before_fallback_type = fallback_item
                .getattr(intern!(py, "type"))?
                .extract::<String>()?;
            let before_fallback_has_value = fallback_item.hasattr(intern!(py, "value"))?;
            let fallback_error = modifier.set_input(access, "Fallback", 1.0_f64);
            assert!(
                matches!(fallback_error, Err(BlError::ValueError(_))),
                "fallback-only socket must be rejected before writes: {fallback_error:?}"
            );
            assert_eq!(
                fallback_item
                    .getattr(intern!(py, "type"))?
                    .extract::<String>()?,
                before_fallback_type
            );
            assert_eq!(
                fallback_item.hasattr(intern!(py, "value"))?,
                before_fallback_has_value
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn modifier_static_bake() -> BlResult<()> {
        use blr::raw::blr_sys::bpy::types::NodesModifierBakeMethods;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Tree: group_in.Geometry -> Bake -> group_out.Geometry (index-based to avoid guessing
            // the bake node's socket names).
            let tree = GeometryNodeTree::try_new(access, "Baked")?;
            let interface = tree.group_interface(access)?.expect("node tree interface");
            interface.add_geometry_io(access)?;
            let group_in = tree.add_node::<NodeGroupInput>(access)?;
            let group_out = tree.add_node::<NodeGroupOutput>(access)?;
            let bake = tree.add_node::<GeometryNodeBake>(access)?;
            tree.link_sockets(
                access,
                &group_in.output(access, "Geometry")?,
                &bake.input_at(access, 0)?,
            )?;
            tree.link_sockets(
                access,
                &bake.output_at(access, 0)?,
                &group_out.input(access, "Geometry")?,
            )?;

            let modifier = cube.add_geometry_nodes(access, &tree)?;

            // Bake to disk in a per-test temp directory (removed when `tmp` drops), so two bake
            // tests can never share or clobber a fixed global path.
            let tmp = tempfile::tempdir().expect("temp dir");
            let dir = tmp.path();
            let dir_str = dir.to_str().expect("bake dir is UTF-8");
            modifier.set_bake_target(py, &NodesModifier_bake_target::Disk)?;
            modifier.set_bake_directory(py, dir_str)?;

            // Range validation happens before sync/context/operator work. The invalid call must
            // leave both the configured directory and its exact contents untouched.
            let before_invalid_directory = modifier.bake_directory(py)?;
            let before_invalid_cache = cache_state(dir)?;
            let invalid = modifier.bake_single(access, -1);
            assert!(
                matches!(invalid, Err(BlError::ValueError(_))),
                "negative bake_id must be rejected before mutation: {invalid:?}"
            );
            assert_eq!(modifier.bake_directory(py)?, before_invalid_directory);
            assert_eq!(cache_state(dir)?, before_invalid_cache);

            modifier.bake(access)?;
            let baked_cache = cache_state(dir)?;
            assert!(
                !baked_cache.is_empty(),
                "bake wrote artifacts to the bake directory"
            );

            // Read the current entries and prove an in-range but absent ID is rejected without a
            // cache delta. This catches accidental operator-side integer coercion or clamping.
            let bake_ids = modifier
                .bakes(py)?
                .iter(py)?
                .into_iter()
                .map(|bake| bake.bake_id(py))
                .collect::<PyResult<Vec<_>>>()?;
            let first_bake_id = *bake_ids.first().expect("modifier has a bake entry");
            let unknown_bake_id = (0..=i64::from(i32::MAX))
                .find(|candidate| !bake_ids.contains(candidate))
                .expect("there is an absent bake ID in the supported range");
            let before_unknown_cache = cache_state(dir)?;
            let unknown = modifier.bake_single(access, unknown_bake_id);
            assert!(
                matches!(unknown, Err(BlError::ValueError(_))),
                "absent bake_id must be rejected before the operator: {unknown:?}"
            );
            assert_eq!(cache_state(dir)?, before_unknown_cache);

            // delete_bakes clears every entry, then bake_single proves the one-entry path writes
            // observable data, and the second delete proves its exact cleanup postcondition.
            modifier.delete_bakes(access)?;
            assert!(
                cache_state(dir)?.is_empty(),
                "delete_bakes removed every cache artifact"
            );
            modifier.bake_single(access, first_bake_id)?;
            assert!(
                !cache_state(dir)?.is_empty(),
                "bake_single kept the bake artifacts"
            );
            modifier.delete_bakes(access)?;
            assert!(
                cache_state(dir)?.is_empty(),
                "delete_bakes removed single-entry artifacts"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn modifier_simulation_bake() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::try_new_mesh_primitive_cube(
                access,
                1.0,
                PrimitiveUvs::Generate,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;
            let scene: Scene = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "context"))?
                .getattr(intern!(py, "scene"))?
                .extract()?;
            scene.set_frame_range(access, 1, 3)?;

            // Tree with a Simulation Input/Output zone; geometry routed through it.
            let tree = GeometryNodeTree::try_new(access, "Sim")?;
            let interface = tree.group_interface(access)?.expect("node tree interface");
            interface.add_geometry_io(access)?;
            let group_in = tree.add_node::<NodeGroupInput>(access)?;
            let group_out = tree.add_node::<NodeGroupOutput>(access)?;
            let simulation_output = tree.add_node::<GeometryNodeSimulationOutput>(access)?;
            let simulation_input = tree.add_node::<GeometryNodeSimulationInput>(access)?;
            // Pair the zone (bpy method, not wrapped in blr).
            simulation_input.bind(py).call_method1(
                intern!(py, "pair_with_output"),
                (simulation_output.bind(py),),
            )?;
            tree.link_sockets(
                access,
                &group_in.output(access, "Geometry")?,
                &simulation_input.input_at(access, 0)?,
            )?;
            tree.link_sockets(
                access,
                &simulation_input.output_at(access, 0)?,
                &simulation_output.input_at(access, 0)?,
            )?;
            tree.link_sockets(
                access,
                &simulation_output.output_at(access, 0)?,
                &group_out.input(access, "Geometry")?,
            )?;

            let modifier = cube.add_geometry_nodes(access, &tree)?;

            // Bake the simulation cache to disk so it produces observable artifacts, mirroring
            // modifier_static_bake (the modifier's bake_target/bake_directory govern both).
            let tmp = tempfile::tempdir().expect("temp dir");
            let dir = tmp.path();
            modifier.set_bake_target(py, &NodesModifier_bake_target::Disk)?;
            modifier.set_bake_directory(py, dir.to_str().expect("bake dir is UTF-8"))?;

            // Full-range simulation cache bake must succeed headless.
            modifier.bake_simulations(access)?;
            let baked_cache = cache_state(dir)?;
            assert!(
                !baked_cache.is_empty(),
                "bake_simulations wrote cache artifacts to the bake directory"
            );
            // ...and it must not corrupt the modifier state: the node group is still wired.
            let tree_name = modifier
                .node_group(py)?
                .expect("node group is still assigned")
                .name(py)?;
            assert_eq!(tree_name, "Sim", "node group must survive bake_simulations");
            modifier.delete_simulations(access)?;
            assert!(
                cache_state(dir)?.is_empty(),
                "delete_simulations removed every simulation cache artifact"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires Blender 5.3.0; run alone in an isolated bpy process"]
    #[expect(
        clippy::too_many_lines,
        reason = "each failing node mutation is checked against the prior tree state in one run"
    )]
    fn node_mutation_failure_state_delta_matrix() -> BlResult<()> {
        use pyo3::types::PyDictMethods;

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;

            // Group preflight failures must not leave a newly-created orphan node behind.
            let tree = GeometryNodeTree::try_new(access, "NodeFailureMatrix")?;
            let interface = tree.group_interface(access)?.expect("node tree interface");
            let before = node_tree_state(py, &tree, &interface)?;
            assert!(
                tree.add_group::<GeometryNodeGroup>(access, &tree).is_err(),
                "group preflight rejects assigning a tree to itself"
            );
            assert_eq!(node_tree_state(py, &tree, &interface)?, before);

            // The generated base setter can otherwise silently leave a wrong-family tree
            // unassigned. Forge only the raw wrapper used by this negative test; add_group must
            // still verify the returned node's stable assignment identity and remove its exact
            // newly-created node.
            let wrong_family = ShaderNodeTree::try_new(access, "WrongGroupFamily")?;
            let forged_geometry_tree: GeometryNodeTree =
                <GeometryNodeTree as PyTypeMarker>::__from_obj(
                    wrong_family.__pyo3_obj().clone_ref(py),
                );
            let before = node_tree_state(py, &tree, &interface)?;
            assert!(
                tree.add_group::<GeometryNodeGroup>(access, &forged_geometry_tree)
                    .is_err(),
                "group preflight rejects a wrong-family tree"
            );
            assert_eq!(node_tree_state(py, &tree, &interface)?, before);

            // A same-family foreign object passes Rust's family preflight but Blender rejects it
            // only at the generated setter. This is the post-create failure that must remove the
            // exact new group node rather than leave an unassigned orphan behind.
            let globals = PyDict::new(py);
            let source = CString::new(
                r"
from types import SimpleNamespace
class FakeGeometryTree:
    session_uid = 0x5e090001
    bl_rna = SimpleNamespace(identifier='GeometryNodeTree')
    nodes = []
    def as_pointer(self):
        return 0x5e090002
foreign_geometry_tree = FakeGeometryTree()
",
            )
            .expect("foreign geometry tree source has no interior NUL");
            py.run(source.as_c_str(), Some(&globals), None)?;
            let foreign_geometry_tree = globals
                .get_item("foreign_geometry_tree")?
                .ok_or_else(|| BlError::ValueError("foreign geometry tree missing".into()))?;
            let forged_same_family: GeometryNodeTree =
                <GeometryNodeTree as PyTypeMarker>::__from_obj(foreign_geometry_tree.unbind());
            let before_nodes = node_pointer_state(py, &tree)?;
            let rejected = tree.add_group::<GeometryNodeGroup>(access, &forged_same_family);
            assert!(
                rejected.is_err(),
                "Blender must reject the foreign RNA object"
            );
            assert_eq!(
                node_pointer_state(py, &tree)?,
                before_nodes,
                "setter failure must remove exactly the newly-created group node"
            );

            // A wrong-family factory request fails before the node collection changes.
            let before = node_tree_state(py, &tree, &interface)?;
            assert!(
                tree.add_node_by_name(access, "ShaderNodeTexImage").is_err(),
                "node factory rejects a wrong-family node"
            );
            assert_eq!(node_tree_state(py, &tree, &interface)?, before);

            // Interface readback checks the requested direction and RNA socket family.
            let socket = interface.add_input::<NodeSocketFloat>(access, "Value")?;
            assert_eq!(
                socket
                    .bind(py)
                    .getattr(intern!(py, "in_out"))?
                    .extract::<String>()?,
                "INPUT"
            );
            assert_eq!(
                socket
                    .bind(py)
                    .getattr(intern!(py, "bl_socket_idname"))?
                    .extract::<String>()?,
                "NodeSocketFloat"
            );
            let before = node_tree_state(py, &tree, &interface)?;
            assert!(
                interface.add_geometry_io(access).is_err(),
                "geometry sockets cannot follow a named interface socket"
            );
            assert_eq!(node_tree_state(py, &tree, &interface)?, before);

            // Keep a pre-existing link so invalid endpoint checks prove the complete collection
            // (RNA identity, endpoints, and metadata) is unchanged rather than only staying empty.
            let math = tree.add_node::<ShaderNodeMath>(access)?;
            let input = math.input(access, "Value")?;
            let output = math.output(access, "Value")?;
            let sink = tree.add_node::<ShaderNodeMath>(access)?;
            tree.link_sockets(access, &output, &sink.input(access, "Value")?)?;
            let before = node_tree_state(py, &tree, &interface)?;
            let before_links = link_identity_state(py, &tree)?;
            assert!(
                tree.link_sockets(access, &input, &output).is_err(),
                "link creation rejects reversed socket directions"
            );
            assert_eq!(node_tree_state(py, &tree, &interface)?, before);
            assert_eq!(
                link_identity_state(py, &tree)?,
                before_links,
                "wrong-direction endpoint rejection changed link identity or metadata"
            );

            let foreign_tree = GeometryNodeTree::try_new(access, "ForeignEndpoint")?;
            let foreign_math = foreign_tree.add_node::<ShaderNodeMath>(access)?;
            let foreign_output = foreign_math.output(access, "Value")?;
            let before = node_tree_state(py, &tree, &interface)?;
            let before_links = link_identity_state(py, &tree)?;
            assert!(
                tree.link_sockets(access, &foreign_output, &output).is_err(),
                "link creation rejects sockets from a foreign tree"
            );
            assert_eq!(node_tree_state(py, &tree, &interface)?, before);
            assert_eq!(
                link_identity_state(py, &tree)?,
                before_links,
                "foreign-tree endpoint rejection changed link identity or metadata"
            );

            // With verify_limits=false, a full target must be rejected without Blender replacing
            // the existing link. Snapshot complete link identities, not only the link count.
            let limited_source = tree.add_node::<ShaderNodeMath>(access)?;
            let replacement_source = tree.add_node::<ShaderNodeMath>(access)?;
            let limited_target = tree.add_node::<ShaderNodeMath>(access)?;
            let limited_target_input = limited_target.input(access, "Value")?;
            limited_target_input
                .bind(py)
                .setattr(intern!(py, "link_limit"), 1_i64)?;
            tree.link_sockets(
                access,
                &limited_source.output(access, "Value")?,
                &limited_target_input,
            )?;
            let before_limited_link = link_identity_state(py, &tree)?;
            let rejected = tree.link_sockets(
                access,
                &replacement_source.output(access, "Value")?,
                &limited_target_input,
            );
            assert!(
                matches!(rejected, Err(BlError::ValueError(_))),
                "full target link limit must reject before links.new: {rejected:?}"
            );
            assert_eq!(
                link_identity_state(py, &tree)?,
                before_limited_link,
                "target-limit rejection must preserve the complete link identity set"
            );

            // A recursive indirect assignment is rejected after the first valid parent->child
            // edge, while leaving the attempted child mutation unchanged.
            let recursive_parent = GeometryNodeTree::try_new(access, "RecursiveParent")?;
            let recursive_sub = GeometryNodeTree::try_new(access, "RecursiveSub")?;
            recursive_parent.add_group::<GeometryNodeGroup>(access, &recursive_sub)?;
            let recursive_sub_interface = recursive_sub
                .group_interface(access)?
                .expect("recursive sub interface");
            let before = node_tree_state(py, &recursive_sub, &recursive_sub_interface)?;
            assert!(
                recursive_sub
                    .add_group::<GeometryNodeGroup>(access, &recursive_parent)
                    .is_err(),
                "group assignment rejects indirect recursion"
            );
            assert_eq!(
                node_tree_state(py, &recursive_sub, &recursive_sub_interface)?,
                before
            );

            // Every item family uses the same checked collection mutation seam. An out-of-range
            // remove is a preflight failure, so nodes, links, interface items, and item count all
            // remain unchanged. This is the Blender 5.2 state-delta matrix for the shared helper.
            let combine = tree.add_node::<NodeCombineBundle>(access)?;
            combine.add_bundle_item(access, SocketItemType::Float, "combine")?;
            let combine_items = combine.bundle_items(access)?;
            let before = item_state(access, py, &tree, &interface, &combine_items)?;
            assert_item_failure(
                "combine bundle item remove",
                before,
                || combine.remove_bundle_item_at(access, usize::MAX),
                || item_state(access, py, &tree, &interface, &combine_items),
            )?;

            let separate = tree.add_node::<NodeSeparateBundle>(access)?;
            separate.add_bundle_item(access, SocketItemType::Float, "separate")?;
            let separate_items = separate.bundle_items(access)?;
            let before = item_state(access, py, &tree, &interface, &separate_items)?;
            assert_item_failure(
                "separate bundle item remove",
                before,
                || separate.remove_bundle_item_at(access, usize::MAX),
                || item_state(access, py, &tree, &interface, &separate_items),
            )?;

            let (_, closure_output) = tree.add_closure_zone(access)?;
            closure_output.add_input_item(access, SocketItemType::Float, "closure_input")?;
            let closure_inputs = closure_output.input_items(access)?;
            let before = item_state(access, py, &tree, &interface, &closure_inputs)?;
            assert_item_failure(
                "closure input item remove",
                before,
                || closure_output.remove_input_item_at(access, usize::MAX),
                || item_state(access, py, &tree, &interface, &closure_inputs),
            )?;
            closure_output.add_output_item(access, SocketItemType::Float, "closure_output")?;
            let closure_outputs = closure_output.output_items(access)?;
            let before = item_state(access, py, &tree, &interface, &closure_outputs)?;
            assert_item_failure(
                "closure output item remove",
                before,
                || closure_output.remove_output_item_at(access, usize::MAX),
                || item_state(access, py, &tree, &interface, &closure_outputs),
            )?;

            let evaluate = tree.add_node::<NodeEvaluateClosure>(access)?;
            evaluate.add_input_item(access, SocketItemType::Float, "evaluate_input")?;
            let evaluate_inputs = evaluate.input_items(access)?;
            let before = item_state(access, py, &tree, &interface, &evaluate_inputs)?;
            assert_item_failure(
                "evaluate input item remove",
                before,
                || evaluate.remove_input_item_at(access, usize::MAX),
                || item_state(access, py, &tree, &interface, &evaluate_inputs),
            )?;
            evaluate.add_output_item(access, SocketItemType::Float, "evaluate_output")?;
            let evaluate_outputs = evaluate.output_items(access)?;
            let before = item_state(access, py, &tree, &interface, &evaluate_outputs)?;
            assert_item_failure(
                "evaluate output item remove",
                before,
                || evaluate.remove_output_item_at(access, usize::MAX),
                || item_state(access, py, &tree, &interface, &evaluate_outputs),
            )?;

            let to_list = tree.add_node::<GeometryNodeClosureToList>(access)?;
            to_list.add_list_item(access, SocketItemType::Float, "list")?;
            let list_items = to_list.list_items(access)?;
            let before = item_state(access, py, &tree, &interface, &list_items)?;
            assert_item_failure(
                "closure-to-list item remove",
                before,
                || to_list.remove_list_item_at(access, usize::MAX),
                || item_state(access, py, &tree, &interface, &list_items),
            )?;

            let (_, repeat_output) = tree.add_repeat_zone(access)?;
            let repeat_items = repeat_output.repeat_items(access)?;
            let before = item_state(access, py, &tree, &interface, &repeat_items)?;
            assert_item_failure(
                "repeat item remove",
                before,
                || repeat_output.remove_repeat_item_at(access, usize::MAX),
                || item_state(access, py, &tree, &interface, &repeat_items),
            )?;

            let (_, simulation_output) = tree.add_simulation_zone(access)?;
            let simulation_items = simulation_output.state_items(access)?;
            let before = item_state(access, py, &tree, &interface, &simulation_items)?;
            assert_item_failure(
                "simulation item remove",
                before,
                || simulation_output.remove_state_item_at(access, usize::MAX),
                || item_state(access, py, &tree, &interface, &simulation_items),
            )?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires Blender 5.3.0; run alone in an isolated bpy process"]
    fn link_rollback_restores_existing_link_metadata() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::try_new(access, "LinkMetadataRollback")?;
            let interface = tree.group_interface(access)?.expect("node tree interface");
            interface.add_geometry_io(access)?;

            let first_source = tree.add_node::<NodeGroupInput>(access)?;
            let second_source = tree.add_node::<NodeGroupInput>(access)?;
            let target = tree.add_node::<NodeGroupOutput>(access)?;
            let first_output = first_source.output(access, "Geometry")?;
            let second_output = second_source.output(access, "Geometry")?;
            let target_input = target.input(access, "Geometry")?;
            // The transaction deliberately passes verify_limits=false. Permit the second link so
            // Blender can retag the first link, then require rollback to restore its metadata.
            target_input
                .bind(py)
                .setattr(intern!(py, "link_limit"), 0_i64)?;
            tree.link_sockets(access, &first_output, &target_input)?;

            let links_handle = tree.links(py)?;
            let existing = links_handle
                .bind(py)
                .try_iter()?
                .next()
                .ok_or_else(|| BlError::ValueError("initial link was not created".into()))??;
            let existing_pointer: u64 = existing
                .call_method0(intern!(py, "as_pointer"))?
                .extract()?;
            existing.setattr(intern!(py, "is_valid"), false)?;
            existing.setattr(intern!(py, "is_muted"), true)?;
            assert!(
                !existing
                    .getattr(intern!(py, "is_valid"))?
                    .extract::<bool>()?,
                "test setup marks the existing link invalid"
            );
            assert!(
                existing
                    .getattr(intern!(py, "is_muted"))?
                    .extract::<bool>()?,
                "test setup marks the existing link muted"
            );

            // Blender 5.2 may change the existing link's validity/mute metadata while inserting a
            // second link. The safe transaction must reject that collateral state and restore the
            // exact pre-existing link, rather than treating matching endpoints as success.
            let result = tree.link_sockets(access, &second_output, &target_input);
            assert!(result.is_err(), "metadata collateral must trigger rollback");
            let links_handle = tree.links(py)?;
            let links = links_handle.bind(py);
            assert_eq!(links.len()?, 1, "rollback removed only the new link");
            let restored = links
                .try_iter()?
                .next()
                .ok_or_else(|| BlError::ValueError("rollback lost initial link".into()))??;
            assert_eq!(
                restored
                    .call_method0(intern!(py, "as_pointer"))?
                    .extract::<u64>()?,
                existing_pointer,
                "rollback preserved existing link RNA identity"
            );
            assert!(
                !restored
                    .getattr(intern!(py, "is_valid"))?
                    .extract::<bool>()?,
                "rollback preserves the existing link invalid state"
            );
            assert!(
                restored
                    .getattr(intern!(py, "is_muted"))?
                    .extract::<bool>()?,
                "rollback preserves the existing link mute state"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn interface_attribute_hints() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::try_new(access, "IfaceAttr")?;
            let interface = tree.group_interface(access)?.expect("node tree interface");
            interface.add_geometry_io(access)?;

            // Float input configured for attribute use via the convenience (domain + default name).
            let density = interface.add_input::<NodeSocketFloat>(access, "Density")?;
            density.set_attribute(
                access,
                &NodeTreeInterfaceSocket_attribute_domain::Face,
                "density",
            )?;
            assert_eq!(
                density.attribute_domain(py)?,
                NodeTreeInterfaceSocket_attribute_domain::Face,
                "attribute domain round-trips"
            );
            assert_eq!(
                density.default_attribute_name(py)?,
                "density",
                "default attribute name round-trips"
            );

            // Direct generated setter (deliberately not wrapped): force_non_field ("single value").
            density.set_force_non_field(py, true)?;
            assert!(density.force_non_field(py)?, "force_non_field round-trips");

            // Vector input: default_input field source via the re-exported enum + generated setter.
            let dir = interface.add_input::<NodeSocketVector>(access, "Dir")?;
            dir.set_default_input(py, &NodeTreeInterfaceSocket_default_input::Normal)?;
            assert_eq!(
                dir.default_input(py)?,
                NodeTreeInterfaceSocket_default_input::Normal,
                "default_input round-trips"
            );
            Ok(())
        })
    }
}
