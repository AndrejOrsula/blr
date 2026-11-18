//! Measurement seams for the performance program (`BLR-PERF-*`).
//!
//! This module is compiled only under `--cfg blr_perf_probe`. Without that flag the crate, the
//! published package, and every repository gate are unchanged, so an ordinary `cargo test`,
//! `cargo clippy`, `cargo package`, or live Blender run cannot execute a measurement by accident.
//!
//! The probes call the real production seams.
use std::fs;

/// Reads `VmRSS` and `VmHWM` in kibibytes from `/proc/self/status`.
///
/// A missing field is `None` rather than zero: the protocol treats absent evidence as unavailable,
/// never as a measurement of zero.
#[must_use]
pub fn rss_hwm_kb() -> Option<(u64, u64)> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    let mut rss: Option<u64> = None;
    let mut hwm: Option<u64> = None;
    for line in status.lines() {
        let (key, rest) = line.split_once(':')?;
        match key {
            "VmRSS" => rss = rest.split_whitespace().next()?.parse().ok(),
            "VmHWM" => hwm = rest.split_whitespace().next()?.parse().ok(),
            _ => {}
        }
    }
    Some((rss?, hwm?))
}

/// `BLR-PERF-07` — requested-versus-available library name validation.
pub mod perf07 {
    use crate::library;
    use std::path::Path;

    /// Validates requested names through the production library-load diagnostic path.
    pub fn validate_names(
        attr: &str,
        requested: &[&str],
        available: &[String],
        filepath: &Path,
    ) -> crate::BlResult<()> {
        library::validate_requested_names(attr, requested, available, filepath)
    }

    /// The production search, reached through its real crate-internal seam.
    #[must_use]
    pub fn baseline<'a>(requested: &'a [&str], available: &[String]) -> Vec<&'a str> {
        library::missing_requested_names(requested, available)
    }

    /// The nested scan production used before the 2026-09-03 baseline replaced it.
    ///
    /// Retained so the comparison stays runnable: a future change that reintroduces quadratic
    /// membership testing can be measured against the shape it would restore, and the probe's
    /// equivalence assertion keeps both implementations answering identically.
    #[must_use]
    pub fn prior_nested_scan<'a>(requested: &[&'a str], available: &[String]) -> Vec<&'a str> {
        requested
            .iter()
            .copied()
            .filter(|name| !available.iter().any(|candidate| candidate == name))
            .collect()
    }
}

/// `BLR-PERF-01` — bulk vertex-buffer read-back plumbing and the bulk write path.
pub mod perf01 {
    use crate::runtime::SessionAccess;
    use pyo3::prelude::*;

    use crate::result;
    pub use crate::types::image::perf_probe::{prior_list_write_pixels, production_write_pixels};
    pub use crate::types::objects::mesh_geometry::perf_probe::{
        prior_list_buffer_positions, production_positions,
    };
    use crate::utils::python_helpers;

    /// The production native-array `foreach_get` plumbing, reached through the real utility
    /// implementation. The probe owns only the prior Python-list comparison path.
    pub fn production_f32_read(
        collection: &Bound<'_, PyAny>,
        access: SessionAccess<'_, '_>,
        attr: Option<&str>,
        len: usize,
    ) -> result::Result<Vec<f32>> {
        python_helpers::foreach_get_f32(collection, access.raw_python(), attr, len)
    }
}

/// `BLR-PERF-02` — polygon (ngon) index readback.
pub mod perf02 {
    pub use crate::types::objects::mesh_geometry::perf_probe::{
        bulk_polygon_indices, bulk_polygon_indices_bytes, production_polygon_indices,
    };
}

/// `BLR-PERF-04` — receiver isolation and context restoration.
pub mod perf04 {
    pub use crate::types::objects::object::context_perf_probe::isolate_and_restore;
}

/// `BLR-PERF-05` — dynamic operator resolution against the operator body.
pub mod perf05 {
    pub use crate::bpy::perf_probe::{
        call_resolved, full_call, kwargs_only, outcome_only, resolve_only,
    };
}

/// `BLR-PERF-06` — node-item generation map, its mutex, and its dead-entry sweep.
pub mod perf06 {
    use crate::types::nodes::items::perf_probe;

    pub use crate::types::nodes::items::runtime_probe::raw_stale_before_python_runtime_oracle;

    use crate::result;
    pub use crate::types::nodes::items::perf_probe::{
        ProbeHandle, acquire, clear, generation_of, invalidate_node, map_len,
    };

    /// Acquires a cell and retains it, so the map entry stays live for the rest of the cell.
    #[expect(
        unused_qualifications,
        reason = "Public perf06 reexports preserve the API; module-qualified calls follow the Rust guide."
    )]
    pub fn acquire_held(
        epoch: u64,
        uid: i64,
        pointer: u64,
        attribute: usize,
    ) -> result::Result<ProbeHandle> {
        perf_probe::acquire(epoch, uid, pointer, attribute)
    }

    /// Acquires a cell, reads its generation, and drops it immediately, leaving a dead entry
    /// behind. This is the shape a short-lived key has in production.
    #[expect(
        unused_qualifications,
        reason = "Public perf06 reexports preserve the API; module-qualified calls follow the Rust guide."
    )]
    pub fn acquire_transient(
        epoch: u64,
        uid: i64,
        pointer: u64,
        attribute: usize,
    ) -> result::Result<u64> {
        let handle = perf_probe::acquire(epoch, uid, pointer, attribute)?;
        Ok(perf_probe::generation_of(&handle))
    }
}
