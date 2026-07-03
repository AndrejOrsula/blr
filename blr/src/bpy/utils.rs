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

/// `bpy.utils.register_class(cls)` — registers a Blender RNA class with the RNA system.
pub fn register_class(py: Python, cls: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "register_class"), (cls,))?;
    Ok(())
}

/// `bpy.utils.unregister_class(cls)` — unregisters a previously registered RNA class.
pub fn unregister_class(py: Python, cls: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "unregister_class"), (cls,))?;
    Ok(())
}

/// `bpy.utils.manual_map()` — returns the URL manual map as a raw Python object.
pub fn manual_map(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(utils(py)?.call_method0(intern!(py, "manual_map"))?)
}

/// `bpy.utils.register_manual_map(manual_hook)` — registers a manual-URL hook.
pub fn register_manual_map(py: Python, manual_hook: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "register_manual_map"), (manual_hook,))?;
    Ok(())
}

/// `bpy.utils.unregister_manual_map(manual_hook)` — unregisters a manual-URL hook.
pub fn unregister_manual_map(py: Python, manual_hook: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "unregister_manual_map"), (manual_hook,))?;
    Ok(())
}

/// `bpy.utils.register_classes_factory(classes)` — returns `(register_fn, unregister_fn)` callables for a list of classes.
pub fn register_classes_factory<'py>(
    py: Python<'py>,
    classes: &Bound<'py, PyAny>,
) -> Result<Bound<'py, PyAny>> {
    Ok(utils(py)?.call_method1(intern!(py, "register_classes_factory"), (classes,))?)
}

/// `bpy.utils.register_submodule_factory(module_name, submodule_names)` — returns `(register_fn, unregister_fn)` for a set of submodules.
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

/// `bpy.utils.register_tool(tool_cls, separator, group)` — registers a tool class.
pub fn register_tool(
    py: Python,
    tool_cls: &Bound<'_, PyAny>,
    separator: bool,
    group: bool,
) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "register_tool"), (tool_cls, separator, group))?;
    Ok(())
}

/// `bpy.utils.unregister_tool(tool_cls)` — unregisters a tool class.
pub fn unregister_tool(py: Python, tool_cls: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "unregister_tool"), (tool_cls,))?;
    Ok(())
}

/// `bpy.utils.blend_paths()` — returns absolute paths to all blend files in the current search path.
pub fn blend_paths(py: Python) -> Result<Vec<PathBuf>> {
    Ok(utils(py)?
        .call_method0(intern!(py, "blend_paths"))?
        .extract()?)
}

/// `bpy.utils.resource_path(type)` — returns the Blender resource path for `type` (e.g. `"USER"`, `"LOCAL"`, `"SYSTEM"`).
pub fn resource_path(py: Python, r#type: &str) -> Result<PathBuf> {
    Ok(utils(py)?
        .call_method1(intern!(py, "resource_path"), (r#type,))?
        .extract()?)
}

/// `bpy.utils.user_resource(resource_type)` — returns the user-writable directory for a resource type (e.g. `"SCRIPTS"`, `"CONFIG"`).
pub fn user_resource(py: Python, resource_type: &str) -> Result<PathBuf> {
    Ok(utils(py)?
        .call_method1(intern!(py, "user_resource"), (resource_type,))?
        .extract()?)
}

/// `bpy.utils.system_resource(type)` — returns the system-level directory for a resource type.
pub fn system_resource(py: Python, r#type: &str) -> Result<PathBuf> {
    Ok(utils(py)?
        .call_method1(intern!(py, "system_resource"), (r#type,))?
        .extract()?)
}

/// `bpy.utils.is_path_builtin(path)` — `true` when `path` is inside one of Blender's built-in directories.
pub fn is_path_builtin(py: Python, path: &Path) -> Result<bool> {
    Ok(utils(py)?
        .call_method1(intern!(py, "is_path_builtin"), (path,))?
        .extract()?)
}

/// `bpy.utils.modules_from_path(path)` — imports and returns all Python modules found in `path`.
pub fn modules_from_path<'py>(py: Python<'py>, path: &Path) -> Result<Vec<Bound<'py, PyAny>>> {
    Ok(utils(py)?
        .call_method1(intern!(py, "modules_from_path"), (path,))?
        .extract()?)
}

/// `bpy.utils.load_scripts(reload_scripts, refresh_scripts)` — (re)loads Python scripts.
pub fn load_scripts(py: Python, reload_scripts: bool, refresh_scripts: bool) -> Result<()> {
    utils(py)?.call_method1(
        intern!(py, "load_scripts"),
        (reload_scripts, refresh_scripts),
    )?;
    Ok(())
}

/// `bpy.utils.script_paths()` — returns all Blender script search directories.
pub fn script_paths(py: Python) -> Result<Vec<PathBuf>> {
    Ok(utils(py)?
        .call_method0(intern!(py, "script_paths"))?
        .extract()?)
}

/// `bpy.utils.script_path_user()` — returns user-level script directories.
pub fn script_path_user(py: Python) -> Result<Vec<PathBuf>> {
    Ok(utils(py)?
        .call_method0(intern!(py, "script_path_user"))?
        .extract()?)
}

/// `bpy.utils.script_paths_pref()` — returns preference-defined additional script paths.
pub fn script_paths_pref(py: Python) -> Result<Vec<PathBuf>> {
    Ok(utils(py)?
        .call_method0(intern!(py, "script_paths_pref"))?
        .extract()?)
}

/// `bpy.utils.refresh_script_paths()` — refreshes Blender's internal script path cache.
pub fn refresh_script_paths(py: Python) -> Result<()> {
    utils(py)?.call_method0(intern!(py, "refresh_script_paths"))?;
    Ok(())
}

/// `bpy.utils.execfile(filepath, mod)` — executes a Python source file in the context of `mod`.
pub fn execfile<'py>(
    py: Python<'py>,
    filepath: &Path,
    r#mod: &Bound<'py, PyAny>,
) -> Result<Bound<'py, PyAny>> {
    Ok(utils(py)?.call_method1(intern!(py, "execfile"), (filepath, r#mod))?)
}
