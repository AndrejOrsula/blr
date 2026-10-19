"""Owner-thread JSON transport for the persistent Blender GUI runtime."""

from __future__ import annotations

import json
import os
import sys
from pathlib import Path
from typing import Any

import bpy
import gpu

ROOT = Path("/blr_gui")
REQUESTS = ROOT / "requests"
COMMANDS = ROOT / "commands"
RESULTS = ROOT / "results"
EVENTS = ROOT / "events"
# BEGIN GENERATED: protocol limits from web/protocol/spec.json (web/build/protocol-limits.mjs)
MAX_COMMAND_BYTES = 262_144
MAX_OBJECTS = 64
# END GENERATED: protocol limits
MAX_PYTHON_SOURCE_BYTES = 256 * 1024
MAX_REQUEST_BYTES = 4096
MAX_DIAGNOSTIC_BYTES = 64 * 1024
MAX_RESULT_BYTES = 32 * 1024 * 1024 + 3 * MAX_DIAGNOSTIC_BYTES + 8192
MAX_SMALL_BYTES = 4096
POLL_SECONDS = 0.05
EXPECTED_BUILD_HASH = "d13f752e3b9c"
SCENE_KEYS = {"schema", "objects"}
# Leased datablocks a replacement or reset may relinquish; a Python lease owns at most 4096 IDs.
MAX_RELINQUISHED_IDS = 4096

_probe: Any = None
_next_request_id = 1
_next_event_id = 1
_lease_token: str | None = None
_timer_registered = False
_running = True
_document_valid = True


class DriverError(ValueError):
    """Invalid transport data or runtime state."""


class FatalDriverError(DriverError):
    """The bridge may have mutated Blender state without a trustworthy result."""


def _unique_object(pairs: list[tuple[str, Any]]) -> dict[str, Any]:
    result: dict[str, Any] = {}
    for key, value in pairs:
        if key in result:
            raise DriverError("duplicate JSON object field")
        result[key] = value
    return result


def _reject_constant(_value: str) -> None:
    raise DriverError("non-finite JSON number")


def _decode(raw: bytes, label: str) -> Any:
    try:
        return json.loads(
            raw.decode("utf-8", "strict"),
            object_pairs_hook=_unique_object,
            parse_constant=_reject_constant,
        )
    except DriverError:
        raise
    except (UnicodeError, json.JSONDecodeError) as error:
        raise DriverError(f"{label} is invalid JSON") from error


def _encode(value: Any, maximum: int, label: str) -> bytes:
    try:
        raw = json.dumps(
            value, ensure_ascii=False, allow_nan=False, separators=(",", ":")
        ).encode("utf-8")
    except (TypeError, ValueError, UnicodeError) as error:
        raise DriverError(f"{label} is not encodable JSON") from error
    if len(raw) > maximum:
        raise DriverError(f"{label} exceeds its byte limit")
    return raw


def _utf8_size(text: str, maximum: int, label: str) -> int:
    size = 0
    for character in text:
        codepoint = ord(character)
        size += (
            1
            if codepoint < 0x80
            else 2 if codepoint < 0x800 else 3 if codepoint < 0x10000 else 4
        )
        if size > maximum:
            raise DriverError(f"{label} exceeds its byte limit")
    return size


def _read_bounded(path: Path, maximum: int, label: str) -> bytes:
    try:
        size = path.stat().st_size
    except FileNotFoundError:
        raise
    if size > maximum:
        raise DriverError(f"{label} exceeds its byte limit")
    with path.open("rb") as handle:
        raw = handle.read(maximum + 1)
    if len(raw) > maximum:
        raise DriverError(f"{label} exceeds its byte limit")
    return raw


def _atomic_write(path: Path, raw: bytes) -> None:
    temporary = path.with_name(path.name + ".tmp")
    try:
        with temporary.open("xb") as handle:
            handle.write(raw)
            handle.flush()
        os.replace(temporary, path)
    finally:
        try:
            temporary.unlink()
        except FileNotFoundError:
            pass


def _identity() -> dict[str, Any]:
    version = tuple(bpy.app.version)
    if version != (5, 2, 2):
        raise DriverError("expected Blender 5.2.2")
    raw_hash = bpy.app.build_hash
    build_hash = (
        raw_hash.decode("ascii", "strict") if isinstance(raw_hash, bytes) else raw_hash
    )
    if (
        not isinstance(build_hash, str)
        or not build_hash.isascii()
        or build_hash != EXPECTED_BUILD_HASH
    ):
        raise DriverError("unexpected Blender build hash")
    if (
        _probe is None
        or _probe.__name__ != "_blr_browser_probe"
        or hasattr(_probe, "__file__")
    ):
        raise DriverError("built-in Rust module identity is invalid")
    spec = getattr(_probe, "__spec__", None)
    if getattr(spec, "origin", None) != "built-in":
        raise DriverError("Rust module is not built in")
    functions = (
        "create_gui_scene",
        "run_python_gui_scene",
        "snapshot_gui_scene",
        "reset_gui_scene",
        "invalidate_gui_scene",
    )
    if any(
        getattr(getattr(_probe, name, None), "__module__", None) != _probe.__name__
        for name in functions
    ):
        raise DriverError("Rust GUI function identity is invalid")
    uncertain_error = getattr(_probe, "GuiRuntimeUncertainError", None)
    if (
        not isinstance(uncertain_error, type)
        or not issubclass(uncertain_error, RuntimeError)
        or uncertain_error.__module__ != _probe.__name__
    ):
        raise DriverError("Rust GUI uncertainty error identity is invalid")
    backend = gpu.platform.backend_type_get()
    if backend != "WEBGPU":
        raise DriverError("expected Blender WEBGPU backend")
    return {
        "module": _probe.__name__,
        "origin": spec.origin,
        "has_file": False,
        "function_module": _probe.__name__,
        "blender_version": list(version),
        "blender_build_hash": build_hash,
        "gpu_backend": backend,
    }


def _validate_commands(text: Any) -> str:
    if not isinstance(text, str):
        raise DriverError("create request is missing command text")
    _utf8_size(text, MAX_COMMAND_BYTES, "scene commands")
    raw = text.encode("utf-8", "strict")
    parsed = _decode(raw, "scene commands")
    if (
        not isinstance(parsed, dict)
        or set(parsed) != SCENE_KEYS
        or parsed.get("schema") != "blr-scene-commands-v1"
    ):
        raise DriverError("unsupported scene command shape")
    if (
        not isinstance(parsed.get("objects"), list)
        or len(parsed["objects"]) > MAX_OBJECTS
    ):
        raise DriverError("unsupported scene command object count")
    return text


def _validate_python_source(text: Any) -> str:
    if not isinstance(text, str):
        raise DriverError("Python request is missing source text")
    _utf8_size(text, MAX_PYTHON_SOURCE_BYTES, "Python source")
    return text


def _validate_request(
    record: Any, expected_id: int
) -> tuple[str, str | None, str | None]:
    if (
        not isinstance(record, dict)
        or type(record.get("id")) is not int
        or record["id"] != expected_id
    ):
        raise DriverError("request id is stale, duplicated, or out of order")
    operation = record.get("operation")
    if operation == "create":
        if set(record) != {"id", "operation"}:
            raise DriverError("create request has unsupported fields")
        return operation, None, None
    if operation == "run_python":
        if set(record) != {"id", "operation"}:
            raise DriverError("Python request has unsupported fields")
        return operation, None, None
    if operation in {"snapshot", "reset"}:
        if set(record) != {"id", "operation", "lease_token"}:
            raise DriverError(f"{operation} request has unsupported fields")
        token = record.get("lease_token")
        if (
            not isinstance(token, str)
            or not token
            or len(token) > 128
            or not token.isascii()
        ):
            raise DriverError("request lease token is invalid")
        return operation, token, None
    raise DriverError("unsupported GUI operation")


def _validate_result(
    operation: str, token: str | None, raw_result: Any
) -> tuple[Any, str | None]:
    if not isinstance(raw_result, str):
        raise DriverError("built-in Rust function did not return JSON text")
    maximum = (
        MAX_RESULT_BYTES
        if operation in {"create", "snapshot", "run_python"}
        else MAX_SMALL_BYTES
    )
    _utf8_size(raw_result, maximum, "built-in Rust result")
    result_bytes = raw_result.encode("utf-8", "strict")
    record = _decode(result_bytes, "built-in Rust result")
    if operation == "run_python":
        expected = {
            "schema",
            "ok",
            "scene",
            "lease_token",
            "missing",
            "stdout",
            "stderr",
            "traceback",
            "relinquished",
        }
        if (
            not isinstance(record, dict)
            or set(record) != expected
            or record.get("schema") != "blr-python-scene-v2"
        ):
            raise DriverError("built-in Python result has an unsupported shape")
        if type(record.get("ok")) is not bool:
            raise DriverError("built-in Python result status is invalid")
        _validate_relinquished(record, "built-in Python")
        returned_token = record.get("lease_token")
        if returned_token is not None and (
            not isinstance(returned_token, str)
            or not returned_token
            or len(returned_token) > 128
            or not returned_token.isascii()
        ):
            raise DriverError("built-in Python result lease token is invalid")
        if (
            not isinstance(record.get("missing"), list)
            or len(record["missing"]) > MAX_OBJECTS
        ):
            raise DriverError("built-in Python missing-object list is invalid")
        if any(
            not isinstance(name, str)
            or not name
            or _utf8_size(name, 256, "missing object name") > 256
            for name in record["missing"]
        ):
            raise DriverError("built-in Python missing-object entry is invalid")
        for name in ("stdout", "stderr", "traceback"):
            value = record.get(name)
            if name == "traceback" and value is None:
                continue
            if not isinstance(value, str):
                raise DriverError(f"built-in Python {name} is invalid")
            _utf8_size(value, MAX_DIAGNOSTIC_BYTES, f"Python {name}")
        scene = record.get("scene")
        if record["ok"]:
            if (
                not isinstance(scene, dict)
                or scene.get("schema") != "blr-scene-v1"
                or set(scene) != SCENE_KEYS
            ):
                raise DriverError("built-in Python scene has an unsupported shape")
            if (
                not isinstance(scene.get("objects"), list)
                or len(scene["objects"]) > MAX_OBJECTS
            ):
                raise DriverError("built-in Python scene object count is invalid")
            if not isinstance(returned_token, str):
                raise DriverError(
                    "successful GUI Python result is missing its lease token"
                )
            if record["missing"]:
                raise DriverError(
                    "successful Python result unexpectedly reports missing objects"
                )
        elif scene is not None or returned_token != token:
            raise DriverError("failed Python result does not preserve the active lease")
        return record, returned_token if record["ok"] else token
    if operation in {"create", "snapshot"}:
        # Only create can replace a lease, so only its envelope reports relinquished data.
        expected = {"schema", "lease_token", "scene", "missing"}
        schema = "blr-gui-scene-v1"
        if operation == "create":
            expected.add("relinquished")
            schema = "blr-gui-scene-v2"
        if (
            not isinstance(record, dict)
            or set(record) != expected
            or record.get("schema") != schema
        ):
            raise DriverError("built-in Rust scene result has an unsupported shape")
        if operation == "create":
            _validate_relinquished(record, "built-in Rust create")
        returned_token = record.get("lease_token")
        if (
            not isinstance(returned_token, str)
            or not returned_token
            or len(returned_token) > 128
            or not returned_token.isascii()
        ):
            raise DriverError("built-in Rust scene result has an invalid lease token")
        if operation == "snapshot" and returned_token != token:
            raise DriverError("built-in Rust returned a different lease token")
        if (
            not isinstance(record.get("missing"), list)
            or len(record["missing"]) > MAX_OBJECTS
        ):
            raise DriverError("built-in Rust missing-object list is invalid")
        scene = record.get("scene")
        if (
            not isinstance(scene, dict)
            or scene.get("schema") != "blr-scene-v1"
            or set(scene) != SCENE_KEYS
        ):
            raise DriverError(
                "built-in Rust scene result has an unsupported scene shape"
            )
        if (
            not isinstance(scene.get("objects"), list)
            or len(scene["objects"]) > MAX_OBJECTS
        ):
            raise DriverError("built-in Rust scene object count is invalid")
        if any(not isinstance(name, str) or not name for name in record["missing"]):
            raise DriverError("built-in Rust missing-object entry is invalid")
        if operation == "create" and record["missing"]:
            raise DriverError("create result unexpectedly reports missing objects")
        return record, returned_token
    expected = {"schema", "lease_token", "removed", "missing", "relinquished"}
    if (
        not isinstance(record, dict)
        or set(record) != expected
        or record.get("schema") != "blr-gui-reset-v2"
    ):
        raise DriverError("built-in Rust reset result has an unsupported shape")
    if record.get("lease_token") != token:
        raise DriverError("built-in Rust reset result has a different lease token")
    if (
        type(record.get("removed")) is not int
        or not 0 <= record["removed"] <= MAX_OBJECTS
    ):
        raise DriverError("built-in Rust reset removed count is invalid")
    if (
        type(record.get("missing")) is not int
        or not 0 <= record["missing"] <= MAX_OBJECTS
    ):
        raise DriverError("built-in Rust reset missing count is invalid")
    _validate_relinquished(record, "built-in Rust reset")
    return record, None


def _validate_relinquished(record: dict[str, Any], label: str) -> None:
    value = record.get("relinquished")
    if type(value) is not int or not 0 <= value <= MAX_RELINQUISHED_IDS:
        raise DriverError(f"{label} relinquished count is invalid")


def _publish_response(
    request_id: int,
    operation: str,
    result: Any = None,
    error: str | None = None,
    fatal: bool = False,
) -> None:
    response: dict[str, Any] = {"id": request_id, "ok": error is None, "fatal": fatal}
    response["identity"] = _identity()
    if error is None:
        response["result"] = result
    else:
        response["error"] = error[:512]
    maximum = (
        MAX_RESULT_BYTES + MAX_SMALL_BYTES
        if operation in {"create", "snapshot", "run_python"}
        else MAX_SMALL_BYTES
    )
    _atomic_write(
        RESULTS / f"{request_id}.json", _encode(response, maximum, "GUI response")
    )


def _execute(
    request_id: int, operation: str, token: str | None, payload: str | None
) -> None:
    global _lease_token
    if operation in {"create", "run_python"}:
        pass
    elif operation == "snapshot":
        if token != _lease_token:
            raise DriverError("GUI scene lease is stale")
    elif operation == "reset":
        if token != _lease_token:
            raise DriverError("GUI scene lease is stale")
    else:
        raise DriverError("unsupported GUI operation")
    try:
        if operation == "create":
            raw_result = _probe.create_gui_scene(payload)
        elif operation == "run_python":
            raw_result = _probe.run_python_gui_scene(payload)
        elif operation == "snapshot":
            raw_result = _probe.snapshot_gui_scene(token)
        else:
            raw_result = _probe.reset_gui_scene(token)
    except _probe.GuiRuntimeUncertainError as error:
        raise FatalDriverError(str(error)) from error
    except Exception as error:
        raise DriverError(str(error)) from error
    try:
        result, new_token = _validate_result(operation, _lease_token, raw_result)
    except Exception as error:
        raise FatalDriverError(
            f"built-in {operation} returned an untrusted result: {error}"
        ) from error
    if operation in {"create", "run_python"} and result.get("ok", True):
        _lease_token = new_token
    elif operation == "reset":
        _lease_token = None
    _publish_response(request_id, operation, result=result)


def _emit_event(event_type: str, message: str | None = None, **fields: Any) -> None:
    global _next_event_id
    event: dict[str, Any] = {"id": _next_event_id, "type": event_type}
    if message:
        event["message"] = message[:512]
    event.update(fields)
    _atomic_write(
        EVENTS / f"{_next_event_id}.json", _encode(event, MAX_SMALL_BYTES, "GUI event")
    )
    _next_event_id += 1


@bpy.app.handlers.persistent
def _load_pre(_unused: Any) -> None:
    global _document_valid, _lease_token, _running
    _document_valid = False
    try:
        _probe.invalidate_gui_scene()
        _lease_token = None
        _emit_event("document-invalidated")
    except (
        Exception
    ) as error:  # Blender lifecycle must receive no cross-thread cleanup.
        _emit_event("fatal", f"GUI lease invalidation failed: {error}")
        _running = False


def _register_timer() -> None:
    global _timer_registered
    if not bpy.app.timers.is_registered(_timer):
        bpy.app.timers.register(_timer, first_interval=POLL_SECONDS, persistent=True)
    _timer_registered = True


def _discard_pending_request() -> None:
    global _next_request_id
    request_path = REQUESTS / f"{_next_request_id}.json"
    if not request_path.exists():
        return
    try:
        request_path.unlink()
    except FileNotFoundError:
        return
    try:
        (COMMANDS / f"{_next_request_id}.json").unlink()
    except FileNotFoundError:
        pass
    _publish_response(
        _next_request_id,
        "reset",
        error="document changed before request execution",
    )
    _next_request_id += 1


@bpy.app.handlers.persistent
def _load_post(_unused: Any) -> None:
    global _document_valid, _running
    if not _running:
        return
    try:
        _register_timer()
        identity = _identity()
        if _lease_token is not None:
            raise DriverError("GUI lease was not cleared during document replacement")
        _discard_pending_request()
        _document_valid = True
        _emit_event("document-ready", identity=identity, lease_active=False)
    except Exception as error:
        _document_valid = False
        _emit_event("fatal", f"GUI document recovery failed: {error}")
        _running = False


@bpy.app.handlers.persistent
def _load_post_fail(_unused: Any) -> None:
    global _document_valid, _running
    _document_valid = False
    if not _running:
        return
    _emit_event(
        "fatal", "Blender document load failed; GUI runtime remains unavailable"
    )
    _running = False


def _timer() -> float | None:
    global _next_request_id, _running, _timer_registered
    if not _running:
        _timer_registered = False
        return None
    if not _document_valid:
        return POLL_SECONDS
    request_path = REQUESTS / f"{_next_request_id}.json"
    try:
        request_bytes = _read_bounded(request_path, MAX_REQUEST_BYTES, "GUI request")
    except FileNotFoundError:
        return POLL_SECONDS
    except Exception as error:
        try:
            request_path.unlink()
        except FileNotFoundError:
            pass
        try:
            (COMMANDS / f"{_next_request_id}.json").unlink()
        except FileNotFoundError:
            pass
        _publish_response(_next_request_id, "reset", error=str(error))
        _next_request_id += 1
        return POLL_SECONDS
    try:
        request = _decode(request_bytes, "GUI request")
        operation, token, _unused_payload = _validate_request(request, _next_request_id)
        request_path.unlink()
        payload = None
        if operation in {"create", "run_python"}:
            command_path = COMMANDS / f"{_next_request_id}.json"
            command_bytes = _read_bounded(
                command_path, MAX_COMMAND_BYTES, "scene commands"
            )
            payload = command_bytes.decode("utf-8", "strict")
            if operation == "create":
                payload = _validate_commands(payload)
            else:
                payload = _validate_python_source(payload)
            command_path.unlink()
        _execute(_next_request_id, operation, token, payload)
    except Exception as error:
        try:
            request_path.unlink()
        except FileNotFoundError:
            pass
        try:
            (COMMANDS / f"{_next_request_id}.json").unlink()
        except FileNotFoundError:
            pass
        try:
            fatal = isinstance(error, FatalDriverError)
            _publish_response(
                _next_request_id,
                "reset",
                error=str(error),
                fatal=fatal,
            )
            if fatal:
                _running = False
                return None
        except Exception as publish_error:
            _emit_event("fatal", f"GUI response publication failed: {publish_error}")
            _running = False
            return None
    _next_request_id += 1
    return POLL_SECONDS


def _install_handlers() -> None:
    for handler_list, callback in (
        (bpy.app.handlers.load_pre, _load_pre),
        (bpy.app.handlers.load_post, _load_post),
        (bpy.app.handlers.load_post_fail, _load_post_fail),
    ):
        if callback not in handler_list:
            handler_list.append(callback)


def _start() -> None:
    global _probe
    for directory in (REQUESTS, COMMANDS, RESULTS, EVENTS):
        directory.mkdir(parents=True, exist_ok=True)
    _probe = __import__("_blr_browser_probe")
    identity = _identity()
    _install_handlers()
    _register_timer()
    _atomic_write(
        ROOT / "ready.json",
        _encode(
            {"schema": "blr-gui-transport-ready-v1", "identity": identity},
            MAX_SMALL_BYTES,
            "ready record",
        ),
    )


if __name__ == "__main__":
    try:
        _start()
    except Exception as error:
        try:
            ROOT.mkdir(parents=True, exist_ok=True)
            _atomic_write(
                ROOT / "ready.json",
                _encode(
                    {"schema": "blr-gui-transport-ready-v1", "error": str(error)[:512]},
                    MAX_SMALL_BYTES,
                    "failure record",
                ),
            )
        except Exception:
            print("BLR_GUI_TRANSPORT_STARTUP_FAILED", file=sys.stderr)
            raise
