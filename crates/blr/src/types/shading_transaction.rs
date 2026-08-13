//! Private transactional texture-graph construction shared by materials and worlds.

use std::path::Path;

use blr_sys::{
    bpy::types::{
        Image, Node, ShaderNodeNormalMap, ShaderNodeTexEnvironment, ShaderNodeTexImage,
        ShaderNodeTree,
    },
    PyObjectBase, PyTypeMarker,
};
use pyo3::{intern, prelude::*};

use crate::{
    result::Result, runtime::SessionAccess, types::nodes::NodeTreeExt, utils::transaction,
};

#[derive(Clone, Copy, Debug)]
pub(crate) enum TexturePlan {
    BaseColor,
    Roughness,
    Normal,
    Environment,
}

impl TexturePlan {
    const fn data_map(self) -> bool {
        matches!(self, Self::Roughness | Self::Normal)
    }

    const fn primary_kind(self) -> TextureNodeKind {
        match self {
            Self::Environment => TextureNodeKind::Environment,
            _ => TextureNodeKind::Image,
        }
    }

    const fn target_input(self) -> &'static str {
        match self {
            Self::BaseColor => "Base Color",
            Self::Roughness => "Roughness",
            Self::Normal => "Normal",
            Self::Environment => "Color",
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum TextureNodeKind {
    Image,
    NormalMap,
    Environment,
}

trait TextureMutationBackend {
    type Image;
    type Node;

    fn load_image(&self, path: &str) -> Result<Self::Image>;
    fn clone_image(&self, image: &Self::Image) -> Self::Image;
    fn remove_image(&self, image: &Self::Image) -> Result<()>;
    fn set_non_color(&self, image: &Self::Image) -> Result<()>;
    fn add_node(&self, kind: TextureNodeKind) -> Result<Self::Node>;
    fn clone_node(&self, node: &Self::Node) -> Self::Node;
    fn remove_node(&self, node: &Self::Node) -> Result<()>;
    fn bind_image(&self, node: &Self::Node, image: &Self::Image) -> Result<()>;
    fn link(&self, from: &Self::Node, output: &str, to: &Self::Node, input: &str) -> Result<()>;
    fn target(&self) -> Self::Node;
}

fn execute_texture_plan<'a, B>(backend: &'a B, path: &str, plan: TexturePlan) -> Result<()>
where
    B: TextureMutationBackend,
    B::Image: 'a,
    B::Node: 'a,
{
    transaction::run("install shader texture", |runner| {
        let image = runner.non_restorable_step(|| backend.load_image(path))?;
        let rollback_image = backend.clone_image(&image);
        runner.register_rollback(move || backend.remove_image(&rollback_image));

        if plan.data_map() {
            runner.non_restorable_step(|| backend.set_non_color(&image))?;
        }

        let primary = runner.non_restorable_step(|| backend.add_node(plan.primary_kind()))?;
        let rollback_primary = backend.clone_node(&primary);
        runner.register_rollback(move || backend.remove_node(&rollback_primary));
        runner.non_restorable_step(|| backend.bind_image(&primary, &image))?;

        let target = backend.target();
        if matches!(plan, TexturePlan::Normal) {
            let normal =
                runner.non_restorable_step(|| backend.add_node(TextureNodeKind::NormalMap))?;
            let rollback_normal = backend.clone_node(&normal);
            runner.register_rollback(move || backend.remove_node(&rollback_normal));
            runner.non_restorable_step(|| backend.link(&primary, "Color", &normal, "Color"))?;
            runner.non_restorable_step(|| {
                backend.link(&normal, "Normal", &target, plan.target_input())
            })?;
        } else {
            runner.non_restorable_step(|| {
                backend.link(&primary, "Color", &target, plan.target_input())
            })?;
        }
        Ok(())
    })
}

struct BlenderTextureBackend<'tree, 'session, 'py> {
    access: SessionAccess<'session, 'py>,
    tree: &'tree ShaderNodeTree,
    target: Node,
}

impl TextureMutationBackend for BlenderTextureBackend<'_, '_, '_> {
    type Image = Image;
    type Node = Node;

    fn load_image(&self, path: &str) -> Result<Self::Image> {
        let py = self.access.raw_python();
        Ok(py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?
            .call_method1(intern!(py, "load"), (path,))?
            .extract()?)
    }

    fn clone_image(&self, image: &Self::Image) -> Self::Image {
        image.clone_ref(self.access.raw_python())
    }

    fn remove_image(&self, image: &Self::Image) -> Result<()> {
        let py = self.access.raw_python();
        py.import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "images"))?
            .call_method1(intern!(py, "remove"), (image.bind(py),))?;
        Ok(())
    }

    fn set_non_color(&self, image: &Self::Image) -> Result<()> {
        let py = self.access.raw_python();
        image
            .bind(py)
            .getattr(intern!(py, "colorspace_settings"))?
            .setattr(intern!(py, "name"), "Non-Color")?;
        Ok(())
    }

    fn add_node(&self, kind: TextureNodeKind) -> Result<Self::Node> {
        let py = self.access.raw_python();
        let node = match kind {
            TextureNodeKind::Image => self
                .tree
                .add_node::<ShaderNodeTexImage>(self.access)?
                .bind(py)
                .extract()?,
            TextureNodeKind::NormalMap => self
                .tree
                .add_node::<ShaderNodeNormalMap>(self.access)?
                .bind(py)
                .extract()?,
            TextureNodeKind::Environment => self
                .tree
                .add_node::<ShaderNodeTexEnvironment>(self.access)?
                .bind(py)
                .extract()?,
        };
        Ok(node)
    }

    fn clone_node(&self, node: &Self::Node) -> Self::Node {
        node.clone_ref(self.access.raw_python())
    }

    fn remove_node(&self, node: &Self::Node) -> Result<()> {
        self.tree.remove_node(self.access, node)
    }

    fn bind_image(&self, node: &Self::Node, image: &Self::Image) -> Result<()> {
        let py = self.access.raw_python();
        node.bind(py)
            .setattr(intern!(py, "image"), image.bind(py))?;
        Ok(())
    }

    fn link(&self, from: &Self::Node, output: &str, to: &Self::Node, input: &str) -> Result<()> {
        self.tree.link(self.access, from, output, to, input)?;
        Ok(())
    }

    fn target(&self) -> Self::Node {
        self.target.clone_ref(self.access.raw_python())
    }
}

pub(crate) fn install_texture(
    access: SessionAccess<'_, '_>,
    tree: &ShaderNodeTree,
    target: Node,
    image_path: &Path,
    plan: TexturePlan,
) -> Result<()> {
    let path = image_path.to_str().ok_or_else(|| {
        crate::error::BlError::ValueError(format!(
            "Texture path is not valid UTF-8: {}",
            image_path.display()
        ))
    })?;
    execute_texture_plan(
        &BlenderTextureBackend {
            access,
            tree,
            target,
        },
        path,
        plan,
    )
}

#[cfg(test)]
mod tests {
    use std::{
        cell::RefCell,
        collections::{BTreeMap, BTreeSet},
    };

    use crate::error::BlError;

    use super::*;

    #[derive(Default)]
    struct RecordingState {
        images: BTreeSet<String>,
        nodes: BTreeSet<String>,
        bindings: BTreeMap<String, String>,
        links: BTreeSet<(String, String)>,
        attempt: usize,
        fail_at: Option<usize>,
        fail_rollbacks: BTreeSet<String>,
        rollback_order: Vec<String>,
    }

    #[derive(Default)]
    struct RecordingBackend {
        state: RefCell<RecordingState>,
    }

    impl RecordingBackend {
        fn mutate(&self, apply: impl FnOnce(&mut RecordingState)) -> Result<()> {
            let mut state = self.state.borrow_mut();
            let attempt = state.attempt;
            state.attempt += 1;
            apply(&mut state);
            if state.fail_at == Some(attempt) {
                Err(BlError::ValueError(format!("step {attempt} failed")))
            } else {
                Ok(())
            }
        }
    }

    impl TextureMutationBackend for RecordingBackend {
        type Image = String;
        type Node = String;

        fn load_image(&self, path: &str) -> Result<Self::Image> {
            let mut state = self.state.borrow_mut();
            let attempt = state.attempt;
            state.attempt += 1;
            if state.fail_at == Some(attempt) {
                return Err(BlError::ValueError(format!("step {attempt} failed")));
            }
            state.images.insert(path.to_owned());
            Ok(path.to_owned())
        }

        fn clone_image(&self, image: &Self::Image) -> Self::Image {
            image.clone()
        }

        fn remove_image(&self, image: &Self::Image) -> Result<()> {
            let mut state = self.state.borrow_mut();
            state.rollback_order.push("image".to_owned());
            if state.fail_rollbacks.contains("image") {
                return Err(BlError::ValueError("rollback image failed".to_owned()));
            }
            state.images.remove(image);
            Ok(())
        }

        fn set_non_color(&self, _image: &Self::Image) -> Result<()> {
            self.mutate(|_| {})
        }

        fn add_node(&self, kind: TextureNodeKind) -> Result<Self::Node> {
            let name = match kind {
                TextureNodeKind::Image => "image",
                TextureNodeKind::NormalMap => "normal",
                TextureNodeKind::Environment => "environment",
            };
            let mut state = self.state.borrow_mut();
            let attempt = state.attempt;
            state.attempt += 1;
            if state.fail_at == Some(attempt) {
                return Err(BlError::ValueError(format!("step {attempt} failed")));
            }
            state.nodes.insert(name.to_owned());
            Ok(name.to_owned())
        }

        fn clone_node(&self, node: &Self::Node) -> Self::Node {
            node.clone()
        }

        fn remove_node(&self, node: &Self::Node) -> Result<()> {
            let mut state = self.state.borrow_mut();
            let rollback_key = format!("node:{node}");
            state.rollback_order.push(rollback_key.clone());
            if state.fail_rollbacks.contains(&rollback_key) {
                return Err(BlError::ValueError(format!("rollback node {node} failed")));
            }
            state.nodes.remove(node);
            state.bindings.remove(node);
            state.links.retain(|(from, to)| from != node && to != node);
            Ok(())
        }

        fn bind_image(&self, node: &Self::Node, image: &Self::Image) -> Result<()> {
            self.mutate(|state| {
                state.bindings.insert(node.clone(), image.clone());
            })
        }

        fn link(
            &self,
            from: &Self::Node,
            _output: &str,
            to: &Self::Node,
            _input: &str,
        ) -> Result<()> {
            self.mutate(|state| {
                state.links.insert((from.clone(), to.clone()));
            })
        }

        fn target(&self) -> Self::Node {
            "target".to_owned()
        }
    }

    fn diagnostics(error: &BlError, output: &mut Vec<String>) {
        match error {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                diagnostics(primary, output);
                diagnostics(cleanup, output);
            }
            other => output.push(other.to_string()),
        }
    }

    fn assert_failure_positions(plan: TexturePlan, steps: usize) {
        for fail_at in 0..steps {
            let backend = RecordingBackend {
                state: RefCell::new(RecordingState {
                    fail_at: Some(fail_at),
                    ..RecordingState::default()
                }),
            };
            let result = execute_texture_plan(&backend, "texture.png", plan);
            assert!(result.is_err(), "failure {fail_at} must fail");
            let state = backend.state.borrow();
            assert!(state.images.is_empty(), "failure {fail_at} left images");
            assert!(state.nodes.is_empty(), "failure {fail_at} left nodes");
            assert!(state.bindings.is_empty(), "failure {fail_at} left bindings");
            assert!(state.links.is_empty(), "failure {fail_at} left links");

            let expected: Vec<String> = match plan {
                TexturePlan::BaseColor => match fail_at {
                    0 => vec![],
                    1 => vec!["image".to_owned()],
                    _ => vec!["node:image".to_owned(), "image".to_owned()],
                },
                TexturePlan::Environment => match fail_at {
                    0 => vec![],
                    1 => vec!["image".to_owned()],
                    _ => vec!["node:environment".to_owned(), "image".to_owned()],
                },
                TexturePlan::Roughness => match fail_at {
                    0 => vec![],
                    1 | 2 => vec!["image".to_owned()],
                    _ => vec!["node:image".to_owned(), "image".to_owned()],
                },
                TexturePlan::Normal => match fail_at {
                    0 => vec![],
                    1 | 2 => vec!["image".to_owned()],
                    3 | 4 => vec!["node:image".to_owned(), "image".to_owned()],
                    _ => vec![
                        "node:normal".to_owned(),
                        "node:image".to_owned(),
                        "image".to_owned(),
                    ],
                },
            };
            assert_eq!(state.rollback_order, expected, "failure {fail_at}");
        }
    }

    #[test]
    fn one_node_plans_restore_every_failure_position() {
        assert_failure_positions(TexturePlan::BaseColor, 4);
        assert_failure_positions(TexturePlan::Roughness, 5);
        assert_failure_positions(TexturePlan::Environment, 4);
    }

    #[test]
    fn normal_plan_restores_every_failure_position() {
        assert_failure_positions(TexturePlan::Normal, 7);
    }

    #[test]
    fn texture_plan_attempts_and_preserves_every_cleanup_failure() {
        let backend = RecordingBackend {
            state: RefCell::new(RecordingState {
                fail_at: Some(6),
                fail_rollbacks: BTreeSet::from([
                    "node:normal".to_owned(),
                    "node:image".to_owned(),
                    "image".to_owned(),
                ]),
                ..RecordingState::default()
            }),
        };
        let error = execute_texture_plan(&backend, "texture.png", TexturePlan::Normal)
            .expect_err("last link must fail");
        let state = backend.state.borrow();
        assert_eq!(state.rollback_order, ["node:normal", "node:image", "image"]);
        let mut messages = Vec::new();
        diagnostics(&error, &mut messages);
        assert_eq!(messages.len(), 4);
        assert!(messages[0].contains("step 6 failed"));
        assert!(messages[1].contains("rollback node normal failed"));
        assert!(messages[2].contains("rollback node image failed"));
        assert!(messages[3].contains("rollback image failed"));
    }

    #[test]
    fn texture_plan_success_keeps_resources_without_rollback() {
        let backend = RecordingBackend::default();
        execute_texture_plan(&backend, "texture.png", TexturePlan::Normal).unwrap();
        let state = backend.state.borrow();
        assert_eq!(state.images.len(), 1);
        assert_eq!(state.nodes.len(), 2);
        assert_eq!(state.links.len(), 2);
        assert!(state.rollback_order.is_empty());
    }
}
