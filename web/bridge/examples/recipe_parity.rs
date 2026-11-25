//! Runs one common Rust scene function and its unchanged Python peer in real Blender.

use std::ffi::CString;
use std::fs;
use std::path::PathBuf;

use blr::domain::{RecipeError, SceneRecipe};
use blr::prelude::BlenderSession;
use blr::raw::blr_sys::PyObjectBase;
use blr::raw::pyo3::prelude::{Bound, PyAny, PyResult, Python};
use blr::raw::pyo3::types::{PyAnyMethods, PyDict};
use blr::runtime::SessionAccess;
use blr::types::{MeshCoordinateSpace, MeshSnapshotOptions, MeshSnapshotSource, Object};
use blr::{BlError, BlResult, BlendProject};
use serde::Serialize;
use std::{array, env};

const POSITION_TOLERANCE: f64 = 1.0e-5;
const TRANSFORM_TOLERANCE: f64 = 1.0e-6;
const COLOR_TOLERANCE: f64 = 1.0e-7;

#[path = "../../guest/examples/mixed_primitives.rs"]
mod mixed_primitives;
#[path = "../../guest/examples/orbiting_ring.rs"]
mod orbiting_ring;
#[path = "../../guest/examples/procedural_heightfield.rs"]
mod procedural_heightfield;
#[path = "../../guest/examples/tower.rs"]
mod tower;

#[derive(Clone, Copy)]
struct Example {
    id: &'static str,
    rust_scene: fn() -> Result<SceneRecipe, RecipeError>,
    python_source: &'static str,
}

impl Example {
    fn by_id(id: &str) -> Option<Self> {
        Some(match id {
            "mixed_primitives" => Self {
                id: "mixed_primitives",
                rust_scene: mixed_primitives::scene,
                python_source: include_str!("../../guest/examples/mixed_primitives.py"),
            },
            "orbiting_ring" => Self {
                id: "orbiting_ring",
                rust_scene: orbiting_ring::scene,
                python_source: include_str!("../../guest/examples/orbiting_ring.py"),
            },
            "procedural_heightfield" => Self {
                id: "procedural_heightfield",
                rust_scene: procedural_heightfield::scene,
                python_source: include_str!("../../guest/examples/procedural_heightfield.py"),
            },
            "tower" => Self {
                id: "tower",
                rust_scene: tower::scene,
                python_source: include_str!("../../guest/examples/tower.py"),
            },
            _ => return None,
        })
    }
}

#[derive(Debug, Serialize)]
struct MeshCapture {
    name: String,
    color: [f32; 4],
    location: [f64; 3],
    rotation: [f64; 3],
    scale: [f64; 3],
    positions: Vec<[f32; 3]>,
    triangles: Vec<[u32; 3]>,
}

#[derive(Debug)]
struct PositionMatch {
    mapping: Vec<u32>,
    max_delta: f64,
}

struct PositionDelta {
    axis_deltas: [f64; 3],
    max_delta: f64,
}

#[derive(Debug, Serialize)]
struct SceneCapture {
    objects: Vec<MeshCapture>,
}

#[derive(Debug, Serialize)]
struct ParityMetrics {
    max_position_delta: f64,
    max_transform_delta: f64,
    max_color_delta: f64,
    vertices: usize,
    triangles: usize,
}

#[derive(Debug, Serialize)]
struct Evidence {
    schema: &'static str,
    example_id: &'static str,
    blender_version: [u32; 3],
    position_tolerance: f64,
    transform_tolerance: f64,
    color_tolerance: f64,
    native: SceneCapture,
    python: SceneCapture,
    parity: ParityMetrics,
}

fn main() -> BlResult<()> {
    let (example, output) = arguments()?;
    let session = BlenderSession::initialize()?;
    let version = session.with_python(|access| {
        let value = access
            .raw_python()
            .import("bpy")?
            .getattr("app")?
            .getattr("version")?
            .extract::<(u32, u32, u32)>()?;
        Ok([value.0, value.1, value.2])
    })?;
    if version != [5, 3, 0] {
        return Err(BlError::DependencyError(format!(
            "native parity requires Blender 5.3.0; found {version:?}"
        )));
    }

    // Reset through the public project lifecycle before each authoring path. This keeps the
    // Python comparison independent of both the factory document and native recipe identities.
    let _project = BlendProject::empty(&session)?;
    let native = session.with_python(|access| {
        let recipe = (example.rust_scene)()
            .map_err(|error| BlError::ValueError(format!("{} Rust recipe: {error}", example.id)))?;
        let objects = recipe.instantiate(access)?;
        objects
            .iter()
            .map(|object| capture_object(object, access))
            .collect::<BlResult<Vec<_>>>()
            .map(|objects| SceneCapture { objects })
    });
    let _project = BlendProject::empty(&session)?;
    let mut native = native?;

    let python = session.with_python(|access| {
        let py = access.raw_python();
        let source = CString::new(example.python_source).map_err(|error| {
            BlError::ValueError(format!(
                "{} Python source contains NUL: {error}",
                example.id
            ))
        })?;
        let globals = PyDict::new(py);
        py.run(source.as_c_str(), Some(&globals), None)?;
        capture_new_scene_objects(py, access)
    });
    let _project = BlendProject::empty(&session)?;
    let mut python = python?;
    // Blender's bpy.data.objects iteration order is not a creation-order contract. Compare and
    // emit both captures in canonical name order so the proof reflects recipe contents, not ID
    // collection enumeration details.
    native
        .objects
        .sort_by(|left, right| left.name.cmp(&right.name));
    python
        .objects
        .sort_by(|left, right| left.name.cmp(&right.name));

    let parity = compare_scenes(example.id, &native, &python)?;
    let evidence = Evidence {
        schema: "blr-native-recipe-parity-v1",
        example_id: example.id,
        blender_version: version,
        position_tolerance: POSITION_TOLERANCE,
        transform_tolerance: TRANSFORM_TOLERANCE,
        color_tolerance: COLOR_TOLERANCE,
        native,
        python,
        parity,
    };
    let bytes = serde_json::to_vec_pretty(&evidence)
        .map_err(|error| BlError::ValueError(format!("encode parity evidence: {error}")))?;
    fs::write(&output, bytes)
        .map_err(|error| BlError::ValueError(format!("write {}: {error}", output.display())))?;
    println!(
        "BLR_NATIVE_RECIPE_PARITY_COMPLETE example={} objects={} vertices={} triangles={} max-position-delta={:.8e} max-transform-delta={:.8e} max-color-delta={:.8e} evidence={}",
        evidence.example_id,
        evidence.native.objects.len(),
        evidence.parity.vertices,
        evidence.parity.triangles,
        evidence.parity.max_position_delta,
        evidence.parity.max_transform_delta,
        evidence.parity.max_color_delta,
        output.display(),
    );
    Ok(())
}

fn arguments() -> BlResult<(Example, PathBuf)> {
    let mut args = env::args().skip(1);
    let mut example = None;
    let mut output = None;
    while let Some(argument) = args.next() {
        match argument.as_str() {
            "--example" => example = args.next(),
            "--output-file" => output = args.next().map(PathBuf::from),
            _ => {
                return Err(BlError::ValueError(format!(
                    "unknown argument {argument:?}; expected --example <id> --output-file <path>"
                )));
            }
        }
    }
    let example_id =
        example.ok_or_else(|| BlError::ValueError("missing required --example <id>".to_owned()))?;
    let example = Example::by_id(&example_id)
        .ok_or_else(|| BlError::ValueError(format!("unknown example {example_id:?}")))?;
    let output = output
        .ok_or_else(|| BlError::ValueError("missing required --output-file <path>".to_owned()))?;
    Ok((example, output))
}

fn capture_object(object: &Object, access: SessionAccess<'_, '_>) -> BlResult<MeshCapture> {
    capture_raw_object(object.bind(access.raw_python()), access)
}

fn capture_raw_object(
    raw: &Bound<'_, PyAny>,
    access: SessionAccess<'_, '_>,
) -> BlResult<MeshCapture> {
    use blr::types::objects::ObjectExt;

    let object = Object::from_py_any(raw.clone())?;
    let snapshot = object.mesh_snapshot(
        access,
        MeshSnapshotSource::Original,
        MeshCoordinateSpace::World,
        &MeshSnapshotOptions::default(),
    )?;
    Ok(MeshCapture {
        name: raw.getattr("name")?.extract()?,
        color: extract_f32_array::<4>(&raw.getattr("color")?)?,
        location: extract_f64_array::<3>(&raw.getattr("location")?)?,
        rotation: extract_f64_array::<3>(&raw.getattr("rotation_euler")?)?,
        scale: extract_f64_array::<3>(&raw.getattr("scale")?)?,
        positions: snapshot.positions,
        triangles: snapshot.triangles,
    })
}

fn extract_f32_array<const N: usize>(value: &Bound<'_, PyAny>) -> BlResult<[f32; N]> {
    let values = value
        .try_iter()?
        .map(|item| item?.extract::<f32>())
        .collect::<PyResult<Vec<_>>>()?;
    values.try_into().map_err(|values: Vec<f32>| {
        BlError::ValueError(format!(
            "expected {N} Blender values, received {}",
            values.len()
        ))
    })
}

fn extract_f64_array<const N: usize>(value: &Bound<'_, PyAny>) -> BlResult<[f64; N]> {
    let values = value
        .try_iter()?
        .map(|item| item?.extract::<f64>())
        .collect::<PyResult<Vec<_>>>()?;
    values.try_into().map_err(|values: Vec<f64>| {
        BlError::ValueError(format!(
            "expected {N} Blender values, received {}",
            values.len()
        ))
    })
}

fn capture_new_scene_objects(
    py: Python<'_>,
    access: SessionAccess<'_, '_>,
) -> BlResult<SceneCapture> {
    let objects = py.import("bpy")?.getattr("data")?.getattr("objects")?;
    let mut captured = Vec::new();
    for raw in objects.try_iter()? {
        let raw = raw?;
        let is_mesh = raw.getattr("type")?.extract::<String>()? == "MESH";
        if !is_mesh {
            return Err(BlError::ValueError(format!(
                "Python example created non-mesh object {:?}",
                raw.getattr("name")?.extract::<String>()?
            )));
        }
        captured.push(capture_raw_object(&raw, access)?);
    }
    Ok(SceneCapture { objects: captured })
}

fn compare_scenes(
    example: &str,
    native: &SceneCapture,
    python: &SceneCapture,
) -> BlResult<ParityMetrics> {
    if native.objects.len() != python.objects.len() || native.objects.is_empty() {
        return Err(BlError::ValueError(format!(
            "{example} native/Python object counts differ or are empty: {} vs {}",
            native.objects.len(),
            python.objects.len()
        )));
    }
    let mut metrics = ParityMetrics {
        max_position_delta: 0.0,
        max_transform_delta: 0.0,
        max_color_delta: 0.0,
        vertices: 0,
        triangles: 0,
    };
    for (index, (rust, python)) in native.objects.iter().zip(&python.objects).enumerate() {
        if rust.name != python.name {
            return Err(BlError::ValueError(format!(
                "{example} ordered object {index} name differs: {:?} vs {:?}",
                rust.name, python.name
            )));
        }
        for (field, left, right) in [
            (
                "location",
                rust.location.as_slice(),
                python.location.as_slice(),
            ),
            (
                "rotation",
                rust.rotation.as_slice(),
                python.rotation.as_slice(),
            ),
            ("scale", rust.scale.as_slice(), python.scale.as_slice()),
        ] {
            for (axis, (left, right)) in left.iter().zip(right).enumerate() {
                let delta = (*left - *right).abs();
                metrics.max_transform_delta = metrics.max_transform_delta.max(delta);
                if delta > TRANSFORM_TOLERANCE {
                    return Err(BlError::ValueError(format!(
                        "{example} object {index} {field}[{axis}] delta {delta} exceeds {TRANSFORM_TOLERANCE}"
                    )));
                }
            }
        }
        for (channel, (left, right)) in rust.color.iter().zip(python.color).enumerate() {
            let delta = f64::from((*left - right).abs());
            metrics.max_color_delta = metrics.max_color_delta.max(delta);
            if delta > COLOR_TOLERANCE {
                return Err(BlError::ValueError(format!(
                    "{example} object {index} color[{channel}] delta {delta} exceeds {COLOR_TOLERANCE}"
                )));
            }
        }
        let matched = match_positions(example, index, &rust.positions, &python.positions)?;
        metrics.max_position_delta = metrics.max_position_delta.max(matched.max_delta);
        let rust_triangles = canonical_triangles(&rust.triangles, &matched.mapping)?;
        let mut python_triangles = python
            .triangles
            .iter()
            .map(|triangle| canonical_wound_triangle(*triangle))
            .collect::<Vec<_>>();
        python_triangles.sort_unstable();
        if rust_triangles != python_triangles {
            return Err(BlError::ValueError(format!(
                "{example} object {index} canonical triangle connectivity differs"
            )));
        }
        metrics.vertices += rust.positions.len();
        metrics.triangles += rust.triangles.len();
    }
    Ok(metrics)
}

fn match_positions(
    example: &str,
    object_index: usize,
    reference: &[[f32; 3]],
    candidate: &[[f32; 3]],
) -> BlResult<PositionMatch> {
    if reference.len() != candidate.len() {
        return Err(BlError::ValueError(format!(
            "{example} object {object_index} vertex counts differ: {} vs {}",
            reference.len(),
            candidate.len()
        )));
    }
    let assignment =
        match_within_tolerance(reference, candidate, POSITION_TOLERANCE).map_err(|vertex_index| {
            BlError::ValueError(format!(
                "{example} object {object_index} vertex {vertex_index} has no unused Python position within {POSITION_TOLERANCE}"
            ))
        })?;
    let mut mapping = Vec::with_capacity(reference.len());
    let mut max_delta = 0.0f64;
    for (point, candidate_index) in reference.iter().zip(assignment) {
        mapping.push(u32::try_from(candidate_index).map_err(|_| {
            BlError::ValueError(format!(
                "{example} vertex index {candidate_index} does not fit the u32 mapping"
            ))
        })?);
        max_delta = max_delta.max(position_delta(point, &candidate[candidate_index]).max_delta);
    }
    Ok(PositionMatch { mapping, max_delta })
}

/// Per-axis absolute deltas and their maximum, computed exactly as the parity report states them.
fn position_delta(point: &[f32; 3], other: &[f32; 3]) -> PositionDelta {
    let axis_deltas = array::from_fn::<_, 3, _>(|axis| f64::from(point[axis] - other[axis]).abs());
    let max_delta = axis_deltas.iter().copied().fold(0.0, f64::max);
    PositionDelta {
        axis_deltas,
        max_delta,
    }
}

/// Finds a complete one-to-one assignment of `reference` vertices to `candidate` positions whose
/// every axis delta is within `tolerance`, or returns the first reference vertex that no complete
/// assignment can place.
///
/// Candidates within tolerance are ordered by maximum axis delta, then index. A first pass gives
/// each vertex, in order, its nearest unused candidate, which is the whole result whenever that
/// succeeds. Vertices the pass leaves unplaced are then inserted by augmenting paths, so
/// overlapping tolerance windows cannot reject a scene that has a complete matching. The result
/// depends only on the inputs. A position with a NaN axis delta is never within tolerance.
fn match_within_tolerance(
    reference: &[[f32; 3]],
    candidate: &[[f32; 3]],
    tolerance: f64,
) -> Result<Vec<usize>, usize> {
    // Sort finite-x candidates once; for a fixed reference x the rounded f32 difference is
    // monotone in the candidate x, so the x-axis tolerance window is one contiguous range.
    let mut by_x = (0..candidate.len())
        .filter(|index| candidate[*index][0].is_finite())
        .collect::<Vec<_>>();
    by_x.sort_unstable_by(|left, right| {
        candidate[*left][0]
            .total_cmp(&candidate[*right][0])
            .then(left.cmp(right))
    });
    let neighbours = reference
        .iter()
        .map(|point| {
            let x_delta = |index: &usize| f64::from(point[0] - candidate[*index][0]);
            let first = by_x.partition_point(|index| x_delta(index) > tolerance);
            let last = by_x.partition_point(|index| x_delta(index) >= -tolerance);
            let mut within = by_x[first..last.max(first)]
                .iter()
                .filter_map(|index| {
                    let delta = position_delta(point, &candidate[*index]);
                    delta
                        .axis_deltas
                        .iter()
                        .all(|delta| *delta <= tolerance)
                        .then_some((delta.max_delta, *index))
                })
                .collect::<Vec<_>>();
            within.sort_unstable_by(|left, right| {
                left.0.total_cmp(&right.0).then(left.1.cmp(&right.1))
            });
            within
                .into_iter()
                .map(|(_, index)| index)
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();

    let mut assigned = vec![None; reference.len()];
    let mut owner = vec![None; candidate.len()];
    for (vertex_index, options) in neighbours.iter().enumerate() {
        if let Some(candidate_index) = options
            .iter()
            .copied()
            .find(|index| owner[*index].is_none())
        {
            owner[candidate_index] = Some(vertex_index);
            assigned[vertex_index] = Some(candidate_index);
        }
    }
    let mut visited = vec![usize::MAX; candidate.len()];
    for vertex_index in 0..reference.len() {
        if assigned[vertex_index].is_none()
            && !augment(
                vertex_index,
                &neighbours,
                &mut assigned,
                &mut owner,
                &mut visited,
            )
        {
            return Err(vertex_index);
        }
    }
    Ok(assigned
        .into_iter()
        .map(|candidate_index| candidate_index.expect("every vertex was assigned or rejected"))
        .collect())
}

/// Searches depth-first, without recursion, for an alternating path from the unassigned `root`
/// to a free candidate and flips it, keeping every previously assigned vertex assigned.
fn augment(
    root: usize,
    neighbours: &[Vec<usize>],
    assigned: &mut [Option<usize>],
    owner: &mut [Option<usize>],
    visited: &mut [usize],
) -> bool {
    // `frames[k]` is a vertex on the path and its next option; `through[k]` is the candidate
    // `frames[k]` is trying, currently owned by `frames[k + 1]`.
    let mut frames = vec![(root, 0usize)];
    let mut through = Vec::new();
    while let Some((vertex_index, cursor)) = frames.last_mut() {
        let Some(&candidate_index) = neighbours[*vertex_index].get(*cursor) else {
            frames.pop();
            through.pop();
            continue;
        };
        *cursor += 1;
        if visited[candidate_index] == root {
            continue;
        }
        visited[candidate_index] = root;
        through.push(candidate_index);
        if let Some(previous) = owner[candidate_index] {
            frames.push((previous, 0));
            continue;
        }
        for ((vertex_index, _), candidate_index) in frames.iter().zip(&through) {
            owner[*candidate_index] = Some(*vertex_index);
            assigned[*vertex_index] = Some(*candidate_index);
        }
        return true;
    }
    false
}

fn canonical_triangles(triangles: &[[u32; 3]], mapping: &[u32]) -> BlResult<Vec<[u32; 3]>> {
    let mut canonical = Vec::with_capacity(triangles.len());
    for triangle in triangles {
        let mut mapped = [0; 3];
        for corner in 0..3 {
            let index = triangle[corner] as usize;
            mapped[corner] = *mapping.get(index).ok_or_else(|| {
                BlError::ValueError(format!("triangle index {index} is outside position array"))
            })?;
        }
        canonical.push(canonical_wound_triangle(mapped));
    }
    canonical.sort_unstable();
    Ok(canonical)
}

fn canonical_wound_triangle(vertices: [u32; 3]) -> [u32; 3] {
    let [a, b, c] = vertices;
    [(a, b, c), (b, c, a), (c, a, b)]
        .into_iter()
        .map(|(first, second, third)| [first, second, third])
        .min()
        .expect("three cyclic triangle rotations")
}

#[cfg(test)]
mod tests {
    use super::{POSITION_TOLERANCE, match_positions, position_delta};

    #[test]
    fn overlapping_windows_use_a_complete_matching_where_nearest_first_fails() {
        // Reference vertex 0 is nearest to candidate 0, the only candidate within tolerance of
        // reference vertex 1. Nearest-first claims it and strands vertex 1; the complete matching
        // places vertex 0 on candidate 1 instead.
        let reference = [[0.0, 0.0, 0.0], [1.4e-5, 0.0, 0.0]];
        let candidate = [[0.7e-5, 0.0, 0.0], [-0.8e-5, 0.0, 0.0]];
        let near = position_delta(&reference[0], &candidate[0]).max_delta;
        let far = position_delta(&reference[0], &candidate[1]).max_delta;
        assert!(
            near < far && far <= POSITION_TOLERANCE,
            "fixture nearest delta {near} must lose to alternate delta {far} within tolerance {POSITION_TOLERANCE}"
        );
        let stranded_delta = position_delta(&reference[1], &candidate[1]).max_delta;
        assert!(
            stranded_delta > POSITION_TOLERANCE,
            "fixture vertex 1 to candidate 1 delta {stranded_delta} must exceed tolerance {POSITION_TOLERANCE}"
        );

        let matched = match_positions("fixture", 3, &reference, &candidate)
            .expect("a complete matching within tolerance exists");
        assert_eq!(
            matched.mapping,
            [1, 0],
            "fixture object 3 must assign both vertices through the complete matching"
        );
        let expected = far.max(position_delta(&reference[1], &candidate[0]).max_delta);
        assert!(
            (matched.max_delta - expected).abs() < f64::EPSILON,
            "fixture object 3 maximum delta {} must equal expected {expected}",
            matched.max_delta
        );
    }

    #[test]
    fn augmenting_paths_reassign_a_chain_of_overlapping_windows() {
        // Vertex 2 can only take candidate 1, which forces vertex 1 onto candidate 0 and vertex 0
        // onto candidate 3; vertex 3 is far from the chain and keeps candidate 2.
        let reference = [
            [0.0, 0.0, 0.0],
            [0.9e-5, 0.0, 0.0],
            [1.8e-5, 0.0, 0.0],
            [5.0, 5.0, 5.0],
        ];
        let candidate = [
            [0.45e-5, 0.0, 0.0],
            [1.35e-5, 0.0, 0.0],
            [5.0, 5.0, 5.0],
            [-0.5e-5, 0.0, 0.0],
        ];
        let matched = match_positions("fixture", 0, &reference, &candidate)
            .expect("a complete matching within tolerance exists");
        assert_eq!(
            matched.mapping,
            [3, 0, 1, 2],
            "fixture object 0 must preserve the complete chain reassignment"
        );
    }

    #[test]
    fn unmatched_and_nan_positions_keep_the_existing_error() {
        let reference = [[0.0, 0.0, 0.0], [2.0e-6, 0.0, 0.0]];
        let candidate = [[1.0e-6, 0.0, 0.0], [1.0, 0.0, 0.0]];
        let error = match_positions("tower", 2, &reference, &candidate)
            .expect_err("only one candidate is within tolerance of both vertices");
        assert_eq!(
            error.to_string(),
            blr::BlError::ValueError(format!(
                "tower object 2 vertex 1 has no unused Python position within {POSITION_TOLERANCE}"
            ))
            .to_string()
        );

        let nan = [[0.0, f32::NAN, 0.0]];
        assert!(
            match_positions("tower", 0, &nan, &[[0.0, 0.0, 0.0]]).is_err(),
            "tower object 0 must reject a NaN reference position"
        );
        assert!(
            match_positions("tower", 0, &[[0.0, 0.0, 0.0]], &nan).is_err(),
            "tower object 0 must reject a NaN candidate position"
        );
    }
}
