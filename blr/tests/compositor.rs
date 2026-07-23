//! Runtime integration for the compositor + texture slice: build a compositor node group on the
//! node core, assign it to the scene via SceneExt, and smoke-test texture-tree creation.
//!
//! `#[ignore]`d because it needs a live embedded `bpy`; run with
//! `cargo test -p blr --features python -- --ignored` inside the bpy container.

#[cfg(test)]
mod tests {
    use blr::blr_sys::bpy::types::{
        CompositorNodeBlur, CompositorNodeGroup, CompositorNodeRLayers, NodeGroupOutput,
        NodeSocketColor, Scene, TextureNodeTree,
    };
    use blr::prelude::*;
    use blr::CompositorNodeTree;
    use pyo3::{intern, prelude::*};

    #[test]
    #[ignore = "requires a live bpy runtime; run with `--ignored` inside the bpy container"]
    fn compositor_build_assign_and_texture_smoke() -> BlResult<()> {
        Python::initialize();
        Python::attach(|py| -> BlResult<()> {
            let _blend = BlendProject::empty(py)?;
            let scene: Scene = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "context"))?
                .getattr(intern!(py, "scene"))?
                .extract()?;

            // A factory-empty scene has no compositor group.
            assert!(
                scene.compositor(py)?.is_none(),
                "fresh scene has no compositor group"
            );

            // ensure_compositor creates and assigns a CompositorNodeTree.
            let comp = scene.ensure_compositor(py, "Comp")?;
            // Build RLayers -> Blur (+ a NodeGroupOutput) through the node core.
            let rlayers = comp.add_node::<CompositorNodeRLayers>(py)?;
            let blur = comp.add_node::<CompositorNodeBlur>(py)?;
            let _output = comp.add_node::<NodeGroupOutput>(py)?;
            let link = comp.link(py, &rlayers, "Image", &blur, "Image")?;
            assert!(
                link.is_valid(py)?,
                "RLayers Image -> Blur Image link is valid"
            );

            // compositor() round-trips and contains the blur node.
            let got = scene
                .compositor(py)?
                .expect("compositor assigned after ensure");
            got.find_node_of::<CompositorNodeBlur>(py)?;
            got.find_node_of::<NodeGroupOutput>(py)?;

            // ensure_compositor is idempotent (returns the existing group, does not replace it).
            let again = scene.ensure_compositor(py, "Other")?;
            let again_name: String = again.bind(py).getattr(intern!(py, "name"))?.extract()?;
            assert_eq!(
                again_name, "Comp",
                "ensure_compositor keeps the existing group"
            );

            // set_compositor re-assigns a different group.
            let comp2 = CompositorNodeTree::new(py, "Comp2")?;
            scene.set_compositor(py, &comp2)?;
            let assigned: String = scene
                .compositor(py)?
                .expect("compositor set")
                .bind(py)
                .getattr(intern!(py, "name"))?
                .extract()?;
            assert_eq!(assigned, "Comp2", "set_compositor round-trip");

            // Nested compositor group: add_group::<CompositorNodeGroup> assigns the sub-tree and the
            // instance exposes the sub-group's interface sockets — the third NodeGroupInstance family
            // (geometry + shader are covered in node_group.rs).
            let comp_sub = CompositorNodeTree::new(py, "CompSub")?;
            let comp_iface = comp_sub.interface(py)?.expect("node tree interface");
            comp_iface.add_input::<NodeSocketColor>(py, "Image")?;
            comp_iface.add_output::<NodeSocketColor>(py, "Image")?;
            let comp_main = CompositorNodeTree::new(py, "CompMain")?;
            let comp_group = comp_main.add_group::<CompositorNodeGroup>(py, &comp_sub)?;
            comp_group.input(py, "Image")?;
            comp_group.output(py, "Image")?;

            // Texture-tree smoke: creation + a node via the generic core (legacy tech, no ergonomics).
            let texture = TextureNodeTree::new(py, "Tex")?;
            texture.add_node_by_name(py, "TextureNodeChecker")?;
            assert_eq!(
                texture.nodes(py)?.iter(py)?.len(),
                1,
                "texture tree has the added checker node"
            );
            Ok(())
        })
    }
}
