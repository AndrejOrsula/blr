//! Live tests for the Blender 5.2 simulation-zone ergonomics: state-item management on the
//! zone's output node, and an end-to-end evaluated-geometry proof that state accumulates across
//! frames.
//!
//! `#[ignore]`d because they need a live embedded `bpy`; run with
//! `cargo test -p blr -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::blr_sys::bpy::types::GeometryNodeSetPosition;
    use blr::prelude::*;
    use blr::types::{
        NodeGroupInput, NodeGroupOutput, SimulationStateItem_attribute_domain, SocketItemType,
    };
    use blr::{GeometryNodeTree, Object};
    use pyo3::prelude::*;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn simulation_zone_state_items() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;
            let tree = GeometryNodeTree::new(py, "SimZone")?;

            // Zone pairing + typed round-trip back to the output node.
            let (sim_in, sim_out) = tree.add_simulation_zone(py)?;
            let paired = sim_in.paired_output_node(py)?;
            assert_eq!(paired.name(py)?, sim_out.name(py)?);

            // Blender creates the simulation output node WITH a default "Geometry" state item
            // (probe-verified on 5.2.0 final) — adding another "Geometry" would dedup to
            // "Geometry.001". Read the default back through the shared vocabulary instead.
            assert_eq!(sim_out.state_items(py)?.len(py)?, 1);
            let geo = sim_out
                .state_items(py)?
                .get(py, 0)?
                .expect("default state item present after zone creation");
            assert_eq!(
                SocketItemType::from(geo.socket_type(py)?),
                SocketItemType::Geometry
            );
            assert_eq!(geo.name(py)?, "Geometry");

            // attribute_domain through the generated enum (sim items have no structure_type).
            // Item-handle validity: `geo` must not be read past this mutation; `vel` is read
            // IMMEDIATELY after its add.
            let vel = sim_out.add_state_item(py, SocketItemType::Vector, "Velocity")?;
            assert_eq!(
                SocketItemType::from(vel.socket_type(py)?),
                SocketItemType::Vector
            );
            vel.set_attribute_domain(py, &SimulationStateItem_attribute_domain::Point)?;
            assert_eq!(
                vel.attribute_domain(py)?,
                SimulationStateItem_attribute_domain::Point
            );

            // `vel` must not be read past this mutation; `age` is read immediately.
            let age = sim_out.add_state_item(py, SocketItemType::Float, "Age")?;
            assert_eq!(
                SocketItemType::from(age.socket_type(py)?),
                SocketItemType::Float
            );
            assert_eq!(sim_out.state_items(py)?.len(py)?, 3);

            // State items materialize as sockets on BOTH zone nodes — the default item's
            // "Geometry" sockets and the added items' "Velocity"/"Age" sockets alike.
            sim_in.output(py, "Geometry")?;
            sim_out.input(py, "Geometry")?;
            sim_in.output(py, "Velocity")?;
            sim_out.input(py, "Velocity")?;
            sim_in.output(py, "Age")?;
            sim_out.input(py, "Age")?;

            // move: "Age" (index 2) to index 0; re-fetch before reading.
            sim_out.move_state_item(py, 2, 0)?;
            let first = sim_out
                .state_items(py)?
                .get(py, 0)?
                .expect("index 0 present after move");
            assert_eq!(first.name(py)?, "Age");

            // Handle-free removal, then by-handle removal with a fresh fetch, then clear.
            sim_out.remove_state_item_at(py, 0)?;
            assert_eq!(sim_out.state_items(py)?.len(py)?, 2);
            let fresh = sim_out
                .state_items(py)?
                .get(py, 0)?
                .expect("index 0 present after remove_state_item_at");
            sim_out.remove_state_item(py, &fresh)?;
            assert_eq!(sim_out.state_items(py)?.len(py)?, 1);
            sim_out.clear_state_items(py)?;
            assert_eq!(sim_out.state_items(py)?.len(py)?, 0);
            Ok(())
        })
    }

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn simulation_zone_end_to_end() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;
            let cube = Object::new_mesh_primitive_cube(
                py,
                2.0,
                true,
                [0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0],
                [1.0, 1.0, 1.0],
            )?;

            // Baseline: the cube's own max-Z before any geometry-nodes modifier is attached.
            let baseline_depsgraph = blr::bpy::evaluated_depsgraph_get(py)?;
            let baseline_max_z =
                cube.with_evaluated_mesh(py, &baseline_depsgraph, false, |py, mesh| {
                    Ok(mesh
                        .positions(py)?
                        .iter()
                        .map(|p| p[2])
                        .fold(f32::NEG_INFINITY, f32::max))
                })?;

            let tree = GeometryNodeTree::new(py, "SimZoneE2E")?;
            let iface = tree.interface(py)?.expect("node tree interface");
            iface.add_geometry_io(py)?;
            let group_in = tree.add_node::<NodeGroupInput>(py)?;
            let group_out = tree.add_node::<NodeGroupOutput>(py)?;

            // Simulation zone whose body offsets positions by +0.5 in Z each step; the zone's
            // default "Geometry" state item (created with the output node) carries the geometry
            // itself, so no add_state_item is needed.
            let (sim_in, sim_out) = tree.add_simulation_zone(py)?;
            let set_pos = tree.add_node::<GeometryNodeSetPosition>(py)?;
            set_pos.set_input(py, "Offset", [0.0, 0.0, 0.5])?;
            tree.link(py, &group_in, "Geometry", &sim_in, "Geometry")?;
            tree.link(py, &sim_in, "Geometry", &set_pos, "Geometry")?;
            tree.link(py, &set_pos, "Geometry", &sim_out, "Geometry")?;
            tree.link(py, &sim_out, "Geometry", &group_out, "Geometry")?;

            cube.add_geometry_nodes(py, &tree)?;

            // Step the scene frame-by-frame (simulation zones accumulate state sequentially, so
            // every intermediate frame must be evaluated — jumping straight to frame 5 would skip
            // the steps in between). Capture the evaluated max-Z at frame 1 and frame 5.
            let scene = blr::bpy::context::scene(py)?.expect("context scene");
            let mut max_z_frame1 = None;
            let mut max_z_frame5 = None;
            for frame in 1..=5 {
                scene.set_frame(py, frame)?;
                // A fresh depsgraph is fetched after every `set_frame` (the baseline one, and any
                // from a prior frame, predate this frame's evaluation).
                let depsgraph = blr::bpy::evaluated_depsgraph_get(py)?;
                let max_z = cube.with_evaluated_mesh(py, &depsgraph, false, |py, mesh| {
                    Ok(mesh
                        .positions(py)?
                        .iter()
                        .map(|p| p[2])
                        .fold(f32::NEG_INFINITY, f32::max))
                })?;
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
