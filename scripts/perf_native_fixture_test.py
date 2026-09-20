#!/usr/bin/env python3
"""Mock native orchestration: no Docker, Cargo, Blender or measurement is executed."""

import argparse
import contextlib
import hashlib
import io
import json
import os
import subprocess
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import perf_native
from perf_samples_fixture_test import REVISION, fixture_samples

IMAGE = "sha256:" + "b" * 64
ALLOCATOR_REPORT = (
    "Error: Not freed memory blocks: 28299, total unfreed memory 6.298080 MB"
)


class FakeCommands:
    def __init__(self, failure=None):
        self.failure = failure
        self.commands = []
        self.containers = []
        self.docker_environments = []

    def __call__(self, command, **kwargs):
        self.commands.append(command)
        if (
            command
            and command[0] in {"docker", "sudo"}
            and kwargs.get("env") is not None
        ):
            self.docker_environments.append(kwargs["env"])
        stdout = ""
        code = 0
        if command == ["id", "-nG"]:
            stdout = "users docker"
        elif command[:3] == ["git", "rev-parse", "HEAD"]:
            stdout = REVISION
        elif command[:2] == ["git", "status"]:
            stdout = " M tracked.txt" if self.failure == "dirty" else ""
        elif command == ["docker", "context", "show"]:
            stdout = (
                "remote\n" if self.failure == "context-not-default" else "default\n"
            )
        elif command == [
            "docker",
            "context",
            "inspect",
            "--format",
            "{{json .}}",
            "default",
        ]:
            host = (
                "tcp://remote.example:2375"
                if self.failure == "remote-endpoint"
                else "unix:///var/run/docker.sock"
            )
            context = {
                "Name": "default",
                "Endpoints": {"docker": {"Host": host}},
            }
            stdout = (
                json.dumps([context, context])
                if self.failure == "ambiguous-endpoint"
                else json.dumps(context)
            )
        elif command == ["docker", "version", "--format", "{{json .}}"]:
            stdout = json.dumps(
                {
                    "Client": {"Version": "29.8.1"},
                    "Server": {"Version": "29.8.1"},
                }
            )
        elif command == ["docker", "info", "--format", "{{json .}}"]:
            daemon = {
                "ID": "daemon-fixture-id",
                "Name": "fixture-daemon",
                "OSType": "linux",
                "Architecture": "amd64",
                "ServerVersion": "29.8.1",
            }
            if self.failure == "daemon-identity":
                daemon.pop("ID")
            if self.failure == "daemon-version":
                daemon["ServerVersion"] = "29.8.2"
            if self.failure == "daemon-os":
                daemon["OSType"] = "windows"
            if self.failure == "daemon-architecture":
                daemon["Architecture"] = "arm64"
            stdout = json.dumps(daemon)
        elif command[:3] == ["docker", "image", "inspect"]:
            stdout = json.dumps(
                [
                    {
                        "Id": IMAGE,
                        "Os": "linux",
                        "Architecture": "amd64",
                        "RepoDigests": [],
                    }
                ]
            )
        elif command[:2] == ["git", "archive"]:
            archive = Path(
                next(
                    arg.removeprefix("--output=")
                    for arg in command
                    if arg.startswith("--output=")
                )
            )
            with tarfile.open(archive, "w") as output:
                for path, contents in {
                    "crates/blr_sys/generated/blr.rs": b"synthetic generated source",
                    ".docker/run.bash": b"synthetic wrapper; never executed",
                }.items():
                    member = tarfile.TarInfo(path)
                    member.size = len(contents)
                    output.addfile(member, io.BytesIO(contents))
        elif command[:3] == ["docker", "container", "ls"]:
            stdout = "leftover" if self.failure == "cleanup" else ""
            code = 69 if self.failure == "cleanup-query" else 0
        elif command[0].endswith("/.docker/run.bash"):
            environment = kwargs["env"]
            self.containers.append((command, environment))
            binds = [
                command[index + 1] for index, arg in enumerate(command) if arg == "-v"
            ]
            artifact = Path(
                next(
                    bind.removesuffix(":/artifacts:rw")
                    for bind in binds
                    if bind.endswith(":/artifacts:rw")
                )
            )
            script = command[command.index("-c") + 1]
            if script == perf_native.BUILD:
                target = artifact / "target/release/examples"
                target.mkdir(parents=True)
                (target / "perf_probe").write_bytes(b"synthetic probe; never executed")
                (artifact / "runtime.txt").write_text(
                    "Linux fixture 6.0 x86_64\n"
                    "CPU_MODEL=fixture CPU\n"
                    "uid=1001\n"
                    "rustc 1.92.0\n"
                    "cargo 1.92.0\n"
                    "Python 3.13.0\n"
                )
                code = 37 if self.failure == "build" else 0
            elif script == perf_native.LIST:
                row = command[-1]
                cells = list(perf_native.perf_samples.native_cells(row))
                if self.failure == "catalog":
                    cells[-1] = cells[0]
                if self.failure == "wrong-catalog-row":
                    cells = list(perf_native.perf_samples.native_cells("perf03"))
                (artifact / "catalog.txt").write_text("\n".join(cells) + "\n")
            elif script == perf_native.CELL:
                revision, cell = command[-2:]
                if revision != REVISION:
                    raise AssertionError("wrong source revision")
                if self.failure != "cell-runtime-metadata":
                    (artifact / "runtime.txt").write_text(
                        "Linux fixture 6.0 x86_64\n"
                        "CPU_MODEL=fixture CPU\n"
                        "uid=1001\n"
                        "rustc 1.92.0\n"
                        "cargo 1.92.0\n"
                        "Python 3.13.0\n"
                        f"BLR_PERF_REVISION={revision}\n"
                        "BLR_PERF_DIRTY=0\n"
                    )
                if self.failure in {"cpu-unavailable", "python-unavailable"}:
                    runtime_file = artifact / "runtime.txt"
                    runtime_file.write_text(
                        runtime_file.read_text().replace(
                            (
                                "CPU_MODEL=fixture CPU"
                                if self.failure == "cpu-unavailable"
                                else "Python 3.13.0"
                            ),
                            (
                                "CPU_MODEL=unavailable"
                                if self.failure == "cpu-unavailable"
                                else "Python unavailable"
                            ),
                        )
                    )
                row, workload, variant, dimensions = cell.split("/")
                if row == "perf01":
                    samples = [
                        sample
                        for sample in fixture_samples(row)
                        if (
                            sample["row"] == "BLR-PERF-01"
                            and sample["variant"]
                            == perf_native.perf_samples.perf01_operation_variant(
                                workload, variant
                            )
                            and sample["cell"] == dimensions
                        )
                        or (
                            sample["row"] == "BLR-PERF-01-observation"
                            and sample["workload"] == workload
                            and sample["variant"] == variant
                            and sample["cell"] == dimensions
                        )
                    ]
                else:
                    samples = [
                        sample
                        for sample in fixture_samples(row)
                        if (sample["variant"], sample["cell"]) == (variant, dimensions)
                    ]
                if self.failure in {"probe", "incomplete"}:
                    samples = samples[:1]
                if self.failure == "unavailable":
                    samples[0]["vm_rss_kb"] = None
                if self.failure == "unavailable-observation":
                    observation = next(
                        (
                            sample
                            for sample in samples
                            if sample["row"] == "BLR-PERF-01-observation"
                        ),
                        None,
                    )
                    if observation is None:
                        samples[0]["vm_rss_kb"] = None
                    else:
                        observation["rss_after_cleanup_kb"] = None
                if self.failure == "wrong-cell":
                    samples[0]["variant"] = (
                        "wrong" if row == "perf01" else "subset-faces"
                    )
                if self.failure == "wrong-identity":
                    samples[0]["revision"] = "b" * 40
                if self.failure == "wrong-sample-row":
                    samples[0]["row"] = "BLR-PERF-03"
                if (
                    self.failure == "cold-overcount"
                    and row == "perf05"
                    and variant.endswith("-cold")
                ):
                    extra = dict(samples[0])
                    extra["repetition"] = 1
                    samples.append(extra)
                (artifact / "stdout.log").write_text(
                    "\n".join(json.dumps(sample) for sample in samples) + "\n"
                )
                raw = artifact / "stdout.log"
                if self.failure == "allocator-report":
                    raw.write_text(raw.read_text() + ALLOCATOR_REPORT + "\n")
                elif self.failure == "unknown-stdout":
                    raw.write_text(
                        raw.read_text() + "Error: unexpected runtime failure\n"
                    )
                (artifact / "stderr.log").write_text("synthetic stderr\n")
                code = 43 if self.failure == "probe" else 0
            elif script == perf_native.ROW:
                revision, row = command[-2:]
                if revision != REVISION or row not in {"perf06", "perf07"}:
                    raise AssertionError("wrong host-row arguments")
                if self.failure != "row-runtime-metadata":
                    (artifact / "runtime.txt").write_text(
                        "Linux fixture 6.0 x86_64\n"
                        "CPU_MODEL=fixture CPU\n"
                        "uid=1001\n"
                        "rustc 1.92.0\n"
                        "cargo 1.92.0\n"
                        "Python 3.13.0\n"
                        f"BLR_PERF_REVISION={revision}\n"
                        "BLR_PERF_DIRTY=0\n"
                    )
                if self.failure in {"cpu-unavailable", "python-unavailable"}:
                    runtime_file = artifact / "runtime.txt"
                    runtime_file.write_text(
                        runtime_file.read_text().replace(
                            (
                                "CPU_MODEL=fixture CPU"
                                if self.failure == "cpu-unavailable"
                                else "Python 3.13.0"
                            ),
                            (
                                "CPU_MODEL=unavailable"
                                if self.failure == "cpu-unavailable"
                                else "Python unavailable"
                            ),
                        )
                    )
                samples = fixture_samples(row)
                if self.failure in {"row-probe", "incomplete"}:
                    samples = samples[:1]
                if self.failure == "row-wrong-identity":
                    samples[0]["revision"] = "b" * 40
                if self.failure == "row-wrong-sample-row":
                    samples[0]["row"] = (
                        "BLR-PERF-07" if row == "perf06" else "BLR-PERF-06"
                    )
                if self.failure == "row-unavailable":
                    samples[0]["vm_rss_kb"] = None
                (artifact / "stdout.log").write_text(
                    "\n".join(json.dumps(sample) for sample in samples) + "\n"
                )
                proof = (
                    f"PERF-06 runtime child: status=exit status: 0, "
                    f'marker="{perf_native.PERF06_RUNTIME_MARKER}", stderr=""\n'
                )
                if row != "perf06" or self.failure == "missing-marker":
                    marker = "synthetic row stderr\n"
                elif self.failure == "wrong-status":
                    marker = proof.replace("exit status: 0", "exit status: 1")
                elif self.failure == "extra-marker":
                    marker = proof.replace(
                        f'marker="{perf_native.PERF06_RUNTIME_MARKER}"',
                        f'marker="{perf_native.PERF06_RUNTIME_MARKER}-EXTRA"',
                    )
                elif self.failure == "duplicate-marker":
                    marker = proof + proof
                else:
                    marker = proof
                (artifact / "stderr.log").write_text(marker)
                code = 43 if self.failure == "row-probe" else 0
            else:
                raise AssertionError(f"unexpected container script: {script}")
            kwargs["stdout"].write(b"wrapper console output must not become a sample\n")
        else:
            raise AssertionError(f"unexpected external command: {command}")
        return subprocess.CompletedProcess(command, code, stdout, "")


class NativeDriver(unittest.TestCase):
    def setUp(self):
        self.directory = tempfile.TemporaryDirectory()
        self.addCleanup(self.directory.cleanup)
        self.base = Path(self.directory.name)
        self.root = self.base / "repo"
        self.root.mkdir()
        self.output = self.base / "artifacts"
        self.args = argparse.Namespace(
            image=IMAGE, output=self.output, trusted_local_confirm="I_UNDERSTAND"
        )

    def run_driver(self, fake):
        with mock.patch.object(os, "getuid", return_value=1001), mock.patch.object(
            os, "getgid", return_value=1001
        ), contextlib.redirect_stdout(io.StringIO()):
            return perf_native.execute(self.args, self.root, fake)

    def metadata(self):
        return json.loads((self.output / "metadata.json").read_text())

    def test_build_once_and_every_cell_in_an_isolated_immutable_container(self):
        fake = FakeCommands()
        with mock.patch.dict(
            os.environ,
            {
                "DOCKER_RUN_OPTS": "--privileged",
                "ENABLE_HOST_NETWORK": "true",
                "BLR_WRAPPER_DRY_RUN": "true",
            },
        ):
            self.assertEqual(self.run_driver(fake), 0)
        metadata = self.metadata()
        self.assertEqual(len(fake.containers), 56)  # one build, one list, 54 cells
        self.assertEqual(metadata["cell_container_invocations"], 54)
        self.assertEqual(metadata["validation"], "passed")
        self.assertEqual(len(metadata["container_cleanup"]), 56)
        self.assertTrue(
            all(
                item["verified"] and not item["remaining_ids"]
                for item in metadata["container_cleanup"]
            )
        )
        self.assertEqual(
            json.loads((self.output / "summary.json").read_text())["sample_count"], 234
        )
        names = set()
        for index, (command, environment) in enumerate(fake.containers):
            names.add(environment["CONTAINER_NAME"])
            self.assertEqual(environment["IMAGE_NAME"], IMAGE)
            self.assertEqual(environment["BLR_CONTAINER_UID"], "1001")
            self.assertEqual(environment["BLR_CONTAINER_GID"], "1001")
            self.assertEqual(environment["BLR_CONTAINER_INTERACTIVE"], "false")
            self.assertEqual(environment["ENABLE_HOST_NETWORK"], "false")
            self.assertNotIn("DOCKER_RUN_OPTS", environment)
            self.assertNotIn("BLR_WRAPPER_DRY_RUN", environment)
            self.assertEqual(
                command[:3],
                [
                    str(self.output / "source/.docker/run.bash"),
                    "--trusted-local-confirm",
                    "I_UNDERSTAND",
                ],
            )
            self.assertIn(f"{self.output}/source:/workspace:ro", command)
            if index:
                self.assertIn(
                    f"{self.output}/build/target/release/examples:/probe:ro", command
                )
        self.assertEqual(len(names), 56)
        self.assertFalse((self.output / "source/.git").exists())
        self.assertEqual(len(metadata["source_archive_sha256"]), 64)
        self.assertIn(
            "${RUSTFLAGS:?image native link flags are required} --cfg blr_perf_probe",
            perf_native.BUILD,
        )
        self.assertIn('"${PYO3_PYTHON:?image Python is required}"', perf_native.BUILD)

    def test_native_allocator_report_is_retained_separately_from_strict_samples(self):
        self.args.row = "perf02"
        self.assertEqual(self.run_driver(FakeCommands("allocator-report")), 0)
        metadata = self.metadata()
        self.assertEqual(metadata["validation"], "passed")
        self.assertEqual(len(metadata["cells"]), 15)
        for entry in metadata["cells"]:
            directory = self.output / entry["directory"]
            raw = (directory / "stdout.log").read_bytes()
            self.assertTrue(raw.endswith((ALLOCATOR_REPORT + "\n").encode()))
            normalized = (directory / "samples.jsonl").read_text()
            self.assertNotIn(ALLOCATOR_REPORT, normalized)
            self.assertEqual(len(normalized.splitlines()), 11)
            evidence = entry["sample_stream"]
            self.assertEqual(evidence["raw_stdout"]["path"], "stdout.log")
            self.assertEqual(
                evidence["raw_stdout"]["sha256"], hashlib.sha256(raw).hexdigest()
            )
            self.assertEqual(evidence["raw_stdout"]["bytes"], len(raw))
            self.assertEqual(
                evidence["diagnostics"],
                [
                    {
                        "kind": "blender-shutdown-allocator-report",
                        "text": ALLOCATOR_REPORT,
                        "memory_blocks": 28299,
                        "unfreed_mb": "6.298080",
                    }
                ],
            )
        for filename in ["perf_native.py", "perf_samples.py"]:
            path = Path(perf_native.__file__).with_name(filename)
            evidence = metadata["collector"]["files"][filename]
            self.assertEqual(
                evidence["sha256"], hashlib.sha256(path.read_bytes()).hexdigest()
            )
            self.assertEqual(evidence["bytes"], path.stat().st_size)
        summary = json.loads((self.output / "summary.json").read_text())
        self.assertEqual(summary["sample_count"], 165)

    def test_unknown_stdout_fails_without_discarding_raw_evidence(self):
        self.args.row = "perf02"
        self.assertEqual(self.run_driver(FakeCommands("unknown-stdout")), 1)
        self.assertFalse((self.output / "summary.json").exists())
        self.assertIn(
            "unexpected runtime failure",
            (self.output / "cells/000/stdout.log").read_text(),
        )
        self.assertEqual(self.metadata()["validation"], "failed")
        raw = (self.output / "cells/000/stdout.log").read_bytes()
        evidence = self.metadata()["cells"][0]["sample_stream"]["raw_stdout"]
        self.assertEqual(evidence["sha256"], hashlib.sha256(raw).hexdigest())
        self.assertEqual(evidence["bytes"], len(raw))

    def test_native_stdout_separator_accepts_only_exact_trailing_native_diagnostic(
        self,
    ):
        sample = '{"row":"BLR-PERF-02"}'
        cell = "perf02/polygon-indices/production/polygons=256,corners=32"
        lines, diagnostics = perf_native.split_native_stdout(
            sample + "\n" + ALLOCATOR_REPORT + "\n", "perf02", cell
        )
        self.assertEqual(lines, [sample])
        self.assertEqual(diagnostics[0]["text"], ALLOCATOR_REPORT)
        self.assertEqual(
            perf_native.split_native_stdout(sample + "\n", "perf02", cell),
            ([sample], []),
        )
        for blocks, megabytes in [(0, "0.000000"), (9, "0.001"), (123456, "42.250000")]:
            report = f"Error: Not freed memory blocks: {blocks}, total unfreed memory {megabytes} MB"
            lines, diagnostics = perf_native.split_native_stdout(
                sample + "\n" + report + "\n", "perf02", cell
            )
            self.assertEqual(lines, [sample])
            self.assertEqual(diagnostics[0]["memory_blocks"], blocks)
            self.assertEqual(diagnostics[0]["unfreed_mb"], megabytes)
        for content in [
            ALLOCATOR_REPORT + "\n" + sample + "\n",
            sample + "\n" + ALLOCATOR_REPORT + "\n" + ALLOCATOR_REPORT + "\n",
            sample + "\n" + ALLOCATOR_REPORT + "\n" + sample + "\n",
            sample + "\nError: unrelated error\n",
            sample + "\n" + ALLOCATOR_REPORT.replace("28299", "-1") + "\n",
            sample + "\n" + ALLOCATOR_REPORT.replace("6.298080", "NaN") + "\n",
            sample + "\n" + ALLOCATOR_REPORT + " extra\n",
            ALLOCATOR_REPORT + "\n",
        ]:
            with self.subTest(content=content):
                with self.assertRaises(ValueError):
                    perf_native.split_native_stdout(content, "perf02", cell)
        for row, forbidden_cell in [
            ("perf06", None),
            ("perf07", None),
            ("perf02", None),
            ("perf02", "perf03/bmesh/create/grid=64,kind=verts"),
            ("perf02", "perf02/polygon-indices/production/polygons=3,corners=32"),
            (
                "perf05",
                "perf05/fake-operator/fake-operator-resolve-cold/operator=object.select_all",
            ),
        ]:
            with self.subTest(row=row, cell=forbidden_cell):
                with self.assertRaises(ValueError):
                    perf_native.split_native_stdout(
                        sample + "\n" + ALLOCATOR_REPORT + "\n", row, forbidden_cell
                    )

    def test_allocator_diagnostic_never_waives_sample_validation(self):
        row = "perf02"
        cell = "perf02/polygon-indices/production/polygons=256,corners=32"
        samples = [
            sample
            for sample in fixture_samples(row)
            if sample["variant"] == "production"
            and sample["cell"] == "polygons=256,corners=32"
        ]
        for mutation, error_type in [
            ({"checksum": 999}, ValueError),
            ({"vm_rss_kb": None}, perf_native.perf_samples.UnavailableEvidence),
            ({"revision": "b" * 40}, ValueError),
        ]:
            with self.subTest(mutation=mutation):
                changed = [dict(sample) for sample in samples]
                changed[0].update(mutation)
                content = (
                    "\n".join(json.dumps(sample) for sample in changed)
                    + "\n"
                    + ALLOCATOR_REPORT
                    + "\n"
                )
                lines, _ = perf_native.split_native_stdout(content, row, cell)
                with self.assertRaises(error_type):
                    perf_native.perf_samples.summarize(
                        lines, row, REVISION, "0", cell=cell
                    )

    def test_perf04_collects_full_selection_matrix_and_rejects_wrong_row(self):
        self.args.row = "perf04"
        fake = FakeCommands()
        self.assertEqual(self.run_driver(fake), 0)
        self.assertEqual(len(fake.containers), 183)
        self.assertEqual(self.metadata()["cell_container_invocations"], 181)
        summary = json.loads((self.output / "summary.json").read_text())
        self.assertEqual(summary["row"], "perf04")
        self.assertEqual(summary["sample_count"], 1991)
        self.assertEqual(len(summary["groups"]), 181)
        for failure in ["wrong-cell", "wrong-catalog-row", "wrong-sample-row"]:
            with self.subTest(failure=failure):
                self.output = self.base / failure
                self.args.output = self.output
                self.assertEqual(self.run_driver(FakeCommands(failure)), 1)
                self.assertFalse((self.output / "summary.json").exists())
                if failure == "wrong-catalog-row":
                    self.assertEqual(self.metadata()["cell_container_invocations"], 0)

    def test_perf01_collects_exact_prefixed_operations_and_observations(self):
        self.args.row = "perf01"
        fake = FakeCommands()
        self.assertEqual(self.run_driver(fake), 0)
        metadata = self.metadata()
        self.assertEqual(len(fake.containers), 50)  # one build, one list, 48 cells
        self.assertEqual(metadata["cell_container_invocations"], 48)
        self.assertEqual(
            metadata["declared_process_counts"],
            {
                "build_container": 1,
                "catalog_container": 1,
                "measurement_container": 48,
                "cell_container": 48,
                "row_container": 0,
                "untimed_runtime_child": 0,
                "total_containers": 50,
                "total_primary_processes": 50,
            },
        )
        self.assertEqual(metadata["observations_per_cell"], 1)
        self.assertEqual(metadata["operation_repetitions"], 11)
        self.assertEqual(metadata["declared_group_count"], 96)
        self.assertEqual(metadata["declared_sample_count"], 576)
        self.assertIn("1 retention observation", metadata["sample_protocol"])
        summary = json.loads((self.output / "summary.json").read_text())
        self.assertEqual(summary["sample_count"], 576)
        self.assertEqual(len(summary["groups"]), 96)
        self.assertEqual(
            sum(group["kind"] == "operation" for group in summary["groups"]), 48
        )
        self.assertEqual(
            sum(group["kind"] == "observation" for group in summary["groups"]), 48
        )
        self.assertIn(
            "positions-production",
            {
                group["variant"]
                for group in summary["groups"]
                if group["kind"] == "operation"
            },
        )
        self.assertIn(
            "validation-flattened-rust-output",
            {
                group["result_capacity_scope"]
                for group in summary["groups"]
                if group["kind"] == "observation"
            },
        )

    def test_perf01_wrong_catalog_and_observation_memory_are_rejected(self):
        self.args.row = "perf01"
        for failure, status in [
            ("wrong-catalog-row", 1),
            ("unavailable-observation", 3),
        ]:
            with self.subTest(failure=failure):
                self.output = self.base / failure
                self.args.output = self.output
                self.assertEqual(self.run_driver(FakeCommands(failure)), status)
                self.assertFalse((self.output / "summary.json").exists())

    def test_perf02_collects_exact_polygon_matrix(self):
        self.args.row = "perf02"
        fake = FakeCommands()
        self.assertEqual(self.run_driver(fake), 0)
        metadata = self.metadata()
        self.assertEqual(len(fake.containers), 17)  # one build, one list, 15 cells
        self.assertEqual(metadata["cell_container_invocations"], 15)
        self.assertEqual(metadata["warmups"], 3)
        self.assertEqual(metadata["operation_repetitions"], 11)
        summary = json.loads((self.output / "summary.json").read_text())
        self.assertEqual(summary["sample_count"], 165)
        self.assertEqual(len(summary["groups"]), 15)
        self.assertEqual(
            metadata["cells"][0]["runtime_metadata"]["path"], "cells/000/runtime.txt"
        )
        self.assertIn("CPU_MODEL=", (self.output / "cells/000/runtime.txt").read_text())
        self.assertTrue(
            all(
                group["checksum"] in {256, 1024, 4096, 8192, 16384}
                for group in summary["groups"]
            )
        )

    def test_perf05_collects_real_and_fake_cold_warm_matrix(self):
        self.args.row = "perf05"
        fake = FakeCommands()
        self.assertEqual(self.run_driver(fake), 0)
        metadata = self.metadata()
        self.assertEqual(len(fake.containers), 22)  # one build, one list, 20 cells
        self.assertEqual(metadata["cell_container_invocations"], 20)
        self.assertEqual(metadata["warmups"], {"cold": 0, "warm": 3})
        self.assertEqual(metadata["operation_repetitions"], {"cold": 1, "warm": 11})
        self.assertEqual(
            metadata["cell_schedules"],
            {
                "cold": {"warmups": 0, "repetitions": 1},
                "warm": {"warmups": 3, "repetitions": 11},
            },
        )
        summary = json.loads((self.output / "summary.json").read_text())
        self.assertEqual(summary["sample_count"], 120)
        self.assertEqual(len(summary["groups"]), 20)
        self.assertTrue(all(group["checksum"] == 1 for group in summary["groups"]))
        self.assertEqual(
            {
                group["samples"]
                for group in summary["groups"]
                if group["variant"].endswith("-cold")
            },
            {1},
        )
        self.assertEqual(
            {
                group["samples"]
                for group in summary["groups"]
                if group["variant"].endswith("-warm")
            },
            {11},
        )

    def test_perf05_adversarial_identity_and_schedule_failures_reject_aggregate(self):
        self.args.row = "perf05"
        for failure in [
            "wrong-sample-row",
            "wrong-identity",
            "wrong-cell",
            "cold-overcount",
            "incomplete",
        ]:
            with self.subTest(failure=failure):
                self.output = self.base / failure
                self.args.output = self.output
                self.assertEqual(self.run_driver(FakeCommands(failure)), 1)
                self.assertFalse((self.output / "summary.json").exists())

    def test_perf06_host_row_collects_runtime_oracle_and_full_aggregate(self):
        self.args.row = "perf06"
        fake = FakeCommands()
        self.assertEqual(self.run_driver(fake), 0)
        metadata = self.metadata()
        self.assertEqual(len(fake.containers), 2)  # build and one fresh row process
        self.assertEqual(metadata["cell_container_invocations"], 0)
        self.assertEqual(metadata["row_container_invocations"], 1)
        self.assertEqual(
            metadata["declared_process_counts"],
            {
                "build_container": 1,
                "catalog_container": 0,
                "measurement_container": 1,
                "cell_container": 0,
                "row_container": 1,
                "untimed_runtime_child": 1,
                "total_containers": 2,
                "total_primary_processes": 3,
            },
        )
        self.assertEqual(metadata["warmups"], 0)
        self.assertEqual(metadata["operation_repetitions"], 11)
        self.assertEqual(metadata["observations_per_row"], 6)
        self.assertEqual(metadata["declared_group_count"], 32)
        self.assertEqual(metadata["declared_sample_count"], 292)
        self.assertEqual(
            metadata["runtime_oracle"],
            {
                "marker": perf_native.PERF06_RUNTIME_MARKER,
                "found": True,
                "proof_line": (
                    "PERF-06 runtime child: status=exit status: 0, "
                    f'marker="{perf_native.PERF06_RUNTIME_MARKER}", stderr=""'
                ),
                "stderr": "row/stderr.log",
            },
        )
        self.assertEqual(metadata["docker_endpoint"], "unix:///var/run/docker.sock")
        self.assertEqual(
            metadata["rows"][0]["runtime_metadata"]["path"], "row/runtime.txt"
        )
        self.assertEqual(
            metadata["runtime_metadata"]["evidence"]["path"], "build/runtime.txt"
        )
        summary = json.loads((self.output / "summary.json").read_text())
        self.assertEqual(summary["sample_count"], 292)
        self.assertEqual(len(summary["groups"]), 32)
        self.assertFalse((self.output / "listing").exists())
        self.assertTrue(
            perf_native.PERF06_RUNTIME_MARKER
            in (self.output / "row/stderr.log").read_text(encoding="utf-8")
        )
        row_commands = [
            command
            for command, _environment in fake.containers
            if command[command.index("-c") + 1] == perf_native.ROW
        ]
        self.assertEqual(len(row_commands), 1)
        self.assertEqual(row_commands[0][-2:], [REVISION, "perf06"])

    def test_perf07_host_row_collects_one_fresh_process_without_catalog(self):
        self.args.row = "perf07"
        fake = FakeCommands()
        self.assertEqual(self.run_driver(fake), 0)
        metadata = self.metadata()
        self.assertEqual(len(fake.containers), 2)
        self.assertEqual(metadata["row_container_invocations"], 1)
        self.assertEqual(
            metadata["declared_process_counts"]["untimed_runtime_child"], 0
        )
        self.assertEqual(metadata["warmups"], 3)
        self.assertEqual(metadata["operation_repetitions"], 11)
        self.assertEqual(metadata["declared_group_count"], 30)
        self.assertEqual(metadata["declared_sample_count"], 330)
        summary = json.loads((self.output / "summary.json").read_text())
        self.assertEqual(summary["sample_count"], 330)
        self.assertEqual(len(summary["groups"]), 30)
        self.assertFalse((self.output / "listing").exists())

    def test_host_rows_reject_missing_or_partial_runtime_evidence(self):
        for row, failure, expected_status in [
            ("perf06", "missing-marker", 1),
            ("perf06", "row-probe", 43),
            ("perf06", "incomplete", 1),
            ("perf06", "row-wrong-identity", 1),
            ("perf06", "row-wrong-sample-row", 1),
            ("perf06", "wrong-status", 1),
            ("perf06", "extra-marker", 1),
            ("perf06", "duplicate-marker", 1),
            ("perf06", "row-unavailable", 3),
            ("perf06", "cpu-unavailable", 3),
            ("perf07", "python-unavailable", 3),
            ("perf06", "row-runtime-metadata", 1),
            ("perf07", "incomplete", 1),
            ("perf07", "row-unavailable", 3),
        ]:
            with self.subTest(row=row, failure=failure):
                self.args.row = row
                self.output = self.base / f"{row}-{failure}"
                self.args.output = self.output
                self.assertEqual(
                    self.run_driver(FakeCommands(failure)), expected_status
                )
                self.assertFalse((self.output / "summary.json").exists())
                self.assertTrue((self.output / "row/stdout.log").exists())
                self.assertTrue((self.output / "row/stderr.log").exists())
                if failure == "missing-marker":
                    runtime_oracle = self.metadata()["runtime_oracle"]
                    self.assertFalse(runtime_oracle["found"])
                if failure == "row-runtime-metadata":
                    self.assertEqual(self.metadata()["rows"][0]["validation"], "failed")
                if failure == "row-probe":
                    self.assertEqual(self.metadata()["rows"][0]["collection"], "failed")
                    self.assertEqual(self.metadata()["rows"][0]["collection_exit"], 43)
                    self.assertEqual(
                        self.metadata()["rows"][0]["validation"], "skipped"
                    )
                if failure in {
                    "row-unavailable",
                    "cpu-unavailable",
                    "python-unavailable",
                }:
                    self.assertEqual(
                        self.metadata()["rows"][0]["validation"], "unavailable"
                    )

    def test_endpoint_identity_and_environment_are_single_local_defaults(self):
        self.args.row = "perf07"
        fake = FakeCommands()
        self.assertEqual(self.run_driver(fake), 0)
        self.assertTrue(fake.docker_environments)
        endpoint_values = {
            environment.get("DOCKER_HOST", "")
            for environment in fake.docker_environments
        }
        self.assertEqual(endpoint_values, {""})
        self.assertTrue(
            all(
                environment.get("DOCKER_CONTEXT", "") in {"", "default"}
                for environment in fake.docker_environments
            )
        )
        self.assertEqual(self.metadata()["docker_context"]["Name"], "default")
        self.assertEqual(self.metadata()["docker_daemon"]["ID"], "daemon-fixture-id")
        self.assertEqual(self.metadata()["docker_daemon_identity"]["os"], "linux")
        self.assertEqual(
            self.metadata()["docker_daemon_identity"]["architecture"], "amd64"
        )
        self.assertEqual(self.metadata()["host_scope"], "controller")
        self.assertEqual(
            self.metadata()["runtime_metadata"]["path"], "build/runtime.txt"
        )
        self.assertIn("Linux fixture", (self.output / "build/runtime.txt").read_text())

    def test_remote_ambiguous_daemon_and_override_endpoints_fail_before_output(self):
        for failure in [
            "remote-endpoint",
            "ambiguous-endpoint",
            "context-not-default",
            "daemon-identity",
            "daemon-version",
            "daemon-os",
            "daemon-architecture",
        ]:
            with self.subTest(failure=failure):
                self.args.row = "perf07"
                self.output = self.base / failure
                self.args.output = self.output
                with self.assertRaises(ValueError):
                    self.run_driver(FakeCommands(failure))
                self.assertFalse(self.output.exists())
        for key, value in [
            ("DOCKER_HOST", "tcp://remote.example:2375"),
            ("DOCKER_HOST", "unix:///var/run/docker.sock"),
            ("DOCKER_CONTEXT", "remote"),
            ("DOCKER_DEFAULT_PLATFORM", "linux/arm64"),
            ("DOCKER_CONFIG", "/tmp/custom-docker-config"),
            ("BUILDX_BUILDER", "foreign-builder"),
        ]:
            with self.subTest(key=key):
                self.args.row = "perf07"
                self.output = self.base / f"override-{key.lower()}"
                self.args.output = self.output
                with mock.patch.dict(os.environ, {key: value}, clear=False):
                    with self.assertRaisesRegex(ValueError, key):
                        self.run_driver(FakeCommands())
                self.assertFalse(self.output.exists())

    def test_failure_exits_and_partial_evidence_are_preserved(self):
        for failure, status in [
            ("build", 37),
            ("probe", 43),
            ("catalog", 1),
            ("incomplete", 1),
            ("wrong-cell", 1),
            ("unavailable", 3),
            ("cpu-unavailable", 3),
            ("python-unavailable", 3),
            ("cleanup", 1),
            ("cleanup-query", 1),
        ]:
            with self.subTest(failure=failure):
                self.args.output = self.base / failure
                self.output = self.args.output
                fake = FakeCommands(failure)
                self.assertEqual(self.run_driver(fake), status)
                metadata = self.metadata()
                self.assertEqual(metadata["exit"], status)
                self.assertFalse((self.output / "summary.json").exists())
                if failure == "probe":
                    self.assertTrue((self.output / "cells/000/stdout.log").read_text())
                    self.assertEqual(metadata["stages"][-1]["exit"], 43)
                if failure in {"cpu-unavailable", "python-unavailable"}:
                    self.assertEqual(metadata["validation"], "unavailable")
                    self.assertEqual(metadata["cells"][0]["validation"], "unavailable")
                    self.assertEqual(metadata["cells"][0]["validation_exit"], 3)
                if failure == "unavailable":
                    self.assertEqual(metadata["validation"], "unavailable")
                    self.assertIn(
                        "null", (self.output / "cells/000/stdout.log").read_text()
                    )

    def test_dirty_source_never_builds_or_claims_output(self):
        fake = FakeCommands("dirty")
        with self.assertRaisesRegex(ValueError, "clean source"):
            self.run_driver(fake)
        self.assertFalse(self.output.exists())
        self.assertFalse(fake.containers)

    def test_docker_group_policy_is_shared_by_inspection_and_cleanup(self):
        fake = FakeCommands("build")
        docker_commands = []

        def without_docker_group(command, **kwargs):
            if command == ["id", "-nG"]:
                return subprocess.CompletedProcess(command, 0, "users", "")
            if command[:3] == ["sudo", "-n", "docker"]:
                docker_commands.append(command)
                command = command[2:]
            elif command[0] == "docker":
                raise AssertionError("driver bypassed wrapper Docker privilege policy")
            return fake(command, **kwargs)

        self.assertEqual(self.run_driver(without_docker_group), 37)
        self.assertEqual(len(docker_commands), 6)
        self.assertEqual(self.metadata()["docker_command"], ["sudo", "-n", "docker"])

    def test_preflight_error_keeps_direct_exit_and_stderr_without_claiming_output(self):
        def failed(command, **_kwargs):
            return subprocess.CompletedProcess(
                command, 43, "", "specific preflight failure"
            )

        with self.assertRaisesRegex(
            perf_native.StageFailure, "exited 43: specific preflight failure"
        ):
            self.run_driver(failed)
        self.assertFalse(self.output.exists())

    def test_output_ownership_and_alias_rejection_preserve_caller_data(self):
        self.output.mkdir()
        marker = self.output / "keep"
        marker.write_text("caller data")
        with self.assertRaises(FileExistsError):
            self.run_driver(FakeCommands())
        self.assertEqual(marker.read_text(), "caller data")
        alias = self.base / "alias"
        alias.symlink_to(self.base, target_is_directory=True)
        for output in [
            self.root / "bad",
            Path("/" + str(self.root / "bad")),
            self.base,
            alias / "new",
            self.base / "x/../new",
            Path("relative"),
        ]:
            self.args.output = output
            with self.subTest(output=output), self.assertRaises(ValueError):
                self.run_driver(FakeCommands())

    def test_mutable_images_and_missing_confirmation_are_rejected(self):
        self.args.image = "blr:latest"
        with self.assertRaisesRegex(ValueError, "immutable"):
            self.run_driver(FakeCommands())
        self.args.image = IMAGE
        self.args.trusted_local_confirm = None
        with self.assertRaisesRegex(ValueError, "confirmation"):
            self.run_driver(FakeCommands())
        self.assertFalse(self.output.exists())

    def test_archive_links_cannot_escape_export(self):
        archive = self.base / "bad.tar"
        with tarfile.open(archive, "w") as output:
            member = tarfile.TarInfo("escape")
            member.type = tarfile.SYMTYPE
            member.linkname = "/etc"
            output.addfile(member)
        with self.assertRaisesRegex(ValueError, "unsupported source"):
            perf_native.extract_source(archive, self.base / "source")

    def test_interruption_records_failure_and_checks_owned_container_cleanup(self):
        fake = FakeCommands()

        def interrupted(command, **kwargs):
            if command[0].endswith("/.docker/run.bash"):
                raise KeyboardInterrupt
            return fake(command, **kwargs)

        self.assertEqual(self.run_driver(interrupted), 130)
        metadata = self.metadata()
        self.assertTrue(metadata["interrupted"])
        self.assertTrue(metadata["container_cleanup"][0]["verified"])
        self.assertIsNone(metadata["stages"][-1]["exit"])
        self.assertFalse((self.output / "summary.json").exists())

    def test_cleanup_removes_exact_owned_id_and_refuses_identity_mismatch(self):
        name = "blr-perf-owned-build"
        identity = "c" * 64
        for mismatch in [False, True]:
            removed = []

            def fake(command, **_kwargs):
                if command[:3] == ["docker", "container", "ls"]:
                    stdout = "" if removed else identity[:12]
                elif command[:3] == ["docker", "container", "inspect"]:
                    stdout = json.dumps(
                        [
                            {
                                "Id": identity,
                                "Name": "/unrelated" if mismatch else f"/{name}",
                                "Image": IMAGE,
                            }
                        ]
                    )
                elif command[:3] == ["docker", "container", "rm"]:
                    self.assertEqual(command[-2:], ["--force", identity])
                    removed.append(identity)
                    stdout = identity
                else:
                    raise AssertionError(command)
                return subprocess.CompletedProcess(command, 0, stdout, "")

            with self.subTest(mismatch=mismatch):
                result = perf_native.cleanup_container(name, IMAGE, self.root, fake)
                self.assertEqual(result["verified"], not mismatch)
                self.assertEqual(removed, [] if mismatch else [identity])


if __name__ == "__main__":
    unittest.main()
