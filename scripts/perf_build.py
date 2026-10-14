#!/usr/bin/env python3
"""Manual PERF-08 cold Docker benchmark collection.

This is a manual benchmark driver.  It exports a clean Git
revision, creates one owned ephemeral ``docker-container`` Buildx builder, and
times the prescribed build.  The fixture test mocks every subprocess; ordinary
repository checks never run this driver.
"""

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import uuid
from pathlib import Path

BUILD_ARGV = [
    "docker",
    "build",
    "--target",
    "test",
    "--no-cache",
    "--pull",
    "--progress=plain",
    ".",
]
TIMED_BUILD_ARGV = ["/usr/bin/time", "-v", *BUILD_ARGV]
BUILDER_DRIVER = "docker-container"
CONFIRMATION = "I_UNDERSTAND"
NETWORK_FAILURE = re.compile(
    r"(?:failed to resolve source metadata for|failed to do request:.*(?:https?://|"
    r"dial tcp)|lookup .*: no such host|network is unreachable|no route to host|"
    r"(?:connection|i/o|tls) (?:timed? out|timeout)|context deadline exceeded)",
    re.IGNORECASE,
)
SHA256 = re.compile(r"sha256:[0-9a-f]{64}\b")
SAFE_HISTORY_COMPONENT = re.compile(r"[A-Za-z0-9_.-]+\Z")
DOCKER_ENV_OVERRIDES = (
    "DOCKER_HOST",
    "DOCKER_CONTEXT",
    "DOCKER_DEFAULT_PLATFORM",
    "DOCKER_CONFIG",
    "DOCKER_TLS_VERIFY",
    "DOCKER_CERT_PATH",
    "BUILDX_BUILDER",
    "BUILDX_NO_DEFAULT_LOAD",
    "BUILDX_CONFIG",
    "BUILDKIT_HOST",
    "DOCKER_BUILDKIT",
)


class StageFailure(Exception):
    """A subprocess failed; preserve its direct exit and captured detail."""

    def __init__(self, stage, code, detail=""):
        super().__init__(f"{stage} exited {code}" + (f": {detail}" if detail else ""))
        self.stage = stage
        self.code = exit_status(code)
        self.detail = detail


class UnavailableEvidence(Exception):
    """Build completed, but exact image/history evidence is unavailable."""


class DriverInterrupted(KeyboardInterrupt):
    """Route termination through owned-builder cleanup."""

    def __init__(self, signum):
        super().__init__(f"signal {signum}")
        self.signum = signum


def interrupt(signum, _frame):
    raise DriverInterrupted(signum)


def exit_status(code):
    """Map subprocess signal exits to the shell status while retaining raw exits in metadata."""
    if not isinstance(code, int) or code == 0:
        return 0 if code == 0 else 1
    return code if code > 0 else 128 - code


def write_json(path, value):
    path.write_text(
        json.dumps(value, indent=2, sort_keys=True) + "\n", encoding="utf-8"
    )


def _canonical_path(value):
    path = Path(value)
    if not path.is_absolute() or ".." in path.parts:
        raise ValueError("output must be an absolute path without parent components")
    if path == Path("/") or path != path.resolve():
        raise ValueError("output must be canonical and must not contain symlinks")
    if any(ord(char) < 32 for char in str(path)):
        raise ValueError("output contains a control character")
    for component in [path, *path.parents]:
        if component.is_symlink():
            raise ValueError("output must not contain symlink components")
    return path


def claim_output(value, root):
    """Claim a new external directory without touching caller-owned data."""
    path = _canonical_path(value)
    root = root.resolve()
    if path == root or root in path.parents or path in root.parents:
        raise ValueError("output must be outside the repository")
    parent = path.parent
    if not parent.exists() or not parent.is_dir() or parent.is_symlink():
        raise ValueError("output parent must be an existing real directory")
    try:
        path.mkdir(mode=0o700)
    except FileExistsError as error:
        raise FileExistsError(f"output already exists: {path}") from error
    return path


def _safe_member(member):
    relative = Path(member.name)
    return (
        not relative.is_absolute()
        and ".." not in relative.parts
        and ".git" not in relative.parts
        and (member.isfile() or member.isdir())
    )


def extract_source(archive, destination):
    """Extract only ordinary Git files into the owned clean build context."""
    destination.mkdir(mode=0o700)
    with tarfile.open(archive) as source:
        for member in source.getmembers():
            if not _safe_member(member):
                raise ValueError(f"unsupported source archive member: {member.name}")
            target = destination / Path(member.name)
            if member.isdir():
                target.mkdir(parents=True, exist_ok=True)
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            data = source.extractfile(member)
            if data is None:
                raise ValueError(f"source archive member has no data: {member.name}")
            with data, target.open("xb") as output:
                while chunk := data.read(1024 * 1024):
                    output.write(chunk)
            target.chmod(0o755 if member.mode & 0o111 else 0o644)


def hash_context(context):
    """Hash context paths, modes, sizes and bytes in deterministic order."""
    digest = hashlib.sha256()
    for path in sorted(context.rglob("*")):
        relative = path.relative_to(context)
        if path.is_symlink() or not (path.is_file() or path.is_dir()):
            raise ValueError(f"build context contains unsupported path: {relative}")
        stat = path.stat()
        digest.update(str(relative).encode("utf-8"))
        digest.update(b"\0")
        digest.update(("d" if path.is_dir() else "f").encode("ascii"))
        digest.update(b"\0")
        digest.update(str(stat.st_mode & 0o777).encode("ascii"))
        digest.update(b"\0")
        if path.is_file():
            digest.update(str(stat.st_size).encode("ascii"))
            digest.update(b"\0")
            with path.open("rb") as stream:
                while chunk := stream.read(1024 * 1024):
                    digest.update(chunk)
        digest.update(b"\n")
    return digest.hexdigest()


def disk_snapshot(path):
    usage = shutil.disk_usage(path)
    return {
        "path": str(path),
        "total_bytes": usage.total,
        "used_bytes": usage.used,
        "free_bytes": usage.free,
    }


def _result_exit(result):
    code = getattr(result, "returncode", None)
    return code if isinstance(code, int) else 1


def _text(value):
    if value is None:
        return ""
    if isinstance(value, bytes):
        return value.decode("utf-8", errors="replace")
    return str(value)


def capture(runner, command, cwd, env=None):
    try:
        result = runner(
            command,
            cwd=cwd,
            env=env,
            capture_output=True,
            text=True,
            check=False,
        )
    except OSError as error:
        raise StageFailure(command[0], 1, str(error)) from error
    if _result_exit(result):
        raise StageFailure(
            command[0],
            _result_exit(result),
            _text(getattr(result, "stderr", "")).strip(),
        )
    return _text(getattr(result, "stdout", "")), _text(getattr(result, "stderr", ""))


def run_logged(runner, command, cwd, stdout_path, stderr_path, env=None):
    stdout_path.parent.mkdir(parents=True, exist_ok=True)
    try:
        with stdout_path.open("wb") as stdout, stderr_path.open("wb") as stderr:
            result = runner(
                command,
                cwd=cwd,
                env=env,
                stdout=stdout,
                stderr=stderr,
                check=False,
            )
    except OSError as error:
        raise StageFailure(command[0], 1, str(error)) from error
    return result


def _read_log(path):
    try:
        return path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return ""


def _network_text(*values):
    return bool(NETWORK_FAILURE.search("\n".join(_text(value) for value in values)))


def _jsonl_rows(text, label):
    rows = []
    for line in _text(text).splitlines():
        if not line.strip():
            continue
        try:
            row = json.loads(line)
        except json.JSONDecodeError as error:
            raise UnavailableEvidence(f"{label} is not JSONL") from error
        if not isinstance(row, dict):
            raise UnavailableEvidence(f"{label} contains a non-object row")
        rows.append(row)
    return rows


def _history_rows(value):
    rows = _jsonl_rows(value, "Buildx history listing")
    if len(rows) != 1:
        raise UnavailableEvidence("Buildx history does not identify exactly one build")
    row = rows[0]
    reference = row.get("ref")
    if not isinstance(reference, str):
        raise UnavailableEvidence("Buildx history listing has no lowercase ref")
    parts = reference.split("/")
    if len(parts) != 3 or not all(
        SAFE_HISTORY_COMPONENT.fullmatch(part) for part in parts
    ):
        raise UnavailableEvidence(
            "Buildx history ref is not builder/node/shortid JSONL"
        )
    return row


def _history_shortid(row):
    reference = row.get("ref")
    parts = reference.split("/") if isinstance(reference, str) else []
    if len(parts) != 3:
        raise UnavailableEvidence("Buildx history ref has no short ID")
    return parts[-1]


def _single_json(text, label):
    try:
        value = json.loads(_text(text))
    except json.JSONDecodeError as error:
        raise UnavailableEvidence(f"{label} is not valid JSON") from error
    if isinstance(value, list):
        if len(value) != 1:
            raise UnavailableEvidence(f"{label} did not identify one object")
        value = value[0]
    if not isinstance(value, dict):
        raise UnavailableEvidence(f"{label} is not a JSON object")
    return value


def parse_image_inspect(text, config_id):
    """Bind the timed config ID to the local Docker Engine image inspect object.

    Docker Engine image inspect has no OCI descriptor or ``config.digest``
    annotation.  The complete local object is the evidence, explicitly scoped
    as an Engine inspect descriptor rather than a registry or OCI manifest.
    """
    image = _single_json(text, "docker image inspect output")
    required = ("Id", "Os", "Architecture", "RootFS", "Size")
    missing = [field for field in required if field not in image]
    if missing:
        raise UnavailableEvidence(
            "docker image inspect is missing required fields: " + ", ".join(missing)
        )
    rootfs = image["RootFS"]
    if (
        not isinstance(rootfs, dict)
        or not isinstance(rootfs.get("Type"), str)
        or not isinstance(rootfs.get("Layers"), list)
        or not isinstance(image["Id"], str)
        or not isinstance(image["Os"], str)
        or not image["Os"]
        or not isinstance(image["Architecture"], str)
        or not image["Architecture"]
        or not isinstance(image["Size"], int)
        or isinstance(image["Size"], bool)
        or image["Size"] < 0
    ):
        raise UnavailableEvidence(
            "docker image inspect required fields have invalid types"
        )
    if image["Id"] != config_id:
        raise UnavailableEvidence(
            "docker image inspect config ID differs from the timed build"
        )
    descriptor = {
        "descriptor_kind": "docker-engine-image-inspect",
        "config_id": config_id,
        "os": image["Os"],
        "architecture": image["Architecture"],
        "rootfs": rootfs,
        "size_bytes": image["Size"],
    }
    return {"config_id": config_id, "descriptor": descriptor, "image": image}


def parse_image_history(text, config_id):
    rows = []
    for line in _text(text).splitlines():
        if not line.strip():
            continue
        try:
            row = json.loads(line)
        except json.JSONDecodeError as error:
            raise UnavailableEvidence(
                "docker image history output is not JSONL"
            ) from error
        if not isinstance(row, dict):
            raise UnavailableEvidence("docker image history contains a non-object row")
        rows.append(row)
    if not rows:
        raise UnavailableEvidence("docker image history is empty")
    first_id = rows[0].get("ID")
    if first_id != config_id:
        raise UnavailableEvidence(
            "docker image history first ID differs from the immutable config ID"
        )
    return rows


def timed_image_config_id(build_text):
    """Read one config ID from either exporter progress line, when present."""
    exporting = {
        digest
        for line in _text(build_text).splitlines()
        if re.search(r"exporting config", line, re.IGNORECASE)
        for digest in SHA256.findall(line)
    }
    writing = {
        digest
        for line in _text(build_text).splitlines()
        if re.search(r"writing image", line, re.IGNORECASE)
        for digest in SHA256.findall(line)
    }
    observed = exporting | writing
    if len(observed) != 1:
        raise UnavailableEvidence(
            "timed build log has missing, duplicate, or divergent image config IDs"
        )
    return next(iter(observed))


def associate_identity(
    history_listing,
    history_record,
    image_identity,
    image_history,
    revision,
    context,
    builder_name,
):
    """Require exact current Buildx history and local image identity evidence."""
    row = _history_rows(history_listing)
    reference = row["ref"]
    if reference.split("/", 1)[0] != builder_name:
        raise UnavailableEvidence("Buildx history ref belongs to a different builder")
    row_status = row.get("status", "")
    if not isinstance(row_status, str) or row_status.lower() not in {
        "completed",
        "complete",
        "success",
    }:
        raise UnavailableEvidence("Buildx history record did not complete successfully")
    build_id = _history_shortid(row)
    if not isinstance(history_record, dict):
        raise UnavailableEvidence("Buildx history inspection is not a JSON object")
    record_ref = history_record.get("Ref")
    if record_ref != build_id:
        raise UnavailableEvidence(
            "history listing and inspection identify different builds"
        )
    status = history_record.get("Status")
    if not isinstance(status, str) or status.lower() not in {
        "completed",
        "complete",
        "success",
    }:
        raise UnavailableEvidence("inspected Buildx history record did not complete")
    if history_record.get("Target") != "test":
        raise UnavailableEvidence("history record target differs from test")
    recorded_context = history_record.get("Context")
    if (
        not isinstance(recorded_context, str)
        or not Path(recorded_context).is_absolute()
    ):
        raise UnavailableEvidence("history record context is not absolute")
    if Path(recorded_context).resolve() != Path(context).resolve():
        raise UnavailableEvidence(
            "history record context differs from exported context"
        )
    vcs_revision = history_record.get("VCSRevision")
    if vcs_revision not in (None, "") and vcs_revision != revision:
        raise UnavailableEvidence("history record source revision is absent or differs")
    config = history_record.get("Config")
    if not isinstance(config, dict) or config.get("NoCache") is not True:
        raise UnavailableEvidence("Buildx history does not prove --no-cache")
    if not isinstance(image_identity, dict) or not image_identity.get("config_id"):
        raise UnavailableEvidence("image config identity is unavailable")
    if not isinstance(image_history, list) or not image_history:
        raise UnavailableEvidence("image history identity is unavailable")
    return {
        "build_id": build_id,
        "config_id": image_identity["config_id"],
        "descriptor": image_identity["descriptor"],
        "image": image_identity["image"],
        "image_history": image_history,
        "history": history_record,
        "association": "fresh-builder history plus immutable image config ID and image history",
    }


def sanitized_docker_env():
    """Reject caller endpoint/cache overrides and return one Docker env object."""
    environment = os.environ.copy()
    docker_host = environment.get("DOCKER_HOST", "")
    if docker_host and not docker_host.startswith("unix://"):
        raise ValueError("remote DOCKER_HOST is forbidden for PERF-08")
    docker_context = environment.get("DOCKER_CONTEXT", "")
    if docker_context and docker_context != "default":
        raise ValueError("non-default DOCKER_CONTEXT is forbidden for PERF-08")
    for key in DOCKER_ENV_OVERRIDES:
        if key in {"DOCKER_HOST", "DOCKER_CONTEXT"}:
            continue
        if environment.get(key):
            raise ValueError(f"{key} override is forbidden for PERF-08")
    for key in (
        "BUILDX_BUILDER",
        "BUILDX_NO_DEFAULT_LOAD",
        "BUILDX_CONFIG",
        "BUILDKIT_HOST",
        "DOCKER_BUILDKIT",
    ):
        environment.pop(key, None)
    environment["DOCKER_BUILDKIT"] = "1"
    return environment


def _context_object(text):
    value = _single_json(text, "docker context inspect output")
    if value.get("Name") != "default":
        raise UnavailableEvidence("Docker context inspect is not the default context")
    endpoints = value.get("Endpoints")
    docker_endpoint = endpoints.get("docker") if isinstance(endpoints, dict) else None
    host = docker_endpoint.get("Host") if isinstance(docker_endpoint, dict) else None
    if not isinstance(host, str) or not host.startswith("unix://"):
        raise UnavailableEvidence("Docker context endpoint is not a local unix socket")
    return {
        "name": value["Name"],
        "endpoint": host,
        "inspect": value,
    }


def _buildkit_versions(text):
    versions = []
    for row in _jsonl_rows(text, "Buildx inventory"):
        nodes = row.get("Nodes")
        if not isinstance(nodes, list):
            continue
        for node in nodes:
            if isinstance(node, dict) and isinstance(node.get("Version"), str):
                versions.append(node["Version"])
    return sorted(set(versions))


def collect_tooling(runner, root, environment):
    """Collect read-only tool, host and local endpoint evidence before claiming output."""
    commands = {
        "docker_version": ["docker", "version", "--format", "{{json .}}"],
        "buildx_version": ["docker", "buildx", "version"],
        "buildx_inventory": ["docker", "buildx", "ls", "--format", "json"],
        "context_show": ["docker", "context", "show"],
        "context_inspect": [
            "docker",
            "context",
            "inspect",
            "--format",
            "{{json .}}",
            "default",
        ],
    }
    observed = {}
    for name, command in commands.items():
        stdout, stderr = capture(runner, command, root, env=environment)
        observed[name] = {
            "command": command,
            "stdout": stdout,
            "stderr": stderr,
        }
    buildx_version = observed["buildx_version"]["stdout"].strip()
    version_parts = buildx_version.split()
    if len(version_parts) < 2 or version_parts[1] != "v0.37.1":
        raise UnavailableEvidence(
            "PERF-08 collector requires Buildx v0.37.1 for the verified history schema"
        )
    docker_version = _single_json(
        observed["docker_version"]["stdout"], "docker version output"
    )
    context = _context_object(observed["context_inspect"]["stdout"])
    docker_host = environment.get("DOCKER_HOST")
    if docker_host and docker_host != context["endpoint"]:
        raise UnavailableEvidence(
            "DOCKER_HOST does not match the inspected local default endpoint"
        )
    return {
        "docker_version": docker_version,
        "buildx_version": observed["buildx_version"]["stdout"].strip(),
        "buildx_inventory": _jsonl_rows(
            observed["buildx_inventory"]["stdout"], "Buildx inventory"
        ),
        "buildkit_versions": _buildkit_versions(observed["buildx_inventory"]["stdout"]),
        "inventory_scope": "prebuild host-context inventory; not fresh-builder measurement",
        "context": context,
        "context_show": observed["context_show"]["stdout"].strip(),
        "host": {
            "platform": platform.platform(),
            "uname": dict(platform.uname()._asdict()),
            "python": sys.version,
        },
    }


def _builder_inventory(text):
    rows = _jsonl_rows(text, "Buildx builder inventory")
    for row in rows:
        if not isinstance(row.get("Name"), str) or not isinstance(
            row.get("Driver"), str
        ):
            raise UnavailableEvidence(
                "Buildx builder inventory lacks exact Name and Driver fields"
            )
    return rows


def parse_measured_builder(text, name):
    """Require post-build evidence for the exact fresh builder and its running node."""
    rows = _builder_inventory(text)
    matches = [row for row in rows if row.get("Name") == name]
    if len(matches) != 1:
        raise UnavailableEvidence(
            "post-build builder inventory does not identify exactly one owned builder"
        )
    builder = matches[0]
    if builder.get("Driver") != BUILDER_DRIVER:
        raise UnavailableEvidence(
            "post-build builder inventory identifies the wrong driver"
        )
    nodes = builder.get("Nodes")
    if not isinstance(nodes, list) or not nodes:
        raise UnavailableEvidence("post-build builder inventory has no nodes")
    running = []
    for node in nodes:
        if not isinstance(node, dict):
            continue
        if str(node.get("Status", "")).lower() != "running":
            continue
        if not isinstance(node.get("Version"), str) or not node["Version"]:
            continue
        if not isinstance(node.get("Endpoint"), str) or not node["Endpoint"]:
            continue
        running.append(node)
    if not running:
        raise UnavailableEvidence(
            "post-build owned builder has no running node with Version and Endpoint"
        )
    return {
        "builder": builder,
        "running_nodes": running,
        "buildkit_versions": sorted({node["Version"] for node in running}),
        "evidence_scope": "post-build owned builder inventory",
    }


def _plain_builder_inspection(stdout, name):
    lines = {}
    for line in _text(stdout).splitlines():
        match = re.fullmatch(r"\s*(Name|Driver):\s*(.*?)\s*", line)
        if match:
            lines[match.group(1)] = match.group(2)
    return lines.get("Name") == name and lines.get("Driver") == BUILDER_DRIVER


def _missing_builder(stderr, name):
    """Recognize only the exact Buildx missing-builder diagnostic."""
    expected = re.compile(
        rf'(?:ERROR:\s*)?no builder "{re.escape(name)}" found\Z', re.IGNORECASE
    )
    return any(expected.fullmatch(line.strip()) for line in _text(stderr).splitlines())


def cleanup_builder(name, root, runner, output, env=None):
    """Remove exactly the owned builder after strict JSONL inventory checks."""
    report = {"name": name, "verified": False, "commands": []}

    def query(command):
        try:
            result = runner(
                command,
                cwd=root,
                env=env,
                capture_output=True,
                text=True,
                check=False,
            )
        except OSError as error:
            report["commands"].append(
                {"command": command, "exit": None, "error": str(error)}
            )
            raise ValueError(str(error)) from error
        code = getattr(result, "returncode", 1)
        entry = {
            "command": command,
            "exit": code,
            "stdout": _text(getattr(result, "stdout", "")),
            "stderr": _text(getattr(result, "stderr", "")),
        }
        report["commands"].append(entry)
        return result

    list_command = ["docker", "buildx", "ls", "--format", "json"]
    plain_inspect_command = ["docker", "buildx", "inspect", name]
    listed = query(list_command)
    if _result_exit(listed):
        report["error"] = f"builder inventory exited {_result_exit(listed)}"
        return report
    try:
        rows = _builder_inventory(getattr(listed, "stdout", ""))
    except UnavailableEvidence as error:
        report["error"] = str(error)
        return report
    matches = [row for row in rows if row.get("Name") == name]
    if len(matches) > 1:
        report["error"] = "owned builder appears more than once in inventory"
        return report
    if not matches:
        absent = query(plain_inspect_command)
        if _result_exit(absent) and _missing_builder(
            getattr(absent, "stderr", ""), name
        ):
            report["remaining"] = False
            report["verified"] = True
            report["absence_evidence"] = "exact-buildx-missing-builder-diagnostic"
        else:
            report["remaining"] = None
            report["error"] = "owned builder is absent without exact builder evidence"
        return report
    if matches[0].get("Driver") != BUILDER_DRIVER:
        report["error"] = "refusing cleanup of an unrelated builder driver"
        return report
    removed = query(["docker", "buildx", "rm", "--force", name])
    if _result_exit(removed):
        report["error"] = f"builder removal exited {_result_exit(removed)}"
        return report
    remaining = query(list_command)
    if _result_exit(remaining):
        report["remaining"] = None
        report["error"] = (
            f"post-cleanup builder inventory exited {_result_exit(remaining)}"
        )
        return report
    try:
        remaining_rows = _builder_inventory(getattr(remaining, "stdout", ""))
    except UnavailableEvidence as error:
        report["remaining"] = None
        report["error"] = str(error)
        return report
    if any(row.get("Name") == name for row in remaining_rows):
        report["remaining"] = True
        report["error"] = "owned builder remains after cleanup"
        return report
    absent = query(plain_inspect_command)
    if _result_exit(absent) and _missing_builder(getattr(absent, "stderr", ""), name):
        report["remaining"] = False
        report["verified"] = True
        report["absence_evidence"] = "exact-buildx-missing-builder-diagnostic"
    else:
        report["remaining"] = None
        report["error"] = (
            "builder inventory omitted owner without exact missing diagnostic"
        )
    return report


def _stage(metadata, name, command):
    observation = {"name": name, "command": command, "exit": None}
    metadata.setdefault("stages", []).append(observation)
    return observation


def execute(args, root=None, runner=subprocess.run):
    root = (
        Path(root) if root is not None else Path(__file__).resolve().parent.parent
    ).resolve()
    if getattr(args, "trusted_local_confirm", None) != CONFIRMATION:
        raise ValueError("command-scoped trusted-local confirmation is required")
    if not root.is_dir() or root.is_symlink():
        raise ValueError("source root must be an existing real directory")

    docker_env = sanitized_docker_env()
    # Git preflight is before output ownership, so failed preflight cannot claim caller paths.
    revision, _ = capture(runner, ["git", "rev-parse", "HEAD"], root)
    revision = revision.strip()
    if not re.fullmatch(r"[0-9a-f]{40}", revision):
        raise ValueError("Git did not return a full source SHA")
    dirty, _ = capture(
        runner, ["git", "status", "--porcelain", "--untracked-files=all"], root
    )
    if dirty.strip():
        raise ValueError("PERF-08 requires a clean source tree")
    tooling = collect_tooling(runner, root, docker_env)
    if tooling["context_show"] != "default":
        raise ValueError("Docker context show did not select default")

    builder_name = f"blr-perf08-{uuid.uuid4().hex}"
    if any(row.get("Name") == builder_name for row in tooling["buildx_inventory"]):
        raise ValueError(f"generated builder name already exists: {builder_name}")

    output = claim_output(args.output, root)
    logs = output / "logs"
    logs.mkdir(mode=0o700)
    archive = output / "source.tar"
    context = output / "context"
    metadata = {
        "schema_version": 1,
        "row": "PERF-08",
        "revision": revision,
        "dirty": "0",
        "invocation": "manual",
        "scope": "manual PERF-08 cold Docker benchmark",
        "output": str(output),
        "timed_build_argv": TIMED_BUILD_ARGV,
        "build_argv": BUILD_ARGV,
        "cache_policy": {
            "builder": "fresh docker-container",
            "default_load": True,
            "cache_from": None,
            "cache_to": None,
            "no_cache": True,
            "pull": True,
        },
        "tooling": tooling,
        "docker_env_policy": {
            "endpoint": "default context with local unix socket",
            "builder_env_is_reused_for_create_build_queries_cleanup": True,
            "ambient_cache_and_remote_endpoint_overrides_rejected": True,
        },
        "stages": [],
        "validation": "pending",
        "cleanup": None,
    }
    metadata["builder_name"] = builder_name
    builder_create_attempted = False
    builder_owned = False
    status = 1
    cleanup_report = None

    def save():
        write_json(output / "metadata.json", metadata)

    try:
        save()
        try:
            metadata["disk_before"] = disk_snapshot(output.parent)
        except OSError as error:
            raise UnavailableEvidence(
                f"initial disk evidence unavailable: {error}"
            ) from error
        archive_stage = _stage(
            metadata,
            "source-export",
            ["git", "archive", "--format=tar", f"--output={archive}", revision],
        )
        save()
        result = run_logged(
            runner,
            archive_stage["command"],
            root,
            logs / "source-export.stdout.log",
            logs / "source-export.stderr.log",
        )
        archive_stage["exit"] = _result_exit(result)
        save()
        if archive_stage["exit"]:
            raise StageFailure(
                "source-export",
                archive_stage["exit"],
                _read_log(logs / "source-export.stderr.log").strip(),
            )
        if not archive.is_file():
            raise ValueError("git archive produced no source archive")
        archive_digest = hashlib.sha256(archive.read_bytes()).hexdigest()
        metadata["source_archive_sha256"] = archive_digest
        extract_source(archive, context)
        metadata["context_path"] = str(context)
        context_digest = hash_context(context)
        metadata["context_sha256"] = context_digest
        metadata["context_hash_algorithm"] = "sha256(path,type,mode,size,bytes)"
        save()

        create_command = [
            "docker",
            "buildx",
            "create",
            "--name",
            builder_name,
            "--driver",
            BUILDER_DRIVER,
            "--driver-opt",
            "default-load=true",
        ]
        create_stage = _stage(metadata, "builder-create", create_command)
        builder_create_attempted = True
        docker_env["BUILDX_BUILDER"] = builder_name
        save()
        result = run_logged(
            runner,
            create_command,
            root,
            logs / "builder-create.stdout.log",
            logs / "builder-create.stderr.log",
            env=docker_env,
        )
        create_stage["exit"] = _result_exit(result)
        metadata["builder_create_exit"] = create_stage["exit"]
        save()
        if create_stage["exit"]:
            detail = _read_log(logs / "builder-create.stderr.log").strip()
            status = 3 if _network_text(detail) else exit_status(create_stage["exit"])
            metadata["validation"] = "unavailable" if status == 3 else "failed"
            metadata["error"] = f"builder-create exited {create_stage['exit']}" + (
                f": {detail}" if detail else ""
            )
            return status

        created_name = _read_log(logs / "builder-create.stdout.log").strip()
        if created_name != builder_name:
            raise UnavailableEvidence(
                "builder-create did not return the exact generated builder name"
            )
        verify_command = ["docker", "buildx", "ls", "--format", "json"]
        verify_stage = _stage(metadata, "builder-create-verify", verify_command)
        save()
        result = run_logged(
            runner,
            verify_command,
            root,
            logs / "builder-create-verify.stdout.log",
            logs / "builder-create-verify.stderr.log",
            env=docker_env,
        )
        verify_stage["exit"] = _result_exit(result)
        metadata["builder_create_verify_exit"] = verify_stage["exit"]
        save()
        if verify_stage["exit"]:
            detail = _read_log(logs / "builder-create-verify.stderr.log").strip()
            raise UnavailableEvidence(
                f"post-create builder inventory exited {verify_stage['exit']}"
                + (f": {detail}" if detail else "")
            )
        observed_rows = _builder_inventory(
            _read_log(logs / "builder-create-verify.stdout.log")
        )
        observed_matches = [
            row for row in observed_rows if row.get("Name") == builder_name
        ]
        if len(observed_matches) != 1:
            raise UnavailableEvidence(
                "post-create inventory does not identify exactly one generated builder"
            )
        if observed_matches[0].get("Driver") != BUILDER_DRIVER:
            raise UnavailableEvidence(
                "post-create inventory identifies the wrong builder driver"
            )
        builder_owned = True

        build_stage = _stage(metadata, "timed-build", TIMED_BUILD_ARGV)
        metadata["build_env"] = {
            "BUILDX_BUILDER": builder_name,
            "DOCKER_BUILDKIT": "1",
        }
        save()
        result = run_logged(
            runner,
            TIMED_BUILD_ARGV,
            context,
            logs / "build.stdout.log",
            logs / "build.stderr.log",
            env=docker_env,
        )
        build_stage["exit"] = _result_exit(result)
        metadata["build_exit"] = build_stage["exit"]
        metadata["time_v_log"] = "logs/build.stderr.log"
        save()
        build_text = (
            _read_log(logs / "build.stdout.log")
            + "\n"
            + _read_log(logs / "build.stderr.log")
        )
        if build_stage["exit"]:
            status = (
                3 if _network_text(build_text) else exit_status(build_stage["exit"])
            )
            metadata["validation"] = "unavailable" if status == 3 else "failed"
            metadata["error"] = f"timed-build exited {build_stage['exit']}"
            if status == 3:
                metadata["unavailable_reason"] = (
                    "network failure during base-image pull or build"
                )
            return status
        if hash_context(context) != context_digest:
            raise ValueError("owned build context changed during timed build")
        image_config_id = timed_image_config_id(build_text)
        metadata["image_config_id"] = image_config_id
        image_inspect_command = [
            "docker",
            "image",
            "inspect",
            "--format",
            "{{json .}}",
            image_config_id,
        ]
        image_inspect_stage = _stage(metadata, "image-inspect", image_inspect_command)
        save()
        result = run_logged(
            runner,
            image_inspect_command,
            root,
            logs / "image-inspect.stdout.log",
            logs / "image-inspect.stderr.log",
            env=docker_env,
        )
        image_inspect_stage["exit"] = _result_exit(result)
        metadata["image_inspect_exit"] = image_inspect_stage["exit"]
        save()
        if image_inspect_stage["exit"]:
            detail = _read_log(logs / "image-inspect.stderr.log").strip()
            raise UnavailableEvidence(
                f"image inspect evidence exited {image_inspect_stage['exit']}"
                + (f": {detail}" if detail else "")
            )
        image_identity = parse_image_inspect(
            _read_log(logs / "image-inspect.stdout.log"), image_config_id
        )
        metadata["descriptor"] = image_identity["descriptor"]
        metadata["retained_image_config_id"] = image_config_id
        metadata["image_retention"] = (
            "default-loaded image retained; collector performs no image removal or prune"
        )
        image_history_command = [
            "docker",
            "image",
            "history",
            "--no-trunc",
            "--format",
            "{{json .}}",
            image_config_id,
        ]
        image_history_stage = _stage(metadata, "image-history", image_history_command)
        save()
        result = run_logged(
            runner,
            image_history_command,
            root,
            logs / "image-history.stdout.log",
            logs / "image-history.stderr.log",
            env=docker_env,
        )
        image_history_stage["exit"] = _result_exit(result)
        metadata["image_history_exit"] = image_history_stage["exit"]
        save()
        if image_history_stage["exit"]:
            detail = _read_log(logs / "image-history.stderr.log").strip()
            raise UnavailableEvidence(
                f"image history evidence exited {image_history_stage['exit']}"
                + (f": {detail}" if detail else "")
            )
        image_history = parse_image_history(
            _read_log(logs / "image-history.stdout.log"), image_config_id
        )
        history_ls_command = [
            "docker",
            "buildx",
            "history",
            "ls",
            "--builder",
            builder_name,
            "--format",
            "json",
        ]
        history_ls_stage = _stage(metadata, "history-list", history_ls_command)
        save()
        result = run_logged(
            runner,
            history_ls_command,
            root,
            logs / "history-ls.stdout.log",
            logs / "history-ls.stderr.log",
            env=docker_env,
        )
        history_ls_stage["exit"] = _result_exit(result)
        metadata["history_list_exit"] = history_ls_stage["exit"]
        save()
        if history_ls_stage["exit"]:
            detail = _read_log(logs / "history-ls.stderr.log").strip()
            raise UnavailableEvidence(
                f"Buildx history listing evidence exited {history_ls_stage['exit']}"
                + (f": {detail}" if detail else "")
            )
        history_listing = _read_log(logs / "history-ls.stdout.log")
        row = _history_rows(history_listing)
        if row["ref"].split("/", 1)[0] != builder_name:
            raise UnavailableEvidence(
                "Buildx history ref belongs to a different builder"
            )
        build_id = _history_shortid(row)
        inspect_command = [
            "docker",
            "buildx",
            "history",
            "inspect",
            "--builder",
            builder_name,
            "--format",
            "json",
            str(build_id),
        ]
        inspect_stage = _stage(metadata, "history-inspect", inspect_command)
        save()
        result = run_logged(
            runner,
            inspect_command,
            root,
            logs / "history-inspect.stdout.log",
            logs / "history-inspect.stderr.log",
            env=docker_env,
        )
        inspect_stage["exit"] = _result_exit(result)
        metadata["history_inspect_exit"] = inspect_stage["exit"]
        save()
        if inspect_stage["exit"]:
            detail = _read_log(logs / "history-inspect.stderr.log").strip()
            raise UnavailableEvidence(
                f"Buildx history inspection evidence exited {inspect_stage['exit']}"
                + (f": {detail}" if detail else "")
            )
        history_record = _single_json(
            _read_log(logs / "history-inspect.stdout.log"),
            "Buildx history inspection",
        )
        association = associate_identity(
            history_listing,
            history_record,
            image_identity,
            image_history,
            revision,
            context,
            builder_name,
        )
        measured_command = ["docker", "buildx", "ls", "--format", "json"]
        measured_stage = _stage(metadata, "measured-builder", measured_command)
        save()
        result = run_logged(
            runner,
            measured_command,
            root,
            logs / "measured-builder.stdout.log",
            logs / "measured-builder.stderr.log",
            env=docker_env,
        )
        measured_stage["exit"] = _result_exit(result)
        metadata["measured_builder_exit"] = measured_stage["exit"]
        save()
        if measured_stage["exit"]:
            detail = _read_log(logs / "measured-builder.stderr.log").strip()
            raise UnavailableEvidence(
                f"post-build builder evidence exited {measured_stage['exit']}"
                + (f": {detail}" if detail else "")
            )
        metadata["measured_builder"] = parse_measured_builder(
            _read_log(logs / "measured-builder.stdout.log"), builder_name
        )
        metadata["build_identity"] = association
        metadata["descriptor"] = association["descriptor"]
        metadata["validation"] = "passed"
        status = 0
    except UnavailableEvidence as error:
        metadata["validation"] = "unavailable"
        metadata["unavailable_reason"] = str(error)
        metadata["error"] = str(error)
        status = 3
    except StageFailure as error:
        metadata["validation"] = "failed"
        metadata["error"] = str(error)
        status = error.code
    except DriverInterrupted as error:
        metadata["interrupted"] = True
        metadata["error"] = str(error)
        metadata["validation"] = "interrupted"
        status = 128 + error.signum if error.signum else 130
    except KeyboardInterrupt:
        metadata["interrupted"] = True
        metadata["error"] = "interrupted by operator"
        metadata["validation"] = "interrupted"
        status = 130
    except (OSError, ValueError, tarfile.TarError) as error:
        metadata["validation"] = "failed"
        metadata["error"] = str(error)
        status = 1
    finally:
        if builder_create_attempted:
            if not builder_owned:
                cleanup_report = {
                    "name": builder_name,
                    "verified": False,
                    "commands": [],
                    "error": "builder ownership is unverified; cleanup not attempted",
                }
            else:
                try:
                    metadata["disk_before_builder_cleanup"] = disk_snapshot(
                        output.parent
                    )
                except OSError as error:
                    metadata["disk_before_builder_cleanup_error"] = str(error)
                    metadata["validation"] = "unavailable"
                    metadata["unavailable_reason"] = (
                        "pre-cleanup disk evidence is unavailable"
                    )
                    status = 3
                try:
                    cleanup_report = cleanup_builder(
                        builder_name, root, runner, output, env=docker_env
                    )
                except (OSError, ValueError, KeyboardInterrupt) as error:
                    cleanup_report = {
                        "name": builder_name,
                        "verified": False,
                        "commands": [],
                        "error": str(error),
                    }
            metadata["cleanup"] = cleanup_report
            cleanup_exits = [
                command.get("exit")
                for command in cleanup_report.get("commands", [])
                if command.get("exit") not in (None, 0)
            ]
            metadata["cleanup_exit"] = (
                0
                if cleanup_report.get("verified")
                else (cleanup_exits[0] if cleanup_exits else 1)
            )
            metadata["cleanup_verified"] = bool(
                cleanup_report and cleanup_report.get("verified")
            )
            if not metadata["cleanup_verified"] and status == 0:
                metadata["validation"] = "failed"
                metadata["error"] = "owned builder cleanup is unproved"
                status = 1
        try:
            metadata["disk_after"] = disk_snapshot(output.parent)
        except OSError as error:
            metadata["disk_after_error"] = str(error)
            metadata["validation"] = "unavailable"
            metadata["unavailable_reason"] = "post-build disk evidence is unavailable"
            status = 3
        metadata["exit"] = status
        save()
        print(f"artifact: {output}")
    return status


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--output", type=Path, required=True, help="new external artifact directory"
    )
    parser.add_argument(
        "--trusted-local-confirm", choices=[CONFIRMATION], required=True
    )
    previous_handler = signal.signal(signal.SIGTERM, interrupt)
    try:
        return execute(parser.parse_args())
    except UnavailableEvidence as error:
        print(f"PERF-08 evidence unavailable: {error}", file=sys.stderr)
        return 3
    except (OSError, ValueError, StageFailure) as error:
        print(f"PERF-08 collector: {error}", file=sys.stderr)
        return error.code if isinstance(error, StageFailure) else 1
    except UnavailableEvidence as error:
        print(f"PERF-08 collector: evidence unavailable: {error}", file=sys.stderr)
        return 3
    finally:
        signal.signal(signal.SIGTERM, previous_handler)


if __name__ == "__main__":
    sys.exit(main())
