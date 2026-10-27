//! Runtime integration for the compositor + texture slice: build a compositor node group on the
//! node core, assign it to the scene via `SceneExt`, and smoke-test texture-tree creation.
//!
//! `#[ignore]`d because it needs a live embedded `bpy`; run with
//! `bash scripts/run_live_tests.sh --only compositor` in the bpy container.

mod common;

#[cfg(test)]
mod tests {
    use crate::common;
    use blr::CompositorNodeTree;
    use blr::blr_sys::bpy::types::{
        CompositorNodeBlur, CompositorNodeGroup, CompositorNodeRLayers, NodeGroupOutput,
        NodeSocketColor, Scene, TextureNodeTree,
    };
    use blr::prelude::PyObjectBase;
    use blr::prelude::{
        BlResult, BlendProject, BlenderSession, NodeExt, NodeTreeExt, NodeTreeInterfaceExt,
        NodeTreeNewExt, SceneExt,
    };
    use pyo3::intern;
    use pyo3::prelude::Python;
    use pyo3::types::PyAnyMethods;

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn compositor_build_assign_and_texture_smoke() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            use blr::blr_sys::bpy::types::NodeLinkMethods;
            use blr::blr_sys::bpy::types::NodeTreeMethods;

            let session = BlenderSession::from_attached(py)?;
            let _blend = BlendProject::empty(&session)?;
            let access = session.access(py)?;
            let scene: Scene = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "context"))?
                .getattr(intern!(py, "scene"))?
                .extract()?;

            // A factory-empty scene has no compositor group.
            assert!(
                scene.compositor(access)?.is_none(),
                "fresh scene has no compositor group"
            );
            let node_groups = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "node_groups"))?;
            let initial_node_group_count = node_groups.len()?;

            // ensure_compositor creates and assigns a CompositorNodeTree.
            let compositor = scene.ensure_compositor(access, "Comp")?;
            assert_eq!(node_groups.len()?, initial_node_group_count + 1);
            let compositor_pointer = common::rna_pointer(compositor.bind(py).as_any())?;
            let assigned_pointer = common::rna_pointer(
                scene
                    .bind(py)
                    .getattr(intern!(py, "compositing_node_group"))?
                    .as_any(),
            )?;
            assert_eq!(assigned_pointer, compositor_pointer);
            // Build RLayers -> Blur (+ a NodeGroupOutput) through the node core.
            let render_layers = compositor.add_node::<CompositorNodeRLayers>(access)?;
            let blur = compositor.add_node::<CompositorNodeBlur>(access)?;
            let _output = compositor.add_node::<NodeGroupOutput>(access)?;
            let link = compositor.link(access, &render_layers, "Image", &blur, "Image")?;
            assert!(
                link.is_valid(py)?,
                "RLayers Image -> Blur Image link is valid"
            );

            // compositor() round-trips and contains the blur node.
            let assigned_compositor = scene
                .compositor(access)?
                .expect("compositor assigned after ensure");
            assigned_compositor.find_node_of::<CompositorNodeBlur>(access)?;
            assigned_compositor.find_node_of::<NodeGroupOutput>(access)?;

            // ensure_compositor is idempotent (returns the existing group, does not replace it).
            let again = scene.ensure_compositor(access, "Other")?;
            assert_eq!(node_groups.len()?, initial_node_group_count + 1);
            assert_eq!(
                common::rna_pointer(again.bind(py).as_any())?,
                compositor_pointer
            );
            let again_name: String = again.bind(py).getattr(intern!(py, "name"))?.extract()?;
            assert_eq!(
                again_name, "Comp",
                "ensure_compositor keeps the existing group"
            );

            // set_compositor re-assigns a different group.
            let replacement_compositor = CompositorNodeTree::new(access, "Comp2")?;
            scene.set_compositor(access, &replacement_compositor)?;
            let assigned: String = scene
                .compositor(access)?
                .expect("compositor set")
                .bind(py)
                .getattr(intern!(py, "name"))?
                .extract()?;
            assert_eq!(assigned, "Comp2", "set_compositor round-trip");

            // Nested compositor group: add_group::<CompositorNodeGroup> assigns the sub-tree and the
            // instance exposes the sub-group's interface sockets — the third NodeGroupInstance family
            // (geometry + shader are covered in node_group.rs).
            let compositor_sub = CompositorNodeTree::new(access, "CompSub")?;
            let compositor_interface = compositor_sub.interface(py)?.expect("node tree interface");
            compositor_interface.add_input::<NodeSocketColor>(access, "Image")?;
            compositor_interface.add_output::<NodeSocketColor>(access, "Image")?;
            let compositor_main = CompositorNodeTree::new(access, "CompMain")?;
            let compositor_group =
                compositor_main.add_group::<CompositorNodeGroup>(access, &compositor_sub)?;
            compositor_group.input(access, "Image")?;
            compositor_group.output(access, "Image")?;

            // Texture-tree smoke: creation + a node via the generic core (legacy tech, no ergonomics).
            let texture = TextureNodeTree::new(access, "Tex")?;
            texture.add_node_by_name(access, "TextureNodeChecker")?;
            assert_eq!(
                texture.nodes(py)?.iter(py)?.len(),
                1,
                "texture tree has the added checker node"
            );
            Ok(())
        })
    }
}
