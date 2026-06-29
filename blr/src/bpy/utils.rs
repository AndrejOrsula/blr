//! Bindings for [`bpy.utils`](https://docs.blender.org/api/latest/bpy.utils.html).
use crate::result::Result;
use pyo3::{intern, prelude::*};
use std::path::{Path, PathBuf};

/// Borrows the `bpy.utils` module.
fn utils(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "utils"))?)
}

pub fn register_class(py: Python, cls: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "register_class"), (cls,))?;
    Ok(())
}

pub fn unregister_class(py: Python, cls: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "unregister_class"), (cls,))?;
    Ok(())
}

pub fn manual_map(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(utils(py)?.call_method0(intern!(py, "manual_map"))?)
}

pub fn register_manual_map(py: Python, manual_hook: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "register_manual_map"), (manual_hook,))?;
    Ok(())
}

pub fn unregister_manual_map(py: Python, manual_hook: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "unregister_manual_map"), (manual_hook,))?;
    Ok(())
}

pub fn register_classes_factory<'py>(
    py: Python<'py>,
    classes: &Bound<'py, PyAny>,
) -> Result<Bound<'py, PyAny>> {
    Ok(utils(py)?.call_method1(intern!(py, "register_classes_factory"), (classes,))?)
}

pub fn register_submodule_factory<'py>(
    py: Python<'py>,
    module_name: &str,
    submodule_names: Vec<&str>,
) -> Result<(Bound<'py, PyAny>, Bound<'py, PyAny>)> {
    Ok(utils(py)?
        .call_method1(
            intern!(py, "register_submodule_factory"),
            (module_name, submodule_names),
        )?
        .extract()?)
}

pub fn register_tool(
    py: Python,
    tool_cls: &Bound<'_, PyAny>,
    separator: bool,
    group: bool,
) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "register_tool"), (tool_cls, separator, group))?;
    Ok(())
}

pub fn unregister_tool(py: Python, tool_cls: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "unregister_tool"), (tool_cls,))?;
    Ok(())
}

pub fn blend_paths(py: Python) -> Result<Vec<PathBuf>> {
    Ok(utils(py)?
        .call_method0(intern!(py, "blend_paths"))?
        .extract()?)
}

pub fn resource_path(py: Python, r#type: &str) -> Result<PathBuf> {
    Ok(utils(py)?
        .call_method1(intern!(py, "resource_path"), (r#type,))?
        .extract()?)
}

pub fn user_resource(py: Python, resource_type: &str) -> Result<PathBuf> {
    Ok(utils(py)?
        .call_method1(intern!(py, "user_resource"), (resource_type,))?
        .extract()?)
}

pub fn system_resource(py: Python, r#type: &str) -> Result<PathBuf> {
    Ok(utils(py)?
        .call_method1(intern!(py, "system_resource"), (r#type,))?
        .extract()?)
}

pub fn is_path_builtin(py: Python, path: &Path) -> Result<bool> {
    Ok(utils(py)?
        .call_method1(intern!(py, "is_path_builtin"), (path,))?
        .extract()?)
}

pub fn modules_from_path<'py>(py: Python<'py>, path: &Path) -> Result<Vec<Bound<'py, PyAny>>> {
    Ok(utils(py)?
        .call_method1(intern!(py, "modules_from_path"), (path,))?
        .extract()?)
}

pub fn load_scripts(py: Python, reload_scripts: bool, refresh_scripts: bool) -> Result<()> {
    utils(py)?.call_method1(
        intern!(py, "load_scripts"),
        (reload_scripts, refresh_scripts),
    )?;
    Ok(())
}

pub fn script_paths(py: Python) -> Result<Vec<PathBuf>> {
    Ok(utils(py)?
        .call_method0(intern!(py, "script_paths"))?
        .extract()?)
}

pub fn script_path_user(py: Python) -> Result<Vec<PathBuf>> {
    Ok(utils(py)?
        .call_method0(intern!(py, "script_path_user"))?
        .extract()?)
}

pub fn script_paths_pref(py: Python) -> Result<Vec<PathBuf>> {
    Ok(utils(py)?
        .call_method0(intern!(py, "script_paths_pref"))?
        .extract()?)
}

pub fn refresh_script_paths(py: Python) -> Result<()> {
    utils(py)?.call_method0(intern!(py, "refresh_script_paths"))?;
    Ok(())
}

pub fn execfile<'py>(
    py: Python<'py>,
    filepath: &Path,
    r#mod: &Bound<'py, PyAny>,
) -> Result<Bound<'py, PyAny>> {
    Ok(utils(py)?.call_method1(intern!(py, "execfile"), (filepath, r#mod))?)
}
