//! Compile-only guard for the listed types reachable through `use blr::prelude::*` (no extra
//! `blr_sys` import). Its assertion is compilation itself — the body never runs.

use blr::prelude::*;
use std::any;

fn _prelude_types_reachable() {
    let _: Option<Object_mode> = None;
    let _: Option<Light_type> = None;
    let _: Option<Modifier_type> = None;
    let _: Option<Constraint_type> = None;
    let _: Option<ImageFormatSettings_file_format> = None;
    let _: Option<NodeTreeInterfaceSocket_attribute_domain> = None;
    let _: Option<OriginType> = None;
    let _: Option<OriginCenter> = None;
    let _: Option<TempOverride> = None;
    let _pyo3_reachable = any::type_name::<pyo3::Python<'_>>();
}
