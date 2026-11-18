//! `MeshSnapshot::polygon_indices` borrows loop slices in polygon order, exposes the standard
//! iterator bounds and rejects malformed polygon ranges before it returns an iterator.

use std::iter::FusedIterator;
use std::path::Path;

use blr::types::objects::mesh_geometry::MeshCoordinateSpace;
use blr::{BlError, MeshPolygonRange, MeshSnapshot};
use std::{fs, ptr};

fn snapshot(loop_vertices: Vec<u32>, polygon_loop_ranges: Vec<MeshPolygonRange>) -> MeshSnapshot {
    MeshSnapshot {
        positions: Vec::new(),
        edges: Vec::new(),
        triangles: Vec::new(),
        triangle_loops: Vec::new(),
        triangle_polygons: Vec::new(),
        loop_vertices,
        loop_edges: Vec::new(),
        polygon_loop_ranges,
        vertex_normals: None,
        corner_normals: None,
        attributes: Vec::new(),
        space: MeshCoordinateSpace::Local,
        mirrored: false,
    }
}

fn assert_standard_iterator<'a, I>(iter: &I)
where
    I: ExactSizeIterator<Item = &'a [u32]> + DoubleEndedIterator + FusedIterator,
{
    let _ = iter.len();
}

#[test]
fn polygon_indices_borrows_slices_in_order_and_exposes_standard_iterator_bounds() {
    let snapshot = snapshot(
        vec![4, 7, 9, 12],
        vec![
            MeshPolygonRange { start: 0, len: 2 },
            MeshPolygonRange { start: 2, len: 0 },
            MeshPolygonRange { start: 2, len: 2 },
        ],
    );

    let mut polygons = snapshot.polygon_indices().expect("valid loop ranges");
    assert_standard_iterator(&polygons);
    assert_eq!(polygons.len(), 3);

    let first = polygons.next().expect("first polygon");
    assert_eq!(first, [4, 7]);
    assert!(
        ptr::eq(first.as_ptr(), snapshot.loop_vertices[0..2].as_ptr()),
        "first polygon should borrow loop_vertices[0..2]"
    );
    assert_eq!(polygons.next_back(), Some(&snapshot.loop_vertices[2..4]));
    assert_eq!(polygons.next(), Some(&snapshot.loop_vertices[2..2]));
    assert_eq!(polygons.len(), 0);
    assert_eq!(polygons.next(), None);
    assert_eq!(polygons.next_back(), None);
}

#[test]
fn polygon_indices_rejects_malformed_ranges_before_returning_iterator() {
    for (case, (loop_vertices, ranges)) in [
        (vec![0, 1], vec![MeshPolygonRange { start: 1, len: 2 }]),
        (
            vec![0],
            vec![MeshPolygonRange {
                start: u32::MAX,
                len: 1,
            }],
        ),
        (
            vec![],
            vec![MeshPolygonRange {
                start: u32::MAX,
                len: u32::MAX,
            }],
        ),
        (
            vec![0],
            vec![
                MeshPolygonRange { start: 0, len: 1 },
                MeshPolygonRange { start: 1, len: 1 },
            ],
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let snapshot = snapshot(loop_vertices, ranges);
        let result = snapshot.polygon_indices();
        assert!(
            matches!(
                &result,
                Err(BlError::ValueError(message)) if message.contains("polygon") && message.contains("range")
            ),
            "malformed range case {case} should return a polygon range error: {:?}",
            result.as_ref().err()
        );
    }
}

/// Typed `Mesh` reads take the vertex collection from the generated `MeshMethods::vertices`
/// accessor. The only dynamic `vertices` lookup left in `mesh_geometry.rs` is the per-polygon index
/// read, which has no typed `Mesh` receiver.
#[test]
fn typed_mesh_vertex_reads_use_the_generated_accessor() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/types/objects/mesh_geometry.rs");
    let source = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
    let dynamic: Vec<&str> = source
        .lines()
        .map(str::trim)
        .filter(|line| line.contains(r#".getattr(intern!(py, "vertices"))"#))
        .collect();
    assert!(
        dynamic
            .iter()
            .all(|line| line.contains("polygon?.getattr(")),
        "a typed mesh read looks up `vertices` dynamically instead of using `MeshMethods::vertices`: {dynamic:?}"
    );
}
