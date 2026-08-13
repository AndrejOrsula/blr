//! Runtime integration for the node core + geometry slice: build a geometry node group through
//! the typed API, drive it via a NODES modifier, and prove the evaluated geometry changes.
//!
//! Like the other runtime-proof tests these are `#[ignore]`d because they need a live embedded
//! `bpy`, which stays bound to one thread while libtest gives every `#[test]` a fresh one — so
//! run ONE test per process inside the bpy container:
//! `cargo test -p blr --features python --test nodes -- --ignored <test_name>`.

#[cfg(test)]
mod tests {
    use blr::blr_sys::bpy::types::{
        GeometryNodeBake, GeometryNodeExtrudeMesh, GeometryNodeExtrudeMeshMethods,
        GeometryNodeExtrudeMesh_mode, GeometryNodeSimulationInput, GeometryNodeSimulationOutput,
        NodeGroupInput, NodeGroupOutput, Scene, ShaderNodeMath, ShaderNodeTexImage,
    };
    use blr::prelude::*;
    use blr::{
        error::BlError, GeometryNodeTree, Modifier_type, NodeSocketFloat, NodeSocketVector,
        NodeTreeInterfaceSocket_attribute_domain, NodeTreeInterfaceSocket_default_input,
        NodesModifier_bake_target, Object,
    };
    use pyo3::{intern, prelude::*};

    /// Max Z over the object's evaluated mesh vertices (forces a `view_layer.update()` first).
    fn evaluated_max_z(py: Python, object: &Object) -> BlResult<f64> {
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

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn geometry_nodes_end_to_end() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::new_mesh_primitive_cube(
                access,
                1.0,
                true,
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
            let tree = GeometryNodeTree::new(access, "Extrude")?;
            assert_eq!(node_groups.len()?, node_group_count + 1);
            let iface = tree.interface(py)?.expect("node tree interface");
            let interface_count = iface.items_tree(py)?.len(py)?;
            let node_count = tree.nodes(py)?.len(py)?;
            let link_count = tree.links(py)?.len(py)?;
            iface.add_geometry_io(access)?;
            assert_eq!(iface.items_tree(py)?.len(py)?, interface_count + 2);
            assert_eq!(tree.nodes(py)?.len(py)?, node_count);
            assert_eq!(tree.links(py)?.len(py)?, link_count);
            let scale = iface.add_input::<NodeSocketFloat>(access, "Scale")?;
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
    fn node_error_and_lookup_contracts() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::new(access, "Contracts")?;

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
            math.input_at(access, 1)?
                .downcast::<NodeSocketFloat>(py)?
                .set_default_value(py, 2.0)?;
            let first: f64 = math
                .input_as::<NodeSocketFloat>(access, "Value")?
                .default_value(py)?;
            assert!((first - 1.0).abs() < 1e-6, "name lookup is first-match");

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
                    assert!(msg.contains("available"), "miss message lists candidates")
                }
                other => panic!("expected ValueError for unknown socket, got {other:?}"),
            }

            // find_node miss is a ValueError too.
            assert!(matches!(
                tree.find_node(access, "Nope"),
                Err(BlError::ValueError(_))
            ));

            // Geometry-first guard: non-empty interface rejects add_geometry_io.
            let tree2 = GeometryNodeTree::new(access, "WrongOrder")?;
            tree2
                .interface(py)?
                .expect("node tree interface")
                .add_input::<NodeSocketFloat>(access, "Scale")?;
            assert!(matches!(
                tree2
                    .interface(py)?
                    .expect("node tree interface")
                    .add_geometry_io(access),
                Err(BlError::ValueError(_))
            ));

            // as_nodes wrong-downcast contract.
            let cube = Object::new_mesh_primitive_cube(
                access,
                1.0,
                true,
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
            let gn_tree = GeometryNodeTree::new(access, "ForModifier")?;
            gn_tree
                .interface(py)?
                .expect("node tree interface")
                .add_geometry_io(access)?;
            let modifier = cube.add_geometry_nodes(access, &gn_tree)?;
            assert!(matches!(
                modifier.set_input(access, "Nope", 1.0),
                Err(BlError::ValueError(_))
            ));
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn modifier_attribute_inputs() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::new_mesh_primitive_cube(
                access,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // GN group: geometry-first + a Float "Density" input; add it as a NODES modifier.
            let tree = GeometryNodeTree::new(access, "Attr")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(access)?;
            iface.add_input::<NodeSocketFloat>(access, "Density")?;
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
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn modifier_static_bake() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::new_mesh_primitive_cube(
                access,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Tree: group_in.Geometry -> Bake -> group_out.Geometry (index-based to avoid guessing
            // the bake node's socket names).
            let tree = GeometryNodeTree::new(access, "Baked")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(access)?;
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

            // Bake to disk in a fresh temp directory.
            let dir = std::env::temp_dir().join("blr_bake_static");
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create bake dir");
            let dir_str = dir.to_str().expect("bake dir is UTF-8");
            modifier.set_bake_target(py, &NodesModifier_bake_target::Disk)?;
            modifier.set_bake_directory(py, dir_str)?;

            modifier.bake(access)?;
            let written = std::fs::read_dir(&dir).expect("read bake dir").count();
            assert!(written > 0, "bake wrote artifacts to the bake directory");

            // bake_single: re-bake one entry by its bake_id (the single-entry path).
            let first_bake_id = modifier
                .bakes(py)?
                .iter(py)?
                .first()
                .expect("modifier has a bake entry")
                .bake_id(py)?;
            modifier.bake_single(access, first_bake_id)?;
            assert!(
                std::fs::read_dir(&dir).expect("read bake dir").count() > 0,
                "bake_single kept the bake artifacts"
            );

            // delete_bakes must not error (clears the bake state).
            modifier.delete_bakes(access)?;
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
            let cube = Object::new_mesh_primitive_cube(
                access,
                1.0,
                true,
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
            let tree = GeometryNodeTree::new(access, "Sim")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(access)?;
            let group_in = tree.add_node::<NodeGroupInput>(access)?;
            let group_out = tree.add_node::<NodeGroupOutput>(access)?;
            let sim_out = tree.add_node::<GeometryNodeSimulationOutput>(access)?;
            let sim_in = tree.add_node::<GeometryNodeSimulationInput>(access)?;
            // Pair the zone (bpy method, not wrapped in blr).
            sim_in
                .bind(py)
                .call_method1(intern!(py, "pair_with_output"), (sim_out.bind(py),))?;
            tree.link_sockets(
                access,
                &group_in.output(access, "Geometry")?,
                &sim_in.input_at(access, 0)?,
            )?;
            tree.link_sockets(
                access,
                &sim_in.output_at(access, 0)?,
                &sim_out.input_at(access, 0)?,
            )?;
            tree.link_sockets(
                access,
                &sim_out.output_at(access, 0)?,
                &group_out.input(access, "Geometry")?,
            )?;

            let modifier = cube.add_geometry_nodes(access, &tree)?;

            // Bake the simulation cache to disk so it produces observable artifacts, mirroring
            // modifier_static_bake (the modifier's bake_target/bake_directory govern both).
            let dir = std::env::temp_dir().join("blr_bake_sim");
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create sim bake dir");
            modifier.set_bake_target(py, &NodesModifier_bake_target::Disk)?;
            modifier.set_bake_directory(py, dir.to_str().expect("bake dir is UTF-8"))?;

            // Full-range simulation cache bake must succeed headless.
            modifier.bake_simulations(access)?;
            assert!(
                std::fs::read_dir(&dir).expect("read sim bake dir").count() > 0,
                "bake_simulations wrote cache artifacts to the bake directory"
            );
            // ...and it must not corrupt the modifier state: the node group is still wired.
            let tree_name = modifier
                .node_group(py)?
                .expect("node group is still assigned")
                .name(py)?;
            assert_eq!(tree_name, "Sim", "node group must survive bake_simulations");
            modifier.delete_simulations(access)?;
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
            let tree = GeometryNodeTree::new(access, "IfaceAttr")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(access)?;

            // Float input configured for attribute use via the convenience (domain + default name).
            let density = iface.add_input::<NodeSocketFloat>(access, "Density")?;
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
            let dir = iface.add_input::<NodeSocketVector>(access, "Dir")?;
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
