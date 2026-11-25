//! Repository-native probe runner for the `BLR-PERF-*` program.
//!
//! Ordinary gates compile only the inert entry point and never execute measurements. The
//! opt-in implementation needs a separate manual compile check with `--cfg blr_perf_probe`;
//! `cargo test` and `cargo clippy` without that flag do not type-check it. This binary refuses
//! to measure anything unless it was compiled with
//! `--cfg blr_perf_probe` and told which revision it is measuring.
//!
//! ```text
//! RUSTFLAGS="--cfg blr_perf_probe" cargo run --release --example perf_probe -- perf07
//! ```
//!
//! Every sample is emitted as one JSON object per line on stdout. No sample is discarded and no
//! outlier is removed; the artifact records whether the worktree was dirty, because a dirty run is
//! diagnostic evidence only.
use std::process;

#[cfg(not(blr_perf_probe))]
fn main() {
    eprintln!(
        "perf_probe is inert: rebuild with RUSTFLAGS=\"--cfg blr_perf_probe\" to enable measurement"
    );
    process::exit(2);
}

#[cfg(blr_perf_probe)]
fn main() {
    match probe::run() {
        Ok(()) => {}
        Err(probe::RunError::Usage(error)) => {
            eprintln!("perf_probe usage: {error}");
            process::exit(2);
        }
        Err(probe::RunError::Failure(error)) => {
            eprintln!("perf_probe failed: {error}");
            process::exit(1);
        }
    }
}

#[cfg(blr_perf_probe)]
mod probe {
    use blr::bpy::perf_probe as perf05_probe;
    use blr::domain::{OperatorArguments, OperatorId, OperatorOutcome, OperatorRequest};
    use blr::perf::perf06::ProbeHandle;
    use blr::perf::{self, perf01, perf02, perf04, perf06, perf07};
    use blr::prelude::{
        Attribute_domain, BMesh, BlError, BlResult, BlendProject, BlenderOperatorExecutor,
        BlenderSession, BmGeom, Image, ImageExt, MeshAttributeExt, MeshExt, MeshGeometryExt,
        Object, OperatorExecutor, PyObjectBase, PyTypeMarker, SessionAccess,
    };
    use blr::pyo3::intern;
    use blr::pyo3::prelude::{Bound, Py, PyAny, PyErr, PyResult, Python};
    use blr::pyo3::types::{
        PyAnyMethods, PyDict, PyDictMethods, PyList, PyModule, PySet, PySetMethods,
    };
    use blr::{ElementCounts, Mesh, bpy};
    use pyo3::exceptions::PyValueError;
    use std::ffi::CString;
    use std::path::Path;
    use std::time::Instant;
    use std::{env, hint, process, thread};

    const USAGE: &str = "usage: perf_probe --list-cells [perf01|perf02|perf03|perf04|perf05] | --cell <id> | perf06 | perf07";

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct NativeCell {
        row: &'static str,
        workload: &'static str,
        variant: &'static str,
        dimensions: &'static str,
    }

    impl NativeCell {
        fn id(self) -> String {
            format!(
                "{}/{}/{}/{}",
                self.row, self.workload, self.variant, self.dimensions
            )
        }
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Command {
        List(Option<&'static str>),
        Cell(NativeCell),
        Row(&'static str),
    }

    #[derive(Debug)]
    pub enum RunError {
        Usage(String),
        Failure(String),
    }

    const PERF01_POSITION_VARIANTS: &[&str] = &["production", "prior-list-buffer"];
    const PERF01_POSITION_DIMENSIONS: &[&str] = &[
        "vertices=1024",
        "vertices=16384",
        "vertices=262144",
        "vertices=1048576",
    ];
    const PERF01_NORMAL_VARIANTS: &[&str] = &["production", "prior-list-buffer"];
    const PERF01_NORMAL_DIMENSIONS: &[&str] = PERF01_POSITION_DIMENSIONS;
    const PERF01_SCALAR_ATTRIBUTE_VARIANTS: &[&str] = &["production", "prior-list-buffer"];
    const PERF01_SCALAR_ATTRIBUTE_DIMENSIONS: &[&str] = PERF01_POSITION_DIMENSIONS;
    const PERF01_VECTOR_ATTRIBUTE_VARIANTS: &[&str] = &["production", "prior-list-buffer"];
    const PERF01_VECTOR_ATTRIBUTE_DIMENSIONS: &[&str] = PERF01_POSITION_DIMENSIONS;
    const PERF01_IMAGE_READ_VARIANTS: &[&str] = &["production", "prior-list-argument"];
    const PERF01_IMAGE_READ_DIMENSIONS: &[&str] =
        &["size=256", "size=512", "size=1024", "size=2048"];
    const PERF01_IMAGE_VARIANTS: &[&str] = &["production", "prior-list-argument"];
    const PERF01_IMAGE_DIMENSIONS: &[&str] = &["size=256", "size=512", "size=1024", "size=2048"];
    const PERF02_VARIANTS: &[&str] = &["production", "bulk-list-buffer", "bulk-byte-buffer"];
    const PERF02_DIMENSIONS: &[&str] = &[
        "polygons=256,corners=32",
        "polygons=1024,corners=32",
        "polygons=4096,corners=32",
        "polygons=8192,corners=32",
        "polygons=16384,corners=32",
    ];
    const PERF03_GRID_DIMENSIONS: &[&str] = &["grid=64", "grid=256", "grid=512"];
    const PERF03_RETAINED_DIMENSIONS: &[&str] = &[
        "grid=64,K=0",
        "grid=64,K=1",
        "grid=64,K=4",
        "grid=64,K=8",
        "grid=256,K=0",
        "grid=256,K=1",
        "grid=256,K=4",
        "grid=256,K=8",
        "grid=512,K=0",
        "grid=512,K=1",
        "grid=512,K=4",
        "grid=512,K=8",
    ];
    const PERF04_VARIANTS: &[&str] = &[
        "member-receiver-selected-active-receiver",
        "member-receiver-selected-active-other",
        "member-receiver-selected-active-none",
        "member-receiver-unselected-active-receiver",
        "member-receiver-unselected-active-other",
        "member-receiver-unselected-active-none",
        "nonmember-receiver-absent-active-member",
        "nonmember-receiver-absent-active-none",
    ];
    const PERF04_OBJECT_COUNTS: &[usize] = &[1, 4, 16, 64, 256, 1024];
    const PERF04_SELECTED_LEVELS: &[usize] = &[0, 1, 4, 16, 64, 256, 512];
    const PERF04_DIMENSIONS: &[&str] = &[
        "objects=1,selected=0",
        "objects=1,selected=1",
        "objects=4,selected=0",
        "objects=4,selected=1",
        "objects=4,selected=4",
        "objects=16,selected=0",
        "objects=16,selected=1",
        "objects=16,selected=4",
        "objects=16,selected=16",
        "objects=64,selected=0",
        "objects=64,selected=1",
        "objects=64,selected=4",
        "objects=64,selected=16",
        "objects=64,selected=64",
        "objects=256,selected=0",
        "objects=256,selected=1",
        "objects=256,selected=4",
        "objects=256,selected=16",
        "objects=256,selected=64",
        "objects=256,selected=256",
        "objects=1024,selected=0",
        "objects=1024,selected=1",
        "objects=1024,selected=4",
        "objects=1024,selected=16",
        "objects=1024,selected=64",
        "objects=1024,selected=256",
        "objects=1024,selected=512",
    ];
    const PERF05_DIMENSIONS: &[&str] = &["operator=object.select_all"];
    const PERF05_OPERATOR_VARIANTS: &[&str] = &[
        "operator-resolve-cold",
        "operator-resolve-warm",
        "operator-kwargs-cold",
        "operator-kwargs-warm",
        "operator-call-cold",
        "operator-call-warm",
        "operator-outcome-cold",
        "operator-outcome-warm",
        "operator-full-executor-cold",
        "operator-full-executor-warm",
    ];
    const PERF05_FAKE_OPERATOR_VARIANTS: &[&str] = &[
        "fake-operator-resolve-cold",
        "fake-operator-resolve-warm",
        "fake-operator-kwargs-cold",
        "fake-operator-kwargs-warm",
        "fake-operator-call-cold",
        "fake-operator-call-warm",
        "fake-operator-outcome-cold",
        "fake-operator-outcome-warm",
        "fake-operator-full-executor-cold",
        "fake-operator-full-executor-warm",
    ];

    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    enum Perf04Receiver {
        Selected,
        Unselected,
        Absent,
    }

    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    enum Perf04Active {
        Receiver,
        Other,
        None,
    }

    #[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
    enum Perf04Membership {
        Member,
        NonMember,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Perf04Scenario {
        receiver: Perf04Receiver,
        active: Perf04Active,
        membership: Perf04Membership,
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct Perf04FixturePlan {
        selected_indices: Vec<usize>,
        receiver_index: Option<usize>,
        active_index: Option<usize>,
        membership: Perf04Membership,
    }

    #[derive(Clone, Debug, Eq, PartialEq)]
    struct Perf04ContextState {
        selected: Vec<i64>,
        active: Option<i64>,
        members: Vec<i64>,
    }

    struct Perf04Fixture<'py> {
        receiver: Object,
        view_layer: Bound<'py, PyAny>,
        data_objects: Bound<'py, PyAny>,
        member_objects: Vec<Object>,
        member_uids: Vec<i64>,
        receiver_uid: i64,
        membership: Perf04Membership,
        expected: Perf04ContextState,
    }

    fn perf04_variant(name: &str) -> Option<Perf04Scenario> {
        match name {
            "member-receiver-selected-active-receiver" => Some(Perf04Scenario {
                receiver: Perf04Receiver::Selected,
                active: Perf04Active::Receiver,
                membership: Perf04Membership::Member,
            }),
            "member-receiver-selected-active-other" => Some(Perf04Scenario {
                receiver: Perf04Receiver::Selected,
                active: Perf04Active::Other,
                membership: Perf04Membership::Member,
            }),
            "member-receiver-selected-active-none" => Some(Perf04Scenario {
                receiver: Perf04Receiver::Selected,
                active: Perf04Active::None,
                membership: Perf04Membership::Member,
            }),
            "member-receiver-unselected-active-receiver" => Some(Perf04Scenario {
                receiver: Perf04Receiver::Unselected,
                active: Perf04Active::Receiver,
                membership: Perf04Membership::Member,
            }),
            "member-receiver-unselected-active-other" => Some(Perf04Scenario {
                receiver: Perf04Receiver::Unselected,
                active: Perf04Active::Other,
                membership: Perf04Membership::Member,
            }),
            "member-receiver-unselected-active-none" => Some(Perf04Scenario {
                receiver: Perf04Receiver::Unselected,
                active: Perf04Active::None,
                membership: Perf04Membership::Member,
            }),
            "nonmember-receiver-absent-active-member" => Some(Perf04Scenario {
                receiver: Perf04Receiver::Absent,
                active: Perf04Active::Other,
                membership: Perf04Membership::NonMember,
            }),
            "nonmember-receiver-absent-active-none" => Some(Perf04Scenario {
                receiver: Perf04Receiver::Absent,
                active: Perf04Active::None,
                membership: Perf04Membership::NonMember,
            }),
            _ => None,
        }
    }

    fn perf04_dimension_values(dimensions: &str) -> Option<(usize, usize)> {
        let (objects, selected) = dimensions.split_once(',')?;
        let objects = objects.strip_prefix("objects=")?.parse().ok()?;
        let selected = selected.strip_prefix("selected=")?.parse().ok()?;
        Some((objects, selected))
    }

    fn perf04_variant_supported(
        object_count: usize,
        selected_count: usize,
        scenario: Perf04Scenario,
    ) -> bool {
        if selected_count > object_count {
            return false;
        }
        match (scenario.receiver, scenario.active, scenario.membership) {
            (
                Perf04Receiver::Selected,
                Perf04Active::Receiver | Perf04Active::None,
                Perf04Membership::Member,
            ) => selected_count > 0,
            (Perf04Receiver::Selected, Perf04Active::Other, Perf04Membership::Member) => {
                selected_count > 0 && object_count > 1
            }
            (
                Perf04Receiver::Unselected,
                Perf04Active::Receiver | Perf04Active::None,
                Perf04Membership::Member,
            ) => selected_count < object_count,
            (Perf04Receiver::Unselected, Perf04Active::Other, Perf04Membership::Member) => {
                selected_count < object_count && object_count > 1
            }
            (
                Perf04Receiver::Absent,
                Perf04Active::Other | Perf04Active::None,
                Perf04Membership::NonMember,
            ) => true,
            _ => false,
        }
    }

    fn perf04_fixture_plan(
        object_count: usize,
        selected_count: usize,
        scenario: Perf04Scenario,
    ) -> Result<Perf04FixturePlan, String> {
        if !perf04_variant_supported(object_count, selected_count, scenario) {
            return Err(format!(
                "unsupported PERF-04 fixture: objects={object_count}, selected={selected_count}, scenario={scenario:?}"
            ));
        }

        let selected_indices = (0..selected_count).collect::<Vec<_>>();
        let receiver_index = match scenario.receiver {
            Perf04Receiver::Selected => Some(0),
            Perf04Receiver::Unselected => Some(selected_count),
            Perf04Receiver::Absent => None,
        };
        let active_index = match scenario.active {
            Perf04Active::Receiver => receiver_index,
            Perf04Active::Other => {
                if receiver_index == Some(0) {
                    Some(1)
                } else {
                    Some(0)
                }
            }
            Perf04Active::None => None,
        };
        Ok(Perf04FixturePlan {
            selected_indices,
            receiver_index,
            active_index,
            membership: scenario.membership,
        })
    }

    fn add_perf04_cells(cells: &mut Vec<NativeCell>) {
        for &dimensions in PERF04_DIMENSIONS {
            let Some((object_count, selected_count)) = perf04_dimension_values(dimensions) else {
                continue;
            };
            if !PERF04_OBJECT_COUNTS.contains(&object_count)
                || !PERF04_SELECTED_LEVELS.contains(&selected_count)
            {
                continue;
            }
            for &variant in PERF04_VARIANTS {
                let Some(scenario) = perf04_variant(variant) else {
                    continue;
                };
                if perf04_variant_supported(object_count, selected_count, scenario) {
                    cells.push(NativeCell {
                        row: "perf04",
                        workload: "selection",
                        variant,
                        dimensions,
                    });
                }
            }
        }
    }

    fn add_native_cells(
        cells: &mut Vec<NativeCell>,
        row: &'static str,
        workload: &'static str,
        variants: &[&'static str],
        dimensions: &[&'static str],
    ) {
        for &dimension in dimensions {
            for &variant in variants {
                cells.push(NativeCell {
                    row,
                    workload,
                    variant,
                    dimensions: dimension,
                });
            }
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one measurement matrix reads clearest as a single sequence"
    )]
    fn native_catalog() -> Vec<NativeCell> {
        let mut cells = Vec::with_capacity(300);
        add_native_cells(
            &mut cells,
            "perf01",
            "positions",
            PERF01_POSITION_VARIANTS,
            PERF01_POSITION_DIMENSIONS,
        );
        add_native_cells(
            &mut cells,
            "perf01",
            "normals",
            PERF01_NORMAL_VARIANTS,
            PERF01_NORMAL_DIMENSIONS,
        );
        add_native_cells(
            &mut cells,
            "perf01",
            "scalar-attributes",
            PERF01_SCALAR_ATTRIBUTE_VARIANTS,
            PERF01_SCALAR_ATTRIBUTE_DIMENSIONS,
        );
        add_native_cells(
            &mut cells,
            "perf01",
            "vector-attributes",
            PERF01_VECTOR_ATTRIBUTE_VARIANTS,
            PERF01_VECTOR_ATTRIBUTE_DIMENSIONS,
        );
        add_native_cells(
            &mut cells,
            "perf01",
            "image-read",
            PERF01_IMAGE_READ_VARIANTS,
            PERF01_IMAGE_READ_DIMENSIONS,
        );
        add_native_cells(
            &mut cells,
            "perf01",
            "image-write",
            PERF01_IMAGE_VARIANTS,
            PERF01_IMAGE_DIMENSIONS,
        );
        add_native_cells(
            &mut cells,
            "perf02",
            "polygon-indices",
            PERF02_VARIANTS,
            PERF02_DIMENSIONS,
        );
        for kind in ["verts", "edges", "faces"] {
            let snapshot_variant = match kind {
                "verts" => "snapshot-verts",
                "edges" => "snapshot-edges",
                _ => "snapshot-faces",
            };
            let subset_variant = match kind {
                "verts" => "subset-verts",
                "edges" => "subset-edges",
                _ => "subset-faces",
            };
            add_native_cells(
                &mut cells,
                "perf03",
                "bmesh",
                &[snapshot_variant],
                PERF03_GRID_DIMENSIONS,
            );
            add_native_cells(
                &mut cells,
                "perf03",
                "bmesh",
                &[subset_variant],
                PERF03_GRID_DIMENSIONS,
            );
            let retention_variant = match kind {
                "verts" => "retention-verts",
                "edges" => "retention-edges",
                _ => "retention-faces",
            };
            add_native_cells(
                &mut cells,
                "perf03",
                "bmesh",
                &[retention_variant],
                PERF03_RETAINED_DIMENSIONS,
            );
        }
        add_perf04_cells(&mut cells);
        add_native_cells(
            &mut cells,
            "perf05",
            "operator",
            PERF05_OPERATOR_VARIANTS,
            PERF05_DIMENSIONS,
        );
        add_native_cells(
            &mut cells,
            "perf05",
            "fake-operator",
            PERF05_FAKE_OPERATOR_VARIANTS,
            PERF05_DIMENSIONS,
        );
        cells
    }

    fn catalog_row(row: &str) -> Option<&'static str> {
        match row {
            "perf01" => Some("perf01"),
            "perf02" => Some("perf02"),
            "perf03" => Some("perf03"),
            "perf04" => Some("perf04"),
            "perf05" => Some("perf05"),
            _ => None,
        }
    }

    fn find_native_cell(id: &str) -> Option<NativeCell> {
        native_catalog().into_iter().find(|cell| cell.id() == id)
    }

    fn listed_cell_ids(row: Option<&str>) -> Vec<String> {
        native_catalog()
            .into_iter()
            .filter(|cell| row.is_none_or(|wanted| cell.row == wanted))
            .map(NativeCell::id)
            .collect()
    }

    fn parse_args(args: &[String]) -> Result<Command, String> {
        match args {
            [flag] if flag == "--list-cells" => Ok(Command::List(None)),
            [flag, row] if flag == "--list-cells" => catalog_row(row)
                .map(|row| Command::List(Some(row)))
                .ok_or_else(|| format!("unknown catalog row {row}; {USAGE}")),
            [flag, id] if flag == "--cell" => find_native_cell(id)
                .map(Command::Cell)
                .ok_or_else(|| format!("unknown native cell {id}; {USAGE}")),
            [row] if row == "perf06" => Ok(Command::Row("perf06")),
            [row] if row == "perf07" => Ok(Command::Row("perf07")),
            [row] if catalog_row(row).is_some() => Err(format!(
                "row-only invocation {row} is not a native cell; use --cell <id>"
            )),
            _ => Err(USAGE.to_owned()),
        }
    }

    fn selected_fixture(
        selection: Option<NativeCell>,
        row: &str,
        workload: &str,
        dimensions: &str,
    ) -> bool {
        selection.is_none_or(|cell| {
            cell.row == row && cell.workload == workload && cell.dimensions == dimensions
        })
    }

    fn selected_variant(selection: Option<NativeCell>, workload: &str, variant: &str) -> bool {
        selection.is_none_or(|cell| cell.workload == workload && cell.variant == variant)
    }

    fn selected_perf03_grid(selection: Option<NativeCell>, grid: usize) -> bool {
        let dimensions = format!("grid={grid}");
        selection.is_none_or(|cell| {
            cell.row == "perf03"
                && cell.workload == "bmesh"
                && cell.dimensions.split(',').next() == Some(dimensions.as_str())
        })
    }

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
    const PERF06_CONTENTION_ACQUISITIONS_PER_THREAD: usize = 1_000;

    fn perf06_contention_checksum(
        threads: usize,
        successful_acquisitions: usize,
    ) -> Result<usize, String> {
        let expected_acquisitions = threads
            .checked_mul(PERF06_CONTENTION_ACQUISITIONS_PER_THREAD)
            .ok_or_else(|| "PERF-06 expected acquisition count overflowed".to_owned())?;
        if successful_acquisitions != expected_acquisitions {
            return Err(format!(
                "PERF-06 contention completed {successful_acquisitions} acquisitions; expected {expected_acquisitions}"
            ));
        }
        Ok(threads)
    }
    const PERF06_SCANS: &[usize] = &[1, 8, 64, 512, 4096];

    const WARMUPS: usize = 3;
    const REPETITIONS: usize = 11;
    const PERF06_RUNTIME_MARKER: &str = "BLR-PERF-06-RUNTIME-ORACLE-PASSED";

    struct Context {
        revision: String,
        dirty: String,
    }

    pub fn run() -> Result<(), RunError> {
        let args: Vec<String> = env::args().skip(1).collect();
        if args == ["--check-perf06-runtime"] {
            Python::initialize();
            let result = Python::attach(perf06::raw_stale_before_python_runtime_oracle);
            return result
                .map(|()| println!("{PERF06_RUNTIME_MARKER}"))
                .map_err(|error| RunError::Failure(error.to_string()));
        }
        let command = parse_args(&args).map_err(RunError::Usage)?;
        if let Command::List(row) = command {
            for id in listed_cell_ids(row) {
                println!("{id}");
            }
            return Ok(());
        }

        let context = Context {
            revision: env::var("BLR_PERF_REVISION").map_err(|_| {
                RunError::Failure("BLR_PERF_REVISION must name the measured revision".to_owned())
            })?,
            dirty: env::var("BLR_PERF_DIRTY").map_err(|_| {
                RunError::Failure(
                    "BLR_PERF_DIRTY must be 0 or 1 so the artifact states its authority".to_owned(),
                )
            })?,
        };

        match command {
            Command::Row("perf07") => perf07_matrix(&context).map_err(RunError::Failure)?,
            Command::Row("perf06") => perf06_matrix(&context).map_err(RunError::Failure)?,
            Command::Cell(cell) => run_native_cell(&context, cell).map_err(RunError::Failure)?,
            Command::List(_) => unreachable!("cell listing returned before execution"),
            Command::Row(other) => {
                return Err(RunError::Usage(format!("unknown row {other}; {USAGE}")));
            }
        }
        Ok(())
    }

    fn run_native_cell(context: &Context, cell: NativeCell) -> Result<(), String> {
        match cell.row {
            "perf01" => perf01_matrix(context, Some(cell)),
            "perf02" => perf02_matrix(context, Some(cell)),
            "perf03" => perf03_matrix(context, Some(cell)),
            "perf04" => perf04_matrix(context, Some(cell)),
            "perf05" => perf05_matrix(context, Some(cell)),
            row => Err(format!("unknown native row {row}")),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "measurement helpers take each recorded dimension explicitly"
    )]
    fn emit(
        context: &Context,
        row: &str,
        variant: &str,
        cell: &str,
        repetition: usize,
        setup_ns: u128,
        operation_ns: u128,
        checksum: usize,
    ) {
        let usage = perf::memory_usage();
        let (rss, hwm) = (usage.map(|u| u.rss_kib), usage.map(|u| u.hwm_kib));
        println!(
            "{{\"row\":\"{row}\",\"variant\":\"{variant}\",\"cell\":\"{cell}\",\"repetition\":{repetition},\"setup_ns\":{setup_ns},\"op_ns\":{operation_ns},\"checksum\":{checksum},\"vm_rss_kb\":{},\"vm_hwm_kb\":{},\"revision\":\"{}\",\"dirty\":\"{}\"}}",
            rss.map_or("null".to_owned(), |value| value.to_string()),
            hwm.map_or("null".to_owned(), |value| value.to_string()),
            context.revision,
            context.dirty,
        );
    }

    fn optional_json_u64(value: Option<u64>) -> String {
        value.map_or_else(|| "null".to_owned(), |value| value.to_string())
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "measurement helpers take each recorded dimension explicitly"
    )]
    fn emit_perf01_observation(
        context: &Context,
        workload: &str,
        variant: &str,
        cell: &str,
        result_capacity_scope: &str,
        result_capacity_bytes: usize,
        retained_result_count: usize,
        rss_before_kb: Option<u64>,
        rss_held_kb: Option<u64>,
        rss_after_release_kb: Option<u64>,
        rss_after_cleanup_kb: Option<u64>,
        datablocks_before: usize,
        datablocks_after: usize,
    ) {
        println!(
            "{{\"row\":\"BLR-PERF-01-observation\",\"workload\":\"{workload}\",\"variant\":\"{variant}\",\"cell\":\"{cell}\",\"result_capacity_scope\":\"{result_capacity_scope}\",\"result_capacity_bytes\":{result_capacity_bytes},\"retained_result_count\":{retained_result_count},\"rss_before_kb\":{},\"rss_held_kb\":{},\"rss_after_release_kb\":{},\"rss_after_cleanup_kb\":{},\"datablocks_before\":{datablocks_before},\"datablocks_after\":{datablocks_after},\"revision\":\"{}\",\"dirty\":\"{}\"}}",
            optional_json_u64(rss_before_kb),
            optional_json_u64(rss_held_kb),
            optional_json_u64(rss_after_release_kb),
            optional_json_u64(rss_after_cleanup_kb),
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

    /// Independent oracle for the production library-name contract. It preserves requested order
    /// and every missing occurrence, including duplicates; availability is exact string equality.
    fn perf07_expected_missing<'a>(requested: &[&'a str], available: &[String]) -> Vec<&'a str> {
        requested
            .iter()
            .copied()
            .filter(|requested_name| {
                !available
                    .iter()
                    .any(|available_name| available_name == requested_name)
            })
            .collect()
    }

    /// Exact PERF-07 equivalence check. Length-only checks cannot detect a wrong value or order.
    fn perf07_assert_matches(
        expected: &[&str],
        actual: &[&str],
        cell: &str,
        variant: &str,
    ) -> Result<(), String> {
        if expected != actual {
            return Err(format!(
                "{variant} changed ordered missing-name values for {cell}: expected {expected:?}, got {actual:?}"
            ));
        }
        Ok(())
    }

    /// Fixed FNV-1a over length-delimited UTF-8 values. The delimiters make both content and
    /// ordering part of the sample checksum without adding a hashing dependency or random seed.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the checksum deliberately folds the 64-bit hash to the platform word"
    )]
    fn perf07_content_checksum(values: &[&str]) -> usize {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        for value in values {
            for byte in (value.len() as u64).to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            for byte in value.as_bytes() {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            hash ^= 0xff;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
        hash as usize
    }

    /// Checks the real library validation boundary without including error construction in
    /// the requested-name search timing. The expected missing names come from the fixture oracle.
    fn perf07_assert_validation(
        requested: &[&str],
        available: &[String],
        expected_missing: &[&str],
    ) -> Result<(), String> {
        let result = perf07::validate_names(
            "objects",
            requested,
            available,
            Path::new("perf07-fixture.blend"),
        );
        match result {
            Ok(()) if expected_missing.is_empty() => Ok(()),
            Err(BlError::ValueError(message)) if !expected_missing.is_empty() => {
                let expected = format!(
                    "objects {expected_missing:?} not found in \"perf07-fixture.blend\" (available: {available:?})"
                );
                if message == expected {
                    Ok(())
                } else {
                    Err(format!(
                        "PERF-07 production diagnostic changed: {message:?}"
                    ))
                }
            }
            result => Err(format!(
                "PERF-07 production validation differed from the fixture oracle: {result:?}"
            )),
        }
    }

    fn perf07_matrix(context: &Context) -> Result<(), String> {
        for &(available_count, requested_count) in PERF07_CELLS {
            for ordering in PERF07_ORDERINGS {
                let setup_start = Instant::now();
                let (available, requested) =
                    perf07_fixture(available_count, requested_count, ordering);
                let requested_refs: Vec<&str> = requested.iter().map(String::as_str).collect();
                let setup_ns = setup_start.elapsed().as_nanos();
                let cell = format!("{available_count}x{requested_count}/{ordering}");

                // Exact-equivalence checks use an independent ordered-value oracle outside every
                // timed region. The production missing-name error boundary is also checked
                // untimed; operation timings cover only the Vec-returning search seam.
                let expected = perf07_expected_missing(&requested_refs, &available);
                perf07_assert_validation(&requested_refs, &available, &expected)?;
                let expected_checksum = perf07_content_checksum(&expected);
                let production = perf07::baseline(&requested_refs, &available);
                perf07_assert_matches(&expected, &production, &cell, "production")?;
                let prior = perf07::prior_nested_scan(&requested_refs, &available);
                perf07_assert_matches(&expected, &prior, &cell, "prior-nested-scan")?;

                for variant in ["production", "prior-nested-scan"] {
                    for _ in 0..WARMUPS {
                        let out = if variant == "production" {
                            perf07::baseline(&requested_refs, &available)
                        } else {
                            perf07::prior_nested_scan(&requested_refs, &available)
                        };
                        perf07_assert_matches(&expected, &out, &cell, variant)?;
                        hint::black_box(out);
                    }
                    for repetition in 0..REPETITIONS {
                        let start = Instant::now();
                        let out = if variant == "production" {
                            perf07::baseline(&requested_refs, &available)
                        } else {
                            perf07::prior_nested_scan(&requested_refs, &available)
                        };
                        let operation_ns = start.elapsed().as_nanos();
                        perf07_assert_matches(&expected, &out, &cell, variant)?;
                        let checksum = hint::black_box(&out);
                        let checksum = perf07_content_checksum(checksum);
                        debug_assert_eq!(
                            checksum, expected_checksum,
                            "candidate matches baseline checksum"
                        );
                        emit(
                            context,
                            "BLR-PERF-07",
                            variant,
                            &cell,
                            repetition,
                            setup_ns,
                            operation_ns,
                            checksum,
                        );
                    }
                }
            }
        }
        Ok(())
    }

    /// `BLR-PERF-01` fixtures from the plan: vertex counts up to 1,048,576, mesh positions and
    /// normals, scalar/vector point attributes, and square RGBA float images through 2,048².
    const PERF01_OPERATION_ROW: &str = "BLR-PERF-01";
    const PERF01_MESH_CAPACITY_SCOPE: &str = "validation-flattened-rust-output";
    const PERF01_IMAGE_CAPACITY_SCOPE: &str = "rust-readback-output";
    const PERF01_VERTICES: &[usize] = &[1_024, 16_384, 262_144, 1_048_576];
    const PERF01_IMAGES: &[u32] = &[256, 512, 1_024, 2_048];

    fn perf01_operation_variant(workload: &str, variant: &str) -> String {
        format!("{workload}-{variant}")
    }

    #[cfg(test)]
    fn perf01_operation_identity(workload: &str, variant: &str, dimensions: &str) -> String {
        format!(
            "{PERF01_OPERATION_ROW}/{}/{dimensions}",
            perf01_operation_variant(workload, variant)
        )
    }

    /// The probe compares the current native-array read/write path with the prior Python-list
    /// argument shape. The fixture is disjoint unit quads with alternating winding, so every
    /// vertex has a specified +Z or -Z normal. Expected values are independent of both
    /// implementations; exact equality is checked before warmups and after every operation.
    #[expect(
        clippy::cast_precision_loss,
        reason = "fixture indices stay far below 2^24, so the float conversion is exact"
    )]
    fn perf01_fixture_position(index: usize) -> [f32; 3] {
        let quad = index / 4;
        let corner = index % 4;
        let x = quad as f32 * 2.0;
        match corner {
            0 => [x, 0.0, 0.0],
            1 => [x + 1.0, 0.0, 0.0],
            2 => [x + 1.0, 1.0, 0.0],
            3 => [x, 1.0, 0.0],
            _ => unreachable!("corner is reduced modulo four"),
        }
    }

    fn perf01_expected_normal(index: usize) -> [f32; 3] {
        if (index / 4).is_multiple_of(2) {
            [0.0, 0.0, 1.0]
        } else {
            [0.0, 0.0, -1.0]
        }
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "fixture indices stay far below 2^24, so the float conversion is exact"
    )]
    fn perf01_expected_mesh(workload: &str, count: usize) -> Vec<f32> {
        match workload {
            "positions" => (0..count).flat_map(perf01_fixture_position).collect(),
            "normals" => (0..count).flat_map(perf01_expected_normal).collect(),
            "scalar-attributes" => (0..count)
                .map(|index| (index % 251) as f32 / 251.0)
                .collect(),
            "vector-attributes" => (0..count)
                .flat_map(|index| {
                    let value = (index % 251) as f32 / 251.0;
                    [value, value * 0.5, value * 0.25]
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    #[expect(
        clippy::cast_precision_loss,
        reason = "fixture indices stay far below 2^24, so the float conversion is exact"
    )]
    fn perf01_expected_image(count: usize) -> Vec<f32> {
        (0..count)
            .map(|index| (index % 251) as f32 / 251.0)
            .collect()
    }

    /// Retaining both candidate outputs makes Rust result-buffer ownership observable. Distinct
    /// live pointers prove that a candidate did not alias or overwrite the other result; capacity
    /// and the final empty vector prove that result buffers are released before the Blender data
    /// block is removed. This does not claim native allocator totals.
    fn perf01_retain_exact(
        retained: &mut Vec<Vec<f32>>,
        expected: &[f32],
        actual: Vec<f32>,
        variant: &str,
        cell: &str,
    ) -> Result<(), String> {
        if actual.len() != expected.len() || actual != expected {
            return Err(format!(
                "{variant} changed exact PERF-01 values for {cell}: expected {} value(s), got {}",
                expected.len(),
                actual.len()
            ));
        }
        if actual.capacity() < actual.len() {
            return Err(format!(
                "{variant} returned a buffer with insufficient capacity for {cell}"
            ));
        }
        if !actual.is_empty()
            && retained
                .iter()
                .any(|previous| previous.as_ptr() == actual.as_ptr())
        {
            return Err(format!(
                "{variant} reused a live output allocation for {cell}"
            ));
        }
        retained.push(actual);
        Ok(())
    }

    fn perf01_retained_bytes(retained: &[Vec<f32>]) -> usize {
        retained.iter().fold(0, |total, values| {
            total.saturating_add(values.capacity().saturating_mul(size_of::<f32>()))
        })
    }

    struct Perf01RetentionObservation {
        result_capacity_bytes: usize,
        retained_result_count: usize,
        rss_before_kb: Option<u64>,
        rss_held_kb: Option<u64>,
        rss_after_release_kb: Option<u64>,
    }

    fn perf01_release_retained(
        retained: &mut Vec<Vec<f32>>,
        expected_len: usize,
        cell: &str,
    ) -> Result<(), String> {
        let expected_bytes = retained
            .len()
            .checked_mul(expected_len)
            .and_then(|values| values.checked_mul(size_of::<f32>()))
            .ok_or_else(|| format!("allocation evidence overflows usize for {cell}"))?;
        let allocated_bytes = perf01_retained_bytes(retained);
        if allocated_bytes < expected_bytes {
            return Err(format!(
                "retained PERF-01 result buffers under-allocate for {cell}: {allocated_bytes} < {expected_bytes} bytes"
            ));
        }
        hint::black_box(allocated_bytes);
        retained.clear();
        if !retained.is_empty() {
            return Err(format!(
                "PERF-01 output retention survived cleanup for {cell}"
            ));
        }
        Ok(())
    }

    fn perf01_list_read(
        collection: &Bound<'_, PyAny>,
        py: Python<'_>,
        attr: Option<&str>,
        len: usize,
    ) -> Result<Vec<f32>, String> {
        let values = PyList::new(py, vec![0.0_f32; len]).map_err(|error| error.to_string())?;
        let result: PyResult<()> = (|| {
            match attr {
                Some(name) => {
                    collection.call_method1(intern!(py, "foreach_get"), (name, &values))?
                }
                None => collection.call_method1(intern!(py, "foreach_get"), (&values,))?,
            };
            Ok(())
        })();
        result.map_err(|error| error.to_string())?;
        let values: Vec<f32> = values.extract().map_err(|error: PyErr| error.to_string())?;
        Ok(values)
    }

    fn perf01_attribute_data<'py>(
        mesh: &Mesh,
        py: Python<'py>,
        name: &str,
    ) -> Result<Bound<'py, PyAny>, String> {
        let result: PyResult<Bound<'py, PyAny>> = (|| {
            let attributes = mesh.bind(py).getattr(intern!(py, "attributes"))?;
            let attribute = attributes.call_method1(intern!(py, "get"), (name,))?;
            if attribute.is_none() {
                return Err(PyValueError::new_err(format!(
                    "missing PERF-01 attribute {name}"
                )));
            }
            attribute.getattr(intern!(py, "data"))
        })();
        result.map_err(|error| error.to_string())
    }

    enum Perf01MeshOutput {
        Vec3(Vec<[f32; 3]>),
        F32(Vec<f32>),
    }

    fn perf01_flatten_mesh_output(output: Perf01MeshOutput) -> Vec<f32> {
        match output {
            Perf01MeshOutput::Vec3(values) => values.into_iter().flatten().collect(),
            Perf01MeshOutput::F32(values) => values,
        }
    }

    fn perf01_mesh_output(
        mesh: &Mesh,
        py: Python<'_>,
        access: SessionAccess<'_, '_>,
        workload: &str,
        variant: &str,
        count: usize,
    ) -> Result<Perf01MeshOutput, String> {
        match (workload, variant) {
            ("positions", "production") => perf01::production_positions(mesh, access)
                .map(Perf01MeshOutput::Vec3)
                .map_err(|error| error.to_string()),
            ("positions", "prior-list-buffer") => perf01::prior_list_buffer_positions(mesh, access)
                .map(Perf01MeshOutput::Vec3)
                .map_err(|error| error.to_string()),
            ("normals", "production") => mesh
                .normals(access)
                .map(Perf01MeshOutput::Vec3)
                .map_err(|error| error.to_string()),
            ("normals", "prior-list-buffer") => {
                let vertices = mesh
                    .bind(py)
                    .getattr(intern!(py, "vertices"))
                    .map_err(|error| error.to_string())?;
                perf01_list_read(&vertices, py, Some("normal"), count * 3)
                    .map(Perf01MeshOutput::F32)
            }
            ("scalar-attributes", variant) => {
                let name = format!("Perf01Scalar_{count}");
                let data = perf01_attribute_data(mesh, py, &name)?;
                if variant == "production" {
                    perf01::production_f32_read(&data, access, Some("value"), count)
                        .map(Perf01MeshOutput::F32)
                        .map_err(|error| error.to_string())
                } else {
                    perf01_list_read(&data, py, Some("value"), count).map(Perf01MeshOutput::F32)
                }
            }
            ("vector-attributes", variant) => {
                let name = format!("Perf01Vector_{count}");
                let data = perf01_attribute_data(mesh, py, &name)?;
                if variant == "production" {
                    perf01::production_f32_read(&data, access, Some("vector"), count * 3)
                        .map(Perf01MeshOutput::F32)
                        .map_err(|error| error.to_string())
                } else {
                    perf01_list_read(&data, py, Some("vector"), count * 3)
                        .map(Perf01MeshOutput::F32)
                }
            }
            _ => Err(format!(
                "unknown PERF-01 mesh workload/variant {workload}/{variant}"
            )),
        }
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "consumes the handle so it cannot be used after the data-block is removed"
    )]
    fn perf01_remove_mesh(
        py: Python<'_>,
        mesh: Mesh,
        before: usize,
        name: &str,
    ) -> Result<(), String> {
        let result: PyResult<()> = (|| {
            let meshes = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "meshes"))?;
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "do_unlink"), true)?;
            meshes.call_method(intern!(py, "remove"), (mesh.bind(py),), Some(&kwargs))?;
            let after = meshes.len()?;
            if after != before {
                return Err(PyValueError::new_err(format!(
                    "PERF-01 mesh cleanup changed bpy.data.meshes from {before} to {after}"
                )));
            }
            if !meshes.call_method1(intern!(py, "get"), (name,))?.is_none() {
                return Err(PyValueError::new_err(format!(
                    "PERF-01 mesh cleanup retained {name}"
                )));
            }
            Ok(())
        })();
        result.map_err(|error| error.to_string())
    }

    fn perf01_join_cleanup(
        primary: Result<(), String>,
        cleanup: Result<(), String>,
    ) -> Result<(), String> {
        match (primary, cleanup) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(primary), Ok(())) => Err(primary),
            (Ok(()), Err(cleanup)) => Err(cleanup),
            (Err(primary), Err(cleanup)) => Err(format!(
                "PERF-01 primary failure: {primary}; cleanup failure: {cleanup}"
            )),
        }
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one measurement matrix reads clearest as a single sequence"
    )]
    #[expect(
        clippy::cast_precision_loss,
        reason = "fixture indices stay far below 2^24, so the float conversion is exact"
    )]
    fn perf01_mesh_fixture(
        context: &Context,
        py: Python<'_>,
        access: SessionAccess<'_, '_>,
        workload: &str,
        count: usize,
        selection: Option<NativeCell>,
    ) -> Result<(), String> {
        let name = format!("Perf01_{workload}_{count}");
        let meshes = py
            .import(intern!(py, "bpy"))
            .and_then(|bpy| bpy.getattr(intern!(py, "data")))
            .and_then(|data| data.getattr(intern!(py, "meshes")))
            .map_err(|error| error.to_string())?;
        let before = meshes.len().map_err(|error| error.to_string())?;
        let rss_before_kb = perf::memory_usage().map(|usage| usage.rss_kib);
        let setup_start = Instant::now();
        let mut mesh = None;
        let mut retention_observation = None;
        let primary = (|| {
            let created: Mesh = meshes
                .call_method1(intern!(py, "new"), (&name,))
                .and_then(|value| value.extract())
                .map_err(|error| error.to_string())?;
            mesh = Some(created);
            if !count.is_multiple_of(4) {
                return Err(format!(
                    "PERF-01 mesh count {count} must be divisible by four for quad normals"
                ));
            }
            let vertices: Vec<[f64; 3]> = (0..count)
                .map(|index| {
                    let [x, y, z] = perf01_fixture_position(index);
                    [f64::from(x), f64::from(y), f64::from(z)]
                })
                .collect();
            let faces: Vec<Vec<usize>> = (0..count / 4)
                .map(|quad| {
                    let base = quad * 4;
                    if quad % 2 == 0 {
                        vec![base, base + 1, base + 2, base + 3]
                    } else {
                        vec![base, base + 3, base + 2, base + 1]
                    }
                })
                .collect();
            mesh.as_ref()
                .expect("PERF-01 mesh stored before setup")
                .from_data(access, &name, vertices, Vec::new(), faces)
                .map_err(|error| error.to_string())?;

            match workload {
                "scalar-attributes" => {
                    let values: Vec<f32> = (0..count)
                        .map(|index| (index % 251) as f32 / 251.0)
                        .collect();
                    mesh.as_ref()
                        .expect("PERF-01 mesh stored before attribute setup")
                        .set_float_attribute(
                            access,
                            &format!("Perf01Scalar_{count}"),
                            Attribute_domain::Point,
                            &values,
                        )
                        .map_err(|error| error.to_string())?;
                }
                "vector-attributes" => {
                    let values: Vec<[f32; 3]> = (0..count)
                        .map(|index| {
                            let value = (index % 251) as f32 / 251.0;
                            [value, value * 0.5, value * 0.25]
                        })
                        .collect();
                    mesh.as_ref()
                        .expect("PERF-01 mesh stored before attribute setup")
                        .set_vector_attribute(
                            access,
                            &format!("Perf01Vector_{count}"),
                            Attribute_domain::Point,
                            &values,
                        )
                        .map_err(|error| error.to_string())?;
                }
                "positions" | "normals" => {}
                _ => return Err(format!("unknown PERF-01 mesh workload {workload}")),
            }
            let setup_ns = setup_start.elapsed().as_nanos();
            let cell = format!("vertices={count}");
            let expected = perf01_expected_mesh(workload, count);
            let mut retained = Vec::new();

            for variant in ["production", "prior-list-buffer"] {
                if !selected_variant(selection, workload, variant) {
                    continue;
                }
                let out = perf01_flatten_mesh_output(perf01_mesh_output(
                    mesh.as_ref().expect("PERF-01 mesh exists during oracle"),
                    py,
                    access,
                    workload,
                    variant,
                    count,
                )?);
                perf01_retain_exact(&mut retained, &expected, out, variant, &cell)?;
            }
            let observation = Perf01RetentionObservation {
                result_capacity_bytes: perf01_retained_bytes(&retained),
                retained_result_count: retained.len(),
                rss_before_kb,
                rss_held_kb: perf::memory_usage().map(|usage| usage.rss_kib),
                rss_after_release_kb: None,
            };
            perf01_release_retained(&mut retained, expected.len(), &cell)?;
            retention_observation = Some(Perf01RetentionObservation {
                rss_after_release_kb: perf::memory_usage().map(|usage| usage.rss_kib),
                ..observation
            });

            for variant in ["production", "prior-list-buffer"] {
                if !selected_variant(selection, workload, variant) {
                    continue;
                }
                let operation_variant = perf01_operation_variant(workload, variant);
                for _ in 0..WARMUPS {
                    let raw = perf01_mesh_output(
                        mesh.as_ref().expect("PERF-01 mesh exists during warmup"),
                        py,
                        access,
                        workload,
                        variant,
                        count,
                    )?;
                    let out = perf01_flatten_mesh_output(raw);
                    if out != expected {
                        return Err(format!(
                            "{variant} changed PERF-01 warmup values for {cell}"
                        ));
                    }
                    hint::black_box(out);
                }
                for repetition in 0..REPETITIONS {
                    let start = Instant::now();
                    let raw = perf01_mesh_output(
                        mesh.as_ref()
                            .expect("PERF-01 mesh exists during repetition"),
                        py,
                        access,
                        workload,
                        variant,
                        count,
                    )?;
                    let operation_ns = start.elapsed().as_nanos();
                    hint::black_box(&raw);
                    let out = perf01_flatten_mesh_output(raw);
                    if out != expected {
                        return Err(format!(
                            "{variant} changed PERF-01 repetition values for {cell}"
                        ));
                    }
                    let checksum = hint::black_box(&out).len();
                    emit(
                        context,
                        PERF01_OPERATION_ROW,
                        &operation_variant,
                        &cell,
                        repetition,
                        setup_ns,
                        operation_ns,
                        checksum,
                    );
                }
            }
            Ok(())
        })();
        let cleanup = mesh
            .take()
            .map_or(Ok(()), |mesh| perf01_remove_mesh(py, mesh, before, &name));
        let result = perf01_join_cleanup(primary, cleanup);
        if result.is_ok()
            && let Some(observation) = retention_observation
        {
            emit_perf01_observation(
                context,
                workload,
                selection.map_or("all-variants", |cell| cell.variant),
                &format!("vertices={count}"),
                PERF01_MESH_CAPACITY_SCOPE,
                observation.result_capacity_bytes,
                observation.retained_result_count,
                observation.rss_before_kb,
                observation.rss_held_kb,
                observation.rss_after_release_kb,
                perf::memory_usage().map(|usage| usage.rss_kib),
                before,
                before,
            );
        }
        result
    }

    /// `BLR-PERF-01` image fixtures: square RGBA float images, values = width * height * 4.
    #[expect(
        clippy::too_many_lines,
        reason = "one measurement matrix reads clearest as a single sequence"
    )]
    fn perf01_image_read_matrix(
        context: &Context,
        py: Python<'_>,
        access: SessionAccess<'_, '_>,
        selection: Option<NativeCell>,
    ) -> Result<(), String> {
        for &size in PERF01_IMAGES {
            let dimensions = format!("size={size}");
            if !selected_fixture(selection, "perf01", "image-read", &dimensions) {
                continue;
            }
            let name = format!("Perf01R_{size}");
            let images = py
                .import(intern!(py, "bpy"))
                .and_then(|bpy| bpy.getattr(intern!(py, "data")))
                .and_then(|data| data.getattr(intern!(py, "images")))
                .map_err(|error| error.to_string())?;
            let before = images.len().map_err(|error| error.to_string())?;
            let rss_before_kb = perf::memory_usage().map(|usage| usage.rss_kib);
            let setup_start = Instant::now();
            let count = size as usize * size as usize * 4;
            let pixels = perf01_expected_image(count);
            let mut image = None;
            let mut retention_observation = None;
            let primary = (|| {
                let created =
                    Image::try_new(access, &name, size, size).map_err(|error| error.to_string())?;
                image = Some(created);
                perf01::production_write_pixels(
                    image.as_ref().expect("PERF-01 image stored during setup"),
                    access,
                    &pixels,
                )
                .map_err(|error| error.to_string())?;
                let setup_ns = setup_start.elapsed().as_nanos();
                let cell = format!("size={size}");
                let mut retained = Vec::new();
                for variant in ["production", "prior-list-argument"] {
                    if !selected_variant(selection, "image-read", variant) {
                        continue;
                    }
                    let out = if variant == "production" {
                        image
                            .as_ref()
                            .expect("PERF-01 image exists during production read")
                            .read_pixels(access)
                            .map_err(|error| error.to_string())?
                    } else {
                        let values = image
                            .as_ref()
                            .expect("PERF-01 image exists during list read")
                            .bind(py)
                            .getattr(intern!(py, "pixels"))
                            .map_err(|error| error.to_string())?;
                        perf01_list_read(&values, py, None, count)?
                    };
                    perf01_retain_exact(&mut retained, &pixels, out, variant, &cell)?;
                }
                let observation = Perf01RetentionObservation {
                    result_capacity_bytes: perf01_retained_bytes(&retained),
                    retained_result_count: retained.len(),
                    rss_before_kb,
                    rss_held_kb: perf::memory_usage().map(|usage| usage.rss_kib),
                    rss_after_release_kb: None,
                };
                perf01_release_retained(&mut retained, pixels.len(), &cell)?;
                retention_observation = Some(Perf01RetentionObservation {
                    rss_after_release_kb: perf::memory_usage().map(|usage| usage.rss_kib),
                    ..observation
                });

                for variant in ["production", "prior-list-argument"] {
                    if !selected_variant(selection, "image-read", variant) {
                        continue;
                    }
                    let operation_variant = perf01_operation_variant("image-read", variant);
                    for _ in 0..WARMUPS {
                        let out = if variant == "production" {
                            image
                                .as_ref()
                                .expect("PERF-01 image exists during read warmup")
                                .read_pixels(access)
                                .map_err(|error| error.to_string())?
                        } else {
                            let values = image
                                .as_ref()
                                .expect("PERF-01 image exists during list warmup")
                                .bind(py)
                                .getattr(intern!(py, "pixels"))
                                .map_err(|error| error.to_string())?;
                            perf01_list_read(&values, py, None, count)?
                        };
                        if out != pixels {
                            return Err(format!(
                                "{variant} changed PERF-01 image read warmup values for {cell}"
                            ));
                        }
                        hint::black_box(out);
                    }
                    for repetition in 0..REPETITIONS {
                        let start = Instant::now();
                        let out = if variant == "production" {
                            image
                                .as_ref()
                                .expect("PERF-01 image exists during read repetition")
                                .read_pixels(access)
                                .map_err(|error| error.to_string())?
                        } else {
                            let values = image
                                .as_ref()
                                .expect("PERF-01 image exists during list repetition")
                                .bind(py)
                                .getattr(intern!(py, "pixels"))
                                .map_err(|error| error.to_string())?;
                            perf01_list_read(&values, py, None, count)?
                        };
                        let operation_ns = start.elapsed().as_nanos();
                        if out != pixels {
                            return Err(format!(
                                "{variant} changed PERF-01 image read repetition values for {cell}"
                            ));
                        }
                        let checksum = hint::black_box(&out).len();
                        emit(
                            context,
                            PERF01_OPERATION_ROW,
                            &operation_variant,
                            &cell,
                            repetition,
                            setup_ns,
                            operation_ns,
                            checksum,
                        );
                    }
                }
                Ok(())
            })();
            let cleanup = image.take().map_or(Ok(()), |image| {
                perf01_remove_image(py, image, before, &name)
            });
            let result = perf01_join_cleanup(primary, cleanup);
            if result.is_ok()
                && let Some(observation) = retention_observation
            {
                emit_perf01_observation(
                    context,
                    "image-read",
                    selection.map_or("all-variants", |cell| cell.variant),
                    &format!("size={size}"),
                    PERF01_IMAGE_CAPACITY_SCOPE,
                    observation.result_capacity_bytes,
                    observation.retained_result_count,
                    observation.rss_before_kb,
                    observation.rss_held_kb,
                    observation.rss_after_release_kb,
                    perf::memory_usage().map(|usage| usage.rss_kib),
                    before,
                    before,
                );
            }
            result?;
        }
        Ok(())
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "consumes the handle so it cannot be used after the data-block is removed"
    )]
    fn perf01_remove_image(
        py: Python<'_>,
        image: Image,
        before: usize,
        name: &str,
    ) -> Result<(), String> {
        let result: PyResult<()> = (|| {
            let images = py
                .import(intern!(py, "bpy"))?
                .getattr(intern!(py, "data"))?
                .getattr(intern!(py, "images"))?;
            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "do_unlink"), true)?;
            images.call_method(intern!(py, "remove"), (image.bind(py),), Some(&kwargs))?;
            let after = images.len()?;
            if after != before {
                return Err(PyValueError::new_err(format!(
                    "PERF-01 image cleanup changed bpy.data.images from {before} to {after}"
                )));
            }
            if !images.call_method1(intern!(py, "get"), (name,))?.is_none() {
                return Err(PyValueError::new_err(format!(
                    "PERF-01 image cleanup retained {name}"
                )));
            }
            Ok(())
        })();
        result.map_err(|error| error.to_string())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one measurement matrix reads clearest as a single sequence"
    )]
    fn perf01_write_matrix(
        context: &Context,
        py: Python<'_>,
        access: SessionAccess<'_, '_>,
        selection: Option<NativeCell>,
    ) -> Result<(), String> {
        for &size in PERF01_IMAGES {
            let dimensions = format!("size={size}");
            if !selected_fixture(selection, "perf01", "image-write", &dimensions) {
                continue;
            }
            let name = format!("Perf01W_{size}");
            let images = py
                .import(intern!(py, "bpy"))
                .and_then(|bpy| bpy.getattr(intern!(py, "data")))
                .and_then(|data| data.getattr(intern!(py, "images")))
                .map_err(|error| error.to_string())?;
            let before = images.len().map_err(|error| error.to_string())?;
            let rss_before_kb = perf::memory_usage().map(|usage| usage.rss_kib);
            let setup_start = Instant::now();
            let count = size as usize * size as usize * 4;
            let pixels = perf01_expected_image(count);
            let mut image = None;
            let mut retention_observation = None;
            let primary = (|| {
                let created =
                    Image::try_new(access, &name, size, size).map_err(|error| error.to_string())?;
                image = Some(created);
                let setup_ns = setup_start.elapsed().as_nanos();
                let cell = format!("size={size}");

                // Write correctness is checked through the independent production reader. The
                // returned buffers are retained simultaneously, then released before datablock
                // cleanup, proving both content and ownership cleanup for the write cell.
                let mut retained = Vec::new();
                for variant in ["production", "prior-list-argument"] {
                    if !selected_variant(selection, "image-write", variant) {
                        continue;
                    }
                    if variant == "production" {
                        perf01::production_write_pixels(
                            image
                                .as_ref()
                                .expect("PERF-01 image exists during write oracle"),
                            access,
                            &pixels,
                        )
                    } else {
                        perf01::prior_list_write_pixels(
                            image
                                .as_ref()
                                .expect("PERF-01 image exists during prior write oracle"),
                            access,
                            &pixels,
                        )
                    }
                    .map_err(|error| error.to_string())?;
                    let out = image
                        .as_ref()
                        .expect("PERF-01 image exists during write readback")
                        .read_pixels(access)
                        .map_err(|error| error.to_string())?;
                    perf01_retain_exact(&mut retained, &pixels, out, variant, &cell)?;
                }
                let observation = Perf01RetentionObservation {
                    result_capacity_bytes: perf01_retained_bytes(&retained),
                    retained_result_count: retained.len(),
                    rss_before_kb,
                    rss_held_kb: perf::memory_usage().map(|usage| usage.rss_kib),
                    rss_after_release_kb: None,
                };
                perf01_release_retained(&mut retained, pixels.len(), &cell)?;
                retention_observation = Some(Perf01RetentionObservation {
                    rss_after_release_kb: perf::memory_usage().map(|usage| usage.rss_kib),
                    ..observation
                });

                for variant in ["production", "prior-list-argument"] {
                    if !selected_variant(selection, "image-write", variant) {
                        continue;
                    }
                    let operation_variant = perf01_operation_variant("image-write", variant);
                    for _ in 0..WARMUPS {
                        if variant == "production" {
                            perf01::production_write_pixels(
                                image
                                    .as_ref()
                                    .expect("PERF-01 image exists during write warmup"),
                                access,
                                &pixels,
                            )
                        } else {
                            perf01::prior_list_write_pixels(
                                image
                                    .as_ref()
                                    .expect("PERF-01 image exists during prior write warmup"),
                                access,
                                &pixels,
                            )
                        }
                        .map_err(|error| error.to_string())?;
                        let out = image
                            .as_ref()
                            .expect("PERF-01 image exists during write warmup validation")
                            .read_pixels(access)
                            .map_err(|error| error.to_string())?;
                        if out != pixels {
                            return Err(format!(
                                "{variant} changed PERF-01 image write warmup values for {cell}"
                            ));
                        }
                    }
                    for repetition in 0..REPETITIONS {
                        let start = Instant::now();
                        if variant == "production" {
                            perf01::production_write_pixels(
                                image
                                    .as_ref()
                                    .expect("PERF-01 image exists during write repetition"),
                                access,
                                &pixels,
                            )
                        } else {
                            perf01::prior_list_write_pixels(
                                image
                                    .as_ref()
                                    .expect("PERF-01 image exists during prior write repetition"),
                                access,
                                &pixels,
                            )
                        }
                        .map_err(|error| error.to_string())?;
                        let operation_ns = start.elapsed().as_nanos();
                        let out = image
                            .as_ref()
                            .expect("PERF-01 image exists during write validation")
                            .read_pixels(access)
                            .map_err(|error| error.to_string())?;
                        if out != pixels {
                            return Err(format!(
                                "{variant} changed PERF-01 image write values for {cell}"
                            ));
                        }
                        emit(
                            context,
                            PERF01_OPERATION_ROW,
                            &operation_variant,
                            &cell,
                            repetition,
                            setup_ns,
                            operation_ns,
                            count,
                        );
                    }
                }
                Ok(())
            })();
            let cleanup = image.take().map_or(Ok(()), |image| {
                perf01_remove_image(py, image, before, &name)
            });
            let result = perf01_join_cleanup(primary, cleanup);
            if result.is_ok()
                && let Some(observation) = retention_observation
            {
                emit_perf01_observation(
                    context,
                    "image-write",
                    selection.map_or("all-variants", |cell| cell.variant),
                    &format!("size={size}"),
                    PERF01_IMAGE_CAPACITY_SCOPE,
                    observation.result_capacity_bytes,
                    observation.retained_result_count,
                    observation.rss_before_kb,
                    observation.rss_held_kb,
                    observation.rss_after_release_kb,
                    perf::memory_usage().map(|usage| usage.rss_kib),
                    before,
                    before,
                );
            }
            result?;
        }
        Ok(())
    }

    fn perf01_matrix(context: &Context, selection: Option<NativeCell>) -> Result<(), String> {
        Python::initialize();
        Python::attach(|py| -> Result<(), String> {
            let session = BlenderSession::from_attached(py).map_err(|error| error.to_string())?;
            let _project = BlendProject::empty(&session).map_err(|error| error.to_string())?;
            let access = session.access(py).map_err(|error| error.to_string())?;

            for &count in PERF01_VERTICES {
                for workload in [
                    "positions",
                    "normals",
                    "scalar-attributes",
                    "vector-attributes",
                ] {
                    let dimensions = format!("vertices={count}");
                    if selected_fixture(selection, "perf01", workload, &dimensions) {
                        perf01_mesh_fixture(context, py, access, workload, count, selection)?;
                    }
                }
            }
            perf01_image_read_matrix(context, py, access, selection)?;
            perf01_write_matrix(context, py, access, selection)
        })
    }

    /// `BLR-PERF-02` fixtures from the plan: disjoint polygon fans, 32 corners each, so every
    /// polygon owns its own vertices and no shared topology can hide an index error.
    const PERF02_CELLS: &[(usize, usize)] =
        &[(256, 32), (1024, 32), (4096, 32), (8192, 32), (16384, 32)];

    /// Builds the exact face list from the fixture dimensions, without consulting Blender or
    /// any candidate reader. Keeping this oracle separate from `from_data` makes a wrong reader
    /// value, order, winding, or split observable even when all lengths still match.
    fn perf02_expected_indices(polygons: usize, corners: usize) -> Result<Vec<Vec<u32>>, String> {
        let mut expected = Vec::with_capacity(polygons);
        for polygon in 0..polygons {
            let base = polygon
                .checked_mul(corners)
                .ok_or_else(|| "PERF-02 fixture vertex index overflows usize".to_owned())?;
            let mut face = Vec::with_capacity(corners);
            for corner in 0..corners {
                let index = base
                    .checked_add(corner)
                    .ok_or_else(|| "PERF-02 fixture vertex index overflows usize".to_owned())?;
                face.push(
                    u32::try_from(index).map_err(|_| {
                        "PERF-02 fixture vertex index does not fit in u32".to_owned()
                    })?,
                );
            }
            expected.push(face);
        }
        Ok(expected)
    }

    fn perf02_fixture_faces(polygons: usize, corners: usize) -> Vec<Vec<usize>> {
        (0..polygons)
            .map(|polygon| {
                (0..corners)
                    .map(|corner| polygon * corners + corner)
                    .collect()
            })
            .collect()
    }

    fn perf02_object_identity(value: &Bound<'_, PyAny>) -> Result<usize, String> {
        value
            .call_method0(intern!(value.py(), "as_pointer"))
            .and_then(|pointer| pointer.extract())
            .map_err(|error| error.to_string())
    }

    fn perf02_require_identity(
        expected: usize,
        actual: Option<usize>,
        name: &str,
    ) -> Result<(), String> {
        match actual {
            Some(actual) if actual == expected => Ok(()),
            Some(actual) => Err(format!(
                "PERF-02 cleanup refused foreign {name} identity: expected {expected}, got {actual}"
            )),
            None => Err(format!(
                "PERF-02 cleanup refused {name} with unavailable identity"
            )),
        }
    }

    fn perf02_identity_present(meshes: &Bound<'_, PyAny>, expected: usize) -> Result<bool, String> {
        for candidate in meshes.try_iter().map_err(|error| error.to_string())? {
            let candidate = candidate.map_err(|error| error.to_string())?;
            if perf02_object_identity(&candidate)? == expected {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Checks the complete PERF-02 polygon contract: face count/order, winding and index values,
    /// per-face lengths, total loops, and vertex-index bounds. This stays pure so its exact-value
    /// failure modes can be exercised without initializing Blender.
    fn perf02_validate_output(
        faces: &[Vec<u32>],
        polygons: usize,
        corners: usize,
        vertex_count: usize,
        variant: &str,
        cell: &str,
    ) -> Result<(), String> {
        let expected_loops = polygons
            .checked_mul(corners)
            .ok_or_else(|| format!("fixture {cell} loop count overflows usize"))?;
        if faces.len() != polygons {
            return Err(format!(
                "{variant} changed polygon count for {cell}: expected {polygons}, got {}",
                faces.len()
            ));
        }
        let actual_loops = faces.iter().try_fold(0usize, |total, face| {
            total
                .checked_add(face.len())
                .ok_or_else(|| format!("{variant} loop count overflows usize for {cell}"))
        })?;
        if actual_loops != expected_loops {
            return Err(format!(
                "{variant} changed total loop count for {cell}: expected {expected_loops}, got {actual_loops}"
            ));
        }
        for (polygon, face) in faces.iter().enumerate() {
            if face.len() != corners {
                return Err(format!(
                    "{variant} changed polygon {polygon} length for {cell}: expected {corners}, got {}",
                    face.len()
                ));
            }
            for (corner, index) in face.iter().enumerate() {
                let out_of_bounds = match usize::try_from(*index) {
                    Ok(index) => index >= vertex_count,
                    Err(_) => true,
                };
                if out_of_bounds {
                    return Err(format!(
                        "{variant} returned out-of-bounds index {index} at polygon {polygon}, corner {corner} for {cell}; vertex count {vertex_count}"
                    ));
                }
            }
        }
        Ok(())
    }

    #[expect(
        clippy::needless_pass_by_value,
        reason = "consumes the handle so it cannot be used after the data-block is removed"
    )]
    fn perf02_remove_mesh(
        py: Python<'_>,
        meshes: &Bound<'_, PyAny>,
        owned_mesh: Py<PyAny>,
        before: usize,
        name: Option<&str>,
        identity: Option<usize>,
    ) -> Result<(), String> {
        let result: PyResult<()> = (|| {
            let identity = identity.ok_or_else(|| {
                PyValueError::new_err(
                    "PERF-02 mesh cleanup has no captured RNA identity; refusing removal",
                )
            })?;
            let name = name.ok_or_else(|| {
                PyValueError::new_err("PERF-02 mesh cleanup has no captured name; refusing removal")
            })?;
            let owned_mesh = owned_mesh.bind(py);
            perf02_require_identity(
                identity,
                perf02_object_identity(owned_mesh).ok(),
                "owned mesh",
            )
            .map_err(PyValueError::new_err)?;

            let current = meshes.call_method1(intern!(py, "get"), (name,))?;
            if current.is_none() {
                if !perf02_identity_present(meshes, identity).map_err(PyValueError::new_err)? {
                    return Err(PyValueError::new_err(format!(
                        "PERF-02 mesh cleanup found no mesh named {name} or matching identity; refusing removal"
                    )));
                }
            } else {
                perf02_require_identity(
                    identity,
                    perf02_object_identity(&current).ok(),
                    "named mesh",
                )
                .map_err(PyValueError::new_err)?;
            }

            let kwargs = PyDict::new(py);
            kwargs.set_item(intern!(py, "do_unlink"), true)?;
            meshes.call_method(intern!(py, "remove"), (owned_mesh,), Some(&kwargs))?;

            let after = meshes.len()?;
            if after != before {
                return Err(PyValueError::new_err(format!(
                    "PERF-02 mesh cleanup changed bpy.data.meshes from {before} to {after}"
                )));
            }
            if !meshes.call_method1(intern!(py, "get"), (name,))?.is_none() {
                return Err(PyValueError::new_err(format!(
                    "PERF-02 mesh cleanup retained mesh {name}"
                )));
            }
            if perf02_identity_present(meshes, identity).map_err(PyValueError::new_err)? {
                return Err(PyValueError::new_err(
                    "PERF-02 mesh cleanup retained the captured mesh identity",
                ));
            }
            Ok(())
        })();
        result.map_err(|error| error.to_string())
    }

    fn perf02_join_cleanup(
        primary: Result<(), String>,
        cleanup: Result<(), String>,
    ) -> Result<(), String> {
        match (primary, cleanup) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(primary), Ok(())) => Err(primary),
            (Ok(()), Err(cleanup)) => Err(cleanup),
            (Err(primary), Err(cleanup)) => Err(format!(
                "PERF-02 primary failure: {primary}; cleanup failure: {cleanup}"
            )),
        }
    }

    /// Exact PERF-02 equality. Nested vector equality makes face order, winding, and every index
    /// value observable even when all candidate face lengths happen to match.
    fn perf02_assert_matches(
        expected: &[Vec<u32>],
        actual: &[Vec<u32>],
        polygons: usize,
        corners: usize,
        vertex_count: usize,
        variant: &str,
        cell: &str,
    ) -> Result<(), String> {
        perf02_validate_output(expected, polygons, corners, vertex_count, "fixture", cell)?;
        perf02_validate_output(actual, polygons, corners, vertex_count, variant, cell)?;
        if expected != actual {
            return Err(format!(
                "{variant} changed polygon order, winding, or index values for {cell}"
            ));
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one measurement matrix reads clearest as a single sequence"
    )]
    #[expect(
        clippy::cast_precision_loss,
        reason = "fixture indices stay far below 2^24, so the float conversion is exact"
    )]
    fn perf02_matrix(context: &Context, selection: Option<NativeCell>) -> Result<(), String> {
        Python::initialize();
        Python::attach(|py| -> Result<(), String> {
            let session = BlenderSession::from_attached(py).map_err(|error| error.to_string())?;
            let _project = BlendProject::empty(&session).map_err(|error| error.to_string())?;
            let access = session.access(py).map_err(|error| error.to_string())?;

            for &(polygons, corners) in PERF02_CELLS {
                let dimensions = format!("polygons={polygons},corners={corners}");
                if !selected_fixture(selection, "perf02", "polygon-indices", &dimensions) {
                    continue;
                }
                let expected = perf02_expected_indices(polygons, corners)?;
                let vertex_count = polygons.checked_mul(corners).ok_or_else(|| {
                    format!("PERF-02 fixture {dimensions} vertex count overflows")
                })?;
                perf02_validate_output(
                    &expected,
                    polygons,
                    corners,
                    vertex_count,
                    "fixture",
                    &dimensions,
                )?;
                let setup_start = Instant::now();
                let meshes = py
                    .import(intern!(py, "bpy"))
                    .and_then(|bpy| bpy.getattr(intern!(py, "data")))
                    .and_then(|data| data.getattr(intern!(py, "meshes")))
                    .map_err(|error| error.to_string())?;
                let before = meshes.len().map_err(|error| error.to_string())?;
                let requested_name = format!("Perf02_{polygons}");
                let mut owned_mesh = None;
                let mut owned_name = None;
                let mut owned_identity = None;

                let vertices: Vec<[f64; 3]> = (0..vertex_count)
                    .map(|index| {
                        let polygon = (index / corners) as f64;
                        let corner = (index % corners) as f64;
                        [polygon, corner, 0.0]
                    })
                    .collect();
                let primary = (|| -> Result<(), String> {
                    let created = meshes
                        .call_method1(intern!(py, "new"), (&requested_name,))
                        .map_err(|error| error.to_string())?;
                    owned_mesh = Some(created.clone().unbind());
                    owned_identity = Some(perf02_object_identity(&created)?);
                    owned_name = Some(
                        created
                            .getattr(intern!(py, "name"))
                            .and_then(|name| name.extract::<String>())
                            .map_err(|error| error.to_string())?,
                    );
                    let mesh: Mesh = created
                        .extract::<Mesh>()
                        .map_err(|error| error.to_string())?;
                    let faces = perf02_fixture_faces(polygons, corners);
                    mesh.from_data(access, &requested_name, vertices, Vec::new(), faces)
                        .map_err(|error| error.to_string())?;
                    let setup_ns = setup_start.elapsed().as_nanos();
                    let cell = dimensions.as_str();

                    for variant in ["production", "bulk-list-buffer", "bulk-byte-buffer"] {
                        if !selected_variant(selection, "polygon-indices", variant) {
                            continue;
                        }
                        for _ in 0..WARMUPS {
                            let out = match variant {
                                "production" => perf02::production_polygon_indices(&mesh, access),
                                "bulk-list-buffer" => perf02::bulk_polygon_indices(&mesh, access),
                                _ => perf02::bulk_polygon_indices_bytes(&mesh, access),
                            }
                            .map_err(|error| error.to_string())?;
                            perf02_assert_matches(
                                &expected,
                                &out,
                                polygons,
                                corners,
                                vertex_count,
                                variant,
                                cell,
                            )?;
                            hint::black_box(out);
                        }
                        for repetition in 0..REPETITIONS {
                            let start = Instant::now();
                            let out = match variant {
                                "production" => perf02::production_polygon_indices(&mesh, access),
                                "bulk-list-buffer" => perf02::bulk_polygon_indices(&mesh, access),
                                _ => perf02::bulk_polygon_indices_bytes(&mesh, access),
                            }
                            .map_err(|error| error.to_string())?;
                            let operation_ns = start.elapsed().as_nanos();
                            perf02_assert_matches(
                                &expected,
                                &out,
                                polygons,
                                corners,
                                vertex_count,
                                variant,
                                cell,
                            )?;
                            let checksum = hint::black_box(polygons);
                            emit(
                                context,
                                "BLR-PERF-02",
                                variant,
                                cell,
                                repetition,
                                setup_ns,
                                operation_ns,
                                checksum,
                            );
                        }
                    }
                    Ok(())
                })();
                let cleanup = owned_mesh.take().map_or(Ok(()), |owned_mesh| {
                    perf02_remove_mesh(
                        py,
                        &meshes,
                        owned_mesh,
                        before,
                        owned_name.as_deref(),
                        owned_identity,
                    )
                });
                perf02_join_cleanup(primary, cleanup)?;
            }
            Ok(())
        })
    }

    /// `BLR-PERF-03` fixtures from the plan: `n x n` grids, snapshot and subset over each kind,
    /// with retained aggregates to expose the lifetime cost of cloned handles.
    const PERF03_GRIDS: &[usize] = &[64, 256, 512];
    const PERF03_RETAINED: &[usize] = &[0, 1, 4, 8];

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Perf03Kind {
        Verts,
        Edges,
        Faces,
    }

    impl Perf03Kind {
        const ALL: [Self; 3] = [Self::Verts, Self::Edges, Self::Faces];

        fn label(self) -> &'static str {
            match self {
                Self::Verts => "verts",
                Self::Edges => "edges",
                Self::Faces => "faces",
            }
        }

        fn expected_count(self, n: usize) -> usize {
            match self {
                Self::Verts => n * n,
                Self::Edges => 2 * n * (n - 1),
                Self::Faces => (n - 1) * (n - 1),
            }
        }

        fn expected_snapshot(self, n: usize) -> ElementCounts {
            match self {
                Self::Verts => ElementCounts {
                    vertices: self.expected_count(n),
                    ..ElementCounts::default()
                },
                Self::Edges => ElementCounts {
                    edges: self.expected_count(n),
                    ..ElementCounts::default()
                },
                Self::Faces => ElementCounts {
                    faces: self.expected_count(n),
                    ..ElementCounts::default()
                },
            }
        }
    }

    fn perf03_expected_grid_counts(n: usize) -> ElementCounts {
        ElementCounts {
            vertices: Perf03Kind::Verts.expected_count(n),
            edges: Perf03Kind::Edges.expected_count(n),
            faces: Perf03Kind::Faces.expected_count(n),
        }
    }

    fn perf03_assert_counts(
        n: usize,
        kind: Perf03Kind,
        actual: ElementCounts,
        context: &str,
    ) -> Result<(), String> {
        let expected = kind.expected_snapshot(n);
        if actual != expected {
            return Err(format!(
                "PERF03 {context} kind={} grid={n} produced {actual:?}, expected {expected:?}",
                kind.label()
            ));
        }
        Ok(())
    }

    fn perf03_snapshot(
        bmesh: &BMesh,
        access: SessionAccess<'_, '_>,
        kind: Perf03Kind,
    ) -> BlResult<BmGeom> {
        match kind {
            Perf03Kind::Verts => bmesh.all_verts(access),
            Perf03Kind::Edges => bmesh.all_edges(access),
            Perf03Kind::Faces => bmesh.all_faces(access),
        }
    }

    fn perf03_subset(snapshot: &BmGeom, access: SessionAccess<'_, '_>, kind: Perf03Kind) -> BmGeom {
        match kind {
            Perf03Kind::Verts => snapshot.verts(access),
            Perf03Kind::Edges => snapshot.edges(access),
            Perf03Kind::Faces => snapshot.faces(access),
        }
    }

    fn perf03_optional_number(value: Option<u64>) -> String {
        value.map_or_else(|| "null".to_owned(), |value| value.to_string())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one measurement matrix reads clearest as a single sequence"
    )]
    #[expect(
        clippy::cast_precision_loss,
        reason = "fixture indices stay far below 2^24, so the float conversion is exact"
    )]
    fn perf03_matrix(context: &Context, selection: Option<NativeCell>) -> Result<(), String> {
        Python::initialize();
        Python::attach(|py| -> Result<(), String> {
            let session = BlenderSession::from_attached(py).map_err(|error| error.to_string())?;
            let _project = BlendProject::empty(&session).map_err(|error| error.to_string())?;
            let access = session.access(py).map_err(|error| error.to_string())?;

            for &n in PERF03_GRIDS {
                if !selected_perf03_grid(selection, n) {
                    continue;
                }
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

                let mut initial_counts = ElementCounts::default();
                for kind in Perf03Kind::ALL {
                    let snapshot =
                        perf03_snapshot(&bmesh, access, kind).map_err(|error| error.to_string())?;
                    let counts = snapshot.counts();
                    perf03_assert_counts(n, kind, counts, "initial snapshot")?;
                    initial_counts.vertices += counts.vertices;
                    initial_counts.edges += counts.edges;
                    initial_counts.faces += counts.faces;
                    drop(snapshot);
                }
                let expected = perf03_expected_grid_counts(n);
                if initial_counts != expected {
                    return Err(format!(
                        "PERF03 grid {n} aggregate counts {initial_counts:?}, expected {expected:?}"
                    ));
                }

                // Each measured variant gets three untimed snapshots first. Warmups retain the
                // exact same kind oracle as measured samples and are dropped before timing.
                for kind in Perf03Kind::ALL {
                    let variant = format!("snapshot-{}", kind.label());
                    if selected_variant(selection, "bmesh", &variant) {
                        for _ in 0..WARMUPS {
                            let snapshot = perf03_snapshot(&bmesh, access, kind)
                                .map_err(|error| error.to_string())?;
                            perf03_assert_counts(n, kind, snapshot.counts(), "snapshot warmup")?;
                            drop(snapshot);
                        }
                        for repetition in 0..REPETITIONS {
                            let start = Instant::now();
                            let snapshot = perf03_snapshot(&bmesh, access, kind)
                                .map_err(|error| error.to_string())?;
                            let operation_ns = start.elapsed().as_nanos();
                            perf03_assert_counts(n, kind, snapshot.counts(), "snapshot")?;
                            emit(
                                context,
                                "BLR-PERF-03",
                                &format!("snapshot-{}", kind.label()),
                                &format!("grid={n}"),
                                repetition,
                                setup_ns,
                                operation_ns,
                                kind.expected_count(n),
                            );
                            drop(snapshot);
                        }
                    }

                    let subset_variant = format!("subset-{}", kind.label());
                    if selected_variant(selection, "bmesh", &subset_variant) {
                        let full = perf03_snapshot(&bmesh, access, kind)
                            .map_err(|error| error.to_string())?;
                        perf03_assert_counts(n, kind, full.counts(), "subset source")?;
                        for _ in 0..WARMUPS {
                            let subset = perf03_subset(&full, access, kind);
                            perf03_assert_counts(n, kind, subset.counts(), "subset warmup")?;
                            drop(subset);
                        }
                        for repetition in 0..REPETITIONS {
                            let start = Instant::now();
                            let subset = perf03_subset(&full, access, kind);
                            let operation_ns = start.elapsed().as_nanos();
                            perf03_assert_counts(n, kind, subset.counts(), "subset")?;
                            emit(
                                context,
                                "BLR-PERF-03",
                                &subset_variant,
                                &format!("grid={n}"),
                                repetition,
                                setup_ns,
                                operation_ns,
                                kind.expected_count(n),
                            );
                            drop(subset);
                        }
                        drop(full);
                    }
                }

                // Retain K cloned aggregates for every kind. RSS/HWM are optional host evidence;
                // an unavailable probe stays JSON null so the sample cannot be mistaken for zero.
                for kind in Perf03Kind::ALL {
                    let variant = format!("retention-{}", kind.label());
                    if selection.is_some() && !selected_variant(selection, "bmesh", &variant) {
                        continue;
                    }
                    let full =
                        perf03_snapshot(&bmesh, access, kind).map_err(|error| error.to_string())?;
                    perf03_assert_counts(n, kind, full.counts(), "retention source")?;
                    for &retained in PERF03_RETAINED {
                        let dimensions = format!("grid={n},K={retained}");
                        if !selected_fixture(selection, "perf03", "bmesh", &dimensions) {
                            continue;
                        }
                        let before = perf::memory_usage().map(|usage| usage.rss_kib);
                        let held: Vec<_> = (0..retained)
                            .map(|_| perf03_subset(&full, access, kind))
                            .collect();
                        let peak = perf::memory_usage();
                        let mut elements = 0;
                        for set in &held {
                            perf03_assert_counts(n, kind, set.counts(), "retention aggregate")?;
                            let counts = set.counts();
                            elements += counts.vertices + counts.edges + counts.faces;
                        }
                        let expected_elements = retained * kind.expected_count(n);
                        if elements != expected_elements {
                            return Err(format!(
                                "PERF03 retention kind={} grid={n},K={retained} produced {elements}, expected {expected_elements}",
                                kind.label()
                            ));
                        }
                        drop(held);
                        let after = perf::memory_usage().map(|usage| usage.rss_kib);
                        let (peak_rss, peak_hwm) =
                            (peak.map(|u| u.rss_kib), peak.map(|u| u.hwm_kib));
                        println!(
                            "{{\"row\":\"BLR-PERF-03\",\"variant\":\"retention-{}\",\"cell\":\"grid={n},K={retained}\",\"repetition\":0,\"setup_ns\":{setup_ns},\"op_ns\":0,\"checksum\":{elements},\"vm_rss_kb\":{},\"vm_hwm_kb\":{},\"rss_before_kb\":{},\"rss_after_kb\":{},\"revision\":\"{}\",\"dirty\":\"{}\"}}",
                            kind.label(),
                            perf03_optional_number(peak_rss),
                            perf03_optional_number(peak_hwm),
                            perf03_optional_number(before),
                            perf03_optional_number(after),
                            context.revision,
                            context.dirty,
                        );
                    }
                    drop(full);
                }

                // Untimed mutation oracle. translate bumps BMesh generation; the old snapshot must
                // be rejected, and fresh snapshots must retain the exact grid counts.
                let mutation_snapshot = perf03_snapshot(&bmesh, access, Perf03Kind::Verts)
                    .map_err(|error| error.to_string())?;
                perf03_assert_counts(
                    n,
                    Perf03Kind::Verts,
                    mutation_snapshot.counts(),
                    "mutation source",
                )?;
                bmesh
                    .translate(access, [1.0, 0.0, 0.0], &mutation_snapshot)
                    .map_err(|error| error.to_string())?;
                match bmesh.translate(access, [0.0, 0.0, 0.0], &mutation_snapshot) {
                    Err(BlError::ValueError(error)) if error.contains("BmGeom is stale") => {}
                    Err(BlError::ValueError(error)) => {
                        return Err(format!(
                            "PERF03 grid {n} stale snapshot returned the wrong ValueError: {error}"
                        ));
                    }
                    Err(error) => {
                        return Err(format!(
                            "PERF03 grid {n} stale snapshot returned the wrong error: {error}"
                        ));
                    }
                    Ok(()) => {
                        return Err(format!(
                            "PERF03 grid {n} accepted a stale vertex snapshot after mutation"
                        ));
                    }
                }
                drop(mutation_snapshot);
                for kind in Perf03Kind::ALL {
                    let snapshot =
                        perf03_snapshot(&bmesh, access, kind).map_err(|error| error.to_string())?;
                    perf03_assert_counts(n, kind, snapshot.counts(), "post-mutation snapshot")?;
                    drop(snapshot);
                }
                let fresh_verts = perf03_snapshot(&bmesh, access, Perf03Kind::Verts)
                    .map_err(|error| error.to_string())?;
                perf03_assert_counts(n, Perf03Kind::Verts, fresh_verts.counts(), "fresh snapshot")?;
                bmesh
                    .translate(access, [0.0, 0.0, 0.0], &fresh_verts)
                    .map_err(|error| error.to_string())?;
                drop(fresh_verts);

                // All snapshots and retained clones are dropped before explicit cleanup. A second
                // close proves the idempotent cleanup path; Drop then has no live native resource.
                bmesh.close(access).map_err(|error| error.to_string())?;
                if bmesh.all_verts(access).is_ok() {
                    return Err(format!("PERF03 grid {n} used a BMesh after close"));
                }
                bmesh.close(access).map_err(|error| error.to_string())?;
            }
            Ok(())
        })
    }

    /// `BLR-PERF-04` fixtures cover the retained object/selection matrix. Every native invocation
    /// supplies one catalog cell, so setup and all repetitions stay in one fresh process.
    fn perf04_select_set(
        py: Python<'_>,
        object: &Object,
        selected: bool,
        view_layer: &Bound<'_, PyAny>,
    ) -> Result<(), String> {
        let kwargs = PyDict::new(py);
        kwargs
            .set_item(intern!(py, "state"), selected)
            .map_err(|error| error.to_string())?;
        kwargs
            .set_item(intern!(py, "view_layer"), view_layer)
            .map_err(|error| error.to_string())?;
        object
            .bind(py)
            .call_method(intern!(py, "select_set"), (), Some(&kwargs))
            .map_err(|error| error.to_string())?;
        Ok(())
    }

    fn perf04_collection_uids(
        py: Python<'_>,
        collection: &Bound<'_, PyAny>,
    ) -> Result<Vec<i64>, String> {
        use blr::raw::blr_sys::bpy::types::IDMethods;

        let objects = collection.try_iter().map_err(|error| error.to_string())?;
        let mut uids = Vec::new();
        for object in objects {
            let object = object.map_err(|error| error.to_string())?;
            let object = object
                .extract::<Object>()
                .map_err(|error| error.to_string())?;
            uids.push(object.session_uid(py).map_err(|error| error.to_string())?);
        }
        Ok(uids)
    }

    fn perf04_context_state(
        py: Python<'_>,
        view_layer: &Bound<'_, PyAny>,
    ) -> Result<Perf04ContextState, String> {
        use blr::raw::blr_sys::bpy::types::IDMethods;

        let selected = bpy::context_manifest::selected_objects(py)
            .map_err(|error| error.to_string())?
            .iter()
            .map(|object| object.session_uid(py).map_err(|error| error.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        let active = bpy::context_manifest::active_object(py)
            .map_err(|error| error.to_string())?
            .as_ref()
            .map(|object| object.session_uid(py).map_err(|error| error.to_string()))
            .transpose()?;
        let member_objects = view_layer
            .getattr(intern!(py, "objects"))
            .map_err(|error| error.to_string())?;
        let members = perf04_collection_uids(py, &member_objects)?;
        Ok(Perf04ContextState {
            selected,
            active,
            members,
        })
    }

    fn perf04_assert_restored_state(
        expected: &Perf04ContextState,
        actual: &Perf04ContextState,
        cell: &str,
        variant: &str,
    ) -> Result<(), String> {
        if expected != actual {
            return Err(format!(
                "PERF-04 {variant} changed context for {cell}: expected {expected:?}, got {actual:?}"
            ));
        }
        Ok(())
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "the checksum deliberately folds the 64-bit hash to the platform word"
    )]
    fn perf04_state_checksum(state: &Perf04ContextState) -> usize {
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut mix = |value: i64| {
            for byte in value.to_le_bytes() {
                hash ^= u64::from(byte);
                hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
            }
            hash ^= 0xff;
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        };
        let mut mix_unsigned = |value: u64| {
            mix(i64::from_le_bytes(value.to_le_bytes()));
        };
        mix_unsigned(state.selected.len() as u64);
        for object in &state.selected {
            mix_unsigned(u64::from_le_bytes(object.to_le_bytes()));
        }
        mix_unsigned(
            state
                .active
                .map_or(u64::MAX, |object| u64::from_le_bytes(object.to_le_bytes())),
        );
        mix_unsigned(state.members.len() as u64);
        for object in &state.members {
            mix_unsigned(u64::from_le_bytes(object.to_le_bytes()));
        }
        hash as usize
    }

    fn perf04_expected_state(member_uids: &[i64], plan: &Perf04FixturePlan) -> Perf04ContextState {
        Perf04ContextState {
            selected: plan
                .selected_indices
                .iter()
                .map(|index| member_uids[*index])
                .collect(),
            active: plan.active_index.map(|index| member_uids[index]),
            members: member_uids.to_vec(),
        }
    }

    fn perf04_assert_fixture_state(
        actual: &Perf04ContextState,
        member_uids: &[i64],
        receiver_uid: i64,
        plan: &Perf04FixturePlan,
        cell: &str,
        variant: &str,
    ) -> Result<Perf04ContextState, String> {
        let expected = perf04_expected_state(member_uids, plan);
        perf04_assert_restored_state(&expected, actual, cell, variant)?;
        match plan.membership {
            Perf04Membership::Member => {
                let receiver_index = plan.receiver_index.ok_or_else(|| {
                    format!("PERF-04 {variant} has no member receiver for {cell}")
                })?;
                if member_uids[receiver_index] != receiver_uid {
                    return Err(format!(
                        "PERF-04 {variant} receiver identity mismatch for {cell}: expected {}, got {receiver_uid}",
                        member_uids[receiver_index]
                    ));
                }
            }
            Perf04Membership::NonMember => {
                if member_uids.contains(&receiver_uid) {
                    return Err(format!(
                        "PERF-04 {variant} receiver unexpectedly belongs to the view layer for {cell}: {receiver_uid}"
                    ));
                }
            }
        }
        Ok(expected)
    }

    fn perf04_setup_fixture<'py>(
        py: Python<'py>,
        object_count: usize,
        selected_count: usize,
        scenario: Perf04Scenario,
        cell: &str,
        variant: &str,
    ) -> Result<Perf04Fixture<'py>, String> {
        use blr::raw::blr_sys::bpy::types::IDMethods;

        let plan = perf04_fixture_plan(object_count, selected_count, scenario)?;
        let bpy = py
            .import(intern!(py, "bpy"))
            .map_err(|error| error.to_string())?;
        let context = bpy
            .getattr(intern!(py, "context"))
            .map_err(|error| error.to_string())?;
        let view_layer = context
            .getattr(intern!(py, "view_layer"))
            .map_err(|error| error.to_string())?;
        let scene_collection = context
            .getattr(intern!(py, "scene"))
            .and_then(|scene| scene.getattr(intern!(py, "collection")))
            .map_err(|error| error.to_string())?;
        let collection_objects = scene_collection
            .getattr(intern!(py, "objects"))
            .map_err(|error| error.to_string())?;
        let data_objects = bpy
            .getattr(intern!(py, "data"))
            .and_then(|data| data.getattr(intern!(py, "objects")))
            .map_err(|error| error.to_string())?;

        let mut member_objects = Vec::with_capacity(object_count);
        for index in 0..object_count {
            let object: Object = data_objects
                .call_method1(
                    intern!(py, "new"),
                    (
                        format!("Perf04_{object_count}_{selected_count}_{index}"),
                        py.None(),
                    ),
                )
                .and_then(|object| object.extract())
                .map_err(|error| error.to_string())?;
            collection_objects
                .call_method1(intern!(py, "link"), (&object,))
                .map_err(|error| error.to_string())?;
            member_objects.push(object);
        }

        for object in &member_objects {
            perf04_select_set(py, object, false, &view_layer)?;
        }
        for &index in &plan.selected_indices {
            perf04_select_set(py, &member_objects[index], true, &view_layer)?;
        }
        let layer_objects = view_layer
            .getattr(intern!(py, "objects"))
            .map_err(|error| error.to_string())?;
        match plan.active_index {
            Some(index) => layer_objects
                .setattr(intern!(py, "active"), member_objects[index].bind(py))
                .map_err(|error| error.to_string())?,
            None => layer_objects
                .setattr(intern!(py, "active"), py.None())
                .map_err(|error| error.to_string())?,
        }

        let receiver = match plan.receiver_index {
            Some(index) => member_objects[index].clone_ref(py),
            None => data_objects
                .call_method1(
                    intern!(py, "new"),
                    (
                        format!("Perf04_NonMember_{object_count}_{selected_count}"),
                        py.None(),
                    ),
                )
                .and_then(|object| object.extract())
                .map_err(|error| error.to_string())?,
        };
        let member_uids = member_objects
            .iter()
            .map(|object| object.session_uid(py).map_err(|error| error.to_string()))
            .collect::<Result<Vec<_>, _>>()?;
        let receiver_uid = receiver
            .session_uid(py)
            .map_err(|error| error.to_string())?;
        let actual = perf04_context_state(py, &view_layer)?;
        let expected =
            perf04_assert_fixture_state(&actual, &member_uids, receiver_uid, &plan, cell, variant)?;
        if member_uids.len() != object_count || expected.selected.len() != selected_count {
            return Err(format!(
                "PERF-04 fixture setup mismatch: expected objects={object_count}, selected={selected_count}, got members={}, selected={}",
                member_uids.len(),
                expected.selected.len()
            ));
        }
        Ok(Perf04Fixture {
            receiver,
            view_layer,
            data_objects,
            member_objects,
            member_uids,
            receiver_uid,
            membership: plan.membership,
            expected,
        })
    }

    fn perf04_validate_operation(
        scenario: Perf04Scenario,
        result: BlResult<usize>,
        expected_selected: usize,
        cell: &str,
        variant: &str,
    ) -> Result<(), String> {
        match scenario.membership {
            Perf04Membership::Member => {
                let restored = result.map_err(|error| error.to_string())?;
                if restored != expected_selected {
                    return Err(format!(
                        "PERF-04 {variant} restored {restored} selections for {cell}, expected {expected_selected}"
                    ));
                }
            }
            Perf04Membership::NonMember => {
                let error = match result {
                    Ok(restored) => {
                        return Err(format!(
                            "PERF-04 {variant} accepted a non-member receiver for {cell} with {restored} restored selections"
                        ));
                    }
                    Err(error) => error,
                };
                if !matches!(&error, BlError::ValueError(message) if message.contains("not a member of the current view layer"))
                {
                    return Err(format!(
                        "PERF-04 {variant} returned the wrong membership error for {cell}: {error}"
                    ));
                }
            }
        }
        Ok(())
    }

    fn perf04_cleanup_fixture(
        py: Python<'_>,
        fixture: &Perf04Fixture<'_>,
        cell: &str,
        variant: &str,
    ) -> Result<(), String> {
        for object in &fixture.member_objects {
            perf04_select_set(py, object, false, &fixture.view_layer)?;
        }
        let layer_objects = fixture
            .view_layer
            .getattr(intern!(py, "objects"))
            .map_err(|error| error.to_string())?;
        layer_objects
            .setattr(intern!(py, "active"), py.None())
            .map_err(|error| error.to_string())?;

        let remove = |object: &Object| -> Result<(), String> {
            let kwargs = PyDict::new(py);
            kwargs
                .set_item(intern!(py, "do_unlink"), true)
                .map_err(|error| error.to_string())?;
            fixture
                .data_objects
                .call_method(intern!(py, "remove"), (object.bind(py),), Some(&kwargs))
                .map(|_| ())
                .map_err(|error| error.to_string())
        };
        for object in &fixture.member_objects {
            remove(object)?;
        }
        if fixture.membership == Perf04Membership::NonMember {
            remove(&fixture.receiver)?;
        }

        let data_uids = perf04_collection_uids(py, &fixture.data_objects)?;
        let actual = perf04_context_state(py, &fixture.view_layer)?;
        let fixture_uids = fixture
            .member_uids
            .iter()
            .copied()
            .chain(
                (fixture.membership == Perf04Membership::NonMember).then_some(fixture.receiver_uid),
            )
            .collect::<Vec<_>>();
        if data_uids.iter().any(|uid| fixture_uids.contains(uid))
            || actual.members.iter().any(|uid| fixture_uids.contains(uid))
            || actual.selected.iter().any(|uid| fixture_uids.contains(uid))
            || actual.active.is_some_and(|uid| fixture_uids.contains(&uid))
        {
            return Err(format!(
                "PERF-04 {variant} cleanup retained fixture identity for {cell}: data={data_uids:?}, context={actual:?}"
            ));
        }
        Ok(())
    }

    fn perf04_matrix(context: &Context, selection: Option<NativeCell>) -> Result<(), String> {
        let cell = selection.ok_or_else(|| {
            "PERF-04 requires one exact --cell selection; row-wide execution is forbidden"
                .to_owned()
        })?;
        let (object_count, selected_count) = perf04_dimension_values(cell.dimensions)
            .ok_or_else(|| format!("invalid PERF-04 dimensions {}", cell.dimensions))?;
        let scenario = perf04_variant(cell.variant)
            .ok_or_else(|| format!("invalid PERF-04 variant {}", cell.variant))?;
        let plan = perf04_fixture_plan(object_count, selected_count, scenario)?;
        debug_assert_eq!(
            plan.membership, scenario.membership,
            "fixture plan keeps its membership"
        );

        Python::initialize();
        Python::attach(|py| -> Result<(), String> {
            let session = BlenderSession::from_attached(py).map_err(|error| error.to_string())?;
            let _project = BlendProject::empty(&session).map_err(|error| error.to_string())?;
            let access = session.access(py).map_err(|error| error.to_string())?;
            let setup_start = Instant::now();
            let fixture = perf04_setup_fixture(
                py,
                object_count,
                selected_count,
                scenario,
                cell.dimensions,
                cell.variant,
            )?;
            let setup_ns = setup_start.elapsed().as_nanos();

            let run_result = (|| -> Result<(), String> {
                for _ in 0..WARMUPS {
                    let result = perf04::isolate_and_restore(&fixture.receiver, access);
                    perf04_validate_operation(
                        scenario,
                        result,
                        fixture.expected.selected.len(),
                        cell.dimensions,
                        cell.variant,
                    )?;
                    let actual = perf04_context_state(py, &fixture.view_layer)?;
                    perf04_assert_restored_state(
                        &fixture.expected,
                        &actual,
                        cell.dimensions,
                        cell.variant,
                    )?;
                }
                for repetition in 0..REPETITIONS {
                    let start = Instant::now();
                    let result = perf04::isolate_and_restore(&fixture.receiver, access);
                    let operation_ns = start.elapsed().as_nanos();
                    perf04_validate_operation(
                        scenario,
                        result,
                        fixture.expected.selected.len(),
                        cell.dimensions,
                        cell.variant,
                    )?;
                    let actual = perf04_context_state(py, &fixture.view_layer)?;
                    perf04_assert_restored_state(
                        &fixture.expected,
                        &actual,
                        cell.dimensions,
                        cell.variant,
                    )?;
                    emit(
                        context,
                        "BLR-PERF-04",
                        cell.variant,
                        cell.dimensions,
                        repetition,
                        setup_ns,
                        operation_ns,
                        perf04_state_checksum(&actual),
                    );
                }
                Ok(())
            })();
            let cleanup_result =
                perf04_cleanup_fixture(py, &fixture, cell.dimensions, cell.variant);
            match (run_result, cleanup_result) {
                (Ok(()), Ok(())) => Ok(()),
                (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
                (Err(run_error), Err(cleanup_error)) => Err(format!(
                    "PERF-04 operation failed: {run_error}; cleanup failed: {cleanup_error}"
                )),
            }
        })
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Perf05Backend {
        Real,
        Fake,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    enum Perf05Stage {
        Resolve,
        Kwargs,
        Call,
        Outcome,
        FullExecutor,
    }

    #[derive(Clone, Copy, Debug, Eq, PartialEq)]
    struct Perf05Plan {
        backend: Perf05Backend,
        stage: Perf05Stage,
        warm: bool,
    }

    impl Perf05Plan {
        fn dispatches(self) -> bool {
            matches!(self.stage, Perf05Stage::Call | Perf05Stage::FullExecutor)
        }

        fn warmups(self) -> usize {
            usize::from(self.warm) * WARMUPS
        }

        fn repetitions(self) -> usize {
            if self.warm { REPETITIONS } else { 1 }
        }
    }

    fn perf05_plan(cell: NativeCell) -> Result<Perf05Plan, String> {
        let backend = match cell.workload {
            "operator" => Perf05Backend::Real,
            "fake-operator" => Perf05Backend::Fake,
            other => return Err(format!("invalid PERF-05 backend {other}")),
        };
        let prefix = match backend {
            Perf05Backend::Real => "operator-",
            Perf05Backend::Fake => "fake-operator-",
        };
        let remainder = cell
            .variant
            .strip_prefix(prefix)
            .ok_or_else(|| format!("variant {} does not match {}", cell.variant, prefix))?;
        let (stage, mode) = remainder
            .rsplit_once('-')
            .ok_or_else(|| format!("invalid PERF-05 variant {}", cell.variant))?;
        let stage = match stage {
            "resolve" => Perf05Stage::Resolve,
            "kwargs" => Perf05Stage::Kwargs,
            "call" => Perf05Stage::Call,
            "outcome" => Perf05Stage::Outcome,
            "full-executor" => Perf05Stage::FullExecutor,
            other => return Err(format!("invalid PERF-05 stage {other}")),
        };
        let warm = match mode {
            "cold" => false,
            "warm" => true,
            other => return Err(format!("invalid PERF-05 mode {other}")),
        };
        Ok(Perf05Plan {
            backend,
            stage,
            warm,
        })
    }

    fn perf05_arguments() -> OperatorArguments {
        OperatorArguments::new().with("action", "TOGGLE")
    }

    fn perf05_request() -> OperatorRequest {
        OperatorRequest::new(OperatorId::new("object", "select_all"), perf05_arguments())
    }

    fn perf05_assert_kwargs(kwargs: &Bound<'_, PyDict>, label: &str) -> Result<(), String> {
        if kwargs.len() != 1 {
            return Err(format!(
                "PERF-05 {label} kwargs count {}, expected 1",
                kwargs.len()
            ));
        }
        let action = kwargs
            .get_item(intern!(kwargs.py(), "action"))
            .map_err(|error| error.to_string())?
            .ok_or_else(|| format!("PERF-05 {label} kwargs omitted action"))?
            .extract::<String>()
            .map_err(|error| error.to_string())?;
        if action != "TOGGLE" {
            return Err(format!("PERF-05 {label} action was {action:?}"));
        }
        Ok(())
    }

    fn perf05_assert_resolved(
        function: &Bound<'_, PyAny>,
        label: &str,
        backend: Perf05Backend,
    ) -> Result<(), String> {
        let identity = if backend == Perf05Backend::Real {
            function
                .call_method0(intern!(function.py(), "idname"))
                .map_err(|error| error.to_string())?
                .extract::<String>()
                .map_err(|error| error.to_string())?
        } else {
            function
                .getattr(intern!(function.py(), "__name__"))
                .map_err(|error| error.to_string())?
                .extract::<String>()
                .map_err(|error| error.to_string())?
        };
        let expected = if backend == Perf05Backend::Real {
            "OBJECT_OT_select_all"
        } else {
            "select_all"
        };
        if identity != expected {
            return Err(format!(
                "PERF-05 {label} resolved {identity:?}, expected {expected}"
            ));
        }
        Ok(())
    }

    fn perf05_assert_finished(outcome: &OperatorOutcome, label: &str) -> Result<(), String> {
        if outcome != &OperatorOutcome::finished() {
            return Err(format!("PERF-05 {label} outcome was not exact FINISHED"));
        }
        Ok(())
    }

    fn perf05_combine<T>(
        primary: Result<T, String>,
        cleanup: Result<(), String>,
    ) -> Result<T, String> {
        match (primary, cleanup) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
            (Err(primary), Err(cleanup)) => Err(format!(
                "PERF-05 operation failed: {primary}; cleanup failed: {cleanup}"
            )),
        }
    }

    fn perf05_real_restore(py: Python<'_>, fixture: &Perf04Fixture<'_>) -> Result<(), String> {
        let select = perf04_select_set(py, &fixture.receiver, false, &fixture.view_layer);
        let active = fixture
            .view_layer
            .getattr(intern!(py, "objects"))
            .and_then(|objects| objects.setattr(intern!(py, "active"), fixture.receiver.bind(py)))
            .map_err(|error| error.to_string());
        select.and(active)?;
        let actual = perf04_context_state(py, &fixture.view_layer)?;
        perf04_assert_restored_state(
            &fixture.expected,
            &actual,
            "operator=object.select_all",
            "operator-restore",
        )
    }

    fn perf05_real_baseline(py: Python<'_>, fixture: &Perf04Fixture<'_>) -> Result<(), String> {
        let actual = perf04_context_state(py, &fixture.view_layer)?;
        perf04_assert_restored_state(
            &fixture.expected,
            &actual,
            "operator=object.select_all",
            "operator-baseline",
        )
    }

    fn perf05_real_dispatched(py: Python<'_>, fixture: &Perf04Fixture<'_>) -> Result<(), String> {
        let actual = perf04_context_state(py, &fixture.view_layer)?;
        let expected = Perf04ContextState {
            selected: vec![fixture.receiver_uid],
            active: Some(fixture.receiver_uid),
            members: vec![fixture.receiver_uid],
        };
        perf04_assert_restored_state(
            &expected,
            &actual,
            "operator=object.select_all",
            "operator-dispatched",
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "measurement helpers take each recorded dimension explicitly"
    )]
    fn perf05_real_operation(
        py: Python<'_>,
        access: SessionAccess<'_, '_>,
        fixture: &Perf04Fixture<'_>,
        plan: Perf05Plan,
        arguments: &OperatorArguments,
        resolved: Option<&Bound<'_, PyAny>>,
        kwargs: Option<&Bound<'_, PyDict>>,
        outcome_input: Option<&Bound<'_, PyAny>>,
        request: &OperatorRequest,
    ) -> Result<(u128, usize), String> {
        if let Err(error) = perf05_real_baseline(py, fixture) {
            return perf05_combine(Err(error), perf05_real_restore(py, fixture));
        }
        let mut measured_resolved = None;
        let mut measured_kwargs = None;
        let mut measured_call = None;
        let mut measured_outcome = None;
        let mut executor =
            (plan.stage == Perf05Stage::FullExecutor).then(|| BlenderOperatorExecutor::new(access));
        let start = Instant::now();
        let result: Result<usize, String> = match plan.stage {
            Perf05Stage::Resolve => perf05_probe::resolve_only(access, "object", "select_all")
                .map_err(|error| error.to_string())
                .map(|function| {
                    measured_resolved = Some(function);
                    1
                }),
            Perf05Stage::Kwargs => perf05_probe::kwargs_only(access, arguments)
                .map_err(|error| error.to_string())
                .map(|value| {
                    measured_kwargs = Some(value);
                    1
                }),
            Perf05Stage::Call => match (resolved, kwargs) {
                (Some(function), Some(kwargs)) => {
                    perf05_probe::call_resolved(access, function, kwargs)
                        .map_err(|error| error.to_string())
                        .map(|value| {
                            measured_call = Some(value);
                            1
                        })
                }
                _ => Err("PERF-05 call setup is incomplete".to_owned()),
            },
            Perf05Stage::Outcome => outcome_input
                .ok_or_else(|| "PERF-05 outcome setup is incomplete".to_owned())
                .and_then(|value| {
                    perf05_probe::outcome_only(access, value).map_err(|error| error.to_string())
                })
                .map(|outcome| {
                    measured_outcome = Some(outcome);
                    1
                }),
            Perf05Stage::FullExecutor => executor
                .as_mut()
                .ok_or_else(|| "PERF-05 full-executor setup is incomplete".to_owned())
                .and_then(|executor| {
                    executor
                        .execute(request)
                        .map_err(|error| error.to_string())
                        .map(|outcome| {
                            measured_outcome = Some(outcome);
                            1
                        })
                }),
        };
        let elapsed = start.elapsed().as_nanos();

        let validation = result.and_then(|checksum| {
            match plan.stage {
                Perf05Stage::Resolve => measured_resolved
                    .as_ref()
                    .ok_or_else(|| "PERF-05 resolve result is missing".to_owned())
                    .and_then(|function| {
                        perf05_assert_resolved(function, "resolve", Perf05Backend::Real)
                    }),
                Perf05Stage::Kwargs => measured_kwargs
                    .as_ref()
                    .ok_or_else(|| "PERF-05 kwargs result is missing".to_owned())
                    .and_then(|kwargs| perf05_assert_kwargs(kwargs, "kwargs")),
                Perf05Stage::Call => measured_call
                    .as_ref()
                    .ok_or_else(|| "PERF-05 call result is missing".to_owned())
                    .and_then(|value| {
                        perf05_probe::outcome_only(access, value)
                            .map_err(|error| error.to_string())
                            .and_then(|outcome| perf05_assert_finished(&outcome, "call result"))
                    }),
                Perf05Stage::Outcome | Perf05Stage::FullExecutor => measured_outcome
                    .as_ref()
                    .ok_or_else(|| "PERF-05 outcome result is missing".to_owned())
                    .and_then(|outcome| perf05_assert_finished(outcome, "outcome")),
            }
            .map(|()| checksum)
        });
        let state = if plan.dispatches() {
            perf05_real_dispatched(py, fixture)
        } else {
            perf05_real_baseline(py, fixture)
        };
        let validation = match (validation, state) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
            (Err(primary), Err(state)) => Err(format!(
                "PERF-05 operation failed: {primary}; state validation failed: {state}"
            )),
        };
        perf05_combine(validation, perf05_real_restore(py, fixture))
            .map(|checksum| (elapsed, checksum))
    }

    fn perf05_make_outcome_input(py: Python<'_>) -> Result<Bound<'_, PyAny>, String> {
        let input = PySet::empty(py).map_err(|error| error.to_string())?;
        input.add("FINISHED").map_err(|error| error.to_string())?;
        Ok(input.into_any())
    }

    fn perf05_real_run(
        context: &Context,
        cell: NativeCell,
        plan: Perf05Plan,
        setup_start: Instant,
        py: Python<'_>,
        access: SessionAccess<'_, '_>,
        fixture: &Perf04Fixture<'_>,
    ) -> Result<(), String> {
        let arguments = perf05_arguments();
        let resolved = (plan.stage == Perf05Stage::Call)
            .then(|| perf05_probe::resolve_only(access, "object", "select_all"))
            .transpose()
            .map_err(|error| error.to_string())?;
        let kwargs = (plan.stage == Perf05Stage::Call)
            .then(|| perf05_probe::kwargs_only(access, &arguments))
            .transpose()
            .map_err(|error| error.to_string())?;
        let outcome_input = (plan.stage == Perf05Stage::Outcome)
            .then(|| perf05_make_outcome_input(py))
            .transpose()?;
        let request = perf05_request();
        let setup_ns = setup_start.elapsed().as_nanos();
        for _ in 0..plan.warmups() {
            perf05_real_operation(
                py,
                access,
                fixture,
                plan,
                &arguments,
                resolved.as_ref(),
                kwargs.as_ref(),
                outcome_input.as_ref(),
                &request,
            )?;
        }
        for repetition in 0..plan.repetitions() {
            let (operation_ns, checksum) = perf05_real_operation(
                py,
                access,
                fixture,
                plan,
                &arguments,
                resolved.as_ref(),
                kwargs.as_ref(),
                outcome_input.as_ref(),
                &request,
            )?;
            emit(
                context,
                "BLR-PERF-05",
                cell.variant,
                "operator=object.select_all",
                repetition,
                setup_ns,
                operation_ns,
                checksum,
            );
        }
        Ok(())
    }

    struct Perf05FakeBpy<'py> {
        modules: Bound<'py, PyDict>,
        previous_bpy: Option<Py<PyAny>>,
        previous_registry: Option<Py<PyAny>>,
        owned_registry: Option<Py<PyAny>>,
        fake_bpy: Py<PyAny>,
        bpy_restored: bool,
        registry_restored: bool,
    }

    impl<'py> Perf05FakeBpy<'py> {
        fn fake(&self, py: Python<'py>) -> Bound<'py, PyAny> {
            self.fake_bpy.bind(py).clone()
        }

        fn capture_registry(&mut self, py: Python<'py>) -> Result<(), String> {
            self.owned_registry = self
                .modules
                .get_item(intern!(py, "_blr_runtime_handlers"))
                .map_err(|error| error.to_string())?
                .map(Bound::unbind);
            Ok(())
        }

        fn restore(mut self, py: Python<'py>) -> Result<(), String> {
            let fake = self.fake_bpy.bind(py);
            for name in [
                "_blr_perf05_selected",
                "_blr_perf05_active",
                "_blr_perf05_members",
                "_blr_perf05_call_count",
                "_blr_perf05_last_kwargs",
            ] {
                fake.delattr(name).map_err(|error| error.to_string())?;
            }
            let current = self
                .modules
                .get_item(intern!(py, "bpy"))
                .map_err(|error| error.to_string())?
                .ok_or_else(|| "PERF-05 fake bpy disappeared before cleanup".to_owned())?;
            if current.as_ptr() != fake.as_ptr() {
                return Err("PERF-05 cleanup found foreign sys.modules bpy".to_owned());
            }
            match self.previous_bpy.take() {
                Some(previous) => self
                    .modules
                    .set_item(intern!(py, "bpy"), previous.bind(py))
                    .map_err(|error| error.to_string())?,
                None => self
                    .modules
                    .del_item(intern!(py, "bpy"))
                    .map_err(|error| error.to_string())?,
            }
            self.bpy_restored = true;
            let registry = self
                .modules
                .get_item(intern!(py, "_blr_runtime_handlers"))
                .map_err(|error| error.to_string())?;
            match self.owned_registry.take() {
                Some(owned) => {
                    let current = registry.ok_or_else(|| {
                        self.registry_restored = true;
                        "PERF-05 handler registry disappeared before cleanup".to_owned()
                    })?;
                    if current.as_ptr() != owned.bind(py).as_ptr() {
                        self.registry_restored = true;
                        return Err("PERF-05 cleanup found foreign handler registry".to_owned());
                    }
                    match self.previous_registry.take() {
                        Some(previous) => self
                            .modules
                            .set_item(intern!(py, "_blr_runtime_handlers"), previous.bind(py))
                            .map_err(|error| error.to_string())?,
                        None => self
                            .modules
                            .del_item(intern!(py, "_blr_runtime_handlers"))
                            .map_err(|error| error.to_string())?,
                    }
                }
                None => match (self.previous_registry.take(), registry) {
                    (Some(previous), Some(current))
                        if current.as_ptr() == previous.bind(py).as_ptr() => {}
                    (Some(_), _) | (None, Some(_)) => {
                        self.registry_restored = true;
                        return Err("PERF-05 cleanup found foreign handler registry".to_owned());
                    }
                    (None, None) => {}
                },
            }
            self.registry_restored = true;
            Ok(())
        }
    }

    impl Drop for Perf05FakeBpy<'_> {
        fn drop(&mut self) {
            let py = self.modules.py();
            if !self.bpy_restored {
                let owned = self
                    .modules
                    .get_item(intern!(py, "bpy"))
                    .ok()
                    .flatten()
                    .is_some_and(|value| value.as_ptr() == self.fake_bpy.bind(py).as_ptr());
                if owned {
                    let _ = match self.previous_bpy.take() {
                        Some(previous) => {
                            self.modules.set_item(intern!(py, "bpy"), previous.bind(py))
                        }
                        None => self.modules.del_item(intern!(py, "bpy")),
                    };
                }
            }
            if !self.registry_restored
                && let Some(owned) = self.owned_registry.take()
            {
                let current = self
                    .modules
                    .get_item(intern!(py, "_blr_runtime_handlers"))
                    .ok()
                    .flatten();
                if current
                    .as_ref()
                    .is_some_and(|current| current.as_ptr() == owned.bind(py).as_ptr())
                {
                    match self.previous_registry.take() {
                        Some(previous) => {
                            let _ = self
                                .modules
                                .set_item(intern!(py, "_blr_runtime_handlers"), previous.bind(py));
                        }
                        None => {
                            let _ = self.modules.del_item(intern!(py, "_blr_runtime_handlers"));
                        }
                    }
                }
            }
        }
    }

    fn perf05_install_fake_bpy(py: Python<'_>) -> Result<Perf05FakeBpy<'_>, String> {
        let sys = PyModule::import(py, "sys").map_err(|error| error.to_string())?;
        let modules = sys
            .getattr(intern!(py, "modules"))
            .map_err(|error| error.to_string())?
            .cast_into::<PyDict>()
            .map_err(|error| error.to_string())?;
        let previous_bpy = modules
            .get_item(intern!(py, "bpy"))
            .map_err(|error| error.to_string())?
            .map(Bound::unbind);
        let previous_registry = modules
            .get_item(intern!(py, "_blr_runtime_handlers"))
            .map_err(|error| error.to_string())?
            .map(Bound::unbind);
        let globals = PyDict::new(py);
        let source = CString::new(
            "import sys, types\nfake_bpy = types.ModuleType('bpy')\nfake_bpy.app = types.SimpleNamespace()\nfake_bpy.app.version = (5, 3, 0)\nfake_bpy.app.handlers = types.SimpleNamespace()\nfake_bpy.app.handlers.load_pre = []\nfake_bpy.app.handlers.load_post = []\nfake_bpy.app.handlers.load_post_fail = []\ndef persistent(callback):\n    callback._bpy_persistent = None\n    return callback\nfake_bpy.app.handlers.persistent = persistent\nfake_bpy._blr_perf05_selected = False\nfake_bpy._blr_perf05_active = 'receiver'\nfake_bpy._blr_perf05_members = ['receiver']\nfake_bpy._blr_perf05_call_count = 0\nfake_bpy._blr_perf05_last_kwargs = None\ndef select_all(**kwargs):\n    fake_bpy._blr_perf05_call_count += 1\n    fake_bpy._blr_perf05_last_kwargs = dict(kwargs)\n    if dict(kwargs) != {'action': 'TOGGLE'}:\n        raise AssertionError('PERF-05 fake received unexpected kwargs')\n    fake_bpy._blr_perf05_selected = not fake_bpy._blr_perf05_selected\n    return {'FINISHED'}\nfake_bpy.ops = types.SimpleNamespace(object=types.SimpleNamespace(select_all=select_all))\nsys.modules['bpy'] = fake_bpy\n",
        )
        .map_err(|error| error.to_string())?;
        py.run(source.as_c_str(), Some(&globals), None)
            .map_err(|error| error.to_string())?;
        let fake_bpy = globals
            .get_item(intern!(py, "fake_bpy"))
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "PERF-05 fake bpy module was not created".to_owned())?
            .unbind();
        Ok(Perf05FakeBpy {
            modules,
            previous_bpy,
            previous_registry,
            owned_registry: None,
            fake_bpy,
            bpy_restored: false,
            registry_restored: false,
        })
    }

    fn perf05_fake_call_count(fake: &Bound<'_, PyAny>) -> Result<usize, String> {
        fake.getattr(intern!(fake.py(), "_blr_perf05_call_count"))
            .map_err(|error| error.to_string())?
            .extract::<usize>()
            .map_err(|error| error.to_string())
    }

    fn perf05_fake_state(
        fake: &Bound<'_, PyAny>,
        selected: bool,
        label: &str,
    ) -> Result<(), String> {
        let actual_selected = fake
            .getattr(intern!(fake.py(), "_blr_perf05_selected"))
            .map_err(|error| error.to_string())?
            .extract::<bool>()
            .map_err(|error| error.to_string())?;
        let active = fake
            .getattr(intern!(fake.py(), "_blr_perf05_active"))
            .map_err(|error| error.to_string())?
            .extract::<String>()
            .map_err(|error| error.to_string())?;
        let members = fake
            .getattr(intern!(fake.py(), "_blr_perf05_members"))
            .map_err(|error| error.to_string())?
            .extract::<Vec<String>>()
            .map_err(|error| error.to_string())?;
        if actual_selected != selected || active != "receiver" || members != ["receiver"] {
            return Err(format!(
                "PERF-05 fake {label} state mismatch: selected={actual_selected}, active={active:?}, members={members:?}"
            ));
        }
        Ok(())
    }

    fn perf05_fake_restore(fake: &Bound<'_, PyAny>) -> Result<(), String> {
        fake.setattr(intern!(fake.py(), "_blr_perf05_selected"), false)
            .map_err(|error| error.to_string())?;
        perf05_fake_state(fake, false, "restore")
    }

    fn perf05_fake_kwargs(fake: &Bound<'_, PyAny>, label: &str) -> Result<(), String> {
        let value = fake
            .getattr(intern!(fake.py(), "_blr_perf05_last_kwargs"))
            .map_err(|error| error.to_string())?;
        if value.is_none() {
            return Err(format!("PERF-05 fake {label} made no dispatch"));
        }
        perf05_assert_kwargs(
            value.cast::<PyDict>().map_err(|error| error.to_string())?,
            label,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "measurement helpers take each recorded dimension explicitly"
    )]
    #[expect(
        clippy::too_many_lines,
        reason = "one measurement matrix reads clearest as a single sequence"
    )]
    fn perf05_fake_operation(
        access: SessionAccess<'_, '_>,
        fake: &Bound<'_, PyAny>,
        plan: Perf05Plan,
        arguments: &OperatorArguments,
        resolved: Option<&Bound<'_, PyAny>>,
        kwargs: Option<&Bound<'_, PyDict>>,
        outcome_input: Option<&Bound<'_, PyAny>>,
        request: &OperatorRequest,
        expected_calls: usize,
    ) -> Result<(u128, usize), String> {
        if let Err(error) = perf05_fake_state(fake, false, "baseline") {
            return perf05_combine(Err(error), perf05_fake_restore(fake));
        }
        let mut measured_resolved = None;
        let mut measured_kwargs = None;
        let mut measured_call = None;
        let mut measured_outcome = None;
        let mut executor =
            (plan.stage == Perf05Stage::FullExecutor).then(|| BlenderOperatorExecutor::new(access));
        let start = Instant::now();
        let result: Result<usize, String> = match plan.stage {
            Perf05Stage::Resolve => perf05_probe::resolve_only(access, "object", "select_all")
                .map_err(|error| error.to_string())
                .map(|function| {
                    measured_resolved = Some(function);
                    1
                }),
            Perf05Stage::Kwargs => perf05_probe::kwargs_only(access, arguments)
                .map_err(|error| error.to_string())
                .map(|value| {
                    measured_kwargs = Some(value);
                    1
                }),
            Perf05Stage::Call => match (resolved, kwargs) {
                (Some(function), Some(kwargs)) => {
                    perf05_probe::call_resolved(access, function, kwargs)
                        .map_err(|error| error.to_string())
                        .map(|value| {
                            measured_call = Some(value);
                            1
                        })
                }
                _ => Err("PERF-05 fake call setup is incomplete".to_owned()),
            },
            Perf05Stage::Outcome => outcome_input
                .ok_or_else(|| "PERF-05 fake outcome setup is incomplete".to_owned())
                .and_then(|value| {
                    perf05_probe::outcome_only(access, value).map_err(|error| error.to_string())
                })
                .map(|outcome| {
                    measured_outcome = Some(outcome);
                    1
                }),
            Perf05Stage::FullExecutor => executor
                .as_mut()
                .ok_or_else(|| "PERF-05 fake full-executor setup is incomplete".to_owned())
                .and_then(|executor| {
                    executor
                        .execute(request)
                        .map_err(|error| error.to_string())
                        .map(|outcome| {
                            measured_outcome = Some(outcome);
                            1
                        })
                }),
        };
        let elapsed = start.elapsed().as_nanos();
        let validation = result.and_then(|checksum| {
            match plan.stage {
                Perf05Stage::Resolve => measured_resolved
                    .as_ref()
                    .ok_or_else(|| "PERF-05 fake resolve result is missing".to_owned())
                    .and_then(|function| {
                        perf05_assert_resolved(function, "fake-resolve", Perf05Backend::Fake)
                    }),
                Perf05Stage::Kwargs => measured_kwargs
                    .as_ref()
                    .ok_or_else(|| "PERF-05 fake kwargs result is missing".to_owned())
                    .and_then(|kwargs| perf05_assert_kwargs(kwargs, "fake-kwargs")),
                Perf05Stage::Call => measured_call
                    .as_ref()
                    .ok_or_else(|| "PERF-05 fake call result is missing".to_owned())
                    .and_then(|value| {
                        perf05_probe::outcome_only(access, value)
                            .map_err(|error| error.to_string())
                            .and_then(|outcome| {
                                perf05_assert_finished(&outcome, "fake call result")
                            })
                    }),
                Perf05Stage::Outcome | Perf05Stage::FullExecutor => measured_outcome
                    .as_ref()
                    .ok_or_else(|| "PERF-05 fake outcome result is missing".to_owned())
                    .and_then(|outcome| perf05_assert_finished(outcome, "fake outcome")),
            }
            .map(|()| checksum)
        });
        let calls = match perf05_fake_call_count(fake) {
            Ok(calls) => calls,
            Err(error) => return perf05_combine(Err(error), perf05_fake_restore(fake)),
        };
        if calls != expected_calls {
            let primary = format!("PERF-05 fake call count {calls}, expected {expected_calls}");
            return match perf05_fake_restore(fake) {
                Ok(()) => Err(primary),
                Err(cleanup) => Err(format!(
                    "PERF-05 operation failed: {primary}; cleanup failed: {cleanup}"
                )),
            };
        }
        let state = if plan.dispatches() {
            let state = perf05_fake_state(fake, true, "dispatched");
            match (state, perf05_fake_kwargs(fake, "dispatch")) {
                (Ok(()), Ok(())) => Ok(()),
                (Err(error), Ok(())) | (Ok(()), Err(error)) => Err(error),
                (Err(primary), Err(kwargs)) => Err(format!(
                    "PERF-05 dispatched state failed: {primary}; kwargs failed: {kwargs}"
                )),
            }
        } else {
            perf05_fake_state(fake, false, "non-dispatched")
        };
        let validation = match (validation, state) {
            (Ok(value), Ok(())) => Ok(value),
            (Err(error), Ok(())) | (Ok(_), Err(error)) => Err(error),
            (Err(primary), Err(state)) => Err(format!(
                "PERF-05 operation failed: {primary}; state validation failed: {state}"
            )),
        };
        let validation = perf05_combine(validation, perf05_fake_restore(fake));
        validation.map(|checksum| (elapsed, checksum))
    }

    fn perf05_fake_run(
        context: &Context,
        cell: NativeCell,
        plan: Perf05Plan,
        setup_start: Instant,
        py: Python<'_>,
        access: SessionAccess<'_, '_>,
        fake_install: &Perf05FakeBpy<'_>,
    ) -> Result<(), String> {
        let fake = fake_install.fake(py);
        let arguments = perf05_arguments();
        let resolved = (plan.stage == Perf05Stage::Call)
            .then(|| perf05_probe::resolve_only(access, "object", "select_all"))
            .transpose()
            .map_err(|error| error.to_string())?;
        let kwargs = (plan.stage == Perf05Stage::Call)
            .then(|| perf05_probe::kwargs_only(access, &arguments))
            .transpose()
            .map_err(|error| error.to_string())?;
        let outcome_input = (plan.stage == Perf05Stage::Outcome)
            .then(|| perf05_make_outcome_input(py))
            .transpose()?;
        let request = perf05_request();
        let setup_ns = setup_start.elapsed().as_nanos();
        let mut expected_calls = 0;
        for _ in 0..plan.warmups() {
            perf05_fake_operation(
                access,
                &fake,
                plan,
                &arguments,
                resolved.as_ref(),
                kwargs.as_ref(),
                outcome_input.as_ref(),
                &request,
                expected_calls + usize::from(plan.dispatches()),
            )?;
            if plan.dispatches() {
                expected_calls += 1;
            }
        }
        for repetition in 0..plan.repetitions() {
            let (operation_ns, checksum) = perf05_fake_operation(
                access,
                &fake,
                plan,
                &arguments,
                resolved.as_ref(),
                kwargs.as_ref(),
                outcome_input.as_ref(),
                &request,
                expected_calls + usize::from(plan.dispatches()),
            )?;
            if plan.dispatches() {
                expected_calls += 1;
            }
            emit(
                context,
                "BLR-PERF-05",
                cell.variant,
                "operator=object.select_all",
                repetition,
                setup_ns,
                operation_ns,
                checksum,
            );
        }
        Ok(())
    }

    fn perf05_matrix(context: &Context, selection: Option<NativeCell>) -> Result<(), String> {
        let cell = selection.ok_or_else(|| {
            "PERF-05 requires one exact --cell selection; row-wide execution is forbidden"
                .to_owned()
        })?;
        if cell.row != "perf05" || cell.dimensions != "operator=object.select_all" {
            return Err(format!("invalid PERF-05 cell {}", cell.id()));
        }
        let plan = perf05_plan(cell)?;
        Python::initialize();
        Python::attach(|py| -> Result<(), String> {
            match plan.backend {
                Perf05Backend::Real => {
                    let session =
                        BlenderSession::from_attached(py).map_err(|error| error.to_string())?;
                    let _project =
                        BlendProject::empty(&session).map_err(|error| error.to_string())?;
                    let access = session.access(py).map_err(|error| error.to_string())?;
                    let setup_start = Instant::now();
                    let scenario = Perf04Scenario {
                        receiver: Perf04Receiver::Unselected,
                        active: Perf04Active::Receiver,
                        membership: Perf04Membership::Member,
                    };
                    let fixture = perf04_setup_fixture(
                        py,
                        1,
                        0,
                        scenario,
                        "operator=object.select_all",
                        cell.variant,
                    )?;
                    let run_result =
                        perf05_real_run(context, cell, plan, setup_start, py, access, &fixture);
                    let cleanup_result = perf04_cleanup_fixture(
                        py,
                        &fixture,
                        "operator=object.select_all",
                        cell.variant,
                    );
                    perf05_combine(run_result, cleanup_result)
                }
                Perf05Backend::Fake => {
                    let setup_start = Instant::now();
                    let mut fake_install = perf05_install_fake_bpy(py)?;
                    let run_result = (|| -> Result<(), String> {
                        let session =
                            BlenderSession::from_attached(py).map_err(|error| error.to_string())?;
                        fake_install.capture_registry(py)?;
                        let access = session.access(py).map_err(|error| error.to_string())?;
                        perf05_fake_run(context, cell, plan, setup_start, py, access, &fake_install)
                    })();
                    let cleanup_result = fake_install.restore(py);
                    perf05_combine(run_result, cleanup_result)
                }
            }
        })
    }

    #[cfg(test)]
    fn perf05_fake_semantics() -> Result<(), String> {
        Python::initialize();
        Python::attach(|py| -> Result<(), String> {
            let mut fake_install = perf05_install_fake_bpy(py)?;
            let result = (|| -> Result<(), String> {
                let session =
                    BlenderSession::from_attached(py).map_err(|error| error.to_string())?;
                fake_install.capture_registry(py)?;
                let access = session.access(py).map_err(|error| error.to_string())?;
                let fake = fake_install.fake(py);
                perf05_fake_state(&fake, false, "semantic-start")?;
                assert_eq!(perf05_fake_call_count(&fake)?, 0);

                let function = perf05_probe::resolve_only(access, "object", "select_all")
                    .map_err(|error| error.to_string())?;
                perf05_assert_resolved(&function, "semantic-resolve", Perf05Backend::Fake)?;
                assert_eq!(perf05_fake_call_count(&fake)?, 0);

                let arguments = perf05_arguments();
                let kwargs = perf05_probe::kwargs_only(access, &arguments)
                    .map_err(|error| error.to_string())?;
                perf05_assert_kwargs(&kwargs, "semantic-kwargs")?;
                assert_eq!(perf05_fake_call_count(&fake)?, 0);

                let returned = perf05_probe::call_resolved(access, &function, &kwargs)
                    .map_err(|error| error.to_string())?;
                let outcome = perf05_probe::outcome_only(access, &returned)
                    .map_err(|error| error.to_string())?;
                perf05_assert_finished(&outcome, "fake semantic call")?;
                perf05_fake_state(&fake, true, "semantic-call")?;
                perf05_fake_kwargs(&fake, "semantic-call")?;
                assert_eq!(perf05_fake_call_count(&fake)?, 1);
                perf05_fake_restore(&fake)?;

                let input = perf05_make_outcome_input(py)?;
                let outcome = perf05_probe::outcome_only(access, &input)
                    .map_err(|error| error.to_string())?;
                perf05_assert_finished(&outcome, "fake semantic outcome")?;
                assert_eq!(perf05_fake_call_count(&fake)?, 1);

                let request = perf05_request();
                let mut executor = BlenderOperatorExecutor::new(access);
                let outcome = executor
                    .execute(&request)
                    .map_err(|error| error.to_string())?;
                perf05_assert_finished(&outcome, "fake semantic executor")?;
                perf05_fake_state(&fake, true, "semantic-executor")?;
                perf05_fake_kwargs(&fake, "semantic-executor")?;
                assert_eq!(perf05_fake_call_count(&fake)?, 2);
                perf05_fake_restore(&fake)
            })();
            let cleanup = fake_install.restore(py);
            perf05_combine(result, cleanup)
        })
    }

    fn perf06_runtime_proof_ok(exit_code: Option<i32>, stdout: &str) -> bool {
        exit_code == Some(0) && stdout.trim() == PERF06_RUNTIME_MARKER
    }

    fn perf06_acquire_held(
        epoch: u64,
        uid: i64,
        pointer: u64,
        attribute: usize,
    ) -> Result<ProbeHandle, String> {
        perf06::acquire_held(epoch, uid, pointer, attribute).map_err(|error| error.to_string())
    }

    fn perf06_acquire_transient(
        epoch: u64,
        uid: i64,
        pointer: u64,
        attribute: usize,
    ) -> Result<u64, String> {
        perf06::acquire_transient(epoch, uid, pointer, attribute).map_err(|error| error.to_string())
    }

    fn perf06_map_len() -> Result<usize, String> {
        perf06::map_len().map_err(|error| error.to_string())
    }

    fn perf06_clear() -> Result<(), String> {
        perf06::clear().map_err(|error| error.to_string())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one measurement matrix reads clearest as a single sequence"
    )]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "generations and cell indices are small probe counters"
    )]
    fn perf06_matrix(context: &Context) -> Result<(), String> {
        let executable = env::current_exe().map_err(|error| error.to_string())?;
        let child = process::Command::new(executable)
            .arg("--check-perf06-runtime")
            .output()
            .map_err(|error| format!("PERF-06 runtime child failed to start: {error}"))?;
        let stdout = String::from_utf8_lossy(&child.stdout);
        let stderr = String::from_utf8_lossy(&child.stderr);
        if !perf06_runtime_proof_ok(child.status.code(), &stdout) {
            return Err(format!(
                "PERF-06 runtime child proof failed: status={}, stdout={stdout:?}, stderr={stderr:?}",
                child.status
            ));
        }
        eprintln!(
            "PERF-06 runtime child: status={}, marker={:?}, stderr={stderr:?}",
            child.status,
            stdout.trim(),
        );
        for &entries in PERF06_ENTRIES {
            perf06_clear()?;
            let setup_start = Instant::now();
            let mut live = Vec::new();
            for index in 0..entries {
                live.push(perf06_acquire_held(1, 7, index as u64, index)?);
            }
            let setup_ns = setup_start.elapsed().as_nanos();
            let cell = format!("entries={entries}");

            // `entries=0` has no retained key, so its first acquisition is a miss even though
            // the other cells exercise a held-key hit. Keep the sample label truthful and pin the
            // held identity contract before entering any timed region.
            if entries == 0 {
                assert_eq!(
                    perf06_map_len()?,
                    0,
                    "the empty PERF-06 setup must not contain a held generation entry"
                );
            } else {
                let held_generation = perf06::generation_of(
                    live.first()
                        .expect("non-empty PERF-06 setup must retain its first key"),
                );
                let reused = perf06_acquire_held(1, 7, 0, 0)?;
                assert_eq!(
                    perf06::generation_of(&reused),
                    held_generation,
                    "reacquiring a held PERF-06 identity must reuse its generation cell"
                );
                assert_eq!(
                    perf06_map_len()?,
                    entries,
                    "a held identity hit must not add a generation-map entry"
                );
                drop(reused);
            }
            let held_generation_before = live.first().map(perf06::generation_of);

            for repetition in 0..REPETITIONS {
                let start = Instant::now();
                let generation = perf06_acquire_transient(1, 7, 0, 0)?;
                let operation_ns = start.elapsed().as_nanos();
                emit(
                    context,
                    "BLR-PERF-06",
                    if entries == 0 {
                        "map-empty-miss"
                    } else {
                        "map-hit"
                    },
                    &cell,
                    repetition,
                    setup_ns,
                    operation_ns,
                    generation as usize,
                );
            }
            if let Some(expected_generation) = held_generation_before {
                assert_eq!(
                    perf06::generation_of(
                        live.first()
                            .expect("held PERF-06 key must survive the map-hit phase"),
                    ),
                    expected_generation,
                    "map-hit acquisitions must not change a held generation"
                );
            }
            for repetition in 0..REPETITIONS {
                let key = 1_000_000 + repetition as u64;
                let start = Instant::now();
                let generation = perf06_acquire_transient(1, 7, key, 0)?;
                let operation_ns = start.elapsed().as_nanos();
                emit(
                    context,
                    "BLR-PERF-06",
                    "map-miss-sweep",
                    &cell,
                    repetition,
                    setup_ns,
                    operation_ns,
                    generation as usize,
                );
            }
            if let Some(expected_generation) = held_generation_before {
                assert_eq!(
                    perf06::generation_of(
                        live.first()
                            .expect("held PERF-06 key must survive the map-miss phase"),
                    ),
                    expected_generation,
                    "map-miss sweeps must not change a held generation"
                );
            }
            drop(live);
            let map_len = perf06_map_len()?;
            assert_eq!(
                map_len,
                entries + 1,
                "dropping handles must leave the held keys and final transient key until a sweep"
            );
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
            let cleanup = perf06_acquire_held(1, 7, 2_000_000, 0)?;
            assert_eq!(
                perf06_map_len()?,
                1,
                "a post-cell miss must sweep every dead PERF-06 entry"
            );
            drop(cleanup);
            perf06_clear()?;
            assert_eq!(
                perf06_map_len()?,
                0,
                "PERF-06 cell cleanup must leave no generation-map entries"
            );
        }

        for &scan in PERF06_SCANS {
            perf06_clear()?;
            let setup_start = Instant::now();
            let mut live = Vec::new();
            for index in 0..scan {
                live.push(perf06_acquire_held(1, 7, index as u64, 0)?);
            }
            let setup_ns = setup_start.elapsed().as_nanos();
            for (position, pointer) in [("first", 0u64), ("last", scan.saturating_sub(1) as u64)] {
                let generations_before: Vec<_> = live.iter().map(perf06::generation_of).collect();
                for repetition in 0..REPETITIONS {
                    let start = Instant::now();
                    let result = perf06::invalidate_node(1, 7, pointer);
                    let operation_ns = start.elapsed().as_nanos();
                    result.map_err(|error| error.to_string())?;
                    emit(
                        context,
                        "BLR-PERF-06",
                        &format!("invalidate-{position}"),
                        &format!("scan={scan}"),
                        repetition,
                        setup_ns,
                        operation_ns,
                        scan,
                    );
                }
                for (index, (handle, generation_before)) in
                    live.iter().zip(generations_before).enumerate()
                {
                    let increment = if index == pointer as usize {
                        REPETITIONS as u64
                    } else {
                        0
                    };
                    assert_eq!(
                        perf06::generation_of(handle),
                        generation_before + increment,
                        "invalidate-{position} must advance its target and preserve other generations"
                    );
                }
            }
            drop(live);
        }

        // Mutex-only contention. This phase makes no Python or Blender call, which is the only
        // reason it may use Rust threads at all.
        for &threads in PERF06_THREADS {
            perf06_clear()?;
            let held = perf06_acquire_held(1, 7, 0, 0)?;
            for repetition in 0..REPETITIONS {
                let start = Instant::now();
                let successes = thread::scope(|scope| -> Result<usize, String> {
                    let mut workers = Vec::with_capacity(threads);
                    for thread in 0..threads {
                        workers.push(scope.spawn(move || -> Result<usize, String> {
                            let mut successes = 0;
                            for iteration in 0..PERF06_CONTENTION_ACQUISITIONS_PER_THREAD as u64 {
                                let pointer = if thread == 0 {
                                    0
                                } else {
                                    thread as u64 * 1_000_000 + iteration
                                };
                                hint::black_box(perf06_acquire_transient(1, 7, pointer, 0)?);
                                successes += 1;
                            }
                            Ok(successes)
                        }));
                    }
                    workers.into_iter().try_fold(0usize, |total, worker| {
                        let worker_successes = worker
                            .join()
                            .map_err(|_| "PERF-06 worker panicked".to_owned())??;
                        Ok(total + worker_successes)
                    })
                })?;
                let operation_ns = start.elapsed().as_nanos();
                let checksum = perf06_contention_checksum(threads, successes)?;
                assert_eq!(
                    perf06::generation_of(&held),
                    0,
                    "held handle keeps generation 0"
                );
                let reused = perf06_acquire_held(1, 7, 0, 0)?;
                assert_eq!(
                    perf06::generation_of(&reused),
                    0,
                    "reused handle keeps generation 0"
                );
                drop(reused);
                emit(
                    context,
                    "BLR-PERF-06",
                    "mutex-contention",
                    &format!("threads={threads}"),
                    repetition,
                    0,
                    operation_ns,
                    checksum,
                );
            }
            drop(held);
            let cleanup = perf06_acquire_held(1, 7, u64::MAX, 0)?;
            assert_eq!(perf06_map_len()?, 1, "cleanup handle is the only map entry");
            drop(cleanup);
            perf06_clear()?;
            assert_eq!(perf06_map_len()?, 0, "clear empties the map");
        }
        perf06_clear()?;
        Ok(())
    }

    #[cfg(test)]
    mod oracle_tests {
        use super::*;
        use std::collections::HashSet;

        #[test]
        fn contention_checksum_matches_validator_dimension_after_success_check() {
            for threads in PERF06_THREADS {
                let successful_acquisitions = *threads * PERF06_CONTENTION_ACQUISITIONS_PER_THREAD;
                assert_eq!(
                    perf06_contention_checksum(*threads, successful_acquisitions),
                    Ok(*threads)
                );
                assert!(
                    perf06_contention_checksum(*threads, successful_acquisitions - 1).is_err(),
                    "PERF-06 contention checksum must reject a missing successful acquisition"
                );
            }
        }

        #[test]
        fn native_catalog_is_complete_for_implemented_workloads() {
            let cells = native_catalog();
            assert_eq!(cells.len(), 318);
            assert_eq!(cells.iter().filter(|cell| cell.row == "perf01").count(), 48);
            assert_eq!(cells.iter().filter(|cell| cell.row == "perf02").count(), 15);
            assert_eq!(cells.iter().filter(|cell| cell.row == "perf03").count(), 54);
            assert_eq!(
                cells.iter().filter(|cell| cell.row == "perf04").count(),
                181
            );
            assert_eq!(cells.iter().filter(|cell| cell.row == "perf05").count(), 20);

            let ids: HashSet<_> = cells.iter().map(|cell| cell.id()).collect();
            assert_eq!(ids.len(), cells.len(), "native cell IDs must be unique");
            assert!(
                ids.contains("perf01/positions/production/vertices=1024"),
                "PERF-01 positions production cell must be catalogued"
            );
            assert!(
                ids.contains("perf01/normals/prior-list-buffer/vertices=1048576"),
                "PERF-01 large normals prior-buffer cell must be catalogued"
            );
            assert!(
                ids.contains("perf01/scalar-attributes/production/vertices=262144"),
                "PERF-01 scalar attribute production cell must be catalogued"
            );
            assert!(
                ids.contains("perf01/vector-attributes/prior-list-buffer/vertices=16384"),
                "PERF-01 vector attribute prior-buffer cell must be catalogued"
            );
            assert!(
                ids.contains("perf01/image-read/production/size=2048"),
                "PERF-01 production image-read cell must be catalogued"
            );
            assert!(
                ids.contains("perf01/image-write/production/size=256"),
                "PERF-01 production image-write cell must be catalogued"
            );
            assert!(
                ids.contains("perf03/bmesh/retention-faces/grid=256,K=8"),
                "PERF-03 retained-face BMesh cell must be catalogued"
            );
            assert!(ids.contains(
                "perf04/selection/nonmember-receiver-absent-active-none/objects=1024,selected=512"
            ), "PERF-04 nonmember receiver with no active object must be catalogued");
            assert!(
                ids.contains(
                    "perf04/selection/member-receiver-unselected-active-none/objects=1,selected=0"
                ),
                "PERF-04 unselected member receiver with no active object must be catalogued"
            );
            assert!(ids.contains(
                "perf04/selection/member-receiver-unselected-active-receiver/objects=4,selected=0"
            ), "PERF-04 unselected member receiver as active object must be catalogued");
            assert!(ids.contains(
                "perf04/selection/nonmember-receiver-absent-active-member/objects=1024,selected=512"
            ), "PERF-04 nonmember receiver with active member must be catalogued");
            assert!(
                ids.contains("perf05/operator/operator-resolve-cold/operator=object.select_all"),
                "PERF-05 production operator resolver cell must be catalogued"
            );
            assert!(ids.contains(
                "perf05/fake-operator/fake-operator-full-executor-warm/operator=object.select_all"
            ), "PERF-05 warm fake-operator executor cell must be catalogued");
        }

        #[test]
        fn perf05_catalog_and_schedule_are_exact_without_running_a_matrix() {
            let cells: Vec<_> = native_catalog()
                .into_iter()
                .filter(|cell| cell.row == "perf05")
                .collect();
            assert_eq!(cells.len(), 20);
            for backend in ["operator", "fake-operator"] {
                let backend_cells: Vec<_> = cells
                    .iter()
                    .copied()
                    .filter(|cell| cell.workload == backend)
                    .collect();
                assert_eq!(backend_cells.len(), 10);
                assert_eq!(
                    backend_cells
                        .iter()
                        .filter(|cell| cell.variant.ends_with("-cold"))
                        .count(),
                    5
                );
                assert_eq!(
                    backend_cells
                        .iter()
                        .filter(|cell| cell.variant.ends_with("-warm"))
                        .count(),
                    5
                );
                for cell in backend_cells {
                    let plan = perf05_plan(cell).expect("declared PERF-05 cell parses");
                    assert_eq!(
                        plan.backend,
                        if backend == "operator" {
                            Perf05Backend::Real
                        } else {
                            Perf05Backend::Fake
                        }
                    );
                    assert_eq!(plan.repetitions(), if plan.warm { REPETITIONS } else { 1 });
                    assert_eq!(plan.warmups(), if plan.warm { WARMUPS } else { 0 });
                    assert_eq!(cell.dimensions, "operator=object.select_all");
                }
            }
        }

        #[test]
        fn perf05_fake_semantics_are_child_isolated() {
            if std::env::var_os("BLR_PERF05_FAKE_CHILD").is_some() {
                perf05_fake_semantics().expect("fake PERF-05 semantic proof must pass");
                return;
            }
            let executable = std::env::current_exe().expect("test executable path");
            let output = std::process::Command::new(executable)
                .args([
                    "--exact",
                    "probe::oracle_tests::perf05_fake_semantics_are_child_isolated",
                    "--nocapture",
                ])
                .env("BLR_PERF05_FAKE_CHILD", "1")
                .output()
                .expect("fake PERF-05 semantic child must start");
            assert!(
                output.status.success(),
                "fake PERF-05 semantic child failed: status={}, stdout={}, stderr={}",
                output.status,
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        }

        #[test]
        fn perf01_operation_identity_preserves_workload_and_variant() {
            let cells: Vec<_> = native_catalog()
                .into_iter()
                .filter(|cell| cell.row == "perf01")
                .collect();
            let identities: HashSet<_> = cells
                .iter()
                .map(|cell| perf01_operation_identity(cell.workload, cell.variant, cell.dimensions))
                .collect();
            assert_eq!(identities.len(), cells.len());
            assert!(
                identities.contains("BLR-PERF-01/positions-production/vertices=1024"),
                "PERF-01 positions operation identity must be stable"
            );
            assert!(
                identities.contains("BLR-PERF-01/normals-production/vertices=1024"),
                "PERF-01 normals operation identity must be stable"
            );
            assert!(
                identities
                    .contains("BLR-PERF-01/scalar-attributes-prior-list-buffer/vertices=16384"),
                "PERF-01 scalar prior-buffer operation identity must be stable"
            );
            assert!(
                identities.contains("BLR-PERF-01/vector-attributes-production/vertices=1048576"),
                "PERF-01 vector production operation identity must be stable"
            );
            assert!(
                identities.contains("BLR-PERF-01/image-read-production/size=2048"),
                "PERF-01 image-read operation identity must be stable"
            );
            assert!(
                identities.contains("BLR-PERF-01/image-write-prior-list-argument/size=512"),
                "PERF-01 prior-argument image-write identity must be stable"
            );
        }

        #[test]
        fn perf01_expected_fixtures_are_exact_and_independent() {
            assert_eq!(
                perf01_expected_mesh("positions", 4),
                [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 0.0, 1.0, 0.0]
            );
            assert_eq!(
                perf01_expected_mesh("normals", 8),
                [
                    0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0, -1.0,
                    0.0, 0.0, -1.0, 0.0, 0.0, -1.0, 0.0, 0.0, -1.0,
                ]
            );
            assert_eq!(
                perf01_expected_mesh("scalar-attributes", 2),
                [0.0, 1.0 / 251.0]
            );
            assert_eq!(
                perf01_expected_mesh("vector-attributes", 2),
                [0.0, 0.0, 0.0, 1.0 / 251.0, 0.5 / 251.0, 0.25 / 251.0]
            );
            assert_eq!(
                perf01_expected_image(4),
                [0.0, 1.0 / 251.0, 2.0 / 251.0, 3.0 / 251.0]
            );
        }

        #[test]
        fn perf01_exact_oracle_rejects_wrong_values_and_releases_buffers() {
            let expected = vec![0.0, 1.0, 2.0];
            let mut retained = Vec::new();
            perf01_retain_exact(
                &mut retained,
                &expected,
                expected.clone(),
                "production",
                "unit",
            )
            .expect("exact fixture must pass");
            assert!(
                perf01_retain_exact(
                    &mut retained,
                    &expected,
                    vec![0.0, 1.0, 3.0],
                    "candidate",
                    "unit",
                )
                .is_err(),
                "PERF-01 exact oracle must reject a wrong mesh value"
            );
            assert!(
                perf01_retain_exact(
                    &mut retained,
                    &expected,
                    vec![0.0, 1.0],
                    "candidate",
                    "unit",
                )
                .is_err(),
                "PERF-01 exact oracle must reject a truncated mesh result"
            );
            perf01_release_retained(&mut retained, expected.len(), "unit")
                .expect("owned fixture output must release");
            assert!(
                retained.is_empty(),
                "PERF-01 retained output buffers must be released"
            );
        }

        #[test]
        fn perf04_catalog_matches_declared_object_and_selection_levels() {
            assert_eq!(PERF04_OBJECT_COUNTS, &[1, 4, 16, 64, 256, 1024]);
            assert_eq!(PERF04_SELECTED_LEVELS, &[0, 1, 4, 16, 64, 256, 512]);
            assert_eq!(PERF04_DIMENSIONS.len(), 27);
            for &object_count in PERF04_OBJECT_COUNTS {
                let declared = PERF04_SELECTED_LEVELS
                    .iter()
                    .copied()
                    .filter(|selected_count| *selected_count <= object_count)
                    .count();
                let actual = PERF04_DIMENSIONS
                    .iter()
                    .filter(|dimensions| {
                        perf04_dimension_values(dimensions) == Some((object_count, 0))
                            || perf04_dimension_values(dimensions).is_some_and(
                                |(objects, selected)| {
                                    objects == object_count && selected <= object_count
                                },
                            )
                    })
                    .count();
                assert_eq!(actual, declared, "object count {object_count}");
            }
            for &dimensions in PERF04_DIMENSIONS {
                let (object_count, selected_count) =
                    perf04_dimension_values(dimensions).expect("declared dimensions parse");
                assert!(
                    PERF04_OBJECT_COUNTS.contains(&object_count),
                    "PERF-04 object count must be a declared fixture level"
                );
                assert!(
                    PERF04_SELECTED_LEVELS.contains(&selected_count),
                    "PERF-04 selected count must be a declared fixture level"
                );
                assert!(
                    selected_count <= object_count,
                    "PERF-04 selected object count cannot exceed total objects"
                );
            }
        }

        #[test]
        fn perf04_fixture_plans_and_exact_state_oracle_cover_valid_variants() {
            let mut seen_membership = HashSet::new();
            let mut seen_active = HashSet::new();
            let mut seen_receiver = HashSet::new();
            for &dimensions in PERF04_DIMENSIONS {
                let (object_count, selected_count) =
                    perf04_dimension_values(dimensions).expect("declared dimensions parse");
                for &variant in PERF04_VARIANTS {
                    let scenario = perf04_variant(variant).expect("declared variant parses");
                    if !perf04_variant_supported(object_count, selected_count, scenario) {
                        continue;
                    }
                    let plan = perf04_fixture_plan(object_count, selected_count, scenario)
                        .expect("supported fixture must produce a plan");
                    assert_eq!(plan.selected_indices.len(), selected_count);
                    assert_eq!(
                        plan.selected_indices,
                        (0..selected_count).collect::<Vec<_>>()
                    );
                    assert!(
                        plan.receiver_index
                            .is_none_or(|receiver| receiver < object_count),
                        "PERF-04 receiver index must be within the fixture"
                    );
                    assert!(
                        plan.active_index.is_none_or(|active| active < object_count),
                        "PERF-04 active object index must be within the fixture"
                    );
                    seen_membership.insert(plan.membership);
                    seen_active.insert(scenario.active);
                    seen_receiver.insert(scenario.receiver);

                    let expected = Perf04ContextState {
                        selected: plan
                            .selected_indices
                            .iter()
                            .map(|index| *index as i64)
                            .collect(),
                        active: plan.active_index.map(|index| index as i64),
                        members: (0..object_count).map(|index| index as i64).collect(),
                    };
                    perf04_assert_restored_state(&expected, &expected, dimensions, variant)
                        .expect("an unchanged context must satisfy the exact oracle");

                    let mut wrong_order = expected.clone();
                    if wrong_order.selected.len() > 1 {
                        wrong_order.selected.swap(0, 1);
                        assert!(
                            perf04_assert_restored_state(
                                &expected,
                                &wrong_order,
                                dimensions,
                                variant,
                            )
                            .is_err(),
                            "PERF-04 changed selected order must fail the restoration oracle"
                        );
                    }
                    let mut wrong_active = expected.clone();
                    wrong_active.active = Some(-1);
                    assert!(perf04_assert_restored_state(
                        &expected,
                        &wrong_active,
                        dimensions,
                        variant,
                    )
                    .is_err(), "PERF-04 changed active object must fail the restoration oracle");
                    let mut wrong_membership = expected.clone();
                    wrong_membership.members.pop();
                    assert!(
                        perf04_assert_restored_state(
                            &expected,
                            &wrong_membership,
                            dimensions,
                            variant,
                        )
                        .is_err(),
                        "PERF-04 changed object membership must fail the restoration oracle"
                    );
                }
            }
            assert_eq!(seen_membership.len(), 2);
            assert_eq!(seen_active.len(), 3);
            assert_eq!(seen_receiver.len(), 3);
        }

        #[test]
        fn perf04_fixture_boundaries_keep_only_feasible_active_cases() {
            let selected_other = perf04_variant("member-receiver-selected-active-other")
                .expect("selected-other variant");
            assert!(
                perf04_variant_supported(4, 1, selected_other),
                "PERF-04 selected-other variant requires another object"
            );
            assert!(
                !perf04_variant_supported(1, 1, selected_other),
                "PERF-04 selected-other variant is infeasible with one selected object"
            );

            let unselected_receiver = perf04_variant("member-receiver-unselected-active-receiver")
                .expect("unselected receiver variant");
            assert!(
                perf04_variant_supported(1, 0, unselected_receiver),
                "PERF-04 unselected receiver variant is feasible with no selection"
            );
            assert!(
                !perf04_variant_supported(1, 1, unselected_receiver),
                "PERF-04 unselected receiver variant is infeasible when all are selected"
            );

            let unselected_other = perf04_variant("member-receiver-unselected-active-other")
                .expect("unselected-other variant");
            assert!(
                perf04_variant_supported(4, 0, unselected_other),
                "PERF-04 unselected-other variant requires multiple objects"
            );
            assert!(
                !perf04_variant_supported(1, 0, unselected_other),
                "PERF-04 unselected-other variant is infeasible with one object"
            );

            let nonmember_active = perf04_variant("nonmember-receiver-absent-active-member")
                .expect("nonmember active-member variant");
            assert!(
                perf04_variant_supported(1, 0, nonmember_active),
                "PERF-04 nonmember receiver may coexist with an active member in a singleton fixture"
            );
            assert!(
                perf04_variant_supported(1024, 512, nonmember_active),
                "PERF-04 nonmember receiver supports the largest declared fixture"
            );

            let plan = perf04_fixture_plan(4, 0, unselected_other)
                .expect("zero-selected unselected-other plan");
            assert_eq!(plan.receiver_index, Some(0));
            assert_eq!(plan.active_index, Some(1));
            let plan =
                perf04_fixture_plan(4, 0, nonmember_active).expect("nonmember active-member plan");
            assert_eq!(plan.receiver_index, None);
            assert_eq!(plan.active_index, Some(0));
        }

        #[test]
        fn native_cell_selection_is_one_exact_case() {
            let args = [
                "--cell".to_owned(),
                "perf03/bmesh/retention-faces/grid=256,K=8".to_owned(),
            ];
            let Command::Cell(cell) = parse_args(&args).expect("known cell must parse") else {
                panic!("--cell must select a native cell");
            };
            assert_eq!(cell.row, "perf03");
            assert_eq!(cell.workload, "bmesh");
            assert_eq!(cell.variant, "retention-faces");
            assert_eq!(cell.dimensions, "grid=256,K=8");
            assert!(
                selected_fixture(Some(cell), "perf03", "bmesh", "grid=256,K=8"),
                "PERF-03 selected cell must match its exact dimensions"
            );
            assert!(
                !selected_fixture(Some(cell), "perf03", "bmesh", "grid=512,K=8"),
                "PERF-03 selected cell must reject different dimensions"
            );
            assert!(
                selected_variant(Some(cell), "bmesh", "retention-faces"),
                "PERF-03 selected variant must match the requested BMesh operation"
            );
            assert!(
                !selected_variant(Some(cell), "bmesh", "snapshot-faces"),
                "PERF-03 selected variant must reject a different BMesh operation"
            );
        }

        #[test]
        fn native_cli_rejects_bad_or_ambiguous_arguments() {
            let bad_arguments = [
                vec!["perf01"],
                vec!["--cell"],
                vec!["--cell", "unknown"],
                vec![
                    "--cell",
                    "perf01/positions/production/vertices=1024",
                    "--cell",
                    "perf01/positions/production/vertices=1024",
                ],
                vec!["--list-cells", "perf03", "extra"],
                vec!["--list-cells", "perf06"],
                vec!["--list-cells", "--list-cells"],
            ];
            for raw in bad_arguments {
                let args: Vec<String> = raw.into_iter().map(str::to_owned).collect();
                assert!(parse_args(&args).is_err(), "arguments must fail: {args:?}");
            }
            assert_eq!(
                parse_args(&["perf06".to_owned()]),
                Ok(Command::Row("perf06"))
            );
            assert_eq!(
                parse_args(&["perf07".to_owned()]),
                Ok(Command::Row("perf07"))
            );
        }

        #[test]
        fn native_cell_listing_is_deterministic_and_environment_free() {
            let args = vec!["--list-cells".to_owned(), "perf03".to_owned()];
            assert_eq!(parse_args(&args), Ok(Command::List(Some("perf03"))));
            let first = listed_cell_ids(Some("perf03"));
            let second = listed_cell_ids(Some("perf03"));
            assert_eq!(first, second);
            assert_eq!(first.len(), 54);
            assert_eq!(
                first.first().map(String::as_str),
                Some("perf03/bmesh/snapshot-verts/grid=64")
            );
            assert_eq!(
                first.last().map(String::as_str),
                Some("perf03/bmesh/retention-faces/grid=512,K=8")
            );
        }

        #[test]
        fn perf06_runtime_child_result_requires_exact_marker() {
            assert!(
                perf06_runtime_proof_ok(Some(0), PERF06_RUNTIME_MARKER),
                "PERF-06 successful runtime child must emit the exact marker"
            );
            assert!(
                perf06_runtime_proof_ok(Some(0), &format!("{PERF06_RUNTIME_MARKER}\n")),
                "PERF-06 runtime proof must allow a trailing newline after the exact marker"
            );
            assert!(
                !perf06_runtime_proof_ok(Some(0), "other"),
                "PERF-06 runtime proof must reject a different marker"
            );
            assert!(
                !perf06_runtime_proof_ok(Some(0), ""),
                "PERF-06 runtime proof must reject an empty marker"
            );
            assert!(
                !perf06_runtime_proof_ok(Some(1), PERF06_RUNTIME_MARKER),
                "PERF-06 runtime proof must reject a failed child status"
            );
            assert!(
                !perf06_runtime_proof_ok(None, PERF06_RUNTIME_MARKER),
                "PERF-06 runtime proof must reject a missing child status"
            );
        }

        #[test]
        fn perf03_oracle_accepts_exact_kind_counts_and_retained_aggregates() {
            for (n, expected) in [
                (
                    64,
                    ElementCounts {
                        vertices: 4096,
                        edges: 8064,
                        faces: 3969,
                    },
                ),
                (
                    256,
                    ElementCounts {
                        vertices: 65536,
                        edges: 130560,
                        faces: 65025,
                    },
                ),
                (
                    512,
                    ElementCounts {
                        vertices: 262144,
                        edges: 523264,
                        faces: 261121,
                    },
                ),
            ] {
                assert_eq!(perf03_expected_grid_counts(n), expected);
                for kind in Perf03Kind::ALL {
                    let counts = kind.expected_snapshot(n);
                    perf03_assert_counts(n, kind, counts, "unit")
                        .expect("exact kind counts must pass");
                    for &retained in PERF03_RETAINED {
                        assert_eq!(
                            retained * kind.expected_count(n),
                            retained * (counts.vertices + counts.edges + counts.faces),
                            "retention checksum must stay within one element kind"
                        );
                    }
                }
            }
        }

        #[test]
        fn perf03_oracle_rejects_wrong_kind_and_wrong_count() {
            let n = 64;
            let vertex_counts = Perf03Kind::Verts.expected_snapshot(n);
            assert!(
                perf03_assert_counts(n, Perf03Kind::Edges, vertex_counts, "wrong-kind").is_err(),
                "a vertex snapshot must not satisfy the edge oracle"
            );

            let mut wrong_count = vertex_counts;
            wrong_count.vertices -= 1;
            assert!(
                perf03_assert_counts(n, Perf03Kind::Verts, wrong_count, "wrong-count").is_err(),
                "a one-element count mismatch must fail the exact oracle"
            );
        }

        #[test]
        fn perf03_oracle_keeps_unavailable_memory_as_null() {
            assert_eq!(perf03_optional_number(None), "null");
            assert_eq!(perf03_optional_number(Some(0)), "0");
        }

        /// Run a cache oracle in a new process. The generation registry is intentionally
        /// process-global, so an ordinary parallel test harness could otherwise make map-length
        /// assertions depend on another test's setup or cleanup.
        fn run_in_fresh_test_process(test_name: &str, child_marker: &str) -> bool {
            if std::env::var_os(child_marker).is_some() {
                return true;
            }

            let test_executable =
                std::env::current_exe().expect("test executable path must be available");
            let output = std::process::Command::new(test_executable)
                .args(["--exact", test_name, "--nocapture"])
                .env(child_marker, "1")
                .output()
                .expect("spawn isolated PERF-06 oracle test");
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let passed_summary = "test result: ok. 1 passed; 0 failed;";
            let summary_count =
                stdout.matches(passed_summary).count() + stderr.matches(passed_summary).count();
            assert!(
                output.status.success() && summary_count == 1,
                "isolated PERF-06 oracle did not run exactly one passing test: status={:?},\nstdout:\n{stdout}\nstderr:\n{stderr}",
                output.status
            );
            false
        }

        #[test]
        fn perf06_held_identity_reuses_one_generation_cell() {
            if !run_in_fresh_test_process(
                "probe::oracle_tests::perf06_held_identity_reuses_one_generation_cell",
                "BLR_PERF06_HELD_IDENTITY_CHILD",
            ) {
                return;
            }

            perf06::clear().expect("PERF-06 cache clear must succeed");
            let first = perf06::acquire_held(11, 22, 33, 0)
                .expect("first held PERF-06 acquisition must succeed");
            let second = perf06::acquire_held(11, 22, 33, 0)
                .expect("second held PERF-06 acquisition must succeed");
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                1
            );
            assert_eq!(perf06::generation_of(&first), 0);
            assert_eq!(
                perf06::generation_of(&second),
                perf06::generation_of(&first),
                "same held identity must return the same generation cell"
            );

            perf06::invalidate_node(11, 22, 33).expect("held node invalidation must succeed");
            assert_eq!(perf06::generation_of(&first), 1);
            assert_eq!(perf06::generation_of(&second), 1);
            // Node invalidation also retires the cell, because Blender may hand the removed node's
            // address to a replacement: reacquisition replaces the entry with a fresh cell.
            let after_invalidation = perf06::acquire_held(11, 22, 33, 0)
                .expect("reacquisition after invalidation must succeed");
            assert_eq!(perf06::generation_of(&after_invalidation), 0);
            assert_eq!(perf06::generation_of(&first), 1);
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                1
            );
            drop(after_invalidation);
            drop(second);
            drop(first);
            perf06::clear().expect("PERF-06 cache clear must succeed");
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                0
            );
        }

        #[test]
        fn perf06_epoch_owner_attribute_identities_are_independent() {
            if !run_in_fresh_test_process(
                "probe::oracle_tests::perf06_epoch_owner_attribute_identities_are_independent",
                "BLR_PERF06_IDENTITY_CHILD",
            ) {
                return;
            }

            perf06::clear().expect("PERF-06 cache clear must succeed");
            let target_bundle = perf06::acquire_held(41, 42, 43, 0)
                .expect("target bundle acquisition must succeed");
            let target_input =
                perf06::acquire_held(41, 42, 43, 1).expect("target input acquisition must succeed");
            let different_epoch = perf06::acquire_held(44, 42, 43, 0)
                .expect("different epoch acquisition must succeed");
            let different_owner = perf06::acquire_held(41, 45, 43, 0)
                .expect("different owner acquisition must succeed");
            let different_pointer = perf06::acquire_held(41, 42, 46, 0)
                .expect("different pointer acquisition must succeed");
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                5
            );
            for handle in [
                &target_bundle,
                &target_input,
                &different_epoch,
                &different_owner,
                &different_pointer,
            ] {
                assert_eq!(perf06::generation_of(handle), 0);
            }

            perf06::invalidate_node(41, 42, 43).expect("target invalidation must succeed");
            assert_eq!(perf06::generation_of(&target_bundle), 1);
            assert_eq!(perf06::generation_of(&target_input), 1);
            assert_eq!(perf06::generation_of(&different_epoch), 0);
            assert_eq!(perf06::generation_of(&different_owner), 0);
            assert_eq!(perf06::generation_of(&different_pointer), 0);
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                5
            );

            drop(different_pointer);
            drop(different_owner);
            drop(different_epoch);
            drop(target_input);
            drop(target_bundle);
            perf06::clear().expect("PERF-06 cache clear must succeed");
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                0
            );
        }

        #[test]
        fn perf06_node_invalidation_changes_target_collections_only() {
            if !run_in_fresh_test_process(
                "probe::oracle_tests::perf06_node_invalidation_changes_target_collections_only",
                "BLR_PERF06_INVALIDATION_CHILD",
            ) {
                return;
            }

            perf06::clear().expect("PERF-06 cache clear must succeed");
            let target_a = perf06::acquire_held(51, 52, 53, 0)
                .expect("target collection acquisition must succeed");
            let target_b = perf06::acquire_held(51, 52, 53, 5)
                .expect("second target collection acquisition must succeed");
            let unrelated = perf06::acquire_held(51, 52, 54, 0)
                .expect("unrelated collection acquisition must succeed");
            let different_document = perf06::acquire_held(55, 52, 53, 0)
                .expect("different document acquisition must succeed");

            perf06::invalidate_node(51, 52, 53).expect("target invalidation must succeed");
            assert_eq!(perf06::generation_of(&target_a), 1);
            assert_eq!(perf06::generation_of(&target_b), 1);
            assert_eq!(perf06::generation_of(&unrelated), 0);
            assert_eq!(perf06::generation_of(&different_document), 0);
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                4
            );

            perf06::invalidate_node(51, 52, 53).expect("repeated target invalidation must succeed");
            assert_eq!(perf06::generation_of(&target_a), 2);
            assert_eq!(perf06::generation_of(&target_b), 2);
            assert_eq!(perf06::generation_of(&unrelated), 0);
            assert_eq!(perf06::generation_of(&different_document), 0);

            drop(different_document);
            drop(unrelated);
            drop(target_b);
            drop(target_a);
            perf06::clear().expect("PERF-06 cache clear must succeed");
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                0
            );
        }

        #[test]
        fn perf06_lazy_sweep_removes_exact_dead_entries_and_cleans_up() {
            if !run_in_fresh_test_process(
                "probe::oracle_tests::perf06_lazy_sweep_removes_exact_dead_entries_and_cleans_up",
                "BLR_PERF06_SWEEP_CHILD",
            ) {
                return;
            }

            perf06::clear().expect("PERF-06 cache clear must succeed");
            let live = perf06::acquire_held(61, 62, 63, 0)
                .expect("live collection acquisition must succeed");
            let mut dead = Vec::new();
            for pointer in 100..104 {
                dead.push(
                    perf06::acquire_held(61, 62, pointer, 0)
                        .expect("dead collection acquisition must succeed"),
                );
            }
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                5
            );
            drop(dead);

            // Removal is lazy: dropping the last strong references does not mutate the map.
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                5
            );
            let sweep_entry = perf06::acquire_held(61, 62, 200, 0)
                .expect("sweep collection acquisition must succeed");
            assert_eq!(perf06::generation_of(&live), 0);
            assert_eq!(perf06::generation_of(&sweep_entry), 0);
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                2,
                "one miss must remove all four dead entries and retain live plus new entry"
            );

            // Reusing an identity removed by that sweep creates a fresh generation cell rather
            // than recovering a hidden stale entry.
            let revived = perf06::acquire_held(61, 62, 100, 0)
                .expect("revived collection acquisition must succeed");
            assert_eq!(perf06::generation_of(&revived), 0);
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                3
            );
            drop(sweep_entry);
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                3
            );

            drop(revived);
            drop(live);
            let final_entry = perf06::acquire_held(61, 62, 201, 0)
                .expect("final collection acquisition must succeed");
            assert_eq!(perf06::generation_of(&final_entry), 0);
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                1,
                "the next miss must remove every dead entry left after the first sweep"
            );
            drop(final_entry);
            perf06::clear().expect("PERF-06 cache clear must succeed");
            assert_eq!(
                perf06::map_len().expect("PERF-06 map length must be readable"),
                0
            );
        }

        #[test]
        fn perf02_oracle_rejects_wrong_values_and_order_with_equal_lengths() {
            let expected = vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]];
            let candidates = [
                vec![vec![0, 1, 2, 5], vec![4, 5, 6, 7]],
                vec![vec![0, 3, 2, 1], vec![4, 5, 6, 7]],
                vec![expected[1].clone(), expected[0].clone()],
            ];

            for candidate in candidates {
                assert!(
                    perf02_assert_matches(
                        &expected,
                        &candidate,
                        2,
                        4,
                        8,
                        "fixture-candidate",
                        "unit"
                    )
                    .is_err(),
                    "equal-length wrong values or order must fail the exact oracle"
                );
            }
        }

        #[test]
        fn perf02_oracle_accepts_exact_order_winding_lengths_and_bounds() {
            let expected = vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]];
            assert!(
                perf02_assert_matches(&expected, &expected, 2, 4, 8, "candidate", "unit").is_ok(),
                "PERF-02 face oracle must accept exact order, winding, lengths, and bounds"
            );
        }

        #[test]
        fn perf02_oracle_rejects_malformed_lengths_and_bounds() {
            let expected = vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]];
            let wrong_lengths = vec![vec![0, 1, 2], vec![4, 5, 6, 7, 0]];
            assert!(
                perf02_assert_matches(&expected, &wrong_lengths, 2, 4, 8, "candidate", "unit")
                    .is_err(),
                "PERF-02 face oracle must reject malformed face lengths"
            );

            let out_of_bounds = vec![vec![0, 1, 2, 8], vec![4, 5, 6, 7]];
            assert!(
                perf02_assert_matches(&expected, &out_of_bounds, 2, 4, 8, "candidate", "unit")
                    .is_err(),
                "PERF-02 face oracle must reject out-of-bounds vertex indices"
            );
        }

        #[test]
        fn perf02_expected_fixture_is_independent_and_uses_canonical_dimensions() {
            assert_eq!(PERF02_CELLS.len(), 5);
            assert_eq!(
                native_catalog()
                    .iter()
                    .filter(|cell| cell.row == "perf02")
                    .count(),
                15
            );
            assert_eq!(
                perf02_expected_indices(2, 4).expect("small fixture must build"),
                vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]]
            );
            assert_eq!(
                perf02_fixture_faces(2, 4),
                vec![vec![0, 1, 2, 3], vec![4, 5, 6, 7]]
            );
            assert_eq!(
                format!(
                    "polygons={},corners={}",
                    PERF02_CELLS[0].0, PERF02_CELLS[0].1
                ),
                "polygons=256,corners=32"
            );
        }

        #[test]
        fn perf02_cleanup_refuses_foreign_identity_and_pairs_failures() {
            assert!(
                perf02_require_identity(17, Some(17), "mesh").is_ok(),
                "PERF-02 mesh cleanup must accept the matching identity"
            );
            assert!(
                perf02_require_identity(17, Some(18), "mesh").is_err(),
                "PERF-02 mesh cleanup must reject a foreign identity"
            );
            assert!(
                perf02_require_identity(17, None, "mesh").is_err(),
                "PERF-02 mesh cleanup must reject a missing identity"
            );

            let paired = perf02_join_cleanup(
                Err("setup failed".to_owned()),
                Err("cleanup failed".to_owned()),
            )
            .expect_err("both failures must be retained");
            assert_eq!(
                paired,
                "PERF-02 primary failure: setup failed; cleanup failure: cleanup failed"
            );
        }

        #[test]
        fn perf02_cleanup_checks_fake_collection_identity_count_and_absence() {
            Python::initialize();
            Python::attach(|py| -> PyResult<()> {
                let globals = PyDict::new(py);
                let source = std::ffi::CString::new(
                    "class FakeMesh:\n    def __init__(self, pointer, name): self.pointer, self.name = pointer, name\n    def as_pointer(self): return self.pointer\nclass FakeMeshes:\n    def __init__(self, items, mode='success'):\n        self.items, self.mode, self.remove_calls = list(items), mode, 0\n    def __len__(self): return len(self.items)\n    def get(self, name):\n        return next((item for item in self.items if item.name == name), None)\n    def remove(self, mesh, do_unlink=False):\n        self.remove_calls += 1\n        if self.mode == 'raise': raise RuntimeError('remove failed')\n        if self.mode == 'retain': return\n        self.items.remove(mesh)\n        if self.mode == 'count': self.items.extend([FakeMesh(300, 'foreign.0'), FakeMesh(301, 'foreign.1')])\nsuccess_target = FakeMesh(101, 'target')\nsuccess_meshes = FakeMeshes([success_target, FakeMesh(202, 'foreign')])\nforeign_target = FakeMesh(101, 'target')\nforeign_meshes = FakeMeshes([FakeMesh(202, 'target')])\nraise_target = FakeMesh(101, 'target')\nraise_meshes = FakeMeshes([raise_target], 'raise')\ncount_target = FakeMesh(101, 'target')\ncount_meshes = FakeMeshes([count_target], 'count')\nabsence_target = FakeMesh(101, 'target')\nabsence_meshes = FakeMeshes([absence_target], 'retain')\n",
                )
                .expect("fake cleanup source has no interior NUL");
                py.run(source.as_c_str(), Some(&globals), None)?;
                py.run(
                    c"FakeMeshes.__iter__ = lambda self: iter(self.items)",
                    Some(&globals),
                    None,
                )?;

                let get = |name: &str| -> Bound<'_, PyAny> {
                    globals
                        .get_item(name)
                        .expect("fake cleanup global lookup")
                        .expect("fake cleanup global exists")
                };
                let success_meshes = get("success_meshes");
                let success = perf02_remove_mesh(
                    py,
                    &success_meshes,
                    get("success_target").unbind(),
                    1,
                    Some("target"),
                    Some(101),
                );
                assert!(success.is_ok(), "success cleanup failed: {success:?}");
                assert_eq!(success_meshes.len()?, 1);
                assert!(success_meshes
                    .call_method1(intern!(py, "get"), ("target",))?
                    .is_none(), "PERF-02 successful cleanup must remove the target mesh");
                assert_eq!(
                    success_meshes
                        .getattr(intern!(py, "remove_calls"))?
                        .extract::<usize>()?,
                    1
                );

                let foreign_meshes = get("foreign_meshes");
                assert!(perf02_remove_mesh(
                    py,
                    &foreign_meshes,
                    get("foreign_target").unbind(),
                    0,
                    Some("target"),
                    Some(101),
                )
                .is_err(), "PERF-02 cleanup must reject a foreign mesh identity");
                assert_eq!(foreign_meshes.len()?, 1);
                assert_eq!(
                    foreign_meshes
                        .getattr(intern!(py, "remove_calls"))?
                        .extract::<usize>()?,
                    0
                );

                let raise_meshes = get("raise_meshes");
                assert!(perf02_remove_mesh(
                    py,
                    &raise_meshes,
                    get("raise_target").unbind(),
                    0,
                    Some("target"),
                    Some(101),
                )
                .is_err(), "PERF-02 cleanup must reject a removal operation that raises");
                assert_eq!(raise_meshes.len()?, 1);
                assert!(!raise_meshes
                    .call_method1(intern!(py, "get"), ("target",))?
                    .is_none(), "PERF-02 failed removal must leave the target mesh present");
                assert_eq!(
                    raise_meshes
                        .getattr(intern!(py, "remove_calls"))?
                        .extract::<usize>()?,
                    1
                );

                let count_meshes = get("count_meshes");
                assert!(perf02_remove_mesh(
                    py,
                    &count_meshes,
                    get("count_target").unbind(),
                    0,
                    Some("target"),
                    Some(101),
                )
                .is_err(), "PERF-02 cleanup must reject an unexpected collection count");
                assert_eq!(count_meshes.len()?, 2);

                let absence_meshes = get("absence_meshes");
                assert!(perf02_remove_mesh(
                    py,
                    &absence_meshes,
                    get("absence_target").unbind(),
                    0,
                    Some("target"),
                    Some(101),
                )
                .is_err(), "PERF-02 cleanup must reject a target that remains in the collection");
                assert_eq!(absence_meshes.len()?, 1);
                assert!(!absence_meshes
                    .call_method1(intern!(py, "get"), ("target",))?
                    .is_none(), "PERF-02 failed absence check must leave the target mesh present");
                Ok(())
            })
            .expect("fake cleanup paths must execute without Python errors");
        }

        #[test]
        fn perf07_oracle_preserves_duplicate_and_missing_requested_names() {
            let available = vec!["Present".to_owned(), "Present".to_owned()];
            let requested = [
                "Missing.0",
                "Present",
                "Missing.0",
                "Missing.1",
                "Present",
                "Missing.1",
            ];
            let expected = perf07_expected_missing(&requested, &available);
            assert_eq!(
                expected,
                ["Missing.0", "Missing.0", "Missing.1", "Missing.1"]
            );

            let production = perf07::baseline(&requested, &available);
            perf07_assert_matches(&expected, &production, "unit", "production")
                .expect("production must preserve ordered duplicate missing names");
            let prior = perf07::prior_nested_scan(&requested, &available);
            perf07_assert_matches(&expected, &prior, "unit", "prior-nested-scan")
                .expect("prior implementation must preserve ordered duplicate missing names");
        }

        #[test]
        fn perf07_oracle_rejects_wrong_values_and_order_with_equal_lengths() {
            let expected = ["Missing.0", "Missing.1"];
            for candidate in [["Missing.2", "Missing.1"], ["Missing.1", "Missing.0"]] {
                assert!(
                    perf07_assert_matches(&expected, &candidate, "unit", "candidate").is_err(),
                    "equal-length wrong values or order must fail the exact oracle"
                );
            }
        }

        #[test]
        fn perf07_fixture_checksums_match_cross_language_values() {
            for (count, expected_checksum) in [
                (16, 0x412c_099a_05ba_7a71usize),
                (64, 0xe8bc_1c8f_0377_c0bdusize),
                (256, 0xd758_9edd_8775_fcd1usize),
                (1024, 0xf58a_c974_c6a3_f27dusize),
                (4096, 0x61a1_f34d_91a2_b721usize),
            ] {
                let (available, requested) = perf07_fixture(count, count, "all-missing");
                let requested_refs: Vec<&str> = requested.iter().map(String::as_str).collect();
                let expected = perf07_expected_missing(&requested_refs, &available);
                assert_eq!(expected, requested_refs);
                assert_eq!(perf07_content_checksum(&expected), expected_checksum);
            }

            let empty_checksum = 0xcbf2_9ce4_8422_2325usize;
            for &(available_count, requested_count) in PERF07_CELLS {
                for ordering in ["front-hit", "tail-hit"] {
                    let (available, requested) =
                        perf07_fixture(available_count, requested_count, ordering);
                    let requested_refs: Vec<&str> = requested.iter().map(String::as_str).collect();
                    let expected = perf07_expected_missing(&requested_refs, &available);
                    assert!(
                        expected.is_empty(),
                        "{ordering} must contain only available names"
                    );
                    assert_eq!(perf07_content_checksum(&expected), empty_checksum);
                }
            }
        }

        #[test]
        fn perf07_production_error_oracle_checks_exact_order_and_success() {
            let available = vec!["Present".to_owned()];
            assert!(
                perf07_assert_validation(&[], &available, &[]).is_ok(),
                "PERF-07 missing-name oracle must accept an empty request"
            );
            assert!(
                perf07_assert_validation(&["Present"], &available, &[]).is_ok(),
                "PERF-07 missing-name oracle must accept an available requested name"
            );
            let requested = ["Missing.1", "Present", "Missing.0", "Missing.1"];
            let expected = ["Missing.1", "Missing.0", "Missing.1"];
            assert!(
                perf07_assert_validation(&requested, &available, &expected).is_ok(),
                "PERF-07 missing-name oracle must preserve exact duplicate order"
            );
            assert!(
                perf07_assert_validation(&requested, &available, &[]).is_err(),
                "PERF-07 missing-name oracle must reject an omitted missing name"
            );
            assert!(
                perf07_assert_validation(
                    &requested,
                    &available,
                    &["Missing.0", "Missing.1", "Missing.1"],
                )
                .is_err(),
                "PERF-07 missing-name oracle must reject the wrong duplicate order"
            );
        }

        #[test]
        fn perf07_checksum_is_deterministic_and_content_ordered() {
            let ordered = ["Missing.0", "Missing.1"];
            assert_eq!(
                perf07_content_checksum(&ordered),
                0x1dd8_0d57_5264_65f0usize
            );
            assert_ne!(
                perf07_content_checksum(&ordered),
                perf07_content_checksum(&["Missing.1", "Missing.0"])
            );
            assert_ne!(
                perf07_content_checksum(&ordered),
                perf07_content_checksum(&["Missing.0", "Missing.2"])
            );
        }
    }
}
