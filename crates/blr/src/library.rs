//! Native `.blend` library linking and appending for [`BlendProject`].
//!
//! Blender's own asset workflow: load datablocks (objects, collections, materials, node
//! groups) from another `.blend` file, either **linked** (`link_*` — referenced, stays in
//! the source file) or **appended** (`append_*` — copied local). Wraps the
//! `bpy.data.libraries.load` context manager (`with … as (data_from, data_to)`), which is
//! not a standard RNA method and so is unavailable through `blr_sys`.
//!
//! Loading brings datablocks into `bpy.data` and returns them; **objects are not added to
//! any scene** — make them visible with the collection API
//! (e.g. [`CollectionExt::link_object`](crate::CollectionExt::link_object)).
use crate::project::BlendProject;
use crate::utils::observability::redacted_path;
use crate::utils::pyx::finish_with_cleanup;
use crate::{error::BlError, result::Result};
use blr_sys::bpy::types::{Collection, Material, NodeTree, Object};
use pyo3::{intern, prelude::*, types::PyDict};
use std::path::Path;

/// Loads the named datablocks of one kind (`attr` = the `data_from`/`data_to` attribute,
/// e.g. `"objects"`) from `filepath` via `bpy.data.libraries.load`, linking or appending,
/// and returns them typed as `T`. The context manager's `__exit__` is always called, so the
/// load context is never left open.
fn load_ids<'py, T>(
    py: Python<'py>,
    filepath: &Path,
    attr: &str,
    names: &[&str],
    link: bool,
) -> Result<Vec<T>>
where
    T: for<'a> FromPyObject<'a, 'py>,
{
    let span = tracing::info_span!(
        "blr.library.load",
        file_name = %redacted_path(filepath),
        data_kind = attr,
        link,
        requested_count = names.len(),
    );
    let _entered = span.enter();
    let result: Result<Vec<T>> = (|| {
        if !filepath.is_file() {
            return Err(BlError::ValueError(format!(
                "file {:?} does not exist",
                filepath.display()
            )));
        }

        let libraries = py
            .import(intern!(py, "bpy"))?
            .getattr(intern!(py, "data"))?
            .getattr(intern!(py, "libraries"))?;
        let kwargs = PyDict::new(py);
        kwargs.set_item(intern!(py, "link"), link)?;
        // `libraries.load(filepath, link=link)` returns a context-manager object.
        let ctx = libraries.call_method(
            intern!(py, "load"),
            (crate::bpy::filepath_arg(filepath)?,),
            Some(&kwargs),
        )?;

        // `data_from, data_to = ctx.__enter__()`
        let entered = ctx.call_method0(intern!(py, "__enter__"))?;
        // Assign the requested names (validating availability first) and hand back the `data_to`
        // handle, then ALWAYS `__exit__` (which is what actually commits the load, swapping the
        // assigned name-strings into loaded datablock instances, and closes the handle),
        // combining so a body error is never masked by the exit.
        let body = (|| -> Result<Bound<'py, PyAny>> {
            let data_from = entered.get_item(0usize)?;
            let data_to = entered.get_item(1usize)?;
            let available: Vec<String> = data_from.getattr(attr)?.extract()?;
            let missing: Vec<&str> = names
                .iter()
                .copied()
                .filter(|name| !available.iter().any(|a| a == name))
                .collect();
            if !missing.is_empty() {
                return Err(BlError::ValueError(format!(
                    "{attr} {missing:?} not found in {:?} (available: {available:?})",
                    filepath.display()
                )));
            }
            data_to.setattr(attr, names)?;
            Ok(data_to)
        })();
        let exit = ctx
            .call_method1(intern!(py, "__exit__"), (py.None(), py.None(), py.None()))
            .map(|_| ())
            .map_err(Into::into);
        // Only after `__exit__` has committed the load do the assigned attributes hold the loaded
        // datablock instances (not the name-strings), so extract the typed handles here.
        let data_to = finish_with_cleanup(body, exit)?;
        Ok(data_to.getattr(attr)?.extract::<Vec<T>>()?)
    })();

    match &result {
        Ok(ids) => tracing::info!(loaded_count = ids.len(), "library load completed"),
        // `finish_with_cleanup` owns warnings for cleanup failures. Keep the high-level outcome as
        // context without duplicating that warning.
        Err(error) => tracing::debug!(error = %error, "library load failed"),
    }
    result
}

impl BlendProject {
    /// Appends (copies local) the named objects from the `.blend` at `filepath`.
    /// Returns the loaded objects; they are NOT added to any scene — link them into a
    /// collection to make them visible.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use blr::prelude::*;
    ///
    /// let session = BlenderSession::initialize().unwrap();
    /// let project = BlendProject::empty(&session).unwrap();
    /// let chairs = project
    ///     .append_objects("assets/furniture.blend", &["Chair"])
    ///     .unwrap();
    /// assert_eq!(chairs.len(), 1);
    /// ```
    pub fn append_objects(
        &self,
        filepath: impl AsRef<Path>,
        names: &[&str],
    ) -> Result<Vec<Object>> {
        let filepath = filepath.as_ref();
        self.session()
            .with_python(|access| load_ids(access.raw_python(), filepath, "objects", names, false))
    }

    /// Links (references) the named objects from the `.blend` at `filepath`. Returns the
    /// loaded objects; they are NOT added to any scene.
    pub fn link_objects(&self, filepath: impl AsRef<Path>, names: &[&str]) -> Result<Vec<Object>> {
        let filepath = filepath.as_ref();
        self.session()
            .with_python(|access| load_ids(access.raw_python(), filepath, "objects", names, true))
    }

    /// Appends the named collections from the `.blend` at `filepath`.
    pub fn append_collections(
        &self,
        filepath: impl AsRef<Path>,
        names: &[&str],
    ) -> Result<Vec<Collection>> {
        let filepath = filepath.as_ref();
        self.session().with_python(|access| {
            load_ids(access.raw_python(), filepath, "collections", names, false)
        })
    }

    /// Links the named collections from the `.blend` at `filepath`.
    pub fn link_collections(
        &self,
        filepath: impl AsRef<Path>,
        names: &[&str],
    ) -> Result<Vec<Collection>> {
        let filepath = filepath.as_ref();
        self.session().with_python(|access| {
            load_ids(access.raw_python(), filepath, "collections", names, true)
        })
    }

    /// Appends the named materials from the `.blend` at `filepath`.
    pub fn append_materials(
        &self,
        filepath: impl AsRef<Path>,
        names: &[&str],
    ) -> Result<Vec<Material>> {
        let filepath = filepath.as_ref();
        self.session().with_python(|access| {
            load_ids(access.raw_python(), filepath, "materials", names, false)
        })
    }

    /// Links the named materials from the `.blend` at `filepath`.
    pub fn link_materials(
        &self,
        filepath: impl AsRef<Path>,
        names: &[&str],
    ) -> Result<Vec<Material>> {
        let filepath = filepath.as_ref();
        self.session()
            .with_python(|access| load_ids(access.raw_python(), filepath, "materials", names, true))
    }

    /// Appends the named node groups from the `.blend` at `filepath`. They come back as the
    /// base [`NodeTree`]; downcast to `GeometryNodeTree`/`ShaderNodeTree`/… as needed.
    pub fn append_node_groups(
        &self,
        filepath: impl AsRef<Path>,
        names: &[&str],
    ) -> Result<Vec<NodeTree>> {
        let filepath = filepath.as_ref();
        self.session().with_python(|access| {
            load_ids(access.raw_python(), filepath, "node_groups", names, false)
        })
    }

    /// Links the named node groups from the `.blend` at `filepath` (as base [`NodeTree`]).
    pub fn link_node_groups(
        &self,
        filepath: impl AsRef<Path>,
        names: &[&str],
    ) -> Result<Vec<NodeTree>> {
        let filepath = filepath.as_ref();
        self.session().with_python(|access| {
            load_ids(access.raw_python(), filepath, "node_groups", names, true)
        })
    }
}
