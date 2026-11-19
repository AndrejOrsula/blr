//! Live tests for the Blender 5.2 simulation-zone ergonomics: state-item management on the
//! zone's output node, and an end-to-end evaluated-geometry proof that state accumulates across
//! frames.
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `bash scripts/run_live_tests.sh --only nodes_simulation` in the bpy container.

#[cfg(test)]
mod tests {
    use blr::blr_sys::bpy::types::GeometryNodeSetPosition;
    use blr::bpy;
    use blr::project::BlendProject;
    use blr::result::BlResult;
    use blr::runtime::{BlenderSession, SessionAccess};
    use blr::types::{
        Depsgraph, GeometryNodeSimulationOutput, GeometryNodeTree, NodeGroupInput, NodeGroupOutput,
        Object, SimulationStateItem_attribute_domain, SocketItemType,
    };
    use pyo3::Python;

    fn evaluated_max_z(
        object: &Object,
        access: SessionAccess<'_, '_>,
        depsgraph: &Depsgraph,
    ) -> BlResult<f32> {
        use blr::types::{MeshGeometryExt, ObjectExt};

        object.with_evaluated_mesh(
            access,
            depsgraph,
            /* preserve_all_data_layers */ false,
            |access, mesh| {
                Ok(mesh
                    .positions(access)?
                    .iter()
                    .map(|position| position[2])
                    .fold(f32::NEG_INFINITY, f32::max))
            },
        )
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn simulation_zone_state_items() -> BlResult<()> {
        use blr::blr_sys::bpy::types::{NodeMethods, NodeTreeMethods};
        use blr::types::{
            GeometryNodeSimulationInputExt, GeometryNodeSimulationOutputExt, NodeExt,
            NodeTreeNewExt, NodeTreeSimulationExt,
        };

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::new(access, "SimZone")?;

            // Zone pairing + typed round-trip back to the output node.
            let node_count = tree.nodes(py)?.len(py)?;
            let link_count = tree.links(py)?.len(py)?;
            let (simulation_input, simulation_output) = tree.add_simulation_zone(access)?;
            assert_eq!(tree.nodes(py)?.len(py)?, node_count + 2);
            assert_eq!(tree.links(py)?.len(py)?, link_count);
            let paired = simulation_input.paired_output_node(access)?;
            assert_eq!(paired.name(py)?, simulation_output.name(py)?);

            // Blender creates the simulation output node WITH a default "Geometry" state item
            // (probe-verified on 5.2.0 final) — adding another "Geometry" would dedup to
            // "Geometry.001". Read the default back through the shared vocabulary instead.
            assert_eq!(simulation_output.state_items(access)?.len(access)?, 1);
            let geometry_item = simulation_output
                .state_items(access)?
                .get(access, 0)?
                .expect("default state item present after zone creation");
            assert_eq!(geometry_item.socket_type(access)?, SocketItemType::Geometry);
            assert_eq!(geometry_item.name(access)?, "Geometry");

            // attribute_domain through the generated enum (sim items have no structure_type).
            // Item-handle validity: `geometry_item` must not be read past this mutation;
            // `velocity_item` is read immediately after its add.
            let velocity_item =
                simulation_output.add_state_item(access, SocketItemType::Vector, "Velocity")?;
            assert_eq!(velocity_item.socket_type(access)?, SocketItemType::Vector);
            velocity_item
                .set_attribute_domain(access, &SimulationStateItem_attribute_domain::Point)?;
            assert_eq!(
                velocity_item.attribute_domain(access)?,
                SimulationStateItem_attribute_domain::Point
            );

            // `velocity_item` must not be read past this mutation; `age` is read immediately.
            let age = simulation_output.add_state_item(access, SocketItemType::Float, "Age")?;
            assert_eq!(age.socket_type(access)?, SocketItemType::Float);
            assert_eq!(simulation_output.state_items(access)?.len(access)?, 3);

            // State items materialize as sockets on BOTH zone nodes — the default item's
            // "Geometry" sockets and the added items' "Velocity"/"Age" sockets alike.
            simulation_input.output(access, "Geometry")?;
            simulation_output.input(access, "Geometry")?;
            simulation_input.output(access, "Velocity")?;
            simulation_output.input(access, "Velocity")?;
            simulation_input.output(access, "Age")?;
            simulation_output.input(access, "Age")?;

            // move: "Age" (index 2) to index 0; re-fetch before reading.
            simulation_output.move_state_item(access, 2, 0)?;
            let first = simulation_output
                .state_items(access)?
                .get(access, 0)?
                .expect("index 0 present after move");
            assert_eq!(first.name(access)?, "Age");

            // Handle-free removal, then by-handle removal with a fresh fetch, then clear.
            simulation_output.remove_state_item_at(access, 0)?;
            assert_eq!(simulation_output.state_items(access)?.len(access)?, 2);
            let fresh = simulation_output
                .state_items(access)?
                .get(access, 0)?
                .expect("index 0 present after remove_state_item_at");
            simulation_output.remove_state_item(access, &fresh)?;
            assert_eq!(simulation_output.state_items(access)?.len(access)?, 1);
            simulation_output.clear_state_items(access)?;
            assert_eq!(simulation_output.state_items(access)?.len(access)?, 0);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run alone in an isolated Blender process"]
    fn stale_simulation_item_keys_are_rejected_before_item_access() -> BlResult<()> {
        use blr::blr_sys::PyObjectBase;
        use blr::blr_sys::bpy::types::NodeMethods;

        use blr::types::{
            GeometryNodeSimulationOutputExt, NodeTreeExt, NodeTreeNewExt, NodeTreeSimulationExt,
        };

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let tree = GeometryNodeTree::new(access, "StaleSimulationKeys")?;
            let (_, simulation_output) = tree.add_simulation_zone(access)?;

            let cross_wrapper =
                simulation_output.add_state_item(access, SocketItemType::Float, "cross")?;
            let simulation_name = simulation_output.name(access.raw_python())?;
            let fresh_simulation = tree
                .find_node(access, &simulation_name)?
                .downcast::<GeometryNodeSimulationOutput>(access.raw_python())?;
            fresh_simulation.add_state_item(access, SocketItemType::Float, "fresh")?;
            assert!(
                cross_wrapper.name(access).is_err(),
                "cross-wrapper key must reject access after another wrapper adds an item"
            );

            let stale_after_add =
                simulation_output.add_state_item(access, SocketItemType::Float, "first")?;
            simulation_output.add_state_item(access, SocketItemType::Float, "second")?;
            assert!(
                stale_after_add.name(access).is_err(),
                "item key must reject access after another item is added"
            );

            let before_remove = simulation_output
                .state_items(access)?
                .get(access, 0)?
                .expect("item exists before remove");
            simulation_output.remove_state_item_at(access, 0)?;
            assert!(
                before_remove.name(access).is_err(),
                "item key must reject access after its item is removed"
            );

            let before_clear =
                simulation_output.add_state_item(access, SocketItemType::Boolean, "clear")?;
            simulation_output.clear_state_items(access)?;
            assert!(
                before_clear.name(access).is_err(),
                "item key must reject access after state items are cleared"
            );

            simulation_output.add_state_item(access, SocketItemType::Float, "left")?;
            simulation_output.add_state_item(access, SocketItemType::Float, "right")?;
            let before_move = simulation_output
                .state_items(access)?
                .get(access, 0)?
                .expect("item exists before move");
            simulation_output.move_state_item(access, 0, 1)?;
            assert!(
                before_move.name(access).is_err(),
                "item key must reject access after state items are moved"
            );

            let (_, independent_out) = tree.add_simulation_zone(access)?;
            let current = simulation_output
                .state_items(access)?
                .get(access, 0)?
                .expect("simulation item exists");
            independent_out.add_state_item(access, SocketItemType::Vector, "other")?;
            assert!(
                current.name(access).is_ok(),
                "item key must remain valid when another simulation zone changes"
            );
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn simulation_zone_end_to_end() -> BlResult<()> {
        use blr::blr_sys::bpy::types::NodeTreeMethods;
        use blr::types::{
            NodeExt, NodeTreeExt, NodeTreeInterfaceExt, NodeTreeNewExt, NodeTreeSimulationExt,
            ObjectExt, ObjectPrimitivesExt, SceneExt,
        };

        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let cube = Object::new_mesh_primitive_cube(
                access,
                2.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Baseline: the cube's own max-Z before any geometry-nodes modifier is attached.
            let baseline_depsgraph = bpy::evaluated_depsgraph_get(py)?;
            let baseline_max_z = evaluated_max_z(&cube, access, &baseline_depsgraph)?;

            let tree = GeometryNodeTree::new(access, "SimZoneE2E")?;
            let node_tree_interface = tree.interface(py)?.expect("node tree interface");
            node_tree_interface.add_geometry_io(access)?;
            let group_in = tree.add_node::<NodeGroupInput>(access)?;
            let group_out = tree.add_node::<NodeGroupOutput>(access)?;

            // Simulation zone whose body offsets positions by +0.5 in Z each step; the zone's
            // default "Geometry" state item (created with the output node) carries the geometry
            // itself, so no add_state_item is needed.
            let (simulation_input, simulation_output) = tree.add_simulation_zone(access)?;
            let set_position = tree.add_node::<GeometryNodeSetPosition>(access)?;
            set_position.set_input(access, "Offset", [0.0, 0.0, 0.5])?;
            tree.link(access, &group_in, "Geometry", &simulation_input, "Geometry")?;
            tree.link(
                access,
                &simulation_input,
                "Geometry",
                &set_position,
                "Geometry",
            )?;
            tree.link(
                access,
                &set_position,
                "Geometry",
                &simulation_output,
                "Geometry",
            )?;
            tree.link(
                access,
                &simulation_output,
                "Geometry",
                &group_out,
                "Geometry",
            )?;

            cube.add_geometry_nodes(access, &tree)?;

            // Step the scene frame-by-frame (simulation zones accumulate state sequentially, so
            // every intermediate frame must be evaluated — jumping straight to frame 5 would skip
            // the steps in between). Capture the evaluated max-Z at frame 1 and frame 5.
            let scene = bpy::context::scene(py)?.expect("context scene");
            let mut max_z_frame1 = None;
            let mut max_z_frame5 = None;
            for frame in 1..=5 {
                scene.set_frame(access, frame)?;
                // A fresh depsgraph is fetched after every `set_frame` (the baseline one, and any
                // from a prior frame, predate this frame's evaluation).
                let depsgraph = bpy::evaluated_depsgraph_get(py)?;
                let max_z = evaluated_max_z(&cube, access, &depsgraph)?;
                match frame {
                    1 => max_z_frame1 = Some(max_z),
                    5 => max_z_frame5 = Some(max_z),
                    _ => {}
                }
            }
            let max_z_frame1 = max_z_frame1.expect("frame 1 max-Z captured");
            let max_z_frame5 = max_z_frame5.expect("frame 5 max-Z captured");

            // Primary (load-bearing) assertion: simulation state accumulates across steps, so
            // frame 5's max-Z must be strictly greater than frame 1's.
            assert!(
                max_z_frame5 > max_z_frame1,
                "simulation state must accumulate across frames \
                 (frame 1 max-Z {max_z_frame1}, frame 5 max-Z {max_z_frame5})"
            );

            // Stronger check: each step offsets Z by +0.5, so frame N's max-Z should equal
            // baseline + N * step_offset exactly. Kept alongside the monotonic check above per
            // the spec; if a live run shows the simulation's frame indexing differs (e.g. an
            // off-by-one at the zone's first evaluated frame), weaken this to the monotonic
            // assertion only and record the observed values in a comment here.
            let step_offset: f32 = 0.5;
            assert!(
                (max_z_frame1 - (baseline_max_z + step_offset)).abs() < 1e-4,
                "frame 1 max-Z should be baseline + 1x{step_offset} \
                 (baseline {baseline_max_z}, frame 1 {max_z_frame1})"
            );
            assert!(
                (max_z_frame5 - (baseline_max_z + 5.0 * step_offset)).abs() < 1e-4,
                "frame 5 max-Z should be baseline + 5x{step_offset} \
                 (baseline {baseline_max_z}, frame 5 {max_z_frame5})"
            );
            Ok(())
        })
    }
}
