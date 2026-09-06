//! Repository-native probe runner for the `BLR-PERF-*` program.
//!
//! Built by ordinary gates (so it cannot rot) but never executed by them: `cargo test`,
//! `cargo clippy`, the live Blender runners, and the package gate compile examples without running
//! them, and this binary additionally refuses to do anything unless it was compiled with
//! `--cfg blr_perf_probe` and told which revision it is measuring.
//!
//! ```text
//! RUSTFLAGS="--cfg blr_perf_probe" cargo run --release --example perf_probe -- perf07
//! ```
//!
//! Every sample is emitted as one JSON object per line on stdout. No sample is discarded and no
//! outlier is removed; the artifact records whether the worktree was dirty, because a dirty run is
//! diagnostic evidence only.

#[cfg(not(blr_perf_probe))]
fn main() {
    eprintln!(
        "perf_probe is inert: rebuild with RUSTFLAGS=\"--cfg blr_perf_probe\" to enable measurement"
    );
    std::process::exit(2);
}

#[cfg(blr_perf_probe)]
fn main() {
    if let Err(error) = probe::run() {
        eprintln!("perf_probe failed: {error}");
        std::process::exit(1);
    }
}

#[cfg(blr_perf_probe)]
mod probe {
    use blr::perf::{perf01, perf02, perf04, perf05, perf06, perf07, rss_hwm_kb};
    use blr::prelude::*;
    use blr::{BMesh, BlendProject, BlenderSession, Image, Mesh, Object};
    use pyo3::{intern, prelude::*, types::PyDict};
    use std::time::Instant;

    const PERF07_CELLS: &[(usize, usize)] = &[
        (64, 64),
        (256, 256),
        (1024, 1024),
        (4096, 4096),
        (16384, 16),
    ];
    const PERF07_ORDERINGS: &[&str] = &["all-missing", "tail-hit", "front-hit"];
    const PERF06_ENTRIES: &[usize] = &[0, 1, 32, 256, 2048, 16384];
    const PERF06_THREADS: &[usize] = &[1, 2, 4, 8];
    const PERF06_SCANS: &[usize] = &[1, 8, 64, 512, 4096];

    const WARMUPS: usize = 3;
    const REPETITIONS: usize = 11;

    struct Context {
        revision: String,
        dirty: String,
    }

    pub fn run() -> Result<(), String> {
        let row = std::env::args()
            .nth(1)
            .ok_or("usage: perf_probe <perf01|perf02|perf03|perf04|perf05|perf06|perf07>")?;
        let context = Context {
            revision: std::env::var("BLR_PERF_REVISION")
                .map_err(|_| "BLR_PERF_REVISION must name the measured revision")?,
            dirty: std::env::var("BLR_PERF_DIRTY").map_err(|_| {
                "BLR_PERF_DIRTY must be 0 or 1 so the artifact states its authority"
            })?,
        };
        match row.as_str() {
            "perf07" => perf07_matrix(&context),
            "perf06" => perf06_matrix(&context),
            "perf01" => perf01_matrix(&context)?,
            "perf02" => perf02_matrix(&context)?,
            "perf03" => perf03_matrix(&context)?,
            "perf04" => perf04_matrix(&context)?,
            "perf05" => perf05_matrix(&context)?,
            other => return Err(format!("unknown row {other}")),
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn emit(
        context: &Context,
        row: &str,
        variant: &str,
        cell: &str,
        repetition: usize,
        setup_ns: u128,
        op_ns: u128,
        checksum: usize,
    ) {
        let (rss, hwm) = rss_hwm_kb().map_or((None, None), |(r, h)| (Some(r), Some(h)));
        println!(
            "{{\"row\":\"{row}\",\"variant\":\"{variant}\",\"cell\":\"{cell}\",\"repetition\":{repetition},\"setup_ns\":{setup_ns},\"op_ns\":{op_ns},\"checksum\":{checksum},\"vm_rss_kb\":{},\"vm_hwm_kb\":{},\"revision\":\"{}\",\"dirty\":\"{}\"}}",
            rss.map_or("null".to_owned(), |value| value.to_string()),
            hwm.map_or("null".to_owned(), |value| value.to_string()),
            context.revision,
            context.dirty,
        );
    }

    /// Builds `(available, requested)` for one ordering. `all-missing` requests names the
    /// collection does not hold; `tail-hit` and `front-hit` place every requested name at the end
    /// or the start of the available list, separating a scan's worst case from its best.
    fn perf07_fixture(
        available_count: usize,
        requested_count: usize,
        ordering: &str,
    ) -> (Vec<String>, Vec<String>) {
        let available: Vec<String> = (0..available_count)
            .map(|index| format!("Object.{index:06}"))
            .collect();
        let span = available_count.max(1);
        let requested: Vec<String> = match ordering {
            "all-missing" => (0..requested_count)
                .map(|index| format!("Absent.{index:06}"))
                .collect(),
            "tail-hit" => (0..requested_count)
                .map(|index| {
                    let position = available_count.saturating_sub(1)
                        - (index % span).min(available_count.saturating_sub(1));
                    format!("Object.{position:06}")
                })
                .collect(),
            _ => (0..requested_count)
                .map(|index| format!("Object.{:06}", index % span))
                .collect(),
        };
        (available, requested)
    }

    fn perf07_matrix(context: &Context) {
        for &(available_count, requested_count) in PERF07_CELLS {
            for ordering in PERF07_ORDERINGS {
                let setup_start = Instant::now();
                let (available, requested) =
                    perf07_fixture(available_count, requested_count, ordering);
                let requested_refs: Vec<&str> = requested.iter().map(String::as_str).collect();
                let setup_ns = setup_start.elapsed().as_nanos();
                let cell = format!("{available_count}x{requested_count}/{ordering}");

                // Exact-equivalence check outside every timed region: a candidate that changes the
                // answer is not a candidate.
                let expected = perf07::baseline(&requested_refs, &available);
                assert_eq!(
                    expected,
                    perf07::prior_nested_scan(&requested_refs, &available),
                    "the retained prior implementation must still answer identically for {cell}"
                );

                for variant in ["production", "prior-nested-scan"] {
                    for _ in 0..WARMUPS {
                        let out = if variant == "production" {
                            perf07::baseline(&requested_refs, &available)
                        } else {
                            perf07::prior_nested_scan(&requested_refs, &available)
                        };
                        std::hint::black_box(out);
                    }
                    for repetition in 0..REPETITIONS {
                        let start = Instant::now();
                        let out = if variant == "production" {
                            perf07::baseline(&requested_refs, &available)
                        } else {
                            perf07::prior_nested_scan(&requested_refs, &available)
                        };
                        let op_ns = start.elapsed().as_nanos();
                        let checksum = std::hint::black_box(&out).len();
                        emit(
                            context,
                            "BLR-PERF-07",
                            variant,
                            &cell,
                            repetition,
                            setup_ns,
                            op_ns,
                            checksum,
                        );
                    }
                }
            }
        }
    }

    /// `BLR-PERF-01` fixtures from the plan: vertex counts up to 1,048,576, read as positions.
    const PERF01_VERTICES: &[usize] = &[1_024, 16_384, 262_144, 1_048_576];

    fn perf01_matrix(context: &Context) -> Result<(), String> {
        Python::initialize();
        Python::attach(|py| -> Result<(), String> {
            let session = BlenderSession::from_attached(py).map_err(|error| error.to_string())?;
            let _project = BlendProject::empty(&session).map_err(|error| error.to_string())?;
            let access = session.access(py).map_err(|error| error.to_string())?;

            for &count in PERF01_VERTICES {
                let setup_start = Instant::now();
                let mesh: Mesh = py
                    .import(intern!(py, "bpy"))
                    .and_then(|bpy| bpy.getattr(intern!(py, "data")))
                    .and_then(|data| data.getattr(intern!(py, "meshes")))
                    .and_then(|meshes| {
                        meshes.call_method1(intern!(py, "new"), (format!("Perf01_{count}"),))
                    })
                    .and_then(|mesh| mesh.extract())
                    .map_err(|error| error.to_string())?;
                let vertices: Vec<[f64; 3]> = (0..count)
                    .map(|index| {
                        let value = index as f64;
                        [value, value * 0.5, value * 0.25]
                    })
                    .collect();
                mesh.from_data(
                    access,
                    &format!("Perf01_{count}"),
                    vertices,
                    Vec::new(),
                    Vec::new(),
                )
                .map_err(|error| error.to_string())?;
                let setup_ns = setup_start.elapsed().as_nanos();
                let cell = format!("vertices={count}");

                let expected =
                    perf01::production_positions(&mesh, access).map_err(|e| e.to_string())?;
                let actual = perf01::prior_list_buffer_positions(&mesh, access)
                    .map_err(|e| e.to_string())?;
                if expected != actual || expected.len() != count {
                    return Err(format!(
                        "byte-buffer positions disagree with production for {cell}"
                    ));
                }

                for variant in ["production", "prior-list-buffer"] {
                    for _ in 0..WARMUPS {
                        let out = if variant == "production" {
                            perf01::production_positions(&mesh, access)
                        } else {
                            perf01::prior_list_buffer_positions(&mesh, access)
                        }
                        .map_err(|error| error.to_string())?;
                        std::hint::black_box(out);
                    }
                    for repetition in 0..REPETITIONS {
                        let start = Instant::now();
                        let out = if variant == "production" {
                            perf01::production_positions(&mesh, access)
                        } else {
                            perf01::prior_list_buffer_positions(&mesh, access)
                        }
                        .map_err(|error| error.to_string())?;
                        let op_ns = start.elapsed().as_nanos();
                        let checksum = std::hint::black_box(&out).len();
                        emit(
                            context,
                            "BLR-PERF-01",
                            variant,
                            &cell,
                            repetition,
                            setup_ns,
                            op_ns,
                            checksum,
                        );
                    }
                }
            }
            perf01_write_matrix(context, access)
        })
    }

    /// `BLR-PERF-01` write fixtures: square RGBA float images, values = width * height * 4.
    const PERF01_IMAGES: &[u32] = &[256, 512, 1024, 2048];

    fn perf01_write_matrix(
        context: &Context,
        access: blr::SessionAccess<'_, '_>,
    ) -> Result<(), String> {
        for &size in PERF01_IMAGES {
            let setup_start = Instant::now();
            let image = Image::new(access, &format!("Perf01W_{size}"), size, size)
                .map_err(|error| error.to_string())?;
            let count = (size as usize) * (size as usize) * 4;
            let pixels: Vec<f32> = (0..count)
                .map(|index| (index % 251) as f32 / 251.0)
                .collect();
            let setup_ns = setup_start.elapsed().as_nanos();
            let cell = format!("{size}x{size}xRGBA");

            // Both writes must land the same buffer. Reading back through the production reader
            // keeps the check independent of the write shape being measured.
            perf01::production_write_pixels(&image, access, &pixels)
                .map_err(|error| error.to_string())?;
            let after_production = image.read_pixels(access).map_err(|e| e.to_string())?;
            perf01::prior_list_write_pixels(&image, access, &pixels)
                .map_err(|error| error.to_string())?;
            let after_array = image.read_pixels(access).map_err(|e| e.to_string())?;
            if after_production != after_array || after_array.len() != count {
                return Err(format!(
                    "the retained prior write must land the same buffer for {cell}"
                ));
            }

            for variant in ["production", "prior-list-argument"] {
                for _ in 0..WARMUPS {
                    if variant == "production" {
                        perf01::production_write_pixels(&image, access, &pixels)
                    } else {
                        perf01::prior_list_write_pixels(&image, access, &pixels)
                    }
                    .map_err(|error| error.to_string())?;
                }
                for repetition in 0..REPETITIONS {
                    let start = Instant::now();
                    if variant == "production" {
                        perf01::production_write_pixels(&image, access, &pixels)
                    } else {
                        perf01::prior_list_write_pixels(&image, access, &pixels)
                    }
                    .map_err(|error| error.to_string())?;
                    let op_ns = start.elapsed().as_nanos();
                    emit(
                        context,
                        "BLR-PERF-01-write",
                        variant,
                        &cell,
                        repetition,
                        setup_ns,
                        op_ns,
                        count,
                    );
                }
            }
        }
        Ok(())
    }

    /// `BLR-PERF-02` fixtures from the plan: disjoint polygon fans, 32 corners each, so every
    /// polygon owns its own vertices and no shared topology can hide an index error.
    const PERF02_CELLS: &[(usize, usize)] =
        &[(256, 32), (1024, 32), (4096, 32), (8192, 32), (16384, 32)];

    fn perf02_matrix(context: &Context) -> Result<(), String> {
        Python::initialize();
        Python::attach(|py| -> Result<(), String> {
            let session = BlenderSession::from_attached(py).map_err(|error| error.to_string())?;
            let _project = BlendProject::empty(&session).map_err(|error| error.to_string())?;
            let access = session.access(py).map_err(|error| error.to_string())?;

            for &(polygons, corners) in PERF02_CELLS {
                let setup_start = Instant::now();
                let mesh: Mesh = py
                    .import(intern!(py, "bpy"))
                    .and_then(|bpy| bpy.getattr(intern!(py, "data")))
                    .and_then(|data| data.getattr(intern!(py, "meshes")))
                    .and_then(|meshes| {
                        meshes.call_method1(intern!(py, "new"), (format!("Perf02_{polygons}"),))
                    })
                    .and_then(|mesh| mesh.extract())
                    .map_err(|error| error.to_string())?;

                let vertices: Vec<[f64; 3]> = (0..polygons * corners)
                    .map(|index| {
                        let polygon = (index / corners) as f64;
                        let corner = (index % corners) as f64;
                        [polygon, corner, 0.0]
                    })
                    .collect();
                let faces: Vec<Vec<usize>> = (0..polygons)
                    .map(|polygon| {
                        (0..corners)
                            .map(|corner| polygon * corners + corner)
                            .collect()
                    })
                    .collect();
                mesh.from_data(
                    access,
                    &format!("Perf02_{polygons}"),
                    vertices,
                    Vec::new(),
                    faces,
                )
                .map_err(|error| error.to_string())?;
                let setup_ns = setup_start.elapsed().as_nanos();
                let cell = format!("{polygons}x{corners}");

                // Exact-equivalence checks outside every timed region: face order, winding,
                // per-face length, indices, and the total loop count must all match.
                let expected =
                    perf02::production_polygon_indices(&mesh, access).map_err(|e| e.to_string())?;
                let actual =
                    perf02::bulk_polygon_indices(&mesh, access).map_err(|e| e.to_string())?;
                if expected != actual {
                    return Err(format!(
                        "bulk readback disagrees with production for {cell}"
                    ));
                }
                if expected.len() != polygons
                    || expected.iter().any(|face| face.len() != corners)
                    || expected.iter().map(Vec::len).sum::<usize>() != polygons * corners
                {
                    return Err(format!(
                        "fixture {cell} did not produce the requested topology"
                    ));
                }

                for variant in ["production", "bulk-list-buffer", "bulk-byte-buffer"] {
                    for _ in 0..WARMUPS {
                        let out = match variant {
                            "production" => perf02::production_polygon_indices(&mesh, access),
                            "bulk-list-buffer" => perf02::bulk_polygon_indices(&mesh, access),
                            _ => perf02::bulk_polygon_indices_bytes(&mesh, access),
                        }
                        .map_err(|error| error.to_string())?;
                        std::hint::black_box(out);
                    }
                    for repetition in 0..REPETITIONS {
                        let start = Instant::now();
                        let out = match variant {
                            "production" => perf02::production_polygon_indices(&mesh, access),
                            "bulk-list-buffer" => perf02::bulk_polygon_indices(&mesh, access),
                            _ => perf02::bulk_polygon_indices_bytes(&mesh, access),
                        }
                        .map_err(|error| error.to_string())?;
                        let op_ns = start.elapsed().as_nanos();
                        let checksum = std::hint::black_box(&out).len();
                        emit(
                            context,
                            "BLR-PERF-02",
                            variant,
                            &cell,
                            repetition,
                            setup_ns,
                            op_ns,
                            checksum,
                        );
                    }
                }
            }
            Ok(())
        })
    }

    /// `BLR-PERF-03` fixtures from the plan: `n x n` grids, snapshot and subset over each kind,
    /// with retained aggregates to expose the lifetime cost of cloned handles.
    const PERF03_GRIDS: &[usize] = &[64, 256, 512];
    const PERF03_RETAINED: &[usize] = &[0, 1, 4, 8];

    fn perf03_matrix(context: &Context) -> Result<(), String> {
        Python::initialize();
        Python::attach(|py| -> Result<(), String> {
            let session = BlenderSession::from_attached(py).map_err(|error| error.to_string())?;
            let _project = BlendProject::empty(&session).map_err(|error| error.to_string())?;
            let access = session.access(py).map_err(|error| error.to_string())?;

            for &n in PERF03_GRIDS {
                let setup_start = Instant::now();
                let mesh: Mesh = py
                    .import(intern!(py, "bpy"))
                    .and_then(|bpy| bpy.getattr(intern!(py, "data")))
                    .and_then(|data| data.getattr(intern!(py, "meshes")))
                    .and_then(|meshes| {
                        meshes.call_method1(intern!(py, "new"), (format!("Perf03_{n}"),))
                    })
                    .and_then(|mesh| mesh.extract())
                    .map_err(|error| error.to_string())?;
                let vertices: Vec<[f64; 3]> = (0..n * n)
                    .map(|index| [(index / n) as f64, (index % n) as f64, 0.0])
                    .collect();
                let faces: Vec<Vec<usize>> = (0..n - 1)
                    .flat_map(|row| {
                        (0..n - 1).map(move |column| {
                            let base = row * n + column;
                            vec![base, base + 1, base + n + 1, base + n]
                        })
                    })
                    .collect();
                mesh.from_data(access, &format!("Perf03_{n}"), vertices, Vec::new(), faces)
                    .map_err(|error| error.to_string())?;
                let mut bmesh =
                    BMesh::from_mesh(access, &mesh).map_err(|error| error.to_string())?;
                let setup_ns = setup_start.elapsed().as_nanos();

                // The plan's grid formulas: n^2 vertices, 2n(n-1) edges, (n-1)^2 faces.
                let expected = (n * n, 2 * n * (n - 1), (n - 1) * (n - 1));
                let counts = bmesh
                    .all_verts(access)
                    .and_then(|verts| {
                        let edges = bmesh.all_edges(access)?;
                        let faces = bmesh.all_faces(access)?;
                        Ok((verts.counts().0, edges.counts().1, faces.counts().2))
                    })
                    .map_err(|error| error.to_string())?;
                if counts != expected {
                    return Err(format!(
                        "grid {n} produced {counts:?}, expected {expected:?}"
                    ));
                }

                for kind in ["verts", "edges", "faces"] {
                    for repetition in 0..REPETITIONS {
                        let start = Instant::now();
                        let snapshot = match kind {
                            "verts" => bmesh.all_verts(access),
                            "edges" => bmesh.all_edges(access),
                            _ => bmesh.all_faces(access),
                        }
                        .map_err(|error| error.to_string())?;
                        let op_ns = start.elapsed().as_nanos();
                        let (v, e, f) = snapshot.counts();
                        emit(
                            context,
                            "BLR-PERF-03",
                            &format!("snapshot-{kind}"),
                            &format!("grid={n}"),
                            repetition,
                            setup_ns,
                            op_ns,
                            v + e + f,
                        );
                    }
                }

                // Subset cloning: every handle is refcount-cloned into the new set.
                let full = bmesh.all_verts(access).map_err(|error| error.to_string())?;
                for repetition in 0..REPETITIONS {
                    let start = Instant::now();
                    let subset = full.verts(access);
                    let op_ns = start.elapsed().as_nanos();
                    emit(
                        context,
                        "BLR-PERF-03",
                        "subset-verts",
                        &format!("grid={n}"),
                        repetition,
                        setup_ns,
                        op_ns,
                        subset.counts().0,
                    );
                }

                // Retention: hold K aggregates and record the peak the lifetime costs.
                for &retained in PERF03_RETAINED {
                    let before = rss_hwm_kb().map_or(0, |(rss, _)| rss);
                    let held: Vec<_> = (0..retained).map(|_| full.verts(access)).collect();
                    let (peak_rss, peak_hwm) = rss_hwm_kb().unwrap_or((0, 0));
                    let elements: usize = held.iter().map(|set| set.counts().0).sum();
                    drop(held);
                    let after = rss_hwm_kb().map_or(0, |(rss, _)| rss);
                    println!(
                        "{{\"row\":\"BLR-PERF-03\",\"variant\":\"retention\",\"cell\":\"grid={n},K={retained}\",\"repetition\":0,\"setup_ns\":{setup_ns},\"op_ns\":0,\"checksum\":{elements},\"vm_rss_kb\":{peak_rss},\"vm_hwm_kb\":{peak_hwm},\"rss_before_kb\":{before},\"rss_after_kb\":{after},\"revision\":\"{}\",\"dirty\":\"{}\"}}",
                        context.revision, context.dirty,
                    );
                }

                drop(full);
                bmesh.close(access).map_err(|error| error.to_string())?;
            }
            Ok(())
        })
    }

    /// `BLR-PERF-04` fixtures: view-layer object counts, every object selected, which is the
    /// worst case for a restoration that resolves each saved token against the layer.
    const PERF04_LAYERS: &[usize] = &[16, 64, 256, 1024];

    fn perf04_matrix(context: &Context) -> Result<(), String> {
        Python::initialize();
        Python::attach(|py| -> Result<(), String> {
            let session = BlenderSession::from_attached(py).map_err(|error| error.to_string())?;
            let _project = BlendProject::empty(&session).map_err(|error| error.to_string())?;
            let access = session.access(py).map_err(|error| error.to_string())?;

            let scene_collection = py
                .import(intern!(py, "bpy"))
                .and_then(|bpy| bpy.getattr(intern!(py, "context")))
                .and_then(|ctx| ctx.getattr(intern!(py, "scene")))
                .and_then(|scene| scene.getattr(intern!(py, "collection")))
                .map_err(|error| error.to_string())?;
            let objects = scene_collection
                .getattr(intern!(py, "objects"))
                .map_err(|error| error.to_string())?;

            let mut created = 0usize;
            for &layer in PERF04_LAYERS {
                let setup_start = Instant::now();
                while created < layer {
                    let object = py
                        .import(intern!(py, "bpy"))
                        .and_then(|bpy| bpy.getattr(intern!(py, "data")))
                        .and_then(|data| data.getattr(intern!(py, "objects")))
                        .and_then(|objects| {
                            objects.call_method1(
                                intern!(py, "new"),
                                (format!("Perf04_{created}"), py.None()),
                            )
                        })
                        .map_err(|error| error.to_string())?;
                    objects
                        .call_method1(intern!(py, "link"), (&object,))
                        .map_err(|error| error.to_string())?;
                    object
                        .call_method1(intern!(py, "select_set"), (true,))
                        .map_err(|error| error.to_string())?;
                    created += 1;
                }
                let receiver: Object = objects
                    .call_method1(intern!(py, "__getitem__"), (0_usize,))
                    .and_then(|first| first.extract())
                    .map_err(|error| error.to_string())?;
                let setup_ns = setup_start.elapsed().as_nanos();
                let cell = format!("layer={layer},selected={layer}");

                for _ in 0..WARMUPS {
                    perf04::isolate_and_restore(&receiver, access)
                        .map_err(|error| error.to_string())?;
                }
                for repetition in 0..REPETITIONS {
                    let start = Instant::now();
                    let restored = perf04::isolate_and_restore(&receiver, access)
                        .map_err(|error| error.to_string())?;
                    let op_ns = start.elapsed().as_nanos();
                    if restored != layer {
                        return Err(format!(
                            "expected {layer} restored selections, got {restored}"
                        ));
                    }
                    emit(
                        context,
                        "BLR-PERF-04",
                        "isolate+restore",
                        &cell,
                        repetition,
                        setup_ns,
                        op_ns,
                        restored,
                    );
                }
            }
            Ok(())
        })
    }

    fn perf05_matrix(context: &Context) -> Result<(), String> {
        Python::initialize();
        Python::attach(|py| -> Result<(), String> {
            let session = BlenderSession::from_attached(py).map_err(|error| error.to_string())?;
            let _project = BlendProject::empty(&session).map_err(|error| error.to_string())?;
            let _access = session.access(py).map_err(|error| error.to_string())?;

            // `object.select_all` returns PASS_THROUGH — a nonterminal status the strict outcome
            // policy correctly rejects — when the scene holds nothing to act on. One linked object
            // makes it a real FINISHED operator while keeping the body trivial.
            let object = py
                .import(intern!(py, "bpy"))
                .and_then(|bpy| bpy.getattr(intern!(py, "data")))
                .and_then(|data| data.getattr(intern!(py, "objects")))
                .and_then(|objects| {
                    objects.call_method1(intern!(py, "new"), ("Perf05_Receiver", py.None()))
                })
                .map_err(|error| error.to_string())?;
            py.import(intern!(py, "bpy"))
                .and_then(|bpy| bpy.getattr(intern!(py, "context")))
                .and_then(|ctx| ctx.getattr(intern!(py, "scene")))
                .and_then(|scene| scene.getattr(intern!(py, "collection")))
                .and_then(|collection| collection.getattr(intern!(py, "objects")))
                .and_then(|objects| objects.call_method1(intern!(py, "link"), (&object,)))
                .map_err(|error| error.to_string())?;

            // `TOGGLE` always changes the selection, so every call is a genuine FINISHED operator;
            // `DESELECT` reports CANCELLED once nothing is selected, which the strict outcome
            // policy rejects — correctly, and that is why this fixture uses TOGGLE.
            let kwargs = PyDict::new(py);
            kwargs
                .set_item(intern!(py, "action"), "TOGGLE")
                .map_err(|error| error.to_string())?;

            for variant in ["resolve-only", "full-call"] {
                for _ in 0..WARMUPS {
                    if variant == "resolve-only" {
                        perf05::resolve_only(py, "object", "select_all")
                            .map(|value| std::hint::black_box(value).is_none())
                            .map_err(|error| error.to_string())?;
                    } else {
                        perf05::full_call(py, "object", "select_all", &kwargs)
                            .map(|outcome| std::hint::black_box(outcome).is_finished())
                            .map_err(|error| error.to_string())?;
                    }
                }
                for repetition in 0..REPETITIONS {
                    let start = Instant::now();
                    let checksum = if variant == "resolve-only" {
                        perf05::resolve_only(py, "object", "select_all")
                            .map(|value| usize::from(std::hint::black_box(value).is_none()))
                            .map_err(|error| error.to_string())?
                    } else {
                        perf05::full_call(py, "object", "select_all", &kwargs)
                            .map(|outcome| usize::from(std::hint::black_box(outcome).is_finished()))
                            .map_err(|error| error.to_string())?
                    };
                    let op_ns = start.elapsed().as_nanos();
                    emit(
                        context,
                        "BLR-PERF-05",
                        variant,
                        "object.select_all",
                        repetition,
                        0,
                        op_ns,
                        checksum,
                    );
                }
            }
            Ok(())
        })
    }

    fn perf06_matrix(context: &Context) {
        for &entries in PERF06_ENTRIES {
            perf06::clear();
            let setup_start = Instant::now();
            let mut live = Vec::new();
            for index in 0..entries {
                live.push(perf06::acquire_held(1, 7, index as u64, index));
            }
            let setup_ns = setup_start.elapsed().as_nanos();
            let cell = format!("entries={entries}");

            for repetition in 0..REPETITIONS {
                let start = Instant::now();
                let generation = perf06::acquire_transient(1, 7, 0, 0);
                let op_ns = start.elapsed().as_nanos();
                emit(
                    context,
                    "BLR-PERF-06",
                    "map-hit",
                    &cell,
                    repetition,
                    setup_ns,
                    op_ns,
                    generation as usize,
                );
            }
            for repetition in 0..REPETITIONS {
                let key = 1_000_000 + repetition as u64;
                let start = Instant::now();
                let generation = perf06::acquire_transient(1, 7, key, 0);
                let op_ns = start.elapsed().as_nanos();
                emit(
                    context,
                    "BLR-PERF-06",
                    "map-miss-sweep",
                    &cell,
                    repetition,
                    setup_ns,
                    op_ns,
                    generation as usize,
                );
            }
            drop(live);
            let map_len = perf06::map_len();
            emit(
                context,
                "BLR-PERF-06",
                "map-len-after-drop",
                &cell,
                0,
                setup_ns,
                0,
                map_len,
            );
        }

        for &scan in PERF06_SCANS {
            perf06::clear();
            let setup_start = Instant::now();
            let mut live = Vec::new();
            for index in 0..scan {
                live.push(perf06::acquire_held(1, 7, index as u64, 0));
            }
            let setup_ns = setup_start.elapsed().as_nanos();
            for (position, pointer) in [("first", 0u64), ("last", scan.saturating_sub(1) as u64)] {
                for repetition in 0..REPETITIONS {
                    let start = Instant::now();
                    let result = perf06::invalidate_node(1, 7, pointer);
                    let op_ns = start.elapsed().as_nanos();
                    assert!(
                        result.is_ok(),
                        "invalidation must not fail during measurement"
                    );
                    emit(
                        context,
                        "BLR-PERF-06",
                        &format!("invalidate-{position}"),
                        &format!("scan={scan}"),
                        repetition,
                        setup_ns,
                        op_ns,
                        scan,
                    );
                }
            }
            drop(live);
        }

        // Mutex-only contention. This phase makes no Python or Blender call, which is the only
        // reason it may use Rust threads at all.
        for &threads in PERF06_THREADS {
            perf06::clear();
            let held = perf06::acquire_held(1, 7, 0, 0);
            for repetition in 0..REPETITIONS {
                let start = Instant::now();
                std::thread::scope(|scope| {
                    for thread in 0..threads {
                        scope.spawn(move || {
                            for iteration in 0..1_000u64 {
                                let pointer = if thread == 0 {
                                    0
                                } else {
                                    thread as u64 * 1_000_000 + iteration
                                };
                                std::hint::black_box(perf06::acquire_transient(1, 7, pointer, 0));
                            }
                        });
                    }
                });
                let op_ns = start.elapsed().as_nanos();
                emit(
                    context,
                    "BLR-PERF-06",
                    "mutex-contention",
                    &format!("threads={threads}"),
                    repetition,
                    0,
                    op_ns,
                    threads,
                );
            }
            drop(held);
        }
        perf06::clear();
    }
}
