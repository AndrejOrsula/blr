#!/usr/bin/env python3
"""Mock PERF-08 orchestration only; never starts Docker, BuildKit or a benchmark."""

import argparse
import contextlib
import hashlib
import io
import json
import os
import signal
import subprocess
import sys
import tarfile
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import perf_build

REVISION = "a" * 40
CONFIG_BYTES = b"fixture image config\n"
CONFIG_ID = "sha256:" + hashlib.sha256(CONFIG_BYTES).hexdigest()


def _fixture_archive(path):
    with tarfile.open(path, "w") as archive:
        for name, contents in {
            "Dockerfile": b"FROM scratch\n",
            ".dockerignore": b".git\n",
            "README.md": b"fixture source\n",
        }.items():
            member = tarfile.TarInfo(name)
            member.mode = 0o644
            member.size = len(contents)
            archive.addfile(member, io.BytesIO(contents))


class FakeDocker:
    def __init__(
        self,
        failure=None,
        mismatch=False,
        interrupt_stage=None,
        existing_builder=None,
    ):
        self.failure = failure
        self.mismatch = mismatch
        self.interrupt_stage = interrupt_stage
        self.commands = []
        self.builder = existing_builder
        self.removed = False
        self.context = None
        self.environment_ids = set()
        self.inventory_calls = 0

    def _write(self, stream, value):
        if stream is not None:
            stream.write(
                value.encode() if "b" in getattr(stream, "mode", "b") else value
            )

    def _result(self, command, kwargs, stdout="", stderr="", code=0):
        self._write(kwargs.get("stdout"), stdout)
        self._write(kwargs.get("stderr"), stderr)
        return subprocess.CompletedProcess(
            command,
            code,
            "" if kwargs.get("stdout") is not None else stdout,
            "" if kwargs.get("stderr") is not None else stderr,
        )

    def __call__(self, command, **kwargs):
        self.commands.append((list(command), kwargs))
        if command == ["git", "rev-parse", "HEAD"]:
            return subprocess.CompletedProcess(command, 0, REVISION + "\n", "")
        if command == ["git", "status", "--porcelain", "--untracked-files=all"]:
            return subprocess.CompletedProcess(command, 0, "", "")
        if command[:3] == ["git", "archive", "--format=tar"]:
            assert command[-1] == REVISION, "source archive must use captured exact SHA"
            archive = Path(
                next(
                    arg.removeprefix("--output=")
                    for arg in command
                    if arg.startswith("--output=")
                )
            )
            _fixture_archive(archive)
            return subprocess.CompletedProcess(command, 0, "", "")
        if command == ["docker", "version", "--format", "{{json .}}"]:
            self.assert_readonly_env(kwargs)
            return self._result(
                command,
                kwargs,
                json.dumps(
                    {
                        "Client": {"Version": "29.8.1"},
                        "Server": {"Version": "29.8.1"},
                    }
                ),
            )
        if command == ["docker", "buildx", "version"]:
            self.assert_readonly_env(kwargs)
            version = "v0.36.0" if self.failure == "tool-version" else "v0.37.1"
            return self._result(
                command, kwargs, f"github.com/docker/buildx {version}\n"
            )
        if command == ["docker", "context", "show"]:
            self.assert_readonly_env(kwargs)
            return self._result(command, kwargs, "default\n")
        if command == [
            "docker",
            "context",
            "inspect",
            "--format",
            "{{json .}}",
            "default",
        ]:
            self.assert_readonly_env(kwargs)
            return self._result(
                command,
                kwargs,
                json.dumps(
                    {
                        "Name": "default",
                        "Endpoints": {
                            "docker": {
                                "Host": "unix:///var/run/docker.sock",
                                "SkipTLSVerify": False,
                            }
                        },
                    }
                ),
            )
        if command == ["docker", "buildx", "ls", "--format", "json"]:
            self.assert_readonly_env(kwargs)
            self.inventory_calls += 1
            rows = [
                {
                    "Name": "default",
                    "Driver": "docker",
                    "Nodes": [
                        {
                            "Name": "default",
                            "Version": "v0.21.0",
                            "Status": "running",
                            "Endpoint": "unix:///var/run/docker.sock",
                        }
                    ],
                },
            ]
            if self.builder and not self.removed:
                node = {
                    "Name": "node0",
                    "Version": "v0.24.0",
                    "Status": "running",
                    "Endpoint": "unix:///var/run/docker.sock",
                }
                if self.failure == "builder-version":
                    node.pop("Version")
                rows.append(
                    {
                        "Name": (
                            "other-builder"
                            if self.mismatch and self.inventory_calls >= 4
                            else self.builder
                        ),
                        "Driver": (
                            "docker"
                            if self.mismatch and self.inventory_calls >= 4
                            else "docker-container"
                        ),
                        "Nodes": [node],
                    }
                )
            return self._result(
                command,
                kwargs,
                "".join(json.dumps(row) + "\n" for row in rows),
            )
        if command[:3] == ["docker", "buildx", "create"]:
            self.assert_readonly_env(kwargs)
            requested_name = command[command.index("--name") + 1]
            self.builder = requested_name
            self._write(kwargs.get("stdout"), requested_name + "\n")
            self._write(kwargs.get("stderr"), "")
            if self.interrupt_stage == "create":
                raise KeyboardInterrupt
            if self.failure == "builder-create-partial":
                self._write(kwargs.get("stderr"), "create failed after partial setup\n")
                return subprocess.CompletedProcess(command, 37)
            if self.failure == "builder-network":
                self._write(
                    kwargs.get("stderr"),
                    "failed to resolve source metadata for buildkit image: network timeout\n",
                )
                return subprocess.CompletedProcess(command, 28)
            return subprocess.CompletedProcess(command, 0)
        if command == perf_build.TIMED_BUILD_ARGV:
            self.assert_build(kwargs)
            self.context = str(Path(kwargs["cwd"]).resolve())
            if self.interrupt_stage == "build":
                raise KeyboardInterrupt
            if self.failure != "writing-only":
                self._write(kwargs.get("stdout"), f"# exporting config {CONFIG_ID}\n")
            writing_id = (
                CONFIG_ID if self.failure != "config-mismatch" else "sha256:" + "e" * 64
            )
            if self.failure != "exporting-only":
                self._write(kwargs.get("stdout"), f"# writing image {writing_id}\n")
            self._write(
                kwargs.get("stderr"),
                "User time (seconds): 0.01\nElapsed (wall clock) time: 0:00.02\n",
            )
            if self.failure == "network":
                self._write(
                    kwargs.get("stderr"),
                    "failed to resolve source metadata for base image: network timeout\n",
                )
                return subprocess.CompletedProcess(command, 28)
            if self.failure == "build":
                self._write(kwargs.get("stderr"), "test stage failed\n")
                return subprocess.CompletedProcess(command, 37)
            if self.failure == "compiler":
                self._write(kwargs.get("stderr"), "compiler failed to resolve symbol\n")
                return subprocess.CompletedProcess(command, 37)
            return subprocess.CompletedProcess(command, 0)
        if command[:4] == ["docker", "image", "inspect", "--format"]:
            assert command[-1] == CONFIG_ID, "inspect must use timed immutable image ID"
            self.assert_builder_env(kwargs)
            if self.failure == "inspect-exit":
                return self._result(
                    command, kwargs, stderr="image unavailable\n", code=17
                )
            image = {
                "Id": CONFIG_ID,
                "Os": "linux",
                "Architecture": "amd64",
                "RootFS": {"Type": "layers", "Layers": []},
                "Size": len(CONFIG_BYTES),
                "RepoTags": [],
                "RepoDigests": [],
            }
            if self.failure == "descriptor":
                image.pop("RootFS")
            if self.failure == "image-mismatch":
                image["Id"] = "sha256:" + "e" * 64
            return self._result(command, kwargs, json.dumps(image))
        if command[:3] == ["docker", "image", "history"]:
            assert command[-1] == CONFIG_ID, "history must use timed immutable image ID"
            self.assert_builder_env(kwargs)
            if self.failure == "image-history-exit":
                return self._result(
                    command, kwargs, stderr="history unavailable\n", code=18
                )
            if self.failure == "image-history":
                self._write(kwargs.get("stdout"), "not-json\n")
            else:
                first_id = (
                    CONFIG_ID
                    if self.failure != "history-mismatch"
                    else "sha256:" + "e" * 64
                )
                self._write(
                    kwargs.get("stdout"),
                    json.dumps({"ID": first_id, "CreatedBy": "fixture"}) + "\n",
                )
            return subprocess.CompletedProcess(command, 0)
        if command[:5] == ["docker", "buildx", "history", "ls", "--builder"]:
            self.assert_builder_env(kwargs)
            if self.failure == "history-exit":
                self._write(kwargs.get("stderr"), "history unavailable\n")
                return subprocess.CompletedProcess(command, 19)
            if self.failure == "ambiguous":
                rows = [
                    {"ref": f"{self.builder}/node0/one", "status": "Completed"},
                    {"ref": f"{self.builder}/node0/two", "status": "Completed"},
                ]
            else:
                rows = [
                    {
                        "ref": f"{self.builder}/node0/build-id",
                        "name": "fixture",
                        "status": "Completed",
                    }
                ]
            self._write(
                kwargs.get("stdout"),
                "".join(json.dumps(row) + "\n" for row in rows),
            )
            return subprocess.CompletedProcess(command, 0)
        if command[:5] == ["docker", "buildx", "history", "inspect", "--builder"]:
            self.assert_builder_env(kwargs)
            record = {
                "Ref": "build-id",
                "Status": "completed",
                "Context": self.context,
                "Target": "test",
                "VCSRevision": REVISION,
                "Config": {"NoCache": True},
            }
            if self.failure == "history-mismatch":
                record["Ref"] = "other-id"
            self._write(kwargs.get("stdout"), json.dumps(record))
            return subprocess.CompletedProcess(command, 0)
        if command[:3] == ["docker", "buildx", "inspect"] and len(command) == 4:
            self.assert_builder_env(kwargs)
            name = command[-1]
            if self.removed:
                return self._result(
                    command,
                    kwargs,
                    stderr=f'ERROR: no builder "{name}" found\n',
                    code=1,
                )
            observed = "other-builder" if self.mismatch else name
            return self._result(
                command,
                kwargs,
                stdout=f"Name: {observed}\nDriver: docker-container\n",
            )
        if command[:4] == ["docker", "buildx", "rm", "--force"]:
            self.assert_builder_env(kwargs)
            self.removed = True
            return subprocess.CompletedProcess(command, 0, self.builder or "", "")
        raise AssertionError(f"unexpected command: {command}")

    def assert_build(self, kwargs):
        self.assert_builder_env(kwargs)
        self.assertEqual(Path(kwargs["cwd"]).name, "context")

    def assert_builder_env(self, kwargs):
        self.assertIsNotNone(kwargs.get("env"))
        self.assertEqual(kwargs["env"]["BUILDX_BUILDER"], self.builder)
        self.environment_ids.add(id(kwargs["env"]))

    def assert_readonly_env(self, kwargs):
        self.assertIsNotNone(kwargs.get("env"))
        self.assertEqual(kwargs["env"]["DOCKER_BUILDKIT"], "1")
        self.assertTrue("BUILDX_NO_DEFAULT_LOAD" not in kwargs["env"])
        self.environment_ids.add(id(kwargs["env"]))

    def assertEqual(self, left, right):
        if left != right:
            raise AssertionError(f"{left!r} != {right!r}")

    def assertIsNotNone(self, value):
        if value is None:
            raise AssertionError("expected non-None value")

    def assertTrue(self, value):
        if not value:
            raise AssertionError("expected true value")


class PerfBuildFixture(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.base = Path(self.temp.name)
        self.root = self.base / "repo"
        self.root.mkdir()
        (self.root / "tracked.txt").write_text("fixture\n", encoding="utf-8")
        self.output = self.base / "artifacts"
        self.args = argparse.Namespace(
            output=self.output,
            trusted_local_confirm=perf_build.CONFIRMATION,
        )

    def run_driver(self, fake):
        with mock.patch.dict(os.environ, {}, clear=False), contextlib.redirect_stdout(
            io.StringIO()
        ):
            return perf_build.execute(self.args, self.root, fake)

    def metadata(self):
        return json.loads(
            (Path(self.args.output) / "metadata.json").read_text(encoding="utf-8")
        )

    def test_success_exact_timed_argv_context_hash_logs_identity_and_owned_cleanup(
        self,
    ):
        fake = FakeDocker()
        with mock.patch.object(
            perf_build.uuid, "uuid4", return_value=mock.Mock(hex="c" * 32)
        ):
            self.assertEqual(self.run_driver(fake), 0)
        metadata = self.metadata()
        self.assertEqual(metadata["validation"], "passed")
        self.assertEqual(metadata["build_exit"], 0)
        self.assertEqual(metadata["image_config_id"], CONFIG_ID)
        self.assertEqual(
            metadata["descriptor"]["descriptor_kind"],
            "docker-engine-image-inspect",
        )
        self.assertEqual(metadata["descriptor"]["config_id"], CONFIG_ID)
        self.assertEqual(metadata["retained_image_config_id"], CONFIG_ID)
        self.assertEqual(metadata["context_path"], str(self.output / "context"))
        self.assertEqual(
            metadata["tooling"]["context"]["endpoint"], "unix:///var/run/docker.sock"
        )
        self.assertEqual(metadata["tooling"]["buildkit_versions"], ["v0.21.0"])
        self.assertEqual(
            metadata["tooling"]["inventory_scope"],
            "prebuild host-context inventory; not fresh-builder measurement",
        )
        self.assertEqual(
            metadata["measured_builder"]["builder"]["Name"],
            metadata["builder_name"],
        )
        self.assertEqual(
            metadata["measured_builder"]["running_nodes"][0]["Version"],
            "v0.24.0",
        )
        self.assertEqual(metadata["measured_builder"]["buildkit_versions"], ["v0.24.0"])
        self.assertEqual(
            metadata["context_hash_algorithm"], "sha256(path,type,mode,size,bytes)"
        )
        self.assertEqual(metadata["timed_build_argv"], perf_build.TIMED_BUILD_ARGV)
        self.assertEqual(metadata["cleanup_verified"], True)
        self.assertIn("disk_before", metadata)
        self.assertIn("disk_before_builder_cleanup", metadata)
        self.assertIn("disk_after", metadata)
        self.assertTrue(
            (self.output / "logs/build.stdout.log").read_text(encoding="utf-8")
        )
        self.assertTrue(
            (self.output / "logs/build.stderr.log").read_text(encoding="utf-8")
        )
        self.assertTrue(
            (self.output / "logs/measured-builder.stdout.log").read_text(
                encoding="utf-8"
            )
        )
        self.assertFalse(any("prune" in command for command, _ in fake.commands))
        timed = [
            command
            for command, _ in fake.commands
            if command == perf_build.TIMED_BUILD_ARGV
        ]
        self.assertEqual(len(timed), 1)
        self.assertTrue(
            any(
                command[:4] == ["docker", "image", "inspect", "--format"]
                for command, _ in fake.commands
            )
        )
        self.assertTrue(
            any(
                command[:3] == ["docker", "image", "history"]
                for command, _ in fake.commands
            )
        )
        self.assertTrue(
            all(
                command[:5] != ["docker", "buildx", "inspect", "--format", "{{json .}}"]
                for command, _ in fake.commands
            )
        )
        self.assertEqual(
            fake.environment_ids,
            {
                id(kwargs["env"])
                for _, kwargs in fake.commands
                if kwargs.get("env") is not None
            },
        )

    def test_generated_name_collision_is_rejected_before_create_or_output_claim(self):
        name = "blr-perf08-" + "c" * 32
        fake = FakeDocker(existing_builder=name)
        with mock.patch.object(
            perf_build.uuid, "uuid4", return_value=mock.Mock(hex="c" * 32)
        ):
            with self.assertRaisesRegex(
                ValueError, "generated builder name already exists"
            ):
                self.run_driver(fake)
        self.assertFalse(self.output.exists())
        self.assertTrue(fake.builder == name and not fake.removed)
        self.assertFalse(
            any(
                command[:3] == ["docker", "buildx", "create"]
                for command, _ in fake.commands
            )
        )
        self.assertFalse(
            any(
                command[:4] == ["docker", "buildx", "rm", "--force"]
                for command, _ in fake.commands
            )
        )

    def test_failed_create_with_partial_builder_state_preserves_primary_error(self):
        fake = FakeDocker(failure="builder-create-partial")
        with mock.patch.object(
            perf_build.uuid, "uuid4", return_value=mock.Mock(hex="d" * 32)
        ):
            self.assertEqual(self.run_driver(fake), 37)
        metadata = self.metadata()
        self.assertEqual(metadata["validation"], "failed")
        self.assertIn("builder-create exited 37", metadata["error"])
        self.assertEqual(metadata["cleanup_verified"], False)
        self.assertEqual(metadata["cleanup"]["verified"], False)
        self.assertIn("ownership is unverified", metadata["cleanup"]["error"])
        self.assertFalse(
            any(
                command[:4] == ["docker", "buildx", "rm", "--force"]
                for command, _ in fake.commands
            )
        )

        create = [
            command
            for command, _ in fake.commands
            if command[:3] == ["docker", "buildx", "create"]
        ]
        self.assertEqual(create[0][-2:], ["--driver-opt", "default-load=true"])

    def test_build_and_network_failures_keep_direct_exit_and_raw_logs(self):
        for failure, expected, direct_exit in [
            ("build", 37, 37),
            ("compiler", 37, 37),
            ("network", 3, 28),
        ]:
            with self.subTest(failure=failure):
                self.args.output = self.base / failure
                fake = FakeDocker(failure)
                self.assertEqual(self.run_driver(fake), expected)
                metadata = self.metadata()
                self.assertEqual(metadata["build_exit"], direct_exit)
                self.assertEqual(metadata["cleanup_exit"], 0)
                self.assertEqual(metadata["exit"], expected)
                self.assertEqual(metadata["cleanup_verified"], True)
                self.assertTrue(
                    (self.args.output / "logs/build.stderr.log").read_text(
                        encoding="utf-8"
                    )
                )

    def test_missing_or_ambiguous_identity_is_honestly_unavailable(self):
        for failure in [
            "descriptor",
            "ambiguous",
            "image-mismatch",
            "image-history",
            "history-mismatch",
            "config-mismatch",
            "inspect-exit",
            "image-history-exit",
            "history-exit",
            "builder-version",
        ]:
            with self.subTest(failure=failure):
                self.args.output = self.base / failure
                self.assertEqual(self.run_driver(FakeDocker(failure)), 3)
                metadata = self.metadata()
                self.assertEqual(metadata["validation"], "unavailable")
                self.assertEqual(metadata["exit"], 3)
                self.assertIn("unavailable_reason", metadata)
                self.assertEqual(metadata["cleanup_verified"], True)
                if failure == "inspect-exit":
                    self.assertEqual(metadata["image_inspect_exit"], 17)
                if failure == "image-history-exit":
                    self.assertEqual(metadata["image_history_exit"], 18)
                if failure == "history-exit":
                    self.assertEqual(metadata["history_list_exit"], 19)
                if failure == "builder-version":
                    self.assertEqual(metadata["measured_builder_exit"], 0)

    def test_exporter_identity_accepts_one_or_both_matching_lines(self):
        cases = {
            "exporting-only": f"exporting config {CONFIG_ID}\n",
            "writing-only": f"writing image {CONFIG_ID}\n",
            "both-same": (f"exporting config {CONFIG_ID}\nwriting image {CONFIG_ID}\n"),
        }
        for name, text in cases.items():
            with self.subTest(name=name):
                self.assertEqual(perf_build.timed_image_config_id(text), CONFIG_ID)
        with self.assertRaisesRegex(
            perf_build.UnavailableEvidence, "divergent|duplicate|missing"
        ):
            perf_build.timed_image_config_id(
                "exporting config "
                + CONFIG_ID
                + "\nwriting image sha256:"
                + "e" * 64
                + "\n"
            )

    def test_exporter_only_and_writer_only_collection_modes_pass(self):
        for mode in ["exporting-only", "writing-only"]:
            with self.subTest(mode=mode):
                self.args.output = self.base / mode
                self.assertEqual(self.run_driver(FakeDocker(mode)), 0)
                self.assertEqual(self.metadata()["image_config_id"], CONFIG_ID)

    def test_cleanup_identity_mismatch_rejects_success_and_never_prunes(self):
        fake = FakeDocker(mismatch=True)
        self.assertEqual(self.run_driver(fake), 1)
        metadata = self.metadata()
        self.assertEqual(metadata["validation"], "failed")
        self.assertEqual(metadata["cleanup_verified"], False)
        self.assertEqual(metadata["cleanup_exit"], 1)
        self.assertEqual(metadata["exit"], 1)
        self.assertFalse(any("prune" in command for command, _ in fake.commands))
        self.assertFalse(
            any(
                command[:4] == ["docker", "buildx", "rm", "--force"]
                for command, _ in fake.commands
            )
        )

    def test_cleanup_rejects_plain_or_socket_errors_without_removal(self):
        name = "blr-perf08-owned"
        for stdout, stderr in [
            ("Name: blr-perf08-owned\nDriver: docker-container\n", ""),
            ("", "error during connect: no such file or directory\n"),
        ]:
            removed = []

            def runner(command, **_kwargs):
                if command == ["docker", "buildx", "ls", "--format", "json"]:
                    return subprocess.CompletedProcess(
                        command, 0 if stdout else 1, stdout, stderr
                    )
                if command[:4] == ["docker", "buildx", "rm", "--force"]:
                    removed.append(command)
                    return subprocess.CompletedProcess(command, 0, "", "")
                raise AssertionError(command)

            report = perf_build.cleanup_builder(name, self.root, runner, self.base)
            self.assertEqual(report["verified"], False)
            self.assertEqual(removed, [])

    def test_interrupt_during_create_or_build_still_records_cleanup(self):
        for stage in ["create", "build"]:
            with self.subTest(stage=stage):
                self.args.output = self.base / f"interrupt-{stage}"
                fake = FakeDocker(interrupt_stage=stage)
                self.assertEqual(self.run_driver(fake), 130)
                metadata = self.metadata()
                self.assertEqual(metadata["interrupted"], True)
                if stage == "create":
                    self.assertEqual(metadata["cleanup_verified"], False)
                    self.assertFalse(
                        any(
                            command[:4] == ["docker", "buildx", "rm", "--force"]
                            for command, _ in fake.commands
                        )
                    )
                else:
                    self.assertEqual(metadata["cleanup_verified"], True)
                    self.assertTrue(
                        any(
                            command[:4] == ["docker", "buildx", "rm", "--force"]
                            for command, _ in fake.commands
                        )
                    )

    def test_initial_disk_failure_retains_metadata_without_building(self):
        fake = FakeDocker()
        with mock.patch.object(
            perf_build, "disk_snapshot", side_effect=OSError("disk unavailable")
        ):
            self.assertEqual(self.run_driver(fake), 3)
        metadata = self.metadata()
        self.assertEqual(metadata["validation"], "unavailable")
        self.assertIn("initial disk", metadata["error"])
        self.assertIsNone(fake.builder)

    def test_unsupported_buildx_version_rejects_before_output_claim(self):
        with self.assertRaisesRegex(
            perf_build.UnavailableEvidence, "requires Buildx v0.37.1"
        ):
            self.run_driver(FakeDocker("tool-version"))
        self.assertFalse(self.output.exists())

    def test_main_reports_unavailable_evidence_with_exit_three(self):
        argv = ["perf_build.py", "--output", str(self.output)]
        argv += ["--trusted-local-confirm", perf_build.CONFIRMATION]
        stderr = io.StringIO()
        handler = signal.getsignal(signal.SIGTERM)
        with mock.patch.object(sys, "argv", argv), mock.patch.object(
            perf_build,
            "execute",
            side_effect=perf_build.UnavailableEvidence("requires Buildx v0.37.1"),
        ), contextlib.redirect_stderr(stderr):
            self.assertEqual(perf_build.main(), 3)
        self.assertEqual(
            stderr.getvalue(),
            "PERF-08 evidence unavailable: requires Buildx v0.37.1\n",
        )
        self.assertIs(signal.getsignal(signal.SIGTERM), handler)

    def test_missing_disk_after_is_unavailable_evidence(self):
        fake = FakeDocker()
        disk = {
            "path": str(self.base),
            "total_bytes": 3,
            "used_bytes": 2,
            "free_bytes": 1,
        }
        with mock.patch.object(
            perf_build,
            "disk_snapshot",
            side_effect=[disk, disk, OSError("disk probe failed")],
        ):
            self.assertEqual(self.run_driver(fake), 3)
        metadata = self.metadata()
        self.assertEqual(metadata["validation"], "unavailable")
        self.assertEqual(metadata["exit"], 3)
        self.assertIn("disk_after_error", metadata)
        self.assertEqual(metadata["cleanup_verified"], True)

    def test_dirty_confirmation_and_caller_output_protections(self):
        marker_dir = self.base / "existing"
        marker_dir.mkdir()
        marker = marker_dir / "keep"
        marker.write_text("caller data", encoding="utf-8")
        self.args.output = marker_dir
        with self.assertRaises(FileExistsError):
            self.run_driver(FakeDocker())
        self.assertEqual(marker.read_text(encoding="utf-8"), "caller data")

        self.args.output = self.base / "missing-confirmation"
        self.args.trusted_local_confirm = None
        with self.assertRaisesRegex(ValueError, "confirmation"):
            self.run_driver(FakeDocker())
        self.assertFalse(self.args.output.exists())

        self.args.trusted_local_confirm = perf_build.CONFIRMATION
        (self.root / "dirty.txt").write_text("dirty\n", encoding="utf-8")
        self.args.output = self.base / "dirty"
        fake = FakeDocker()

        def dirty_runner(command, **kwargs):
            if command == ["git", "status", "--porcelain", "--untracked-files=all"]:
                return subprocess.CompletedProcess(command, 0, " M dirty.txt\n", "")
            return fake(command, **kwargs)

        with self.assertRaisesRegex(ValueError, "clean source"):
            self.run_driver(dirty_runner)
        self.assertFalse(self.args.output.exists())
        self.assertFalse(
            any(
                command[:3] == ["docker", "buildx", "create"]
                for command, _ in fake.commands
            )
        )

    def test_remote_and_cache_override_environment_is_rejected_before_output_claim(
        self,
    ):
        for key, value in [
            ("DOCKER_HOST", "tcp://builder.example:2375"),
            ("DOCKER_CONTEXT", "remote"),
            ("DOCKER_DEFAULT_PLATFORM", "linux/arm64"),
            ("DOCKER_CONFIG", "/tmp/custom-docker-config"),
            ("BUILDX_NO_DEFAULT_LOAD", "1"),
            ("BUILDKIT_HOST", "tcp://builder.example:1234"),
            ("DOCKER_BUILDKIT", "0"),
        ]:
            with self.subTest(key=key):
                self.args.output = self.base / f"rejected-{key.lower()}"
                with mock.patch.dict(os.environ, {key: value}, clear=False):
                    with self.assertRaisesRegex(ValueError, key):
                        self.run_driver(FakeDocker())
                self.assertFalse(self.args.output.exists())

    def test_source_archive_escape_is_rejected_without_docker(self):
        archive = self.base / "bad.tar"
        with tarfile.open(archive, "w") as output:
            member = tarfile.TarInfo("../escape")
            member.size = 1
            output.addfile(member, io.BytesIO(b"x"))
        with self.assertRaisesRegex(ValueError, "unsupported source"):
            perf_build.extract_source(archive, self.base / "context")


if __name__ == "__main__":
    unittest.main()
