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
//!
//! The append/link methods accept borrowed slices of any `AsRef<str>` names, such as
//! `&[String]` and `&[&str]`. For an empty request, specify the slice element type (for
//! example, `&[] as &[&str]`) because Rust cannot infer it from an empty slice.
//!
//! The path and every name are converted exactly once, before the project's document check and
//! before Python is entered. A conversion is caller code: if it panics, the panic unwinds before
//! any `blr` or Blender state is touched, and if it replaces the document (for example, by
//! creating another project), the call fails with [`BlError::StaleDocument`] instead of loading
//! into the replacement.
//!
//! After a successful `__enter__`, the Rust methods preserve a body failure even if the Python
//! context manager returns a truthy value from `__exit__`: a `Result<Vec<_>>` has no meaningful
//! suppressed-load value. The `__exit__` hook still receives the exact Python exception triple,
//! and any exit failure is retained with the body failure.
//!
//! Closing the context needs a live runtime. If the runtime becomes invalid while the context is
//! open, nothing calls `__exit__` or rolls back, because both would touch that runtime. The load
//! fails with the liveness error, as [`BlError::PartialMutation`] once `data_to` was assigned: the
//! IDs can then be neither confirmed nor removed.
use crate::bpy;
use crate::error::BlError;
use crate::project::BlendProject;
use crate::result::Result;
use crate::utils::{observability, python_helpers};
use blr_sys::bpy::types::{Collection, Material, NodeTree, Object};
use pyo3::intern;
use pyo3::prelude::{Bound, FromPyObject, Py, PyAny, Python};
use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods, PyList, PyStringMethods, PyTypeMethods};
use std::cell::Cell;
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::fmt::{Debug, Write};
use std::path::Path;

const LIBRARY_OPERATION: &str = "load library datablocks";
const MISSING_NAMES_DIAGNOSTIC_MAX_BYTES: usize = 8_192;
const MISSING_NAMES_DIAGNOSTIC_NAMES_BUDGET: usize = 5_120;
const MISSING_NAME_DEBUG_MAX_BYTES: usize = 512;

/// The `bpy.data` pointer sets captured around one library context.
///
/// Blender's library context receives only names in `data_to` and replaces those names with RNA
/// pointers from `bpy_lib_exit`.  The complete data snapshot includes dependencies (for example,
/// an object's mesh) and the linked `Library` datablock, so a failed exit or readback cannot be
/// treated as an ordinary error merely because the requested collection looks unchanged.
struct LibraryDataSnapshot {
    collections: BTreeMap<String, LibraryCollectionSnapshot>,
}

struct LibraryCollectionSnapshot {
    collection: Py<PyAny>,
    ids: BTreeMap<usize, Py<PyAny>>,
}

/// What one load asks of a library file.
#[derive(Clone, Copy)]
struct LibraryRequest<'request> {
    filepath: &'request Path,
    attr: &'request str,
    names: &'request [&'request str],
}

/// Wraps an error after a library context crossed its assignment/exit boundary.
fn partial_library_error(source: BlError, completed_steps: usize) -> BlError {
    if matches!(source, BlError::PartialMutation { .. }) {
        source
    } else {
        BlError::PartialMutation {
            operation: LIBRARY_OPERATION,
            completed_steps,
            source: Box::new(source),
        }
    }
}

/// Nests cleanup diagnostics in execution order without dropping a later failure.
fn combine_library_diagnostics(errors: impl IntoIterator<Item = BlError>) -> Option<BlError> {
    errors
        .into_iter()
        .reduce(|primary, cleanup| BlError::PrimaryAndCleanup {
            primary: Box::new(primary),
            cleanup: Box::new(cleanup),
        })
}

fn log_library_failure(error: &BlError) {
    tracing::debug!(
        status = "error",
        category = error.tracing_category(),
        "library load failed"
    );
}

/// Returns the requested names that `available` does not contain.
///
/// Requested order and duplicates are preserved, and so is the occurrence order used by the
/// caller's diagnostic. This is a named seam rather than an inline filter so the `BLR-PERF-07`
/// probe measures the exact production search instead of a re-implementation of it.
///
/// One membership set is built per call, replacing a nested scan that was `O(requested x
/// available)`. The set is bounded by work the caller has already done: `available` was just
/// extracted from Python into this `Vec<String>`, and the measured 2026-09-03 baseline shows
/// materializing 16,384 names costs ~410 us against ~168 us to hash them. Where the scan was
/// quadratic it dominated everything — 29.7 ms versus 73 us at 4,096 requested against 4,096
/// available.
pub(crate) fn missing_requested_names<'a, N: AsRef<str>>(
    names: &'a [N],
    available: &[String],
) -> Vec<&'a str> {
    let present: HashSet<&str> = available.iter().map(String::as_str).collect();
    names
        .iter()
        .map(AsRef::as_ref)
        .filter(|name| !present.contains(name))
        .collect()
}

/// Converts caller-supplied names once, before the project's document check and Python entry.
///
/// `AsRef<str>` is caller code that may panic or re-enter `blr`, for example by creating another
/// project. Converted inside the entered body, such a re-entry would replace the document that the
/// load then mutates before the post-body stale check could reject it. The returned views borrow
/// the caller's values, so names are still not cloned into owned Rust strings.
fn requested_names<N: AsRef<str>>(names: &[N]) -> Vec<&str> {
    names.iter().map(AsRef::as_ref).collect()
}

/// Validates requested library names and formats the production missing-name diagnostic.
pub(crate) fn validate_requested_names(
    attr: &str,
    names: &[impl AsRef<str>],
    available: &[String],
    filepath: &Path,
) -> Result<()> {
    let missing = missing_requested_names(names, available);
    if missing.is_empty() {
        return Ok(());
    }
    Err(BlError::ValueError(format_missing_names_diagnostic(
        attr, &missing, available, filepath,
    )))
}

/// Formats the existing diagnostic shape while keeping its allocated output under a fixed cap.
/// Each debug value is written through a bounded formatter; names that do not fit atomically are
/// counted as omitted so a huge UTF-8 value cannot allocate an unbounded intermediate string.
fn format_missing_names_diagnostic(
    attr: &str,
    missing: &[&str],
    available: &[String],
    filepath: &Path,
) -> String {
    use std::fmt::Write as _;

    let mut output = DiagnosticWriter::new(MISSING_NAMES_DIAGNOSTIC_MAX_BYTES);
    let attr = text_atom(attr, 256).unwrap_or_else(|| "<omitted>".to_owned());
    let path = debug_atom(&filepath.display(), 2_048);
    let mut omitted_missing = 0;
    let mut omitted_available = 0;
    let mut names_budget = MISSING_NAMES_DIAGNOSTIC_NAMES_BUDGET;

    // Fixed suffixes fit because the name budget leaves room for the path and summary.
    write!(&mut output, "{attr} [").expect("bounded diagnostic writer failed");
    append_debug_values(
        &mut output,
        missing,
        &mut omitted_missing,
        &mut names_budget,
    );
    output
        .try_push("] not found in ")
        .expect("reserved diagnostic space must fit the missing-name suffix");
    if let Some(path) = &path {
        output
            .try_push(path)
            .expect("reserved diagnostic space must fit a bounded path");
    } else {
        output
            .try_push("<omitted>")
            .expect("reserved diagnostic space must fit an omitted path marker");
    }
    output
        .try_push(" (available: [")
        .expect("reserved diagnostic space must fit the available-name prefix");
    append_debug_values(
        &mut output,
        available,
        &mut omitted_available,
        &mut names_budget,
    );
    output
        .try_push("])")
        .expect("reserved diagnostic space must fit the available-name suffix");

    if omitted_missing > 0 || omitted_available > 0 || path.is_none() || attr == "<omitted>" {
        write!(
            &mut output,
            " (diagnostic truncated; attr omitted {}; missing count {}, omitted {}; available count {}, omitted {}; path omitted {})",
            usize::from(attr == "<omitted>"),
            missing.len(),
            omitted_missing,
            available.len(),
            omitted_available,
            usize::from(path.is_none()),
        )
        .expect("reserved diagnostic space must fit truncation counts");
    }
    output.into_string()
}

fn append_debug_values<V>(
    output: &mut DiagnosticWriter,
    values: impl IntoIterator<Item = V>,
    omitted: &mut usize,
    names_budget: &mut usize,
) where
    V: AsRef<str>,
{
    let mut first = true;
    for value in values {
        let Some(atom) = debug_atom(value.as_ref(), MISSING_NAME_DEBUG_MAX_BYTES) else {
            *omitted += 1;
            continue;
        };
        let rendered = if first { atom } else { format!(", {atom}") };
        if rendered.len() > *names_budget {
            *omitted += 1;
            continue;
        }
        if output.try_push(&rendered).is_err() {
            *omitted += 1;
            continue;
        }
        *names_budget -= rendered.len();
        first = false;
    }
}

fn text_atom(value: &str, limit: usize) -> Option<String> {
    let mut output = DiagnosticWriter::new(limit);
    if output.try_push(value).is_err() {
        None
    } else {
        Some(output.into_string())
    }
}

/// Produces one complete debug value or no value; the formatter itself cannot exceed `limit`.
fn debug_atom(value: &(impl Debug + ?Sized), limit: usize) -> Option<String> {
    use std::fmt::Write as _;

    let mut output = DiagnosticWriter::new(limit);
    write!(&mut output, "{value:?}").expect("bounded diagnostic writer failed");
    if output.truncated {
        None
    } else {
        Some(output.into_string())
    }
}

struct DiagnosticWriter {
    value: String,
    limit: usize,
    truncated: bool,
}

impl DiagnosticWriter {
    fn new(limit: usize) -> Self {
        Self {
            value: String::with_capacity(limit),
            limit,
            truncated: false,
        }
    }

    fn try_push(&mut self, value: &str) -> fmt::Result {
        if self.value.len() + value.len() > self.limit {
            return Err(fmt::Error);
        }
        self.value.push_str(value);
        Ok(())
    }

    fn into_string(self) -> String {
        self.value
    }
}

impl Write for DiagnosticWriter {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        if self.try_push(value).is_err() {
            let remaining = self.limit.saturating_sub(self.value.len());
            let mut end = remaining.min(value.len());
            while !value.is_char_boundary(end) {
                end -= 1;
            }
            self.value.push_str(&value[..end]);
            self.truncated = true;
        }
        Ok(())
    }
}

fn snapshot_library_collection(
    collection: &Bound<'_, PyAny>,
) -> Result<BTreeMap<usize, Py<PyAny>>> {
    let mut ids = BTreeMap::new();
    for item in collection.try_iter()? {
        let item = item?;
        ids.insert(python_helpers::rna_pointer(&item)?, item.unbind());
    }
    Ok(ids)
}

/// Captures every RNA collection exposed by `bpy.data`.
///
/// Blender's `BlendData` exposes ID collections as `bpy_prop_collection` values.  Discovering the
/// collections through `dir` keeps this list aligned with Blender 5.2's linkable IDs (including
/// dependencies not named by this facade) and also lets an empty collection become observable in
/// the post-exit snapshot.
fn snapshot_library_data(data: &Bound<'_, PyAny>) -> Result<LibraryDataSnapshot> {
    let py = data.py();
    let names: Vec<String> = py
        .import(intern!(py, "builtins"))?
        .getattr(intern!(py, "dir"))?
        .call1((data,))?
        .extract()?;
    let mut collections = BTreeMap::new();
    for name in names {
        let collection = data.getattr(name.as_str())?;
        let type_object = collection.get_type();
        let type_name = type_object.name()?.to_string_lossy().into_owned();
        // Blender 5.2 exposes `BlendData.all_ids` as a read-only aggregate over every concrete
        // ID collection.  It has the same Python collection type, but is not an owning
        // datablock collection and has no `remove` method; including it would duplicate every
        // delta and make an otherwise exact rollback attempt unsafe.
        if !type_name.starts_with("bpy_prop_collection") || name == "all_ids" {
            continue;
        }
        collections.insert(
            name,
            LibraryCollectionSnapshot {
                ids: snapshot_library_collection(&collection)?,
                collection: collection.unbind(),
            },
        );
    }
    Ok(LibraryDataSnapshot { collections })
}

fn snapshot_keys(snapshot: &LibraryDataSnapshot) -> BTreeMap<&str, Vec<usize>> {
    snapshot
        .collections
        .iter()
        .map(|(name, collection)| (name.as_str(), collection.ids.keys().copied().collect()))
        .collect()
}

fn library_snapshot_delta(
    before: &LibraryDataSnapshot,
    after: &LibraryDataSnapshot,
    py: Python<'_>,
) -> Result<Vec<(String, Py<PyAny>)>> {
    if before.collections.keys().ne(after.collections.keys()) {
        return Err(BlError::ValueError(
            "library load changed the set of bpy.data ID collections".to_owned(),
        ));
    }

    for (name, before_collection) in &before.collections {
        let after_collection = after.collections.get(name).ok_or_else(|| {
            BlError::ValueError(format!(
                "library load lost the bpy.data ID collection `{name}`"
            ))
        })?;
        if before_collection
            .ids
            .keys()
            .any(|pointer| !after_collection.ids.contains_key(pointer))
        {
            return Err(BlError::ValueError(
                "library load removed a pre-existing datablock".to_owned(),
            ));
        }
    }

    let mut added = Vec::new();
    for (name, after_collection) in &after.collections {
        let before_collection = before.collections.get(name).ok_or_else(|| {
            BlError::ValueError(format!(
                "library load introduced an untracked bpy.data collection `{name}`"
            ))
        })?;
        for (pointer, item) in &after_collection.ids {
            if !before_collection.ids.contains_key(pointer) {
                added.push((name.clone(), item.clone_ref(py)));
            }
        }
    }
    Ok(added)
}

fn find_library_id<'py>(
    collection: &Bound<'py, PyAny>,
    pointer: usize,
) -> Result<Option<Bound<'py, PyAny>>> {
    for item in collection.try_iter()? {
        let item = item?;
        if python_helpers::rna_pointer(&item)? == pointer {
            return Ok(Some(item));
        }
    }
    Ok(None)
}

/// Removes only IDs absent from the pre-load pointer snapshot and proves the full snapshot was
/// restored.  `do_unlink=True` is safe here only because ownership is proved by the before/after
/// identity delta; pre-existing IDs are never passed to Blender's removal API.
fn rollback_library_delta(
    data: &Bound<'_, PyAny>,
    before: &LibraryDataSnapshot,
    target_attr: &str,
) -> Result<()> {
    let after = snapshot_library_data(data)?;
    if !before.collections.contains_key(target_attr) || !after.collections.contains_key(target_attr)
    {
        return Err(BlError::ValueError(format!(
            "library rollback could not identify the requested bpy.data collection `{target_attr}`"
        )));
    }
    let added = library_snapshot_delta(before, &after, data.py())?;
    if added.is_empty() {
        return Ok(());
    }

    let mut by_collection: BTreeMap<String, Vec<(usize, Py<PyAny>)>> = BTreeMap::new();
    for (name, item) in added {
        let pointer = python_helpers::rna_pointer(item.bind(data.py()))?;
        by_collection.entry(name).or_default().push((pointer, item));
    }

    // Objects can hold users of newly loaded meshes/curves/etc.; unlink them first.  Libraries
    // are removed last so linked IDs still have a valid owner while their collections are walked.
    let mut names: Vec<String> = by_collection.keys().cloned().collect();
    names.sort_by_key(|name| {
        if name == "objects" {
            0_u8
        } else if name == "collections" {
            1
        } else if name == "libraries" {
            2
        } else {
            1
        }
    });

    let mut cleanup_errors = Vec::new();
    for name in names {
        let Some(items) = by_collection.remove(&name) else {
            continue;
        };
        let Some(collection) = after.collections.get(&name) else {
            cleanup_errors.push(BlError::ValueError(format!(
                "library rollback lost collection `{name}` before removal"
            )));
            continue;
        };
        let collection = collection.collection.bind(data.py());
        let kwargs = PyDict::new(data.py());
        kwargs.set_item(intern!(data.py(), "do_unlink"), true)?;
        for (pointer, item) in items.into_iter().rev() {
            let current = match find_library_id(collection, pointer) {
                Ok(current) => current,
                Err(error) => {
                    cleanup_errors.push(error);
                    continue;
                }
            };
            let Some(current) = current else {
                continue;
            };
            if let Err(error) =
                collection.call_method(intern!(data.py(), "remove"), (&current,), Some(&kwargs))
            {
                // Retain the exact failed removal's Python diagnostic and continue with every
                // other owned ID so one cleanup failure cannot conceal additional deltas.
                cleanup_errors.push(error.into());
            }
            drop(item);
        }
    }

    match snapshot_library_data(data) {
        Ok(final_state) => {
            if snapshot_keys(before) != snapshot_keys(&final_state) {
                cleanup_errors.push(BlError::ValueError(
                    "library rollback left a non-baseline bpy.data identity delta".to_owned(),
                ));
            }
        }
        Err(error) => cleanup_errors.push(error),
    }
    match combine_library_diagnostics(cleanup_errors) {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

/// Calls a Python context manager's `__exit__` with the active body exception, if any.
///
/// This is called only after `__enter__` has succeeded. Python ignores the `__exit__` return value
/// after a successful body, so this path does not evaluate its truthiness. For a failed body, the
/// library API returns a Rust [`Result`], so a truthy return cannot turn the load into a successful
/// `Vec<T>` without inventing a value. The body error therefore remains the primary result even
/// when Python reports that it would suppress the exception; `__exit__` still receives and may
/// inspect the exact Python exception triple. Exit failures are always retained as cleanup
/// failures by [`finish_library_context_after_assignment`].
fn call_library_exit<'py, T>(
    py: Python<'py>,
    context: &Bound<'py, PyAny>,
    body: &Result<T>,
) -> Result<()> {
    match body {
        Ok(_) => {
            let none = py.None();
            context.call_method1(intern!(py, "__exit__"), (&none, &none, &none))?;
            Ok(())
        }
        Err(error) => {
            // The exception the public operation would raise for this failure.
            let python_error = error.to_py_err();
            let exit_result = context.call_method1(
                intern!(py, "__exit__"),
                (
                    python_error.get_type(py),
                    python_error.value(py),
                    python_error.traceback(py),
                ),
            )?;
            // Evaluate truthiness only for a failed body, matching Python's with-statement
            // protocol. The Rust `Result` contract intentionally retains the body error as
            // described above, even when this value is truthy.
            exit_result.is_truthy()?;
            Ok(())
        }
    }
}

/// Runs a library body and, after successful `__enter__`, always closes its Python context
/// manager, preserving both failures.
#[cfg(test)]
fn finish_library_context<'py, T>(
    py: Python<'py>,
    context: &Bound<'py, PyAny>,
    body: Result<T>,
) -> Result<T> {
    let exit = call_library_exit(py, context, &body);
    match (body, exit) {
        // A successful body means `data_to` was assigned and `__exit__` crossed Blender's
        // link/append boundary.  Without a state witness available to this generic helper, an
        // exit error must not look like an ordinary cleanup failure.
        (Ok(_value), Err(exit)) => Err(partial_library_error(exit, 0)),
        (body, exit) => python_helpers::finish_with_cleanup(body, exit),
    }
}

/// Closes a library context whose body may have assigned `data_to`, then reconciles the complete
/// `bpy.data` delta when `__exit__` fails.  The callback is run after the one and only exit call;
/// it can return `Ok(())` only after proving that all newly introduced IDs were removed.
fn finish_library_context_after_assignment<'py, T>(
    py: Python<'py>,
    context: &Bound<'py, PyAny>,
    body: Result<T>,
    assignment_attempted: bool,
    rollback: impl FnOnce() -> Result<()>,
) -> Result<T> {
    let exit = call_library_exit(py, context, &body);
    let exit = match exit {
        Ok(()) => {
            if !assignment_attempted {
                return body;
            }
            let Err(primary) = body else {
                return body;
            };
            return match rollback() {
                Ok(()) => Err(primary),
                Err(cleanup) => python_helpers::finish_with_cleanup(
                    Err(partial_library_error(primary, 0)),
                    Err(cleanup),
                ),
            };
        }
        Err(exit) => exit,
    };

    if !assignment_attempted {
        return python_helpers::finish_with_cleanup(body, Err(exit));
    }

    let rollback = rollback();
    match (body, rollback) {
        (Ok(_value), Ok(())) => Err(exit),
        (Err(primary), Ok(())) => python_helpers::finish_with_cleanup(Err(primary), Err(exit)),
        (Ok(_value), Err(cleanup)) => {
            python_helpers::finish_with_cleanup(Err(partial_library_error(exit, 0)), Err(cleanup))
        }
        (Err(primary), Err(cleanup)) => {
            let primary = partial_library_error(primary, 0);
            let cleanup = BlError::PrimaryAndCleanup {
                primary: Box::new(exit),
                cleanup: Box::new(cleanup),
            };
            python_helpers::finish_with_cleanup(Err(primary), Err(cleanup))
        }
    }
}

/// Reconciles an error raised after a successful library exit.  A successful exact rollback makes
/// the original error ordinary; any unknown or failed rollback is structurally partial.
fn finish_library_post_exit_error(
    primary: BlError,
    rollback: Result<()>,
    completed_steps: usize,
) -> BlError {
    match rollback {
        Ok(()) => primary,
        Err(cleanup) => python_helpers::primary_and_cleanup(
            partial_library_error(primary, completed_steps),
            cleanup,
        ),
    }
}

/// Reports a load abandoned before `__exit__` because the runtime became invalid.  Assignment may
/// already have changed Blender's destination list, and an invalid runtime cannot be inspected.
fn abandon_library_context<T>(
    body: Result<T>,
    invalid: BlError,
    assignment_attempted: bool,
) -> BlError {
    let classify = |error| {
        if assignment_attempted {
            partial_library_error(error, 0)
        } else {
            error
        }
    };
    match body {
        Ok(_value) => classify(invalid),
        Err(primary) => python_helpers::primary_and_cleanup(classify(primary), invalid),
    }
}

/// Constructs `libraries.load(filepath, link=link)`, which returns a context manager.
fn open_library_context<'py>(
    py: Python<'py>,
    data: &Bound<'py, PyAny>,
    filepath: &Path,
    link: bool,
) -> Result<Bound<'py, PyAny>> {
    let libraries = data.getattr(intern!(py, "libraries"))?;
    let kwargs = PyDict::new(py);
    kwargs.set_item(intern!(py, "link"), link)?;
    Ok(libraries.call_method(
        intern!(py, "load"),
        (bpy::filepath_arg(filepath)?,),
        Some(&kwargs),
    )?)
}

/// Validates availability, assigns the requested names and hands back the `data_to` handle.
fn assign_requested_names<'py>(
    py: Python<'py>,
    entered: &Bound<'py, PyAny>,
    request: &LibraryRequest<'_>,
    assignment_attempted: &Cell<bool>,
) -> Result<Bound<'py, PyAny>> {
    let LibraryRequest {
        filepath,
        attr,
        names,
    } = *request;
    let data_from = entered.get_item(0usize)?;
    let data_to = entered.get_item(1usize)?;
    let available: Vec<String> = data_from.getattr(attr)?.extract()?;
    validate_requested_names(attr, names, &available, filepath)?;
    // Blender's descriptor may report an error after changing its destination list.  The
    // before/after identity witness decides whether that state can be removed.
    assignment_attempted.set(true);
    // Build Blender's destination list from borrowed views, without cloning names into owned Rust
    // strings.
    let requested_names = PyList::new(py, names.iter().copied())?;
    data_to.setattr(attr, requested_names)?;
    Ok(data_to)
}

/// Reads the typed handles once `__exit__` has swapped the assigned name-strings for loaded
/// datablock instances.  A failed read reconciles the post-boundary data delta first.
fn extract_loaded_ids<'py, T>(
    data: &Bound<'py, PyAny>,
    data_to: &Bound<'py, PyAny>,
    before: &LibraryDataSnapshot,
    attr: &str,
    ensure_live: &impl Fn() -> Result<()>,
) -> Result<Vec<T>>
where
    T: for<'a> FromPyObject<'a, 'py>,
{
    data_to
        .getattr(attr)
        .and_then(|value| value.extract::<Vec<T>>())
        .map_err(|error| {
            let rollback = ensure_live().and_then(|()| rollback_library_delta(data, before, attr));
            finish_library_post_exit_error(BlError::from(error), rollback, 1)
        })
}

/// Resolves `bpy.data` once `filepath` is known to exist.
fn library_data<'py>(py: Python<'py>, filepath: &Path) -> Result<Bound<'py, PyAny>> {
    if !filepath.is_file() {
        return Err(BlError::ValueError(format!(
            "file {:?} does not exist",
            filepath.display()
        )));
    }
    Ok(py
        .import(intern!(py, "bpy"))?
        .getattr(intern!(py, "data"))?)
}

/// How a load that reached `__exit__` without an error ended.
enum LibraryLoadOutcome<T> {
    /// The loaded datablocks, read from `data_to`.
    Loaded(Vec<T>),
    /// A handler inside `__exit__` replaced the document, freeing the loaded IDs with it, so
    /// nothing was read from `data_to` and nothing was rolled back in the replacement document.
    DocumentReplaced(BlError),
}

/// Runs one load through the context manager's `__enter__`, assignment and `__exit__`.
///
/// `ensure_document` checks that the project still owns the current document. Blender runs
/// `blend_import_post` handlers inside `__exit__`, and one that replaces the document frees the
/// loaded IDs, so after `__exit__` neither the handles nor a rollback may touch it.
fn run_library_load<'py, T>(
    py: Python<'py>,
    request: &LibraryRequest<'_>,
    link: bool,
    ensure_live: &impl Fn() -> Result<()>,
    ensure_document: &impl Fn() -> Result<()>,
) -> Result<LibraryLoadOutcome<T>>
where
    T: for<'a> FromPyObject<'a, 'py>,
{
    let LibraryRequest { filepath, attr, .. } = *request;
    let data = library_data(py, filepath)?;
    // `__exit__` is the Blender mutation boundary.  Snapshot before constructing the context so
    // dependencies (and the linked Library ID) are included if exit commits partially.
    let before = snapshot_library_data(&data)?;
    let ctx = open_library_context(py, &data, filepath, link)?;

    // `data_from, data_to = ctx.__enter__()`
    let entered = ctx.call_method0(intern!(py, "__enter__"))?;
    ensure_live()?;
    // `__exit__` is what actually commits the load and closes the handle, so a live runtime always
    // reaches it, combining errors so a body error is never masked by the exit.
    let assignment_attempted = Cell::new(false);
    let body = assign_requested_names(py, &entered, request, &assignment_attempted);
    if let Err(invalid) = ensure_live() {
        return Err(abandon_library_context(
            body,
            invalid,
            assignment_attempted.get(),
        ));
    }
    // Exit failures reconcile the post-boundary data delta before reporting.
    let data_to = finish_library_context_after_assignment(
        py,
        &ctx,
        body,
        assignment_attempted.get(),
        || {
            ensure_live()?;
            ensure_document()?;
            rollback_library_delta(&data, &before, attr)
        },
    )?;
    // `__exit__` committed the load, and rolling it back would touch the invalid runtime.
    if let Err(invalid) = ensure_live() {
        return Err(partial_library_error(invalid, 1));
    }
    if let Err(stale) = ensure_document() {
        return Ok(LibraryLoadOutcome::DocumentReplaced(stale));
    }
    extract_loaded_ids(&data, &data_to, &before, attr, ensure_live).map(LibraryLoadOutcome::Loaded)
}

/// Loads the named datablocks of one kind (`attr` = the `data_from`/`data_to` attribute,
/// e.g. `"objects"`) from `filepath` via `bpy.data.libraries.load`, linking or appending,
/// and returns them typed as `T`. After a successful `__enter__`, the context manager's
/// `__exit__` is called exactly once while the runtime stays live; an invalid runtime leaves the
/// context open and is reported instead, because closing it would touch that runtime.
///
/// `names` are already converted by [`requested_names`]: this entered body runs no caller code.
fn load_ids<'py, T>(
    py: Python<'py>,
    filepath: &Path,
    attr: &str,
    names: &[&str],
    link: bool,
    ensure_live: impl Fn() -> Result<()>,
    ensure_document: impl Fn() -> Result<()>,
) -> Result<LibraryLoadOutcome<T>>
where
    T: for<'a> FromPyObject<'a, 'py>,
{
    let span = tracing::info_span!(
        "blr.library.load",
        file_name = %observability::redacted_path(filepath),
        data_kind = attr,
        link,
        requested_count = names.len(),
    );
    let _entered = span.enter();
    let request = LibraryRequest {
        filepath,
        attr,
        names,
    };
    let result = run_library_load(py, &request, link, &ensure_live, &ensure_document);

    // `finish_with_cleanup` owns warnings for cleanup failures. Keep the high-level outcome as
    // context without duplicating that warning.
    match &result {
        Ok(LibraryLoadOutcome::Loaded(ids)) => {
            tracing::info!(loaded_count = ids.len(), "library load completed");
        }
        Ok(LibraryLoadOutcome::DocumentReplaced(error)) | Err(error) => log_library_failure(error),
    }
    result
}

/// Whether Blender's `bpy.data.libraries.load` links or appends the requested datablocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum LibraryLoad {
    /// Copy datablocks locally (`link=False`).
    Append,
    /// Keep references to the external library (`link=True`).
    Link,
}

impl BlendProject {
    /// Shared entry for every append/link method. The caller's path (converted by the public
    /// method) and names are converted before the document check, so no caller code runs after
    /// that check or inside the entered body.
    fn load_library_ids<T, N>(
        &self,
        filepath: &Path,
        attr: &str,
        names: &[N],
        load: LibraryLoad,
    ) -> Result<Vec<T>>
    where
        T: for<'a, 'py> FromPyObject<'a, 'py>,
        N: AsRef<str>,
    {
        let names = requested_names(names);
        let link = load == LibraryLoad::Link;
        let session = self.session();
        let outcome = session.with_python(|access| {
            let py = access.checked_python()?;
            load_ids(
                py,
                filepath,
                attr,
                &names,
                link,
                || access.ensure_live(),
                || session.ensure_current(),
            )
        })?;
        match outcome {
            LibraryLoadOutcome::Loaded(ids) => Ok(ids),
            LibraryLoadOutcome::DocumentReplaced(stale) => Err(stale),
        }
    }

    /// Appends (copies local) the named objects from the `.blend` at `filepath`.
    /// Returns the loaded objects; they are NOT added to any scene — link them into a
    /// collection to make them visible.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if this project no longer owns the current document, and
    /// an error if the runtime is invalidated or used off its owner thread. Returns
    /// [`BlError::ValueError`] if `filepath` is not an existing file or any of `names` is not among
    /// the objects in that file. Python exceptions from `bpy.data.libraries.load` are propagated;
    /// when the append fails after Blender may have committed datablocks and the new IDs cannot be
    /// proven removed, the error is [`BlError::PartialMutation`], with any cleanup failure
    /// retained.
    ///
    /// # Example
    ///
    /// ```no_run
    /// use blr::prelude::*;
    ///
    /// fn main() -> BlResult<()> {
    ///     let session = BlenderSession::initialize()?;
    ///     let project = BlendProject::empty(&session)?;
    ///     let chairs = project.append_objects("assets/furniture.blend", &["Chair"])?;
    ///     assert_eq!(chairs.len(), 1);
    ///     Ok(())
    /// }
    /// ```
    pub fn append_objects(
        &self,
        filepath: impl AsRef<Path>,
        names: &[impl AsRef<str>],
    ) -> Result<Vec<Object>> {
        self.load_library_ids(filepath.as_ref(), "objects", names, LibraryLoad::Append)
    }

    /// Links (references) the named objects from the `.blend` at `filepath`. Returns the
    /// loaded objects; they are NOT added to any scene.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if this project no longer owns the current document, and
    /// an error if the runtime is invalidated or used off its owner thread. Returns
    /// [`BlError::ValueError`] if `filepath` is not an existing file or any of `names` is not among
    /// the objects in that file. Python exceptions from `bpy.data.libraries.load` are propagated;
    /// when the link fails after Blender may have committed datablocks and the new IDs cannot be
    /// proven removed, the error is [`BlError::PartialMutation`], with any cleanup failure
    /// retained.
    pub fn link_objects(
        &self,
        filepath: impl AsRef<Path>,
        names: &[impl AsRef<str>],
    ) -> Result<Vec<Object>> {
        self.load_library_ids(filepath.as_ref(), "objects", names, LibraryLoad::Link)
    }

    /// Appends the named collections from the `.blend` at `filepath`.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if this project no longer owns the current document, and
    /// an error if the runtime is invalidated or used off its owner thread. Returns
    /// [`BlError::ValueError`] if `filepath` is not an existing file or any of `names` is not among
    /// the collections in that file. Python exceptions from `bpy.data.libraries.load` are
    /// propagated; when the append fails after Blender may have committed datablocks and the new
    /// IDs cannot be proven removed, the error is [`BlError::PartialMutation`], with any cleanup
    /// failure retained.
    pub fn append_collections(
        &self,
        filepath: impl AsRef<Path>,
        names: &[impl AsRef<str>],
    ) -> Result<Vec<Collection>> {
        self.load_library_ids(filepath.as_ref(), "collections", names, LibraryLoad::Append)
    }

    /// Links the named collections from the `.blend` at `filepath`.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if this project no longer owns the current document, and
    /// an error if the runtime is invalidated or used off its owner thread. Returns
    /// [`BlError::ValueError`] if `filepath` is not an existing file or any of `names` is not among
    /// the collections in that file. Python exceptions from `bpy.data.libraries.load` are
    /// propagated; when the link fails after Blender may have committed datablocks and the new IDs
    /// cannot be proven removed, the error is [`BlError::PartialMutation`], with any cleanup
    /// failure retained.
    pub fn link_collections(
        &self,
        filepath: impl AsRef<Path>,
        names: &[impl AsRef<str>],
    ) -> Result<Vec<Collection>> {
        self.load_library_ids(filepath.as_ref(), "collections", names, LibraryLoad::Link)
    }

    /// Appends the named materials from the `.blend` at `filepath`.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if this project no longer owns the current document, and
    /// an error if the runtime is invalidated or used off its owner thread. Returns
    /// [`BlError::ValueError`] if `filepath` is not an existing file or any of `names` is not among
    /// the materials in that file. Python exceptions from `bpy.data.libraries.load` are propagated;
    /// when the append fails after Blender may have committed datablocks and the new IDs cannot be
    /// proven removed, the error is [`BlError::PartialMutation`], with any cleanup failure
    /// retained.
    pub fn append_materials(
        &self,
        filepath: impl AsRef<Path>,
        names: &[impl AsRef<str>],
    ) -> Result<Vec<Material>> {
        self.load_library_ids(filepath.as_ref(), "materials", names, LibraryLoad::Append)
    }

    /// Links the named materials from the `.blend` at `filepath`.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if this project no longer owns the current document, and
    /// an error if the runtime is invalidated or used off its owner thread. Returns
    /// [`BlError::ValueError`] if `filepath` is not an existing file or any of `names` is not among
    /// the materials in that file. Python exceptions from `bpy.data.libraries.load` are propagated;
    /// when the link fails after Blender may have committed datablocks and the new IDs cannot be
    /// proven removed, the error is [`BlError::PartialMutation`], with any cleanup failure
    /// retained.
    pub fn link_materials(
        &self,
        filepath: impl AsRef<Path>,
        names: &[impl AsRef<str>],
    ) -> Result<Vec<Material>> {
        self.load_library_ids(filepath.as_ref(), "materials", names, LibraryLoad::Link)
    }

    /// Appends the named node groups from the `.blend` at `filepath`. They come back as the
    /// base [`NodeTree`]; downcast to `GeometryNodeTree`/`ShaderNodeTree`/… as needed.
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if this project no longer owns the current document, and
    /// an error if the runtime is invalidated or used off its owner thread. Returns
    /// [`BlError::ValueError`] if `filepath` is not an existing file or any of `names` is not among
    /// the node groups in that file. Python exceptions from `bpy.data.libraries.load` are
    /// propagated; when the append fails after Blender may have committed datablocks and the new
    /// IDs cannot be proven removed, the error is [`BlError::PartialMutation`], with any cleanup
    /// failure retained.
    pub fn append_node_groups(
        &self,
        filepath: impl AsRef<Path>,
        names: &[impl AsRef<str>],
    ) -> Result<Vec<NodeTree>> {
        self.load_library_ids(filepath.as_ref(), "node_groups", names, LibraryLoad::Append)
    }

    /// Links the named node groups from the `.blend` at `filepath` (as base [`NodeTree`]).
    ///
    /// # Errors
    ///
    /// Returns [`BlError::StaleDocument`] if this project no longer owns the current document, and
    /// an error if the runtime is invalidated or used off its owner thread. Returns
    /// [`BlError::ValueError`] if `filepath` is not an existing file or any of `names` is not among
    /// the node groups in that file. Python exceptions from `bpy.data.libraries.load` are
    /// propagated; when the link fails after Blender may have committed datablocks and the new IDs
    /// cannot be proven removed, the error is [`BlError::PartialMutation`], with any cleanup
    /// failure retained.
    pub fn link_node_groups(
        &self,
        filepath: impl AsRef<Path>,
        names: &[impl AsRef<str>],
    ) -> Result<Vec<NodeTree>> {
        self.load_library_ids(filepath.as_ref(), "node_groups", names, LibraryLoad::Link)
    }
}

#[cfg(test)]
mod tests {
    use super::LibraryDataSnapshot;
    use crate::error::BlError;
    use crate::result::Result;
    use pyo3::intern;
    use pyo3::prelude::{Bound, FromPyObject, Py, PyAny, PyModule, PyResult, Python};
    use pyo3::types::{PyAnyMethods, PyDict, PyDictMethods, PyStringMethods};

    #[test]
    fn library_failure_trace_omits_path_but_error_keeps_it() {
        let secret_path = "/private/users/alice/assets/missing.blend";
        let error = BlError::ValueError(format!("cannot load `{secret_path}`"));
        let ((), capture) = test_tracing::with_capture(|| super::log_library_failure(&error));
        let events = capture.events_named("library load failed");
        let [event] = events.as_slice() else {
            panic!("expected one library failure event: {capture:?}");
        };

        assert_eq!(event.field("status"), Some("error"));
        assert_eq!(event.field("category"), Some("value"));
        assert!(
            event.field("error").is_none(),
            "library trace omits error details"
        );
        assert!(
            !format!("{event:?}").contains(secret_path),
            "library trace debug output omits secret paths"
        );
        assert!(
            error.to_string().contains(secret_path),
            "library error retains its path"
        );
    }
    use crate::project::BlendProject;
    use crate::runtime::BlenderSession;
    use crate::utils::{test_child, test_tracing};
    use blr_sys::bpy::types::Object;
    use pyo3::exceptions::{PyLookupError, PyTypeError};
    use std::cell::{Cell, RefCell};
    use std::collections::{BTreeMap, BTreeSet};
    use std::ffi::CString;
    use std::panic::AssertUnwindSafe;
    use std::path::Path;
    use std::{env, panic};
    use tempfile::NamedTempFile;

    /// Restores the process-global `bpy` module after a fake-library test, including when an
    /// assertion panics.  The test lock below keeps concurrent host tests from observing the
    /// temporary replacement.
    struct FakeBpyGuard<'py> {
        modules: Bound<'py, PyDict>,
        previous: Option<Py<PyAny>>,
    }

    impl Drop for FakeBpyGuard<'_> {
        fn drop(&mut self) {
            let py = self.modules.py();
            match self.previous.take() {
                Some(previous) => {
                    let _ = self.modules.set_item(intern!(py, "bpy"), previous.bind(py));
                }
                _ => {
                    let _ = self.modules.del_item(intern!(py, "bpy"));
                }
            }
        }
    }

    /// [`super::load_ids`] for a document that stays current, as the fake `bpy` tests need.
    fn load_ids_current<'py, T>(
        py: Python<'py>,
        filepath: &Path,
        attr: &str,
        names: &[&str],
        link: bool,
        ensure_live: impl Fn() -> Result<()>,
    ) -> Result<Vec<T>>
    where
        T: for<'a> FromPyObject<'a, 'py>,
    {
        match super::load_ids(py, filepath, attr, names, link, ensure_live, || Ok(()))? {
            super::LibraryLoadOutcome::Loaded(ids) => Ok(ids),
            super::LibraryLoadOutcome::DocumentReplaced(stale) => Err(stale),
        }
    }

    /// Installs a deterministic fake `bpy` whose library context commits a known complete
    /// identity delta before optionally failing.  The fake uses the same `bpy_prop_collection`
    /// shape consumed by `snapshot_library_data` and supports the production rollback calls.
    fn install_fake_bpy(
        py: Python<'_>,
        fail_assignment: bool,
        fail_exit: bool,
        fail_remove: Option<usize>,
    ) -> Result<(FakeBpyGuard<'_>, Bound<'_, PyAny>, Bound<'_, PyDict>)> {
        let module = PyModule::from_code(
            py,
            c"stats = {'assignment_calls': 0, 'enter_calls': 0, 'exit_calls': 0, 'load_calls': 0, 'assigned_names': None, 'remove_calls': [], 'seen_type': None, 'seen_value': None, 'seen_traceback': False, 'at_exit': None, 'load_filepath': None, 'link': None}\n\
baseline = {'collections': [101], 'libraries': [102], 'materials': [103], 'meshes': [104], 'node_groups': [105], 'objects': [106]}\n\
added = {'collections': [201], 'libraries': [202], 'materials': [203], 'meshes': [204], 'node_groups': [205], 'objects': [206]}\n\
fail_assignment = False\n\
fail_exit = False\n\
fail_remove = -1\n\
FakeID = type('FakeID', (), {'__init__': lambda self, pointer: setattr(self, 'pointer', pointer), 'as_pointer': lambda self: self.pointer})\n\
pointer_sets = lambda data: {name: sorted(item.as_pointer() for item in getattr(data, name)) for name in data.collection_names}\n\
collection_remove = lambda self, item, do_unlink=False: (stats.__setitem__('remove_calls', stats['remove_calls'] + [item.as_pointer()]), (_ for _ in ()).throw(RuntimeError('remove failure for pointer %d' % item.as_pointer())) if item.as_pointer() == fail_remove else None, setattr(self, 'items', [current for current in self.items if current.as_pointer() != item.as_pointer()]))[-1]\n\
collection_add = lambda self, pointer: self.items.append(FakeID(pointer))\n\
collection_load = lambda self, filepath, link=False: (stats.__setitem__('load_calls', stats['load_calls'] + 1), stats.__setitem__('load_filepath', filepath), stats.__setitem__('link', link), FakeContext(self.data))[-1]\n\
bpy_prop_collection = type('bpy_prop_collection', (), {'__init__': lambda self, pointers=(), data=None: (setattr(self, 'items', [FakeID(pointer) for pointer in pointers]), setattr(self, 'data', data), None)[-1], '__iter__': lambda self: iter(self.items), 'add': collection_add, 'remove': collection_remove, 'load': collection_load})\n\
FakeData = type('FakeData', (), {'collection_names': ('collections', 'libraries', 'materials', 'meshes', 'node_groups', 'objects'), '__init__': lambda self: ([setattr(self, name, bpy_prop_collection(baseline[name], self)) for name in self.collection_names], None)[-1], '__dir__': lambda self: list(self.collection_names)})\n\
FakeDataFrom = type('FakeDataFrom', (), {'objects': ['Wanted']})\n\
data_to_setattr = lambda self, name, value: ((stats.__setitem__('assignment_calls', stats['assignment_calls'] + 1), self.assigned.__setitem__(name, list(value)), stats.__setitem__('assigned_names', list(value)), object.__setattr__(self, name, list(value)), (_ for _ in ()).throw(TypeError('assignment failure after mutation')) if fail_assignment else None)[-1] if name in self.data.collection_names else object.__setattr__(self, name, value))\n\
FakeDataTo = type('FakeDataTo', (), {'__init__': lambda self, data: (object.__setattr__(self, 'data', data), object.__setattr__(self, 'assigned', {}), None)[-1], '__setattr__': data_to_setattr})\n\
commit = lambda context: [getattr(context.data, collection_name).add(pointer) for name in context.data_to.assigned for collection_name, pointers in added.items() for pointer in pointers]\n\
context_exit = lambda self, exc_type, exc_value, exc_traceback: (stats.__setitem__('exit_calls', stats['exit_calls'] + 1), stats.__setitem__('seen_type', None if exc_type is None else exc_type.__name__), stats.__setitem__('seen_value', None if exc_value is None else str(exc_value)), stats.__setitem__('seen_traceback', exc_traceback is not None), commit(self), stats.__setitem__('at_exit', pointer_sets(self.data)), (_ for _ in ()).throw(RuntimeError('exit failure after commit')) if fail_exit else False)[-1]\n\
context_enter = lambda self: (stats.__setitem__('enter_calls', stats['enter_calls'] + 1), (FakeDataFrom(), self.data_to))[-1]\n\
FakeContext = type('FakeContext', (), {'__init__': lambda self, data: (setattr(self, 'data', data), setattr(self, 'data_to', FakeDataTo(data)), None)[-1], '__enter__': context_enter, '__exit__': context_exit})\n\
data = FakeData()\n",
            c"blr_library_fake.py",
            c"blr_library_fake",
        )?;
        module.setattr(intern!(py, "fail_assignment"), fail_assignment)?;
        module.setattr(intern!(py, "fail_exit"), fail_exit)?;
        let fail_remove = fail_remove
            .map(i64::try_from)
            .transpose()
            .map_err(|_| BlError::ValueError("fake library pointer exceeds i64".to_owned()))?
            .unwrap_or(-1);
        module.setattr(intern!(py, "fail_remove"), fail_remove)?;

        let sys = py.import(intern!(py, "sys"))?;
        let modules = sys
            .getattr(intern!(py, "modules"))?
            .cast_into::<PyDict>()
            .map_err(|error| BlError::TypeError(error.to_string()))?;
        let previous = modules.get_item(intern!(py, "bpy"))?.map(Bound::unbind);
        modules.set_item(intern!(py, "bpy"), &module)?;
        let fake = FakeBpyGuard { modules, previous };

        let data = module.getattr(intern!(py, "data"))?;
        let stats = module
            .getattr(intern!(py, "stats"))?
            .cast_into::<PyDict>()
            .map_err(|error| BlError::TypeError(error.to_string()))?;
        Ok((fake, data, stats))
    }

    type IdentitySets = BTreeMap<String, BTreeSet<usize>>;

    fn identity_sets(snapshot: &LibraryDataSnapshot) -> IdentitySets {
        snapshot
            .collections
            .iter()
            .map(|(name, collection)| {
                (
                    name.clone(),
                    collection.ids.keys().copied().collect::<BTreeSet<_>>(),
                )
            })
            .collect()
    }

    fn snapshot_identity_sets(data: &Bound<'_, PyAny>) -> Result<IdentitySets> {
        Ok(identity_sets(&super::snapshot_library_data(data)?))
    }

    fn baseline_identity_sets() -> IdentitySets {
        BTreeMap::from([
            ("collections".to_owned(), BTreeSet::from([101])),
            ("libraries".to_owned(), BTreeSet::from([102])),
            ("materials".to_owned(), BTreeSet::from([103])),
            ("meshes".to_owned(), BTreeSet::from([104])),
            ("node_groups".to_owned(), BTreeSet::from([105])),
            ("objects".to_owned(), BTreeSet::from([106])),
        ])
    }

    fn committed_identity_sets() -> IdentitySets {
        BTreeMap::from([
            ("collections".to_owned(), BTreeSet::from([101, 201])),
            ("libraries".to_owned(), BTreeSet::from([102, 202])),
            ("materials".to_owned(), BTreeSet::from([103, 203])),
            ("meshes".to_owned(), BTreeSet::from([104, 204])),
            ("node_groups".to_owned(), BTreeSet::from([105, 205])),
            ("objects".to_owned(), BTreeSet::from([106, 206])),
        ])
    }

    fn stat<'py, T>(stats: &Bound<'py, PyDict>, key: &str) -> Result<T>
    where
        T: for<'a> FromPyObject<'a, 'py>,
    {
        stats
            .get_item(key)?
            .ok_or_else(|| BlError::ValueError(format!("missing fake library stat {key}")))?
            .extract::<T>()
            .map_err(|_| BlError::TypeError(format!("invalid fake library stat {key}")))
    }

    fn stat_identity_sets(stats: &Bound<'_, PyDict>, key: &str) -> Result<IdentitySets> {
        let raw: BTreeMap<String, Vec<usize>> = stat(stats, key)?;
        Ok(raw
            .into_iter()
            .map(|(name, pointers)| (name, pointers.into_iter().collect()))
            .collect())
    }

    #[test]
    fn requested_name_validation_accepts_empty_and_all_present_inputs() {
        let available = vec!["Cube".to_owned(), "Sphere".to_owned()];
        assert!(
            super::validate_requested_names(
                "objects",
                &[] as &[&str],
                &available,
                Path::new("scene.blend"),
            )
            .is_ok(),
            "empty requested object names are accepted"
        );
        assert!(
            super::validate_requested_names(
                "objects",
                &["Cube", "Sphere", "Cube"],
                &available,
                Path::new("scene.blend"),
            )
            .is_ok(),
            "present requested object names are accepted"
        );
    }

    #[test]
    fn requested_name_validation_reports_missing_names_in_request_order_with_duplicates() {
        let available = vec!["Present".to_owned(), "AlsoPresent".to_owned()];
        let requested = ["Missing.1", "Present", "Missing.0", "Missing.1"];
        let error = super::validate_requested_names(
            "objects",
            &requested,
            &available,
            Path::new("scene.blend"),
        )
        .expect_err("missing names must fail validation");
        assert!(
            matches!(
                error,
                BlError::ValueError(message)
                    if message == "objects [\"Missing.1\", \"Missing.0\", \"Missing.1\"] not found in \"scene.blend\" (available: [\"Present\", \"AlsoPresent\"])"
            ),
            "missing requested object names preserve order and duplicates"
        );
    }

    #[test]
    fn requested_owned_names_keep_the_existing_diagnostic() {
        let available = vec!["Present".to_owned(), "AlsoPresent".to_owned()];
        let requested = [
            String::from("Missing.1"),
            String::from("Present"),
            String::from("Missing.0"),
            String::from("Missing.1"),
        ];
        let error = super::validate_requested_names(
            "objects",
            &requested,
            &available,
            Path::new("scene.blend"),
        )
        .expect_err("missing owned names must fail validation");
        assert!(
            matches!(
                error,
                BlError::ValueError(message)
                    if message == "objects [\"Missing.1\", \"Missing.0\", \"Missing.1\"] not found in \"scene.blend\" (available: [\"Present\", \"AlsoPresent\"])"
            ),
            "owned missing object names preserve the existing diagnostic"
        );
    }

    struct PanickingName;

    impl AsRef<str> for PanickingName {
        fn as_ref(&self) -> &str {
            panic!("name conversion panic")
        }
    }

    struct ChangingName(Cell<usize>);

    impl AsRef<str> for ChangingName {
        fn as_ref(&self) -> &str {
            if self.0.replace(1) == 0 {
                "Wanted"
            } else {
                "Changed"
            }
        }
    }

    #[test]
    fn panicking_name_conversion_precedes_library_context_construction() -> Result<()> {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let (_fake, data, stats) = install_fake_bpy(py, false, false, None)?;
            let file = NamedTempFile::new()?;
            let before = snapshot_identity_sets(&data)?;
            let unwind = panic::catch_unwind(AssertUnwindSafe(|| {
                let names = super::requested_names(&[PanickingName]);
                let _ = load_ids_current::<Py<PyAny>>(
                    py,
                    file.path(),
                    "objects",
                    &names,
                    false,
                    || Ok(()),
                );
            }));

            assert!(unwind.is_err(), "custom name conversion must panic");
            assert_eq!(stat::<usize>(&stats, "load_calls")?, 0);
            assert_eq!(stat::<usize>(&stats, "enter_calls")?, 0);
            assert_eq!(stat::<usize>(&stats, "assignment_calls")?, 0);
            assert_eq!(stat::<usize>(&stats, "exit_calls")?, 0);
            assert_eq!(snapshot_identity_sets(&data)?, before);
            Ok(())
        })
    }

    #[test]
    fn missing_file_preflight_precedes_bpy_access() {
        Python::initialize();
        Python::attach(|py| {
            let result = load_ids_current::<Py<PyAny>>(
                py,
                Path::new("missing-library-preflight.blend"),
                "objects",
                &["Wanted"],
                false,
                || Ok(()),
            );
            assert!(
                matches!(
                    result,
                    Err(BlError::ValueError(message)) if message == "file \"missing-library-preflight.blend\" does not exist"
                ),
                "missing library preflight returns its file error"
            );
        });
    }

    #[test]
    fn requested_name_conversion_is_evaluated_once_and_keeps_its_borrowed_value() -> Result<()> {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let (_fake, data, stats) = install_fake_bpy(py, false, false, None)?;
            let file = NamedTempFile::new()?;
            let requested = [ChangingName(Cell::new(0))];
            let names = super::requested_names(&requested);
            let result = load_ids_current::<Py<PyAny>>(
                py,
                file.path(),
                "objects",
                &names,
                false,
                || Ok(()),
            )?;

            assert_eq!(result.len(), 1);
            assert_eq!(requested[0].0.get(), 1);
            assert_eq!(
                stat::<Vec<String>>(&stats, "assigned_names")?,
                vec![String::from("Wanted")]
            );
            assert_eq!(stat::<usize>(&stats, "load_calls")?, 1);
            assert_eq!(stat::<usize>(&stats, "enter_calls")?, 1);
            assert_eq!(snapshot_identity_sets(&data)?, committed_identity_sets());
            Ok(())
        })
    }

    #[test]
    fn requested_name_validation_preserves_quoted_unicode_path_and_values() {
        let available = vec!["Присутствует".to_owned(), "Present".to_owned()];
        let requested = ["Present", "Нужен", "Нужен", "Присутствует", "é"];
        let error = super::validate_requested_names(
            "collections",
            &requested,
            &available,
            Path::new("assets/scene \"révisé\"/∆.blend"),
        )
        .expect_err("missing names must fail validation");
        assert!(
            matches!(
                error,
                BlError::ValueError(message)
                    if message == "collections [\"Нужен\", \"Нужен\", \"é\"] not found in \"assets/scene \\\"révisé\\\"/∆.blend\" (available: [\"Присутствует\", \"Present\"])"
            ),
            "missing collection diagnostic preserves unicode and quoted path"
        );
    }

    #[test]
    fn requested_name_diagnostic_is_bounded_for_large_unicode_inputs() {
        let available = (0..4_000)
            .map(|index| format!("Available{index}"))
            .collect::<Vec<_>>();
        let long_name = "界".repeat(2_000);
        let requested = ["UsefulMissing", long_name.as_str(), "UsefulTail"];
        let long_path = "界".repeat(4_000);
        let error = super::validate_requested_names(
            "objects",
            &requested,
            &available,
            Path::new(&long_path),
        )
        .expect_err("all requested names are missing");
        let BlError::ValueError(message) = error else {
            panic!("missing names must retain the ValueError variant");
        };

        assert!(
            message.len() <= super::MISSING_NAMES_DIAGNOSTIC_MAX_BYTES,
            "missing name diagnostic stays within its byte limit"
        );
        assert!(
            message.contains("UsefulMissing"),
            "missing name diagnostic retains a useful missing name"
        );
        assert!(
            message.contains("UsefulTail"),
            "missing name diagnostic retains its useful tail"
        );
        assert!(
            message.contains("Available0"),
            "missing name diagnostic retains available names"
        );
        assert!(
            message.contains("diagnostic truncated"),
            "missing name diagnostic reports truncation"
        );
        assert!(
            message.contains("missing count 3"),
            "missing name diagnostic reports missing count"
        );
        assert!(
            message.contains("available count 4000"),
            "missing name diagnostic reports available count"
        );
        assert!(
            message.contains("omitted 1"),
            "missing name diagnostic reports omitted names"
        );
        assert!(
            message.contains("path omitted 1"),
            "missing name diagnostic reports omitted path bytes"
        );
        assert!(
            !message.contains(&long_name),
            "missing name diagnostic omits oversized names"
        );
        assert!(
            !message.contains(&long_path),
            "missing name diagnostic omits oversized paths"
        );
    }

    fn assert_fake_context_exit(
        stats: &Bound<'_, PyDict>,
        expected_type: Option<&str>,
        expected_value: Option<&str>,
        expected_traceback: bool,
    ) -> Result<()> {
        assert_eq!(stat::<usize>(stats, "exit_calls")?, 1);
        assert_eq!(
            stat::<Option<String>>(stats, "seen_type")?.as_deref(),
            expected_type
        );
        assert_eq!(
            stat::<Option<String>>(stats, "seen_value")?.as_deref(),
            expected_value
        );
        assert_eq!(stat::<bool>(stats, "seen_traceback")?, expected_traceback);
        Ok(())
    }

    fn run_fake_load<'py, T>(
        py: Python<'py>,
        fail_assignment: bool,
        fail_exit: bool,
        fail_remove: Option<usize>,
        check: impl FnOnce(
            Python<'py>,
            &Bound<'py, PyAny>,
            &Bound<'py, PyDict>,
            &IdentitySets,
            Result<Vec<Py<PyAny>>>,
        ) -> Result<T>,
    ) -> Result<T> {
        let (_fake, data, stats) = install_fake_bpy(py, fail_assignment, fail_exit, fail_remove)?;
        let file = NamedTempFile::new()?;
        let before = snapshot_identity_sets(&data)?;
        let result = load_ids_current::<Py<PyAny>>(
            py,
            file.path(),
            "objects",
            &["Wanted"],
            false,
            || Ok(()),
        );
        check(py, &data, &stats, &before, result)
    }

    fn new_context(
        py: Python<'_>,
        suppress: bool,
        fail_exit: bool,
        fail_truthiness: bool,
    ) -> PyResult<Bound<'_, PyAny>> {
        let module = PyModule::from_code(
            py,
            c"class RaisingTruthiness:\n    def __bool__(self):\n        raise RuntimeError('truthiness failure')\n\nclass RecordingContext:\n    def __init__(self, suppress=False, fail_exit=False, fail_truthiness=False):\n        self.suppress = suppress\n        self.fail_exit = fail_exit\n        self.fail_truthiness = fail_truthiness\n        self.exit_calls = 0\n        self.closed = False\n        self.seen_type = None\n        self.seen_value = None\n        self.seen_traceback = None\n    def __exit__(self, exc_type, exc_value, exc_traceback):\n        self.exit_calls += 1\n        self.closed = True\n        self.seen_type = exc_type\n        self.seen_value = exc_value\n        self.seen_traceback = exc_traceback\n        if self.fail_exit:\n            raise RuntimeError('exit failure')\n        if self.fail_truthiness:\n            return RaisingTruthiness()\n        return self.suppress\n",
            c"library_exception_test.py",
            c"library_exception_test",
        )?;
        module.getattr(intern!(py, "RecordingContext"))?.call1((
            suppress,
            fail_exit,
            fail_truthiness,
        ))
    }

    fn assert_closed_once(py: Python<'_>, context: &Bound<'_, PyAny>) -> Result<()> {
        assert_eq!(
            context
                .getattr(intern!(py, "exit_calls"))?
                .extract::<usize>()?,
            1
        );
        assert!(
            context.getattr(intern!(py, "closed"))?.extract::<bool>()?,
            "library context exit closes the context"
        );
        Ok(())
    }

    fn assert_python_error(
        py: Python<'_>,
        error: &BlError,
        expected_type: &str,
        expected_message: &str,
    ) -> Result<()> {
        let BlError::PyError(error) = error else {
            panic!("expected a Python error, got {error:?}");
        };
        assert_eq!(
            error
                .get_type(py)
                .getattr(intern!(py, "__name__"))?
                .extract::<String>()?,
            expected_type
        );
        assert_eq!(error.value(py).str()?.to_string_lossy(), expected_message);
        Ok(())
    }

    #[test]
    fn exceptional_exit_receives_the_original_python_exception_triple() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, false, false, false)?;
            let body_error = py
                .run(
                    c"def fail():\n    raise LookupError('body failure')\nfail()",
                    None,
                    None,
                )
                .expect_err("body must fail");
            let expected = body_error.clone_ref(py);
            let expected_traceback = expected.traceback(py).expect("body traceback");

            let result = super::finish_library_context(
                py,
                &context,
                Err::<(), _>(BlError::PyError(body_error)),
            );
            match &result {
                Err(error) => assert_python_error(py, error, "LookupError", "body failure")?,
                Ok(()) => panic!("body error must remain the primary result"),
            }
            assert_eq!(
                context
                    .getattr(intern!(py, "seen_type"))?
                    .getattr(intern!(py, "__name__"))?
                    .extract::<String>()?,
                "LookupError"
            );
            assert!(
                context
                    .getattr(intern!(py, "seen_value"))?
                    .is(expected.value(py)),
                "library context exit receives the original python value"
            );
            assert!(
                context
                    .getattr(intern!(py, "seen_traceback"))?
                    .is(&expected_traceback),
                "library context exit receives the original traceback"
            );
            assert_closed_once(py, &context)?;
            Ok(())
        })
    }

    #[test]
    fn validation_failure_closes_context_and_passes_a_value_error() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, false, false, false)?;
            let result = super::finish_library_context(
                py,
                &context,
                Err::<(), _>(BlError::ValueError("missing name".to_owned())),
            );
            match &result {
                Err(error) => {
                    assert!(
                        matches!(error, BlError::ValueError(message) if message == "missing name"),
                        "library context preserves validation failure"
                    );
                }
                Ok(()) => panic!("validation failure must remain the primary result"),
            }
            assert_eq!(
                context
                    .getattr(intern!(py, "seen_type"))?
                    .getattr(intern!(py, "__name__"))?
                    .extract::<String>()?,
                "ValueError"
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "seen_value"))?
                    .str()?
                    .to_string_lossy(),
                "missing name"
            );
            assert!(
                context.getattr(intern!(py, "seen_traceback"))?.is_none(),
                "library context receives no traceback for validation errors"
            );
            assert_closed_once(py, &context)
        })
    }

    #[test]
    fn assignment_failure_closes_context_and_passes_the_python_error() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, false, false, false)?;
            let result = super::finish_library_context(
                py,
                &context,
                Err::<(), _>(BlError::PyError(PyTypeError::new_err("assignment failure"))),
            );
            match &result {
                Err(error) => {
                    assert_python_error(py, error, "TypeError", "assignment failure")?;
                }
                Ok(()) => panic!("assignment failure must remain the primary result"),
            }
            assert_eq!(
                context
                    .getattr(intern!(py, "seen_type"))?
                    .getattr(intern!(py, "__name__"))?
                    .extract::<String>()?,
                "TypeError"
            );
            assert_eq!(
                context
                    .getattr(intern!(py, "seen_value"))?
                    .str()?
                    .to_string_lossy(),
                "assignment failure"
            );
            assert!(
                context.getattr(intern!(py, "seen_traceback"))?.is_none(),
                "library context receives no traceback after assignment failure"
            );
            assert_closed_once(py, &context)
        })
    }

    #[test]
    fn exit_failure_is_returned_after_a_successful_body() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, false, true, false)?;
            let result = super::finish_library_context(py, &context, Ok::<_, BlError>(7_u8));
            match &result {
                Err(BlError::PartialMutation {
                    operation,
                    completed_steps,
                    source,
                }) => {
                    assert_eq!(*operation, "load library datablocks");
                    assert_eq!(*completed_steps, 0);
                    assert_python_error(py, source, "RuntimeError", "exit failure")?;
                }
                Ok(_) => panic!("exit failure must be returned"),
                Err(error) => panic!("exit failure must be partial, got {error:?}"),
            }
            assert!(
                context.getattr(intern!(py, "seen_type"))?.is_none(),
                "successful exit receives no error type"
            );
            assert!(
                context.getattr(intern!(py, "seen_value"))?.is_none(),
                "successful exit receives no error value"
            );
            assert!(
                context.getattr(intern!(py, "seen_traceback"))?.is_none(),
                "successful exit receives no traceback"
            );
            assert_closed_once(py, &context)
        })
    }

    #[test]
    fn successful_body_ignores_exit_truthiness_failure() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, false, false, true)?;
            let result = super::finish_library_context(py, &context, Ok::<_, BlError>(7_u8));
            assert_eq!(result?, 7);
            assert!(
                context.getattr(intern!(py, "seen_type"))?.is_none(),
                "successful body exit receives no error type"
            );
            assert!(
                context.getattr(intern!(py, "seen_value"))?.is_none(),
                "successful body exit receives no error value"
            );
            assert!(
                context.getattr(intern!(py, "seen_traceback"))?.is_none(),
                "successful body exit receives no traceback"
            );
            assert_closed_once(py, &context)
        })
    }

    #[test]
    fn body_and_exit_failures_retain_both_python_errors() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, false, true, false)?;
            let body_error = PyLookupError::new_err("body failure");
            let result = super::finish_library_context(
                py,
                &context,
                Err::<(), _>(BlError::PyError(body_error)),
            );
            match &result {
                Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                    assert_python_error(py, primary, "LookupError", "body failure")?;
                    assert_python_error(py, cleanup, "RuntimeError", "exit failure")?;
                }
                other => panic!("expected primary and cleanup errors, got {other:?}"),
            }
            assert_closed_once(py, &context)
        })
    }

    #[test]
    fn body_and_exit_truthiness_failures_retain_both_python_errors() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, false, false, true)?;
            let body_error = PyLookupError::new_err("body failure");
            let result = super::finish_library_context(
                py,
                &context,
                Err::<(), _>(BlError::PyError(body_error)),
            );
            match &result {
                Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                    assert_python_error(py, primary, "LookupError", "body failure")?;
                    assert_python_error(py, cleanup, "RuntimeError", "truthiness failure")?;
                }
                other => panic!("expected primary and cleanup errors, got {other:?}"),
            }
            assert_closed_once(py, &context)
        })
    }

    #[test]
    fn truthy_exit_does_not_suppress_a_library_body_error() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, true, false, false)?;
            let result = super::finish_library_context(
                py,
                &context,
                Err::<(), _>(BlError::ValueError("body failure".to_owned())),
            );
            assert!(
                matches!(
                    result,
                    Err(BlError::ValueError(message)) if message == "body failure"
                ),
                "body failure remains primary when exit succeeds"
            );
            assert_closed_once(py, &context)
        })
    }

    type TerminalLoad<'py> = (Result<Vec<Py<PyAny>>>, Bound<'py, PyDict>);

    /// Loads through the fake with a runtime that turns terminal at the `dead_from`th liveness check.
    fn load_with_terminal_invalidation(
        py: Python<'_>,
        dead_from: usize,
    ) -> Result<TerminalLoad<'_>> {
        let (_fake, _data, stats) = install_fake_bpy(py, false, false, None)?;
        let file = NamedTempFile::new()?;
        let checks = Cell::new(0_usize);
        let result =
            load_ids_current::<Py<PyAny>>(py, file.path(), "objects", &["Wanted"], false, || {
                checks.set(checks.get() + 1);
                if checks.get() >= dead_from {
                    Err(BlError::DependencyError("terminal".to_owned()))
                } else {
                    Ok(())
                }
            });
        Ok((result, stats))
    }

    fn assert_terminal(error: &BlError) {
        assert!(
            matches!(error, BlError::DependencyError(message) if message == "terminal"),
            "expected the terminal liveness error, got {error:?}"
        );
    }

    #[test]
    fn invalidation_after_enter_leaves_the_context_unexited_and_reports_no_mutation() -> Result<()>
    {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let (result, stats) = load_with_terminal_invalidation(py, 1)?;
            assert_terminal(&result.expect_err("a terminal runtime must fail the load"));
            assert_eq!(stat::<usize>(&stats, "enter_calls")?, 1);
            assert_eq!(stat::<usize>(&stats, "assignment_calls")?, 0);
            assert_eq!(stat::<usize>(&stats, "exit_calls")?, 0);
            Ok(())
        })
    }

    #[test]
    fn invalidation_during_the_body_skips_exit_and_reports_uncertain_mutation() -> Result<()> {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let (result, stats) = load_with_terminal_invalidation(py, 2)?;
            match result {
                Err(BlError::PartialMutation {
                    completed_steps: 0,
                    source,
                    ..
                }) => assert_terminal(&source),
                other => panic!("expected a partial load before exit, got {other:?}"),
            }
            assert_eq!(stat::<usize>(&stats, "assignment_calls")?, 1);
            assert_eq!(stat::<usize>(&stats, "exit_calls")?, 0);
            assert_eq!(
                stat::<Vec<usize>>(&stats, "remove_calls")?,
                [] as [usize; 0]
            );
            Ok(())
        })
    }

    #[test]
    fn invalidation_after_exit_reports_the_committed_load_without_rollback() -> Result<()> {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let (result, stats) = load_with_terminal_invalidation(py, 3)?;
            match result {
                Err(BlError::PartialMutation {
                    completed_steps: 1,
                    source,
                    ..
                }) => assert_terminal(&source),
                other => panic!("expected a partial load after exit, got {other:?}"),
            }
            assert_eq!(stat::<usize>(&stats, "exit_calls")?, 1);
            assert_eq!(
                stat::<Vec<usize>>(&stats, "remove_calls")?,
                [] as [usize; 0]
            );
            Ok(())
        })
    }

    #[test]
    fn abandoned_body_failure_stays_primary_and_is_partial_only_after_assignment() {
        let body = || Err::<(), _>(BlError::ValueError("missing name".to_owned()));
        let invalid = || BlError::DependencyError("terminal".to_owned());

        match super::abandon_library_context(body(), invalid(), false) {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                assert!(
                    matches!(*primary, BlError::ValueError(_)),
                    "unassigned body failure remains primary"
                );
                assert_terminal(&cleanup);
            }
            other => panic!("expected body plus liveness errors, got {other:?}"),
        }
        match super::abandon_library_context(body(), invalid(), true) {
            BlError::PrimaryAndCleanup { primary, cleanup } => {
                assert!(
                    matches!(*primary, BlError::PartialMutation { .. }),
                    "assigned body failure reports partial mutation"
                );
                assert_terminal(&cleanup);
            }
            other => panic!("expected partial body plus liveness errors, got {other:?}"),
        }
    }

    #[test]
    fn assigned_exit_failure_with_exact_rollback_keeps_boundary_and_close_truthful() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, false, true, false)?;
            let rollback_calls = Cell::new(0_usize);
            let result = super::finish_library_context_after_assignment(
                py,
                &context,
                Ok::<_, BlError>(7_u8),
                true,
                || {
                    rollback_calls.set(rollback_calls.get() + 1);
                    Ok(())
                },
            );
            match &result {
                Err(error) => assert_python_error(py, error, "RuntimeError", "exit failure")?,
                Ok(_) => panic!("exit failure must remain an error"),
            }
            assert_eq!(rollback_calls.get(), 1);
            assert_closed_once(py, &context)
        })
    }

    #[test]
    fn pre_assignment_exit_failure_remains_cleanup_and_does_not_rollback() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, false, true, false)?;
            let rollback_calls = Cell::new(0_usize);
            let result = super::finish_library_context_after_assignment(
                py,
                &context,
                Err::<(), _>(BlError::ValueError("missing name".to_owned())),
                false,
                || {
                    rollback_calls.set(rollback_calls.get() + 1);
                    Ok(())
                },
            );
            match result {
                Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                    assert!(
                        matches!(
                            *primary,
                            BlError::ValueError(message) if message == "missing name"
                        ),
                        "unassigned missing name remains primary"
                    );
                    assert_python_error(py, &cleanup, "RuntimeError", "exit failure")?;
                }
                other => panic!("expected body plus pre-assignment exit errors, got {other:?}"),
            }
            assert_eq!(rollback_calls.get(), 0);
            assert_closed_once(py, &context)
        })
    }

    #[test]
    fn assigned_body_failure_with_successful_exit_rolls_back_once() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, false, false, false)?;
            let rollback_calls = Cell::new(0_usize);
            let result = super::finish_library_context_after_assignment(
                py,
                &context,
                Err::<(), _>(BlError::PyError(PyTypeError::new_err("assignment failure"))),
                true,
                || {
                    rollback_calls.set(rollback_calls.get() + 1);
                    Ok(())
                },
            );
            match result {
                Err(error) => assert_python_error(py, &error, "TypeError", "assignment failure")?,
                Ok(()) => panic!("assignment failure must remain the primary result"),
            }
            assert_eq!(rollback_calls.get(), 1);
            assert_closed_once(py, &context)
        })
    }

    #[test]
    fn assigned_exit_failure_with_failed_rollback_is_partial_and_retains_cleanup() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, false, true, false)?;
            let result = super::finish_library_context_after_assignment(
                py,
                &context,
                Ok::<_, BlError>(7_u8),
                true,
                || Err(BlError::ValueError("rollback failure".to_owned())),
            );
            match result {
                Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                    assert!(
                        matches!(
                            *primary,
                            BlError::PartialMutation {
                                operation: "load library datablocks",
                                completed_steps: 0,
                                source,
                            } if matches!(*source, BlError::PyError(_))
                        ),
                        "assigned failure reports partial mutation as primary"
                    );
                    assert!(
                        matches!(
                            *cleanup,
                            BlError::ValueError(message) if message == "rollback failure"
                        ),
                        "rollback failure remains cleanup error"
                    );
                }
                other => panic!("expected partial boundary plus cleanup, got {other:?}"),
            }
            assert_closed_once(py, &context)
        })
    }

    #[test]
    fn assignment_and_exit_failures_keep_assignment_primary_and_exit_cleanup() -> Result<()> {
        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let context = new_context(py, false, true, false)?;
            let result = super::finish_library_context_after_assignment(
                py,
                &context,
                Err::<(), _>(BlError::PyError(PyTypeError::new_err("assignment failure"))),
                true,
                || Err(BlError::ValueError("rollback failure".to_owned())),
            );
            match result {
                Err(BlError::PrimaryAndCleanup { primary, cleanup }) => {
                    assert!(
                        matches!(
                            primary.as_ref(),
                            BlError::PartialMutation {
                                operation: "load library datablocks",
                                completed_steps: 0,
                                source,
                            } if matches!(source.as_ref(), BlError::PyError(_))
                        ),
                        "assignment failure reports partial mutation as primary"
                    );
                    assert!(
                        matches!(
                            cleanup.as_ref(),
                            BlError::PrimaryAndCleanup { primary, cleanup }
                                if matches!(primary.as_ref(), BlError::PyError(_))
                                    && matches!(cleanup.as_ref(), BlError::ValueError(message) if message == "rollback failure")
                        ),
                        "exit and rollback errors remain paired cleanup diagnostics"
                    );
                }
                other => {
                    panic!("expected assignment, exit, and rollback diagnostics, got {other:?}")
                }
            }
            assert_closed_once(py, &context)
        })
    }

    #[test]
    fn post_exit_extraction_failure_is_ordinary_only_after_exact_rollback() {
        let primary = BlError::TypeError("typed extraction failed".to_owned());
        assert!(
            matches!(
                super::finish_library_post_exit_error(primary, Ok(()), 1),
                BlError::TypeError(message) if message == "typed extraction failed"
            ),
            "successful rollback preserves the extraction error"
        );

        let primary = BlError::TypeError("typed extraction failed".to_owned());
        assert!(
            matches!(
                super::finish_library_post_exit_error(
                    primary,
                    Err(BlError::ValueError("rollback unknown".to_owned())),
                    1,
                ),
                BlError::PrimaryAndCleanup { primary, cleanup }
                    if matches!(primary.as_ref(), BlError::PartialMutation {
                        operation: "load library datablocks",
                        completed_steps: 1,
                        source,
                    } if matches!(source.as_ref(), BlError::TypeError(message) if message == "typed extraction failed"))
                        && matches!(cleanup.as_ref(), BlError::ValueError(message) if message == "rollback unknown")
            ),
            "failed rollback pairs its error with partial mutation"
        );
    }

    #[test]
    fn assignment_failure_after_destination_mutation_rolls_back_exact_data_delta() -> Result<()> {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            run_fake_load(py, true, false, None, |py, data, stats, before, result| {
                let baseline = baseline_identity_sets();
                assert_eq!(before, &baseline);
                assert_eq!(
                    stat_identity_sets(stats, "at_exit")?,
                    committed_identity_sets()
                );
                assert_eq!(snapshot_identity_sets(data)?, baseline);
                assert_eq!(
                    stat::<usize>(stats, "assignment_calls")?,
                    1,
                    "the destination setter must be attempted exactly once"
                );
                assert_eq!(
                    stat::<Vec<usize>>(stats, "remove_calls")?,
                    vec![206, 201, 203, 204, 205, 202]
                );
                assert_fake_context_exit(
                    stats,
                    Some("TypeError"),
                    Some("assignment failure after mutation"),
                    true,
                )?;
                match result {
                    Err(error) => {
                        assert_python_error(
                            py,
                            &error,
                            "TypeError",
                            "assignment failure after mutation",
                        )?;
                    }
                    Ok(_) => panic!("assignment failure must remain the primary result"),
                }
                Ok(())
            })
        })
    }

    #[test]
    fn exit_failure_after_commit_rolls_back_exact_data_delta() -> Result<()> {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            run_fake_load(py, false, true, None, |py, data, stats, before, result| {
                let baseline = baseline_identity_sets();
                assert_eq!(before, &baseline);
                assert_eq!(
                    stat_identity_sets(stats, "at_exit")?,
                    committed_identity_sets()
                );
                assert_eq!(snapshot_identity_sets(data)?, baseline);
                assert_fake_context_exit(stats, None, None, false)?;
                assert_eq!(
                    stat::<Vec<usize>>(stats, "remove_calls")?,
                    vec![206, 201, 203, 204, 205, 202]
                );
                match result {
                    Err(error) => {
                        assert_python_error(
                            py,
                            &error,
                            "RuntimeError",
                            "exit failure after commit",
                        )?;
                    }
                    Ok(_) => panic!("exit failure must remain an error"),
                }
                Ok(())
            })
        })
    }

    #[test]
    fn exit_failure_and_rollback_failure_report_exact_partial_delta() -> Result<()> {
        let _python = test_tracing::python_test_lock();
        Python::initialize();
        Python::attach(|py| {
            run_fake_load(
                py,
                false,
                true,
                Some(206),
                |py, data, stats, before, result| {
                    let baseline = baseline_identity_sets();
                    assert_eq!(before, &baseline);
                    assert_eq!(
                        stat_identity_sets(stats, "at_exit")?,
                        committed_identity_sets()
                    );
                    let mut partial = baseline.clone();
                    partial
                        .get_mut("objects")
                        .expect("objects baseline must be present")
                        .insert(206);
                    assert_eq!(snapshot_identity_sets(data)?, partial);
                    assert_fake_context_exit(stats, None, None, false)?;
                    assert_eq!(
                        stat::<Vec<usize>>(stats, "remove_calls")?,
                        vec![206, 201, 203, 204, 205, 202]
                    );

                    let Err(BlError::PrimaryAndCleanup { primary, cleanup }) = &result else {
                        panic!("exit and rollback failures must be retained: {result:?}")
                    };
                    let BlError::PartialMutation {
                        operation,
                        completed_steps,
                        source,
                    } = primary.as_ref()
                    else {
                        panic!("exit failure must be marked partial when rollback fails")
                    };
                    assert_eq!(*operation, "load library datablocks");
                    assert_eq!(*completed_steps, 0);
                    assert_python_error(py, source, "RuntimeError", "exit failure after commit")?;

                    let BlError::PrimaryAndCleanup {
                        primary: removal,
                        cleanup: delta,
                    } = cleanup.as_ref()
                    else {
                        panic!("rollback diagnostics must preserve removal and delta failures")
                    };
                    assert_python_error(
                        py,
                        removal,
                        "RuntimeError",
                        "remove failure for pointer 206",
                    )?;
                    assert!(
                        matches!(
                            delta.as_ref(),
                            BlError::ValueError(message)
                                if message == "library rollback left a non-baseline bpy.data identity delta"
                        ),
                        "rollback reports identity delta after cleanup"
                    );
                    Ok(())
                },
            )
        })
    }

    /// Adds the session-activation surface (`bpy.app`, the persistent load handlers, and a
    /// factory-settings operator that fires them) to the fake library `bpy`, so a real
    /// [`BlenderSession`](crate::runtime::BlenderSession) and project drive the production
    /// `append_objects` path. Child-process tests only: activation is process-global.
    fn install_fake_session_api(py: Python<'_>) -> Result<()> {
        let code = CString::new(
            r"import sys, types
bpy = sys.modules['bpy']
bpy.stats['factory_loads'] = 0
bpy.app = types.SimpleNamespace(version=(5, 2, 2))
bpy.app.handlers = types.SimpleNamespace(load_pre=[], load_post=[], load_post_fail=[])
def persistent(callback):
    callback._bpy_persistent = None
    return callback
bpy.app.handlers.persistent = persistent
def read_factory_settings(**kwargs):
    bpy.stats['factory_loads'] += 1
    [handler() for handler in list(bpy.app.handlers.load_pre)]
    [handler() for handler in list(bpy.app.handlers.load_post)]
    return {'FINISHED'}
read_factory_settings.poll = lambda: True
bpy.ops = types.SimpleNamespace(wm=types.SimpleNamespace(read_factory_settings=read_factory_settings))
",
        )
        .expect("fake session source has no interior NUL");
        py.run(code.as_c_str(), None, None)?;
        Ok(())
    }

    /// A caller conversion that replaces the current document, as any user code may.
    struct ReentrantName<'session> {
        session: &'session BlenderSession,
        name: String,
        conversions: Cell<usize>,
        replacement: RefCell<Option<Result<BlendProject>>>,
    }

    impl AsRef<str> for ReentrantName<'_> {
        fn as_ref(&self) -> &str {
            self.conversions.set(self.conversions.get() + 1);
            let replacement = BlendProject::empty(self.session);
            self.replacement.borrow_mut().get_or_insert(replacement);
            &self.name
        }
    }

    #[test]
    fn reentrant_name_conversion_fails_stale_before_the_library_load() -> Result<()> {
        const CHILD: &str = "BLR_LIBRARY_REENTRANT_NAME_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "library::tests::reentrant_name_conversion_fails_stale_before_the_library_load",
                CHILD,
                "1",
            );
            return Ok(());
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let (_fake, data, stats) = install_fake_bpy(py, false, false, None)?;
            install_fake_session_api(py)?;
            let session = BlenderSession::from_attached(py)?;
            let project = BlendProject::empty(&session)?;
            let file = NamedTempFile::new()?;
            let before = snapshot_identity_sets(&data)?;
            let name = ReentrantName {
                session: &session,
                name: String::from("Wanted"),
                conversions: Cell::new(0),
                replacement: RefCell::new(None),
            };

            let result = project.append_objects(file.path(), &[&name]);

            // The conversion replaced the document. The append must reject the old project
            // before Blender's load context exists, never load into the replacement document.
            assert_eq!(name.conversions.get(), 1);
            assert_eq!(stat::<usize>(&stats, "factory_loads")?, 2);
            assert_eq!(
                stat::<usize>(&stats, "load_calls")?,
                0,
                "the library load ran after a caller conversion replaced the document"
            );
            assert_eq!(stat::<usize>(&stats, "enter_calls")?, 0);
            assert_eq!(snapshot_identity_sets(&data)?, before);
            assert!(
                matches!(&result, Err(BlError::StaleDocument { .. })),
                "expected StaleDocument, got {:?}",
                result.as_ref().map(Vec::len)
            );
            let replacement = name
                .replacement
                .take()
                .expect("the conversion created a project")?;

            // A panicking conversion unwinds before entry: the runtime and the replacement
            // project stay usable, and no library context was constructed.
            let unwind = panic::catch_unwind(AssertUnwindSafe(|| {
                let _ = replacement.append_objects(file.path(), &[PanickingName]);
            }));
            assert!(unwind.is_err(), "custom name conversion must panic");
            assert_eq!(stat::<usize>(&stats, "load_calls")?, 0);
            assert!(
                matches!(
                    replacement.append_objects("missing-reentrant-library.blend", &["Wanted"]),
                    Err(BlError::ValueError(message))
                        if message == "file \"missing-reentrant-library.blend\" does not exist"
                ),
                "replacement project remains usable after name conversion panic"
            );
            Ok(())
        })
    }

    /// Makes the fake context's `__exit__` replace the document after committing, as a
    /// `blend_import_post` handler may, and counts reads of `data_to.objects` after that
    /// replacement: in Blender those handles belong to the freed document.
    fn replace_document_inside_exit(py: Python<'_>) -> Result<()> {
        py.run(
            c"import sys
bpy = sys.modules['bpy']
bpy.stats['replaced'] = False
bpy.stats['reads_after_replace'] = 0
original_exit = bpy.FakeContext.__exit__
def exit_and_replace(self, *args):
    try:
        return original_exit(self, *args)
    finally:
        bpy.ops.wm.read_factory_settings(use_empty=True)
        bpy.stats['replaced'] = True
bpy.FakeContext.__exit__ = exit_and_replace
def counting_getattribute(self, name):
    if name == 'objects' and bpy.stats['replaced']:
        bpy.stats['reads_after_replace'] += 1
    return object.__getattribute__(self, name)
bpy.FakeDataTo.__getattribute__ = counting_getattribute
",
            None,
            None,
        )?;
        Ok(())
    }

    /// Runs one append whose `__exit__` replaces the document and returns its result with the
    /// fake's statistics; `fail_exit` makes that `__exit__` raise after committing.
    fn append_with_document_replaced_inside_exit(
        py: Python<'_>,
        fail_exit: bool,
    ) -> Result<(Result<Vec<Object>>, Bound<'_, PyDict>)> {
        let (fake, _data, stats) = install_fake_bpy(py, false, fail_exit, None)?;
        install_fake_session_api(py)?;
        let session = BlenderSession::from_attached(py)?;
        let project = BlendProject::empty(&session)?;
        replace_document_inside_exit(py)?;
        let file = NamedTempFile::new()?;
        let result = project.append_objects(file.path(), &["Wanted"]);
        assert_eq!(stat::<usize>(&stats, "exit_calls")?, 1);
        assert!(stat::<bool>(&stats, "replaced")?);
        drop(fake);
        Ok((result, stats))
    }

    #[test]
    fn document_replaced_inside_exit_is_stale_without_reading_loaded_handles() -> Result<()> {
        const CHILD: &str = "BLR_LIBRARY_REPLACED_IN_EXIT_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "library::tests::document_replaced_inside_exit_is_stale_without_reading_loaded_handles",
                CHILD,
                "1",
            );
            return Ok(());
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let (result, stats) = append_with_document_replaced_inside_exit(py, false)?;

            // The replacement freed the loaded IDs: reading `data_to` would dereference them,
            // and a rollback would run against the replacement document.
            assert_eq!(stat::<usize>(&stats, "reads_after_replace")?, 0);
            assert_eq!(
                stat::<Vec<usize>>(&stats, "remove_calls")?,
                Vec::<usize>::new()
            );
            assert!(
                matches!(&result, Err(BlError::StaleDocument { .. })),
                "expected StaleDocument, got {:?}",
                result.as_ref().map(Vec::len)
            );
            Ok(())
        })
    }

    #[test]
    fn document_replaced_inside_failing_exit_skips_rollback() -> Result<()> {
        const CHILD: &str = "BLR_LIBRARY_REPLACED_IN_FAILING_EXIT_CHILD";
        if env::var_os(CHILD).is_none() {
            test_child::run_exact_child(
                "library::tests::document_replaced_inside_failing_exit_skips_rollback",
                CHILD,
                "1",
            );
            return Ok(());
        }

        Python::initialize();
        Python::attach(|py| -> Result<()> {
            let (result, stats) = append_with_document_replaced_inside_exit(py, true)?;

            // Rolling back against the replacement document could remove its datablocks.
            assert_eq!(
                stat::<Vec<usize>>(&stats, "remove_calls")?,
                Vec::<usize>::new()
            );
            assert_eq!(stat::<usize>(&stats, "reads_after_replace")?, 0);
            let Err(BlError::PrimaryAndCleanup { cleanup, .. }) = &result else {
                panic!(
                    "expected a paired stale-document error, got {:?}",
                    result.as_ref().map(Vec::len)
                );
            };
            assert!(
                matches!(cleanup.as_ref(), BlError::StaleDocument { .. }),
                "the paired cleanup must be the stale document, got {cleanup:?}"
            );
            Ok(())
        })
    }
}
