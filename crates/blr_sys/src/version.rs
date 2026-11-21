//! The Blender release these bindings were generated from.

/// Blender release whose RNA schema generated these bindings, as `(major, minor, patch)`.
///
/// `blr` accepts exactly this `bpy` version at runtime, and the provenance contract checks it
/// against `generated/provenance.json` and the pinned RNA schema.
pub const BLENDER_VERSION: (u64, u64, u64) = (5, 2, 2);
