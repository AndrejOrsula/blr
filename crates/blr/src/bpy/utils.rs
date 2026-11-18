//! Bindings for [`bpy.utils`](https://docs.blender.org/api/latest/bpy.utils.html).
use crate::bpy;
use crate::foundation::result::Result;
use pyo3::intern;
use pyo3::prelude::{Bound, PyAny, Python};
use pyo3::types::{PyAnyMethods, PyDict, PySet};
use std::path::{Path, PathBuf};

/// Borrows the `bpy.utils` module.
fn utils(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "utils"))?)
}

/// `bpy.utils.register_class(cls)` — registers a Blender RNA class with the RNA system.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported or Blender rejects the
/// registration, for example because `cls` is not a valid RNA subclass or is already registered.
pub fn register_class(py: Python<'_>, cls: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "register_class"), (cls,))?;
    Ok(())
}

/// `bpy.utils.unregister_class(cls)` — unregisters a previously registered RNA class.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported or Blender rejects the
/// unregistration, for example because `cls` is not currently registered.
pub fn unregister_class(py: Python<'_>, cls: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "unregister_class"), (cls,))?;
    Ok(())
}

/// `bpy.utils.manual_map()` — returns the URL manual map as a raw Python object.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported or the `manual_map()` call
/// raises a Python exception.
pub fn manual_map(py: Python<'_>) -> Result<Bound<'_, PyAny>> {
    Ok(utils(py)?.call_method0(intern!(py, "manual_map"))?)
}

/// `bpy.utils.register_manual_map(manual_hook)` — registers a manual-URL hook.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported or Blender raises while
/// registering `manual_hook`.
pub fn register_manual_map(py: Python<'_>, manual_hook: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "register_manual_map"), (manual_hook,))?;
    Ok(())
}

/// `bpy.utils.unregister_manual_map(manual_hook)` — unregisters a manual-URL hook.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported or Blender raises while
/// unregistering `manual_hook`, for example because the hook was never registered.
pub fn unregister_manual_map(py: Python<'_>, manual_hook: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "unregister_manual_map"), (manual_hook,))?;
    Ok(())
}

/// The `register` and `unregister` callables a `bpy.utils` registration factory returns.
#[derive(Clone, Debug)]
pub struct RegistrationFunctions<'py> {
    /// Registers every class or submodule the factory covers, in order.
    pub register: Bound<'py, PyAny>,
    /// Unregisters them in reverse order.
    pub unregister: Bound<'py, PyAny>,
}

impl<'py> RegistrationFunctions<'py> {
    fn extract(pair: &Bound<'py, PyAny>) -> Result<Self> {
        let (register, unregister) = pair.extract()?;
        Ok(Self {
            register,
            unregister,
        })
    }
}

/// `bpy.utils.register_classes_factory(classes)` — returns the `register` and `unregister`
/// callables for a list of classes.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported, the factory call raises a
/// Python exception for `classes`, or its result cannot be extracted as a pair of Python objects.
pub fn register_classes_factory<'py>(
    py: Python<'py>,
    classes: &Bound<'py, PyAny>,
) -> Result<RegistrationFunctions<'py>> {
    RegistrationFunctions::extract(
        &utils(py)?.call_method1(intern!(py, "register_classes_factory"), (classes,))?,
    )
}

/// `bpy.utils.register_submodule_factory(module_name, submodule_names)` — returns the `register`
/// and `unregister` callables for a set of submodules.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported, the factory call raises a
/// Python exception, or its result cannot be extracted as a pair of Python objects.
pub fn register_submodule_factory<'py>(
    py: Python<'py>,
    module_name: &str,
    submodule_names: Vec<&str>,
) -> Result<RegistrationFunctions<'py>> {
    RegistrationFunctions::extract(&utils(py)?.call_method1(
        intern!(py, "register_submodule_factory"),
        (module_name, submodule_names),
    )?)
}

/// Whether [`register_tool`] draws a separator before the tool (`separator=…`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolSeparator {
    /// No separator (`separator=False`, Blender's default).
    #[default]
    Omit,
    /// Draw a separator before the tool (`separator=True`).
    Before,
}

impl ToolSeparator {
    fn is_enabled(self) -> bool {
        matches!(self, Self::Before)
    }
}

/// Whether [`register_tool`] groups the tool with the previous one (`group=…`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ToolGrouping {
    /// A tool of its own (`group=False`, Blender's default).
    #[default]
    Standalone,
    /// Group the tool with the previous tool (`group=True`).
    WithPrevious,
}

impl ToolGrouping {
    fn is_enabled(self) -> bool {
        matches!(self, Self::WithPrevious)
    }
}

/// Whether [`load_scripts`] unregisters loaded scripts before loading them again
/// (`reload_scripts=…`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScriptReload {
    /// Leave loaded scripts registered (`reload_scripts=False`, Blender's default).
    #[default]
    Keep,
    /// Call every script's `unregister` before loading (`reload_scripts=True`).
    Reload,
}

impl ScriptReload {
    fn is_enabled(self) -> bool {
        matches!(self, Self::Reload)
    }
}

/// Which scripts [`load_scripts`] loads (`refresh_scripts=…`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScriptRefresh {
    /// Load every script (`refresh_scripts=False`, Blender's default).
    #[default]
    All,
    /// Load only scripts not already loaded as modules (`refresh_scripts=True`).
    NewOnly,
}

impl ScriptRefresh {
    fn is_enabled(self) -> bool {
        matches!(self, Self::NewOnly)
    }
}

/// `bpy.utils.register_tool(tool_cls, *, separator, group)` — registers a tool class.
///
/// `separator` and `group` are keyword-only in Blender, so they are passed as keyword arguments
/// (passing them positionally raises `TypeError`).
///
/// # Errors
///
/// Returns `BlError::PyError` if the keyword arguments cannot be built, `bpy.utils` cannot be
/// imported, or Blender rejects the tool registration.
pub fn register_tool(
    py: Python<'_>,
    tool_cls: &Bound<'_, PyAny>,
    separator: ToolSeparator,
    group: ToolGrouping,
) -> Result<()> {
    use pyo3::types::PyDictMethods;

    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "separator"), separator.is_enabled())?;
    kwargs.set_item(intern!(py, "group"), group.is_enabled())?;
    utils(py)?.call_method(intern!(py, "register_tool"), (tool_cls,), Some(&kwargs))?;
    Ok(())
}

/// `bpy.utils.unregister_tool(tool_cls)` — unregisters a tool class.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported or Blender rejects the tool
/// unregistration, for example because `tool_cls` is not registered.
pub fn unregister_tool(py: Python<'_>, tool_cls: &Bound<'_, PyAny>) -> Result<()> {
    utils(py)?.call_method1(intern!(py, "unregister_tool"), (tool_cls,))?;
    Ok(())
}

/// `bpy.utils.blend_paths()` — returns paths to external files referenced by the loaded `.blend` file.
///
/// Returned paths may be relative (for example, Blender's `//` paths); they are not guaranteed to
/// be absolute.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported, the call raises a Python
/// exception, or the result cannot be extracted as a list of paths.
pub fn blend_paths(py: Python<'_>) -> Result<Vec<PathBuf>> {
    Ok(utils(py)?
        .call_method0(intern!(py, "blend_paths"))?
        .extract()?)
}

/// `bpy.utils.resource_path(type)` — returns the Blender resource path for `type` (e.g. `"USER"`, `"LOCAL"`, `"SYSTEM"`).
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported, Blender rejects `type` as an
/// unknown resource type, or the result cannot be extracted as a path.
pub fn resource_path(py: Python<'_>, r#type: &str) -> Result<PathBuf> {
    Ok(utils(py)?
        .call_method1(intern!(py, "resource_path"), (r#type,))?
        .extract()?)
}

/// `bpy.utils.user_resource(resource_type)` — returns the user-writable directory for a resource type (e.g. `"SCRIPTS"`, `"CONFIG"`).
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported, Blender rejects
/// `resource_type`, or the result cannot be extracted as a path.
pub fn user_resource(py: Python<'_>, resource_type: &str) -> Result<PathBuf> {
    Ok(utils(py)?
        .call_method1(intern!(py, "user_resource"), (resource_type,))?
        .extract()?)
}

/// `bpy.utils.system_resource(type)` — returns the system-level directory for a resource type.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported, Blender rejects `type`, or
/// the result cannot be extracted as a path.
pub fn system_resource(py: Python<'_>, r#type: &str) -> Result<PathBuf> {
    Ok(utils(py)?
        .call_method1(intern!(py, "system_resource"), (r#type,))?
        .extract()?)
}

/// `bpy.utils.is_path_builtin(path)` — `true` when `path` is inside one of Blender's built-in directories.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported, the call raises a Python
/// exception for `path`, or the result cannot be extracted as a `bool`.
pub fn is_path_builtin(py: Python<'_>, path: &Path) -> Result<bool> {
    Ok(utils(py)?
        .call_method1(intern!(py, "is_path_builtin"), (path,))?
        .extract()?)
}

/// `bpy.utils.modules_from_path(path, loaded_modules)` — imports and returns all Python modules
/// found in `path`.
///
/// Blender requires the second `loaded_modules` argument (a set it records already-loaded module
/// names into); an empty set is supplied here so the call is well-formed (omitting it raises
/// `TypeError`).
///
/// # Errors
///
/// Returns `BlError::PyError` if the empty set cannot be created, `bpy.utils` cannot be
/// imported, the call raises a Python exception (including one raised while importing a module
/// found in `path`), or the result cannot be extracted as a list of Python objects.
pub fn modules_from_path<'py>(py: Python<'py>, path: &Path) -> Result<Vec<Bound<'py, PyAny>>> {
    let loaded_modules = PySet::empty(py)?;
    Ok(utils(py)?
        .call_method1(intern!(py, "modules_from_path"), (path, loaded_modules))?
        .extract()?)
}

/// `bpy.utils.load_scripts(*, reload_scripts, refresh_scripts)` — (re)loads Python scripts.
///
/// Both flags are keyword-only in Blender, so they are passed as keyword arguments (passing them
/// positionally raises `TypeError`).
///
/// # Errors
///
/// Returns `BlError::PyError` if the keyword arguments cannot be built, `bpy.utils` cannot be
/// imported, or loading the scripts raises a Python exception.
pub fn load_scripts(
    py: Python<'_>,
    reload_scripts: ScriptReload,
    refresh_scripts: ScriptRefresh,
) -> Result<()> {
    use pyo3::types::PyDictMethods;

    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "reload_scripts"), reload_scripts.is_enabled())?;
    kwargs.set_item(intern!(py, "refresh_scripts"), refresh_scripts.is_enabled())?;
    utils(py)?.call_method(intern!(py, "load_scripts"), (), Some(&kwargs))?;
    Ok(())
}

/// `bpy.utils.script_paths()` — returns all Blender script search directories.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported, the call raises a Python
/// exception, or the result cannot be extracted as a list of paths.
pub fn script_paths(py: Python<'_>) -> Result<Vec<PathBuf>> {
    Ok(utils(py)?
        .call_method0(intern!(py, "script_paths"))?
        .extract()?)
}

/// `bpy.utils.script_path_user()` — returns the user-level script directory, if one is configured.
///
/// Unlike the plural `script_paths`/`script_paths_pref`, bpy returns a single path string (or
/// `None`) here — not a list — so this yields `Option<PathBuf>`.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported, the call raises a Python
/// exception, or the result is neither a path string nor `None`.
pub fn script_path_user(py: Python<'_>) -> Result<Option<PathBuf>> {
    Ok(utils(py)?
        .call_method0(intern!(py, "script_path_user"))?
        .extract()?)
}

/// `bpy.utils.script_paths_pref()` — returns preference-defined additional script paths.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported, the call raises a Python
/// exception, or the result cannot be extracted as a list of paths.
pub fn script_paths_pref(py: Python<'_>) -> Result<Vec<PathBuf>> {
    Ok(utils(py)?
        .call_method0(intern!(py, "script_paths_pref"))?
        .extract()?)
}

/// `bpy.utils.refresh_script_paths()` — refreshes Blender's internal script path cache.
///
/// # Errors
///
/// Returns `BlError::PyError` if `bpy.utils` cannot be imported or the refresh raises a Python
/// exception.
pub fn refresh_script_paths(py: Python<'_>) -> Result<()> {
    utils(py)?.call_method0(intern!(py, "refresh_script_paths"))?;
    Ok(())
}

/// `bpy.utils.execfile(filepath, *, mod)` — executes a Python source file in the context of `mod`.
///
/// # Security
///
/// Only pass trusted files: the file runs unrestricted in the embedding process, and `blr`
/// performs no sandboxing or filtering.
///
/// # Errors
///
/// Returns `BlError::ValueError` if `filepath` is not valid UTF-8. Returns `BlError::PyError`
/// if the keyword arguments cannot be built, `bpy.utils` cannot be imported, or executing the file
/// raises a Python exception.
pub fn execfile<'py>(
    py: Python<'py>,
    filepath: &Path,
    r#mod: &Bound<'py, PyAny>,
) -> Result<Bound<'py, PyAny>> {
    use pyo3::types::PyDictMethods;

    let filepath = bpy::filepath_arg(filepath)?;
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "mod"), r#mod)?;
    Ok(utils(py)?.call_method(intern!(py, "execfile"), (filepath,), Some(&kwargs))?)
}

#[cfg(test)]
mod tests {
    use super::{RegistrationFunctions, ScriptRefresh, ScriptReload, ToolGrouping, ToolSeparator};
    use crate::error::BlError;
    use crate::foundation::result;
    use pyo3::prelude::Python;
    use pyo3::types::{PyAnyMethods, PyString, PyTuple};

    #[test]
    fn flags_default_to_blender_defaults_and_map_to_their_keyword() {
        assert!(
            !ToolSeparator::default().is_enabled(),
            "separator defaults to False"
        );
        assert!(
            ToolSeparator::Before.is_enabled(),
            "Before passes separator=True"
        );
        assert!(
            !ToolGrouping::default().is_enabled(),
            "group defaults to False"
        );
        assert!(
            ToolGrouping::WithPrevious.is_enabled(),
            "WithPrevious passes group=True"
        );
        assert!(
            !ScriptReload::default().is_enabled(),
            "reload_scripts defaults to False"
        );
        assert!(
            ScriptReload::Reload.is_enabled(),
            "Reload passes reload_scripts=True"
        );
        assert!(
            !ScriptRefresh::default().is_enabled(),
            "refresh_scripts defaults to False"
        );
        assert!(
            ScriptRefresh::NewOnly.is_enabled(),
            "NewOnly passes refresh_scripts=True"
        );
    }

    #[test]
    fn registration_functions_name_the_factory_pair_in_order() {
        Python::initialize();
        Python::attach(|py| -> result::Result<()> {
            let pair = PyTuple::new(py, ["register", "unregister"])?;
            let functions = RegistrationFunctions::extract(pair.as_any())?;
            assert_eq!(functions.register.extract::<String>()?, "register");
            assert_eq!(functions.unregister.extract::<String>()?, "unregister");

            let single = PyTuple::new(py, ["register"])?;
            assert!(
                matches!(
                    RegistrationFunctions::extract(single.as_any()),
                    Err(BlError::PyError(_))
                ),
                "a factory result that is not a pair must fail extraction"
            );
            let text = PyString::new(py, "ab");
            assert!(
                RegistrationFunctions::extract(text.as_any()).is_err(),
                "a string is not a pair of callables even though it has two items"
            );
            Ok(())
        })
        .expect("registration pair extraction");
    }
}
