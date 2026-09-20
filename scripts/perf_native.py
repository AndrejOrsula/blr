#!/usr/bin/env python3
"""Manual native orchestration; run it by hand.

Build once from clean exported source, then run each catalog cell or host row in a fresh container.
The fixture tests mock all subprocesses; ordinary gates never execute this driver.
"""

import argparse
import hashlib
import json
import os
import platform
import re
import signal
import subprocess
import sys
import tarfile
import time
import uuid
from pathlib import Path

import perf_samples

RUNTIME_METADATA = r"""{
    uname -a
    printf 'CPU_MODEL='
    grep -m1 '^model name' /proc/cpuinfo || printf 'unavailable\n'
    id
    rustc --version --verbose
    cargo --version
    if [[ -n "${PYO3_PYTHON:-}" ]]; then
        "${PYO3_PYTHON}" --version
    else
        printf 'Python unavailable\n'
    fi
    printf 'RUSTFLAGS=%s\nPYO3_PYTHON=%s\nBLR_PERF_REVISION=%s\nBLR_PERF_DIRTY=%s\n' \
        "${RUSTFLAGS:-unavailable}" "${PYO3_PYTHON:-unavailable}" \
        "${BLR_PERF_REVISION:-unavailable}" "${BLR_PERF_DIRTY:-unavailable}"
} > /artifacts/runtime.txt 2>&1
"""
BUILD = (
    r"""set -euo pipefail
cd /workspace
export CARGO_HOME=/artifacts/cargo CARGO_TARGET_DIR=/artifacts/target
export RUSTFLAGS="${RUSTFLAGS:?image native link flags are required} --cfg blr_perf_probe"
: "${PYO3_PYTHON:?image Python is required}"
"""
    + RUNTIME_METADATA
    + r"""exec cargo build --release --locked -p blr --example perf_probe
"""
)
LIST = r"""set -euo pipefail
exec /probe/perf_probe --list-cells "$1" > /artifacts/catalog.txt 2> /artifacts/stderr.log
"""
CELL = (
    r"""set -euo pipefail
export BLR_PERF_REVISION="$1" BLR_PERF_DIRTY=0
"""
    + RUNTIME_METADATA
    + r"""exec /probe/perf_probe --cell "$2" > /artifacts/stdout.log 2> /artifacts/stderr.log
"""
)
ROW = (
    r"""set -euo pipefail
export BLR_PERF_REVISION="$1" BLR_PERF_DIRTY=0
"""
    + RUNTIME_METADATA
    + r"""exec /probe/perf_probe "$2" > /artifacts/stdout.log 2> /artifacts/stderr.log
"""
)

PERF06_RUNTIME_MARKER = "BLR-PERF-06-RUNTIME-ORACLE-PASSED"
PERF06_RUNTIME_PROOF = re.compile(
    rf"^PERF-06 runtime child: status=exit status: 0, "
    rf'marker="{re.escape(PERF06_RUNTIME_MARKER)}", stderr=".*"$'
)
DOCKER_ENV_OVERRIDES = (
    "DOCKER_DEFAULT_PLATFORM",
    "DOCKER_CONFIG",
    "DOCKER_TLS_VERIFY",
    "DOCKER_CERT_PATH",
    "BUILDX_BUILDER",
    "BUILDX_NO_DEFAULT_LOAD",
    "BUILDX_CONFIG",
    "BUILDKIT_HOST",
    "DOCKER_BUILDKIT",
    "BUILDX_PLATFORM",
)
HOST_ROWS = {"perf06", "perf07"}
NATIVE_DIAGNOSTIC_ROWS = {"perf01", "perf02", "perf03", "perf04", "perf05"}
ALLOCATOR_REPORT = re.compile(
    r"^Error: Not freed memory blocks: (?P<memory_blocks>[0-9]+), "
    r"total unfreed memory (?P<unfreed_mb>[0-9]+\.[0-9]+) MB$"
)


class StageFailure(Exception):
    """A subprocess failed; retain its direct exit and every partial artifact."""

    def __init__(self, stage, code, detail=""):
        super().__init__(f"{stage} exited {code}" + (f": {detail}" if detail else ""))
        self.code = code


class DriverInterrupted(KeyboardInterrupt):
    """Route termination through the same owned-container cleanup as Ctrl-C."""

    def __init__(self, signum):
        super().__init__(f"signal {signum}")
        self.signum = signum


def interrupt(signum, _frame):
    raise DriverInterrupted(signum)


def write_json(path, value):
    path.write_text(
        json.dumps(value, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )


def _native_allocator_cell(row, cell):
    """Return whether a cell may emit Blender's shutdown allocator diagnostic."""
    if row not in NATIVE_DIAGNOSTIC_ROWS or not isinstance(cell, str):
        return False
    try:
        if cell not in perf_samples.native_cells(row):
            return False
    except ValueError:
        return False
    return not (row == "perf05" and cell.split("/", 2)[1] == "fake-operator")


def split_native_stdout(content, row, cell=None):
    """Separate strict JSONL samples from one exact trailing native diagnostic."""
    if not isinstance(content, str):
        raise ValueError("native stdout must be text")
    lines = content.splitlines()
    diagnostic_indexes = []
    diagnostics = []
    samples = []
    for index, line in enumerate(lines):
        match = ALLOCATOR_REPORT.fullmatch(line)
        if match:
            diagnostic_indexes.append(index)
            diagnostics.append(
                {
                    "kind": "blender-shutdown-allocator-report",
                    "text": line,
                    "memory_blocks": int(match["memory_blocks"]),
                    "unfreed_mb": match["unfreed_mb"],
                }
            )
            continue
        try:
            json.loads(line)
        except (TypeError, ValueError) as error:
            raise ValueError(
                f"native stdout contains unexpected non-JSON text at line {index + 1}"
            ) from error
        samples.append(line)
    if diagnostic_indexes:
        if not _native_allocator_cell(row, cell):
            raise ValueError("allocator diagnostic is not allowed for this native cell")
        if len(diagnostic_indexes) != 1:
            raise ValueError("native stdout contains duplicate allocator diagnostics")
        if diagnostic_indexes[0] != len(lines) - 1:
            raise ValueError("allocator diagnostic is not the trailing native output")
        if not samples:
            raise ValueError("allocator diagnostic has no JSON samples")
    return samples, diagnostics


def _raw_stdout_evidence(directory):
    directory = Path(directory)
    path = directory / "stdout.log"
    content = path.read_bytes()
    return {
        "path": "stdout.log",
        "sha256": hashlib.sha256(content).hexdigest(),
        "bytes": len(content),
    }


def collect_sample_stream(directory, row, cell=None):
    """Normalize one retained native stdout stream and return its evidence."""
    directory = Path(directory)
    path = directory / "stdout.log"
    content = path.read_bytes()
    raw_stdout = {
        "path": "stdout.log",
        "sha256": hashlib.sha256(content).hexdigest(),
        "bytes": len(content),
    }
    lines, diagnostics = split_native_stdout(content.decode("utf-8"), row, cell)
    (directory / "samples.jsonl").write_text(
        "".join(f"{line}\n" for line in lines), encoding="utf-8"
    )
    return lines, {
        "raw_stdout": raw_stdout,
        "diagnostics": diagnostics,
    }


def _record_sample_stream(entry, directory, row, cell=None):
    """Attach stream evidence while retaining raw bytes when normalization fails."""
    try:
        lines, evidence = collect_sample_stream(directory, row, cell)
    except (OSError, ValueError):
        try:
            entry["sample_stream"] = {
                "raw_stdout": _raw_stdout_evidence(directory),
                "diagnostics": [],
            }
        except OSError:
            pass
        raise
    entry["sample_stream"] = evidence
    return lines


def collector_file_evidence():
    """Hash the external collector files independently from the measured source."""
    files = {}
    for path in (Path(__file__).resolve(), Path(perf_samples.__file__).resolve()):
        content = path.read_bytes()
        files[path.name] = {
            "path": str(path),
            "sha256": hashlib.sha256(content).hexdigest(),
            "bytes": len(content),
        }
    return {
        "scope": "external collector files; independent of measured source archive",
        "files": files,
    }


def runtime_evidence(path, output):
    """Require retained uname, CPU and tool identity from a container process."""
    content = path.read_text(encoding="utf-8")
    lines = content.splitlines()
    if not lines or not lines[0].startswith("Linux "):
        raise ValueError(f"runtime metadata lacks Linux uname: {path}")
    required = {
        "CPU_MODEL=": "CPU model",
        "rustc ": "rustc version",
        "cargo ": "cargo version",
    }
    for prefix, label in required.items():
        if not any(line.startswith(prefix) for line in lines):
            raise ValueError(f"runtime metadata lacks {label}: {path}")
    cpu = next(
        line.removeprefix("CPU_MODEL=").strip()
        for line in lines
        if line.startswith("CPU_MODEL=")
    )
    if not cpu or cpu == "unavailable":
        raise perf_samples.UnavailableEvidence(
            f"runtime CPU identity is unavailable: {path}"
        )
    if "Python unavailable" in lines:
        raise perf_samples.UnavailableEvidence(
            f"runtime Python identity is unavailable: {path}"
        )
    if not any(re.match(r"Python [0-9]+\.[0-9]+", line) for line in lines):
        raise ValueError(f"runtime metadata lacks Python version: {path}")
    return {
        "path": str(path.relative_to(output)),
        "sha256": hashlib.sha256(content.encode("utf-8")).hexdigest(),
        "bytes": len(content.encode("utf-8")),
    }


def external_output(value, root):
    """Claim a new directory atomically, rejecting aliases and caller-owned content."""
    path = Path(value)
    if not path.is_absolute() or ".." in path.parts:
        raise ValueError("output must be an absolute path without parent components")
    if (
        path != path.resolve()
        or ":" in str(path)
        or any(ord(char) < 32 for char in str(path))
    ):
        raise ValueError("output must be canonical and valid as a Docker bind path")
    for component in [path, *path.parents]:
        if component.is_symlink():
            raise ValueError("output must not contain symlink components")
    if path == root or root in path.parents or path in root.parents:
        raise ValueError("output must be outside, and must not contain, the repository")
    # Do not reuse even an empty caller directory; mkdir supplies exclusive ownership.
    path.mkdir(mode=0o700)
    return path


def extract_source(archive, destination):
    """Only ordinary Git source files/directories belong in the exported tree."""
    destination.mkdir(mode=0o700)
    with tarfile.open(archive) as source:
        for member in source.getmembers():
            relative = Path(member.name)
            if (
                relative.is_absolute()
                or ".." in relative.parts
                or ".git" in relative.parts
                or not (member.isfile() or member.isdir())
            ):
                raise ValueError(f"unsupported source archive member: {member.name}")
            target = destination / relative
            if member.isdir():
                target.mkdir(parents=True, exist_ok=True)
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                with source.extractfile(member) as data, target.open("xb") as output:
                    while chunk := data.read(1024 * 1024):
                        output.write(chunk)
                target.chmod(0o755 if member.mode & 0o111 else 0o644)


def wrapper_environment(image, name, uid, gid, base_environment=None):
    # Carry Docker connection/tool lookup settings, but never ambient wrapper capabilities.
    if base_environment is None:
        base_environment = os.environ
    environment = {
        key: value
        for key, value in base_environment.items()
        if not key.startswith(("BLR_", "ENABLE_", "DOCKER_RUN_"))
        and key
        not in {"IMAGE_NAME", "CONTAINER_NAME", "REPOSITORY_NAME", "DOCKERHUB_USER"}
    }
    environment.update(
        IMAGE_NAME=image,
        CONTAINER_NAME=name,
        BLR_TRUSTED_LOCAL="true",
        BLR_CONTAINER_INTERACTIVE="false",
        BLR_CONTAINER_UID=str(uid),
        BLR_CONTAINER_GID=str(gid),
        ENABLE_GPU="false",
        ENABLE_GUI="false",
        ENABLE_HOST_NETWORK="false",
        ENABLE_HOST_IPC="false",
    )
    return environment


def cleanup_container(
    name, image_id, root, runner, docker_prefix=None, environment=None
):
    """Verify --rm, or remove only an inspected container from this exact invocation."""
    report = {"name": name, "verified": False, "commands": []}
    docker_prefix = docker_prefix or ["docker"]

    def query(command):
        command = [*docker_prefix, *command[1:]]
        result = runner(
            command,
            cwd=root,
            env=environment,
            capture_output=True,
            text=True,
            check=False,
        )
        report["commands"].append({"command": command, "exit": result.returncode})
        if result.returncode:
            raise ValueError(f"cleanup command exited {result.returncode}")
        return result.stdout.strip()

    listing = [
        "docker",
        "container",
        "ls",
        "--all",
        "--filter",
        f"name=^/{name}$",
        "--format",
        "{{.ID}}",
    ]
    try:
        remaining = query(listing)
        report["remaining_ids"] = remaining
        if remaining:
            if not re.fullmatch(r"[0-9a-f]{12,64}", remaining):
                raise ValueError("cleanup did not identify exactly one container")
            inspected = json.loads(query(["docker", "container", "inspect", remaining]))
            if not isinstance(inspected, list) or len(inspected) != 1:
                raise ValueError("ambiguous container cleanup identity")
            container = inspected[0]
            identity = container.get("Id", "")
            if (
                not re.fullmatch(r"[0-9a-f]{64}", identity)
                or not identity.startswith(remaining)
                or container.get("Name") != f"/{name}"
                or container.get("Image") != image_id
            ):
                raise ValueError("refusing cleanup of an unrelated container")
            query(["docker", "container", "rm", "--force", identity])
            report["remaining_ids"] = query(listing)
            if report["remaining_ids"]:
                raise ValueError("owned container remains after cleanup")
        report["verified"] = True
    except (OSError, ValueError, AttributeError) as error:
        report["error"] = str(error)
    return report


def sanitized_docker_environment():
    """Reject endpoint, config, and platform overrides outside local defaults."""
    environment = os.environ.copy()
    if environment.get("DOCKER_HOST"):
        raise ValueError("DOCKER_HOST override is forbidden for native collection")
    docker_context = environment.get("DOCKER_CONTEXT", "")
    if docker_context and docker_context != "default":
        raise ValueError(
            "non-default DOCKER_CONTEXT is forbidden for native collection"
        )
    for key in DOCKER_ENV_OVERRIDES:
        if environment.get(key):
            raise ValueError(f"{key} override is forbidden for native collection")
    return environment


def architecture_family(value):
    if not isinstance(value, str):
        return None
    return {"amd64": "amd64", "x86_64": "amd64"}.get(value.lower())


def _single_json(text, label):
    try:
        value = json.loads(text)
    except (TypeError, ValueError) as error:
        raise ValueError(f"{label} is not valid JSON") from error
    if isinstance(value, list):
        if len(value) != 1:
            raise ValueError(f"{label} did not identify exactly one object")
        value = value[0]
    if not isinstance(value, dict):
        raise ValueError(f"{label} is not a JSON object")
    return value


def docker_endpoint_evidence(runner, root, docker_prefix, environment):
    """Capture one local default Docker endpoint and its controller/daemon identity."""

    def capture(command):
        command = [*docker_prefix, *command]
        result = runner(
            command,
            cwd=root,
            env=environment,
            capture_output=True,
            text=True,
            check=False,
        )
        if result.returncode:
            raise StageFailure(command[0], result.returncode, result.stderr.strip())
        return result.stdout.strip()

    context_name = capture(["context", "show"])
    if context_name != "default":
        raise ValueError("Docker context is not the default context")
    context = _single_json(
        capture(["context", "inspect", "--format", "{{json .}}", "default"]),
        "Docker context inspect output",
    )
    if context.get("Name") != "default":
        raise ValueError("Docker context inspect is not the default context")
    endpoints = context.get("Endpoints")
    if not isinstance(endpoints, dict) or set(endpoints) != {"docker"}:
        raise ValueError("Docker context has an ambiguous endpoint set")
    endpoint_info = endpoints.get("docker") if isinstance(endpoints, dict) else None
    endpoint = endpoint_info.get("Host") if isinstance(endpoint_info, dict) else None
    if not isinstance(endpoint, str) or not re.fullmatch(r"unix:///[^?]+", endpoint):
        raise ValueError("Docker context endpoint is not a local unix socket")
    if environment.get("DOCKER_HOST"):
        raise ValueError("DOCKER_HOST override is forbidden for native collection")

    version = _single_json(
        capture(["version", "--format", "{{json .}}"]),
        "Docker version output",
    )
    controller = version.get("Client")
    daemon_version = version.get("Server")
    if not isinstance(controller, dict) or not isinstance(daemon_version, dict):
        raise ValueError("Docker version lacks controller or daemon identity")
    if not isinstance(controller.get("Version"), str) or not isinstance(
        daemon_version.get("Version"), str
    ):
        raise ValueError("Docker version lacks controller or daemon version")
    daemon = _single_json(
        capture(["info", "--format", "{{json .}}"]), "Docker daemon info output"
    )
    if not isinstance(daemon.get("ID"), str) or not daemon["ID"]:
        raise ValueError("Docker daemon info lacks an exact daemon ID")
    if not isinstance(daemon.get("OSType"), str) or not daemon["OSType"]:
        raise ValueError("Docker daemon info lacks an operating system")
    if not isinstance(daemon.get("Architecture"), str) or not daemon["Architecture"]:
        raise ValueError("Docker daemon info lacks an architecture")
    if not isinstance(daemon.get("ServerVersion"), str) or not daemon["ServerVersion"]:
        raise ValueError("Docker daemon info lacks a server version")
    if daemon["ServerVersion"] != daemon_version["Version"]:
        raise ValueError("Docker daemon versions disagree")
    if daemon["OSType"].lower() != "linux":
        raise ValueError("Docker daemon is not Linux")
    if architecture_family(daemon["Architecture"]) != "amd64":
        raise ValueError("Docker daemon is not amd64/x86_64")
    return {
        "context": context,
        "context_name": context_name,
        "endpoint": endpoint,
        "controller": controller,
        "daemon_version": daemon_version,
        "daemon": daemon,
    }


def perf06_runtime_proof_line(stderr):
    """Return the one exact successful child-proof line, or reject the proof."""
    candidates = [line for line in stderr.splitlines() if PERF06_RUNTIME_MARKER in line]
    if (
        len(candidates) != 1
        or candidates[0].count(PERF06_RUNTIME_MARKER) != 1
        or not PERF06_RUNTIME_PROOF.fullmatch(candidates[0])
    ):
        return None
    return candidates[0]


def execute(args, root=None, runner=subprocess.run):
    root = (root or Path(__file__).resolve().parent.parent).resolve()
    row = getattr(args, "row", "perf03")
    host_row = row in HOST_ROWS
    expected = set() if host_row else set(perf_samples.native_cells(row))
    expected_groups = perf_samples.expected_groups(row)
    uid, gid = os.getuid(), os.getgid()
    if uid == 0 or gid == 0:
        raise ValueError("native driver requires a non-root host UID and GID")
    if args.trusted_local_confirm != "I_UNDERSTAND":
        raise ValueError("command-scoped trusted-local confirmation is required")
    if not re.fullmatch(
        r"sha256:[0-9a-f]{64}|[A-Za-z0-9][A-Za-z0-9_.:/-]*@sha256:[0-9a-f]{64}",
        args.image,
    ):
        raise ValueError(
            "image must be an immutable local SHA-256 ID or repository digest"
        )
    docker_environment = sanitized_docker_environment()

    def capture(command, environment=None):
        result = runner(
            command,
            cwd=root,
            env=environment,
            capture_output=True,
            text=True,
            check=False,
        )
        if result.returncode:
            raise StageFailure(command[0], result.returncode, result.stderr.strip())
        return result.stdout.strip()

    revision = capture(["git", "rev-parse", "HEAD"])
    if not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise ValueError("Git did not return a full source SHA")
    if capture(["git", "status", "--porcelain", "--untracked-files=all"]):
        raise ValueError("native release evidence requires a clean source tree")
    # Match run.bash's Docker-group policy; sudo must already be available noninteractively.
    docker_prefix = (
        ["docker"]
        if "docker" in capture(["id", "-nG"]).split()
        else ["sudo", "-n", "docker"]
    )
    docker_evidence = docker_endpoint_evidence(
        runner, root, docker_prefix, docker_environment
    )
    inspected = json.loads(
        capture(
            [*docker_prefix, "image", "inspect", args.image],
            docker_environment,
        )
    )
    if not isinstance(inspected, list) or len(inspected) != 1:
        raise ValueError("image inspection did not identify exactly one local image")
    image = inspected[0]
    if not isinstance(image, dict) or (image.get("Os"), image.get("Architecture")) != (
        "linux",
        "amd64",
    ):
        raise ValueError("native evidence requires the declared Linux/amd64 image")
    if image.get("Os") != docker_evidence["daemon"]["OSType"].lower():
        raise ValueError("image operating system differs from the Docker daemon")
    if architecture_family(image.get("Architecture")) != architecture_family(
        docker_evidence["daemon"]["Architecture"]
    ):
        raise ValueError("image architecture differs from the Docker daemon")
    image_id = image.get("Id", "")
    if not re.fullmatch(r"sha256:[0-9a-f]{64}", image_id):
        raise ValueError("image inspection did not return a content-addressed image ID")
    if args.image.startswith("sha256:") and image_id != args.image:
        raise ValueError("inspected image differs from the requested immutable ID")
    if "@" in args.image and args.image not in image.get("RepoDigests", []):
        raise ValueError(
            "requested repository digest is absent from local image metadata"
        )

    output = external_output(args.output, root)
    if row == "perf05":
        schedule = {
            "cold": {"warmups": 0, "repetitions": 1},
            "warm": {"warmups": 3, "repetitions": 11},
        }
        warmups = {mode: values["warmups"] for mode, values in schedule.items()}
        operation_repetitions = {
            mode: values["repetitions"] for mode, values in schedule.items()
        }
        sample_protocol = (
            "cold cells: 0 warmups and 1 timed operation; "
            "warm cells: 3 warmups and 11 timed operations per native cell"
        )
    elif row == "perf06":
        schedule = {
            "operation": {"warmups": 0, "repetitions": 11},
            "map-length-observation": {"warmups": 0, "repetitions": 1},
        }
        warmups = 0
        operation_repetitions = 11
        sample_protocol = (
            "0 warmups and 11 timed operations per operation group; "
            "6 single map-length observations"
        )
    elif row == "perf07":
        schedule = {"default": {"warmups": 3, "repetitions": 11}}
        warmups = 3
        operation_repetitions = 11
        sample_protocol = "3 warmups and 11 timed operations per operation group"
    else:
        schedule = {"default": {"warmups": 3, "repetitions": 11}}
        warmups = 3
        operation_repetitions = 11
        sample_protocol = (
            "3 warmups, 11 timed operations, and 1 retention observation per native cell"
            if row == "perf01"
            else (
                "operation cells: 3 warmups and 11 timed operations; retention cells: 1 observation"
                if row == "perf03"
                else "3 warmups and 11 timed operations per native cell"
            )
        )
    separate_observations = (
        len(perf_samples._perf01_observation_keys()) if row == "perf01" else 0
    )
    declared_group_count = len(expected_groups) + separate_observations
    declared_sample_count = sum(expected_groups.values()) + separate_observations
    controller_uname = platform.uname()._asdict()
    controller_cpu_model = next(
        (
            line.partition(":")[2].strip()
            for line in Path("/proc/cpuinfo").read_text().splitlines()
            if line.startswith("model name")
        ),
        "unavailable",
    )
    controller_logical_cpus = os.cpu_count()
    measurement_containers = 1 if host_row else len(expected)
    process_counts = {
        "build_container": 1,
        "catalog_container": 0 if host_row else 1,
        "measurement_container": measurement_containers,
        "cell_container": 0 if host_row else len(expected),
        "row_container": 1 if host_row else 0,
        "untimed_runtime_child": 1 if row == "perf06" else 0,
    }
    process_counts["total_containers"] = sum(
        process_counts[key]
        for key in ["build_container", "catalog_container", "measurement_container"]
    )
    process_counts["total_primary_processes"] = (
        process_counts["total_containers"] + process_counts["untimed_runtime_child"]
    )
    metadata = {
        "schema_version": 1,
        "row": row,
        "collector": collector_file_evidence(),
        "revision": revision,
        "dirty": "0",
        "profile": "release",
        "image_requested": args.image,
        "docker_command": docker_prefix,
        "docker_context_name": docker_evidence["context_name"],
        "docker_context": docker_evidence["context"],
        "docker_endpoint": docker_evidence["endpoint"],
        "docker_controller": docker_evidence["controller"],
        "docker_daemon_version": docker_evidence["daemon_version"],
        "docker_daemon": docker_evidence["daemon"],
        "image_id": image_id,
        "image_repo_digests": image.get("RepoDigests", []),
        "image_os": image.get("Os"),
        "image_architecture": image.get("Architecture"),
        "host_scope": "controller",
        "host": controller_uname,
        "logical_cpus": controller_logical_cpus,
        "cpu_model": controller_cpu_model,
        "controller_host": {
            "scope": "controller",
            "uname": controller_uname,
            "logical_cpus": controller_logical_cpus,
            "cpu_model": controller_cpu_model,
        },
        "runtime_metadata": {
            "scope": "fresh build container",
            "path": "build/runtime.txt",
            "contents": "container uname, CPU model, identity, and tool versions",
        },
        "docker_daemon_identity": {
            "scope": "runtime daemon",
            "id": docker_evidence["daemon"]["ID"],
            "os": docker_evidence["daemon"]["OSType"],
            "architecture": docker_evidence["daemon"]["Architecture"],
            "server_version": docker_evidence["daemon"]["ServerVersion"],
        },
        "uid": uid,
        "gid": gid,
        "warmups": warmups,
        "operation_repetitions": operation_repetitions,
        "retention_observations": 1 if row in {"perf01", "perf03"} else 0,
        "observations_per_cell": 1 if row == "perf01" else 0,
        "observations_per_row": 6 if row == "perf06" else 0,
        "cell_schedules": schedule,
        "sample_protocol": sample_protocol,
        "declared_group_count": declared_group_count,
        "declared_sample_count": declared_sample_count,
        "declared_process_counts": process_counts,
        "process_count_scope": "container entry processes and the runtime oracle child; excludes compiler, metadata and other tooling subprocesses",
        "runtime_oracle": None,
        "process_policy": (
            "one fresh host-row container/owner-thread process; PERF-06 helper threads are"
            " limited to the Python-free mutex phase"
            if host_row
            else "one catalog cell per fresh container/owner-thread process"
        ),
        "scope": f"PERF-{row[-2:]} sample collection; not complete R5 acceptance",
        "stages": [],
        "cells": [],
        "rows": [],
        "container_cleanup": [],
        "validation": "skipped",
    }
    run_name = "blr-perf-" + uuid.uuid4().hex

    def stage(name, command, directory, environment=None):
        observation = {"name": name, "command": command, "exit": None}
        metadata["stages"].append(observation)
        write_json(output / "metadata.json", metadata)
        with (directory / "driver.stdout.log").open("wb") as stdout, (
            directory / "driver.stderr.log"
        ).open("wb") as stderr:
            start = time.monotonic_ns()
            try:
                result = runner(
                    command,
                    cwd=root,
                    env=environment,
                    stdout=stdout,
                    stderr=stderr,
                    check=False,
                )
            finally:
                observation["end_to_end_ns"] = time.monotonic_ns() - start
        observation["exit"] = result.returncode
        write_json(output / "metadata.json", metadata)
        if result.returncode:
            raise StageFailure(name, result.returncode)

    def container(name, directory, script, arguments=(), probe=None):
        command = [
            str(output / "source/.docker/run.bash"),
            "--trusted-local-confirm",
            "I_UNDERSTAND",
            "-v",
            f"{output / 'source'}:/workspace:ro",
            "-v",
            f"{directory}:/artifacts:rw",
        ]
        if probe is not None:
            command += ["-v", f"{probe}:/probe:ro"]
        command += ["bash", "-c", script, "blr-perf", *arguments]
        container_name = f"{run_name}-{name}"
        failure = None
        try:
            stage(
                name,
                command,
                directory,
                wrapper_environment(
                    image_id,
                    container_name,
                    uid,
                    gid,
                    docker_environment,
                ),
            )
        except (StageFailure, OSError, KeyboardInterrupt) as error:
            failure = error
        # --rm is requested by the wrapper. Verify disappearance before accepting samples;
        # a daemon/query failure is not proof that the owned container was removed.
        cleanup = cleanup_container(
            container_name,
            image_id,
            root,
            runner,
            docker_prefix,
            docker_environment,
        )
        metadata["container_cleanup"].append(cleanup)
        if failure:
            raise failure
        if not cleanup["verified"]:
            raise ValueError(f"container cleanup is unproved: {container_name}")

    status = 1
    try:
        write_json(output / "metadata.json", metadata)
        archive = output / "source.tar"
        stage(
            "archive",
            ["git", "archive", "--format=tar", f"--output={archive}", revision],
            output,
        )
        metadata["source_archive_sha256"] = hashlib.sha256(
            archive.read_bytes()
        ).hexdigest()
        extract_source(archive, output / "source")
        metadata["generated_sha256"] = hashlib.sha256(
            (output / "source/crates/blr_sys/generated/blr.rs").read_bytes()
        ).hexdigest()
        build = output / "build"
        build.mkdir(mode=0o700)
        container("build", build, BUILD)
        metadata["runtime_metadata"]["evidence"] = runtime_evidence(
            build / "runtime.txt", output
        )
        write_json(output / "metadata.json", metadata)
        probe = build / "target/release/examples"
        metadata["probe_sha256"] = hashlib.sha256(
            (probe / "perf_probe").read_bytes()
        ).hexdigest()
        if host_row:
            row_directory = output / "row"
            row_directory.mkdir(mode=0o700)
            entry = {
                "id": row,
                "directory": str(row_directory.relative_to(output)),
                "validation": "skipped",
            }
            metadata["rows"].append(entry)
            try:
                container("row", row_directory, ROW, (revision, row), probe=probe)
            except StageFailure as error:
                try:
                    _record_sample_stream(entry, row_directory, row)
                except (OSError, ValueError):
                    pass
                entry.update(
                    collection="failed",
                    collection_exit=error.code,
                    validation="skipped",
                    validation_reason="collection failed before validation",
                )
                raise
            except (OSError, ValueError, KeyboardInterrupt):
                try:
                    _record_sample_stream(entry, row_directory, row)
                except (OSError, ValueError):
                    pass
                entry.update(
                    collection="failed",
                    validation="skipped",
                    validation_reason="collection or cleanup failed before validation",
                )
                raise
            entry.update(collection="passed", collection_exit=0)
            try:
                lines = _record_sample_stream(entry, row_directory, row)
            except (OSError, ValueError):
                entry.update(validation="failed", validation_exit=1)
                raise
            try:
                entry["runtime_metadata"] = runtime_evidence(
                    row_directory / "runtime.txt", output
                )
            except perf_samples.UnavailableEvidence:
                entry.update(validation="unavailable", validation_exit=3)
                raise
            except (OSError, ValueError):
                entry.update(validation="failed", validation_exit=1)
                raise
            try:
                stderr = (row_directory / "stderr.log").read_text(encoding="utf-8")
            except OSError:
                entry.update(validation="failed", validation_exit=1)
                raise
            if row == "perf06":
                proof_line = perf06_runtime_proof_line(stderr)
                marker_found = proof_line is not None
                metadata["runtime_oracle"] = {
                    "marker": PERF06_RUNTIME_MARKER,
                    "found": marker_found,
                    "proof_line": proof_line,
                    "stderr": str((row_directory / "stderr.log").relative_to(output)),
                }
                if not marker_found:
                    entry.update(validation="failed", validation_exit=1)
                    raise ValueError(
                        "PERF-06 runtime oracle proof is absent or unsuccessful"
                    )
            try:
                summary = perf_samples.summarize(lines, row, revision, "0")
            except perf_samples.UnavailableEvidence:
                entry.update(validation="unavailable", validation_exit=3)
                raise
            except ValueError:
                entry.update(validation="failed", validation_exit=1)
                raise
            write_json(row_directory / "summary.json", summary)
            entry.update(validation="passed", validation_exit=0)
            with (output / "samples.jsonl").open("w", encoding="utf-8") as aggregate:
                for line in lines:
                    aggregate.write(line + "\n")
        else:
            listing = output / "listing"
            listing.mkdir(mode=0o700)
            container("catalog", listing, LIST, (row,), probe=probe)
            cells = (listing / "catalog.txt").read_text(encoding="utf-8").splitlines()
            if len(cells) != len(expected) or set(cells) != expected:
                raise ValueError(
                    f"native catalog differs from the complete {row} matrix"
                )
            metadata["declared_cells"] = cells
            cell_root = output / "cells"
            cell_root.mkdir(mode=0o700)
            with (output / "samples.jsonl").open("w", encoding="utf-8") as aggregate:
                for index, cell in enumerate(cells):
                    directory = cell_root / f"{index:03}"
                    directory.mkdir(mode=0o700)
                    entry = {
                        "id": cell,
                        "directory": str(directory.relative_to(output)),
                        "validation": "skipped",
                    }
                    metadata["cells"].append(entry)
                    try:
                        container(
                            f"cell-{index:03}", directory, CELL, (revision, cell), probe
                        )
                    except (StageFailure, OSError, ValueError, KeyboardInterrupt):
                        try:
                            _record_sample_stream(entry, directory, row, cell)
                        except (OSError, ValueError):
                            pass
                        raise
                    try:
                        lines = _record_sample_stream(entry, directory, row, cell)
                    except (OSError, ValueError):
                        entry.update(validation="failed", validation_exit=1)
                        raise
                    try:
                        entry["runtime_metadata"] = runtime_evidence(
                            directory / "runtime.txt", output
                        )
                    except perf_samples.UnavailableEvidence:
                        entry.update(validation="unavailable", validation_exit=3)
                        raise
                    except (OSError, ValueError):
                        entry.update(validation="failed", validation_exit=1)
                        raise
                    try:
                        (directory / "stderr.log").read_text(encoding="utf-8")
                    except OSError:
                        entry.update(validation="failed", validation_exit=1)
                        raise
                    try:
                        summary = perf_samples.summarize(
                            lines, row, revision, "0", cell=cell
                        )
                    except perf_samples.UnavailableEvidence:
                        entry.update(validation="unavailable", validation_exit=3)
                        raise
                    except ValueError:
                        entry.update(validation="failed", validation_exit=1)
                        raise
                    write_json(directory / "summary.json", summary)
                    entry.update(validation="passed", validation_exit=0)
                    for line in lines:
                        aggregate.write(line + "\n")
                    aggregate.flush()
        with (output / "samples.jsonl").open(encoding="utf-8") as lines:
            summary = perf_samples.summarize(lines, row, revision, "0")
        if (
            hashlib.sha256((probe / "perf_probe").read_bytes()).hexdigest()
            != metadata["probe_sha256"]
        ):
            raise ValueError("compiled probe bytes changed during collection")
        write_json(output / "summary.json", summary)
        metadata["validation"] = "passed"
        status = 0
    except StageFailure as error:
        metadata["error"] = str(error)
        status = error.code if error.code > 0 else 128 - error.code
    except KeyboardInterrupt as error:
        metadata.update(interrupted=True, error="interrupted by operator")
        status = 128 + getattr(error, "signum", signal.SIGINT)
    except perf_samples.UnavailableEvidence as error:
        metadata.update(validation="unavailable", error=str(error))
        status = 3
    except (OSError, ValueError, tarfile.TarError) as error:
        metadata.update(validation="failed", error=str(error))
    finally:
        metadata["exit"] = status
        metadata["cell_container_invocations"] = sum(
            stage["name"].startswith("cell-") for stage in metadata["stages"]
        )
        metadata["row_container_invocations"] = sum(
            stage["name"] == "row" for stage in metadata["stages"]
        )
        write_json(output / "metadata.json", metadata)
        print(f"artifact: {output}")
    return status


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--row",
        choices=[
            "perf01",
            "perf02",
            "perf03",
            "perf04",
            "perf05",
            "perf06",
            "perf07",
        ],
        default="perf03",
    )
    parser.add_argument("--image", required=True)
    parser.add_argument(
        "--output",
        type=Path,
        required=True,
        help="new external directory; parent must exist",
    )
    parser.add_argument(
        "--trusted-local-confirm", choices=["I_UNDERSTAND"], required=True
    )
    args = parser.parse_args()
    previous_handler = signal.signal(signal.SIGTERM, interrupt)
    try:
        return execute(args)
    except (OSError, ValueError, StageFailure) as error:
        print(f"native performance driver: {error}", file=sys.stderr)
        return error.code if isinstance(error, StageFailure) and error.code > 0 else 1
    finally:
        signal.signal(signal.SIGTERM, previous_handler)


if __name__ == "__main__":
    sys.exit(main())
