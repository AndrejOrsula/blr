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
            let _blend = BlendProject::empty(py)?;
            let cube = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Typed group build: geometry-first interface + a float parameter.
            let tree = GeometryNodeTree::new(py, "Extrude")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(py)?;
            let scale = iface.add_input::<NodeSocketFloat>(py, "Scale")?;
            assert_eq!(
                scale.identifier(py)?,
                "Socket_2",
                "identifier creation order"
            );

            let group_in = tree.add_node::<NodeGroupInput>(py)?;
            let group_out = tree.add_node::<NodeGroupOutput>(py)?;
            let extrude = tree.add_node::<GeometryNodeExtrudeMesh>(py)?;
            // Generated typed RNA prop, free after the typed add_node.
            extrude.set_mode(py, &GeometryNodeExtrudeMesh_mode::Faces)?;
            tree.link(py, &group_in, "Geometry", &extrude, "Mesh")?;
            tree.link(py, &group_in, "Scale", &extrude, "Offset Scale")?;
            tree.link(py, &extrude, "Mesh", &group_out, "Geometry")?;
            // Generic unlinked-default setter on a bool socket.
            extrude.set_input(py, "Individual", false)?;

            // Modifier wiring + input by interface NAME.
            let modifier = cube.add_geometry_nodes(py, &tree)?;
            modifier.set_input(py, "Scale", 3.0)?;
            assert!(
                (modifier.input_value::<f64>(py, "Scale")? - 3.0).abs() < 1e-6,
                "modifier input round-trip"
            );
            // Same input via its Socket_N identifier.
            modifier.set_input(py, "Socket_2", 3.0)?;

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
            let _blend = BlendProject::empty(py)?;
            let tree = GeometryNodeTree::new(py, "Contracts")?;

            // Wrong tree family and unknown bl_idname error at the bpy layer.
            assert!(
                tree.add_node::<ShaderNodeTexImage>(py).is_err(),
                "shader-only node in a geometry tree must fail"
            );
            assert!(
                tree.add_node_by_name(py, "GeometryNodeDoesNotExist")
                    .is_err(),
                "unknown node type must fail"
            );

            // Shared-family node + duplicate socket names: first-match vs index access.
            let math = tree.add_node::<ShaderNodeMath>(py)?;
            math.set_input(py, "Value", 1.0)?; // first "Value" input
            math.input_at(py, 1)?
                .downcast::<NodeSocketFloat>(py)?
                .set_default_value(py, 2.0)?;
            let first: f64 = math
                .input_as::<NodeSocketFloat>(py, "Value")?
                .default_value(py)?;
            assert!((first - 1.0).abs() < 1e-6, "name lookup is first-match");

            // output_at: positional output access matches the by-name lookup; out-of-range errors.
            assert_eq!(
                math.output_at(py, 0)?.name(py)?,
                math.output(py, "Value")?.name(py)?,
                "output_at(0) resolves the same socket as output(\"Value\")"
            );
            assert!(
                matches!(math.output_at(py, 99), Err(BlError::ValueError(_))),
                "out-of-range output index is a ValueError"
            );

            // link_sockets orientation guards: a reversed socket pair is rejected on each side.
            let value_in = math.input(py, "Value")?;
            let value_out = math.output(py, "Value")?;
            assert!(
                matches!(
                    tree.link_sockets(py, &value_in, &value_out),
                    Err(BlError::ValueError(_))
                ),
                "link source that is not an output socket is rejected"
            );
            assert!(
                matches!(
                    tree.link_sockets(py, &value_out, &value_out),
                    Err(BlError::ValueError(_))
                ),
                "link target that is not an input socket is rejected"
            );

            // find_node positive path: the tree returns (and types) the node named `name`.
            let math_name = math
                .bind(py)
                .getattr(intern!(py, "name"))?
                .extract::<String>()?;
            tree.find_node(py, &math_name)?
                .downcast::<ShaderNodeMath>(py)?;

            // Socket-name miss lists candidates as a ValueError.
            match math.input(py, "Nope") {
                Err(BlError::ValueError(msg)) => {
                    assert!(msg.contains("available"), "miss message lists candidates")
                }
                other => panic!("expected ValueError for unknown socket, got {other:?}"),
            }

            // find_node miss is a ValueError too.
            assert!(matches!(
                tree.find_node(py, "Nope"),
                Err(BlError::ValueError(_))
            ));

            // Geometry-first guard: non-empty interface rejects add_geometry_io.
            let tree2 = GeometryNodeTree::new(py, "WrongOrder")?;
            tree2
                .interface(py)?
                .expect("node tree interface")
                .add_input::<NodeSocketFloat>(py, "Scale")?;
            assert!(matches!(
                tree2
                    .interface(py)?
                    .expect("node tree interface")
                    .add_geometry_io(py),
                Err(BlError::ValueError(_))
            ));

            // as_nodes wrong-downcast contract.
            let cube = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;
            assert!(
                cube.add_modifier(py, Modifier_type::Subsurf)?
                    .as_nodes(py)
                    .is_err(),
                "downcasting a SUBSURF modifier to NodesModifier must fail"
            );

            // Unknown modifier input key is a ValueError with candidates.
            let gn_tree = GeometryNodeTree::new(py, "ForModifier")?;
            gn_tree
                .interface(py)?
                .expect("node tree interface")
                .add_geometry_io(py)?;
            let modifier = cube.add_geometry_nodes(py, &gn_tree)?;
            assert!(matches!(
                modifier.set_input(py, "Nope", 1.0),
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
            let _blend = BlendProject::empty(py)?;
            let cube = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // GN group: geometry-first + a Float "Density" input; add it as a NODES modifier.
            let tree = GeometryNodeTree::new(py, "Attr")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(py)?;
            iface.add_input::<NodeSocketFloat>(py, "Density")?;
            let modifier = cube.add_geometry_nodes(py, &tree)?;

            // A fresh input starts in VALUE mode.
            assert!(
                !modifier.input_uses_attribute(py, "Density")?,
                "fresh input is in VALUE mode"
            );
            assert_eq!(modifier.input_attribute(py, "Density")?, None);

            // Drive the input from a named attribute.
            modifier.set_input_attribute(py, "Density", "my_density")?;
            assert!(
                modifier.input_uses_attribute(py, "Density")?,
                "set_input_attribute switches to ATTRIBUTE mode"
            );
            assert_eq!(
                modifier.input_attribute(py, "Density")?,
                Some("my_density".to_string()),
                "attribute name round-trips"
            );

            // A value write that fails (a vector into a scalar Float input) must NOT leave the
            // mode flipped to VALUE: the input's ATTRIBUTE binding has to survive intact.
            assert!(
                modifier
                    .set_input(py, "Density", [1.0_f64, 2.0, 3.0])
                    .is_err(),
                "writing a vector value to a scalar Float input must fail"
            );
            assert!(
                modifier.input_uses_attribute(py, "Density")?,
                "a failed set_input must restore ATTRIBUTE mode, not leave it flipped to VALUE"
            );
            assert_eq!(
                modifier.input_attribute(py, "Density")?,
                Some("my_density".to_string()),
                "the attribute binding must survive a failed value write"
            );

            // set_input flips the input back to VALUE mode and the value takes effect.
            modifier.set_input(py, "Density", 1.5)?;
            assert!(
                !modifier.input_uses_attribute(py, "Density")?,
                "set_input resets to VALUE mode"
            );
            assert_eq!(
                modifier.input_attribute(py, "Density")?,
                None,
                "no attribute reported in VALUE mode"
            );
            assert!(
                (modifier.input_value::<f64>(py, "Density")? - 1.5).abs() < 1e-6,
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
            let _blend = BlendProject::empty(py)?;
            let cube = Object::new_mesh_primitive_cube(
                py,
                1.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Tree: group_in.Geometry -> Bake -> group_out.Geometry (index-based to avoid guessing
            // the bake node's socket names).
            let tree = GeometryNodeTree::new(py, "Baked")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(py)?;
            let group_in = tree.add_node::<NodeGroupInput>(py)?;
            let group_out = tree.add_node::<NodeGroupOutput>(py)?;
            let bake = tree.add_node::<GeometryNodeBake>(py)?;
            tree.link_sockets(
                py,
                &group_in.output(py, "Geometry")?,
                &bake.input_at(py, 0)?,
            )?;
            tree.link_sockets(
                py,
                &bake.output_at(py, 0)?,
                &group_out.input(py, "Geometry")?,
            )?;

            let modifier = cube.add_geometry_nodes(py, &tree)?;

            // Bake to disk in a fresh temp directory.
            let dir = std::env::temp_dir().join("blr_bake_static");
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create bake dir");
            let dir_str = dir.to_str().expect("bake dir is UTF-8");
            modifier.set_bake_target(py, &NodesModifier_bake_target::Disk)?;
            modifier.set_bake_directory(py, dir_str)?;

            modifier.bake(py)?;
            let written = std::fs::read_dir(&dir).expect("read bake dir").count();
            assert!(written > 0, "bake wrote artifacts to the bake directory");

            // bake_single: re-bake one entry by its bake_id (the single-entry path).
            let first_bake_id = modifier
                .bakes(py)?
                .iter(py)?
                .first()
                .expect("modifier has a bake entry")
                .bake_id(py)?;
            modifier.bake_single(py, first_bake_id)?;
            assert!(
                std::fs::read_dir(&dir).expect("read bake dir").count() > 0,
                "bake_single kept the bake artifacts"
            );

            // delete_bakes must not error (clears the bake state).
            modifier.delete_bakes(py)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn modifier_simulation_bake() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;
            let cube = Object::new_mesh_primitive_cube(
                py,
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
            scene.set_frame_range(py, 1, 3)?;

            // Tree with a Simulation Input/Output zone; geometry routed through it.
            let tree = GeometryNodeTree::new(py, "Sim")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(py)?;
            let group_in = tree.add_node::<NodeGroupInput>(py)?;
            let group_out = tree.add_node::<NodeGroupOutput>(py)?;
            let sim_out = tree.add_node::<GeometryNodeSimulationOutput>(py)?;
            let sim_in = tree.add_node::<GeometryNodeSimulationInput>(py)?;
            // Pair the zone (bpy method, not wrapped in blr).
            sim_in
                .bind(py)
                .call_method1(intern!(py, "pair_with_output"), (sim_out.bind(py),))?;
            tree.link_sockets(
                py,
                &group_in.output(py, "Geometry")?,
                &sim_in.input_at(py, 0)?,
            )?;
            tree.link_sockets(py, &sim_in.output_at(py, 0)?, &sim_out.input_at(py, 0)?)?;
            tree.link_sockets(
                py,
                &sim_out.output_at(py, 0)?,
                &group_out.input(py, "Geometry")?,
            )?;

            let modifier = cube.add_geometry_nodes(py, &tree)?;

            // Bake the simulation cache to disk so it produces observable artifacts, mirroring
            // modifier_static_bake (the modifier's bake_target/bake_directory govern both).
            let dir = std::env::temp_dir().join("blr_bake_sim");
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create sim bake dir");
            modifier.set_bake_target(py, &NodesModifier_bake_target::Disk)?;
            modifier.set_bake_directory(py, dir.to_str().expect("bake dir is UTF-8"))?;

            // Full-range simulation cache bake must succeed headless.
            modifier.bake_simulations(py)?;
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
            modifier.delete_simulations(py)?;
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone (one test per process) inside the bpy container"]
    fn interface_attribute_hints() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;
            let tree = GeometryNodeTree::new(py, "IfaceAttr")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(py)?;

            // Float input configured for attribute use via the convenience (domain + default name).
            let density = iface.add_input::<NodeSocketFloat>(py, "Density")?;
            density.set_attribute(
                py,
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
            let dir = iface.add_input::<NodeSocketVector>(py, "Dir")?;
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
