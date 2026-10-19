import importlib.util
import json
import sys
import tempfile
import threading
import types
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
DRIVER = ROOT / "runtime" / "gui" / "session_driver.py"


class FakeTimers:
    def __init__(self):
        self.callbacks = set()
        self.registration_error = None

    def is_registered(self, callback):
        return callback in self.callbacks

    def register(self, callback, **_kwargs):
        if self.registration_error is not None:
            raise self.registration_error
        self.callbacks.add(callback)


def persistent(callback):
    callback._bpy_persistent = True
    return callback


class GuiRuntimeUncertainError(RuntimeError):
    pass


GuiRuntimeUncertainError.__module__ = "_blr_browser_probe"


class FakeBpy(types.ModuleType):
    def __init__(self):
        super().__init__("bpy")
        self.app = types.SimpleNamespace(
            version=(5, 2, 2),
            build_hash=b"d13f752e3b9c",
            timers=FakeTimers(),
            handlers=types.SimpleNamespace(
                load_pre=[],
                load_post=[],
                load_post_fail=[],
                persistent=persistent,
            ),
        )


class FakeProbe:
    __name__ = "_blr_browser_probe"
    __spec__ = types.SimpleNamespace(origin="built-in")
    GuiRuntimeUncertainError = GuiRuntimeUncertainError

    def __init__(self):
        self.calls = []
        self.reset_error = None
        self.reset_result = None
        self.reset_relinquished = 0
        self.create_result = None
        self.python_result = None
        self.lease_active = False
        for name in (
            "create_gui_scene",
            "run_python_gui_scene",
            "snapshot_gui_scene",
            "reset_gui_scene",
            "invalidate_gui_scene",
        ):
            getattr(type(self), name).__module__ = "_blr_browser_probe"

    def create_gui_scene(self, commands):
        self.calls.append(("create", threading.get_ident(), commands))
        self.lease_active = True
        if self.create_result is not None:
            return self.create_result
        return json.dumps(
            {
                "schema": "blr-gui-scene-v2",
                "lease_token": "lease-1",
                "scene": {"schema": "blr-scene-v1", "objects": []},
                "missing": [],
                "relinquished": 0,
            },
            separators=(",", ":"),
        )

    def snapshot_gui_scene(self, token):
        self.calls.append(("snapshot", threading.get_ident(), token))
        return json.dumps(
            {
                "schema": "blr-gui-scene-v1",
                "lease_token": token,
                "scene": {"schema": "blr-scene-v1", "objects": []},
                "missing": [],
            },
            separators=(",", ":"),
        )

    def run_python_gui_scene(self, source):
        self.calls.append(("run_python", threading.get_ident(), source))
        if self.python_result is not None:
            self.lease_active = (
                json.loads(self.python_result).get("ok", False) or self.lease_active
            )
            return self.python_result
        self.lease_active = True
        return json.dumps(
            {
                "schema": "blr-python-scene-v2",
                "ok": True,
                "scene": {"schema": "blr-scene-v1", "objects": []},
                "lease_token": "lease-python",
                "missing": [],
                "stdout": "hello",
                "stderr": "",
                "traceback": None,
                "relinquished": 0,
            },
            separators=(",", ":"),
        )

    def reset_gui_scene(self, token):
        self.calls.append(("reset", threading.get_ident(), token))
        if self.reset_error is not None:
            raise self.reset_error
        self.lease_active = False
        if self.reset_result is not None:
            return self.reset_result
        return json.dumps(
            {
                "schema": "blr-gui-reset-v2",
                "lease_token": token,
                "removed": 1,
                "missing": 0,
                "relinquished": self.reset_relinquished,
            }
        )

    def invalidate_gui_scene(self):
        self.calls.append(("invalidate", threading.get_ident()))


def load_driver():
    sys.modules["bpy"] = FakeBpy()
    sys.modules["gpu"] = types.ModuleType("gpu")
    sys.modules["gpu"].platform = types.SimpleNamespace(
        backend_type_get=lambda: "WEBGPU"
    )
    spec = importlib.util.spec_from_file_location("blr_gui_session_driver_test", DRIVER)
    module = importlib.util.module_from_spec(spec)
    assert spec.loader is not None
    spec.loader.exec_module(module)
    return module


class GuiDriverTests(unittest.TestCase):
    def setUp(self):
        self.driver = load_driver()
        self.temp = tempfile.TemporaryDirectory()
        root = Path(self.temp.name)
        self.driver.ROOT = root
        self.driver.REQUESTS = root / "requests"
        self.driver.COMMANDS = root / "commands"
        self.driver.RESULTS = root / "results"
        self.driver.EVENTS = root / "events"
        for directory in (
            self.driver.REQUESTS,
            self.driver.COMMANDS,
            self.driver.RESULTS,
            self.driver.EVENTS,
        ):
            directory.mkdir()
        self.driver._probe = FakeProbe()
        self.driver._next_request_id = 1
        self.driver._next_event_id = 1
        self.driver._lease_token = None
        self.driver._running = True
        self.driver._document_valid = True

    def tearDown(self):
        self.temp.cleanup()

    def request(self, record, path=None):
        target = path or self.driver.REQUESTS / "1.json"
        target.write_bytes(json.dumps(record, separators=(",", ":")).encode())
        return target

    def simulate_blender_file_load(self, failed=False):
        handlers = sys.modules["bpy"].app.handlers
        for callback in tuple(handlers.load_pre):
            callback(None)
        for name in ("load_pre", "load_post", "load_post_fail"):
            handler_list = getattr(handlers, name)
            handler_list[:] = [
                callback
                for callback in handler_list
                if getattr(callback, "_bpy_persistent", False)
            ]
        callback_name = "load_post_fail" if failed else "load_post"
        for callback in tuple(getattr(handlers, callback_name)):
            callback(None)

    def test_duplicate_keys_and_non_finite_values_rejected(self):
        for raw in (b'{"id":1,"\\u0069d":2}', b'{"value":NaN}'):
            with self.assertRaises(self.driver.DriverError):
                self.driver._decode(raw, "test")

    def test_request_shape_order_operation_and_sidecar_commands_checked(self):
        valid = {"id": 1, "operation": "create"}
        self.assertEqual(self.driver._validate_request(valid, 1)[0], "create")
        invalid = [
            ({**valid, "extra": True}, 1),
            ({**valid, "id": 2}, 1),
            ({"id": 1, "operation": "python", "source": "pass"}, 1),
        ]
        for record, request_id in invalid:
            with self.subTest(record=record), self.assertRaises(
                self.driver.DriverError
            ):
                self.driver._validate_request(record, request_id)
        with self.assertRaises(self.driver.DriverError):
            self.driver._validate_commands(
                '{"schema":"blr-scene-commands-v1","\\u0073chema":"bad","objects":[]}'
            )

    def test_scene_input_bound_checked_before_decode(self):
        too_large = " " * (self.driver.MAX_COMMAND_BYTES + 1)
        with self.assertRaisesRegex(self.driver.DriverError, "byte limit"):
            self.driver._validate_commands(too_large)

    def test_object_bounds_follow_the_protocol_spec(self):
        spec = json.loads((ROOT / "protocol" / "spec.json").read_text(encoding="utf-8"))
        limit = spec["limits"]["objects"]
        self.assertEqual(self.driver.MAX_OBJECTS, limit)
        self.assertEqual(self.driver.MAX_COMMAND_BYTES, spec["limits"]["commandBytes"])

        def commands(count):
            objects = [
                {"kind": "cube", "name": f"cube-{index}"} for index in range(count)
            ]
            return json.dumps({"schema": "blr-scene-commands-v1", "objects": objects})

        self.assertEqual(
            self.driver._validate_commands(commands(limit)), commands(limit)
        )
        with self.assertRaisesRegex(self.driver.DriverError, "object count"):
            self.driver._validate_commands(commands(limit + 1))

        def reset(removed):
            return json.dumps(
                {
                    "schema": "blr-gui-reset-v2",
                    "lease_token": "gui-1",
                    "removed": removed,
                    "missing": 0,
                    "relinquished": 0,
                }
            )

        record, token = self.driver._validate_result("reset", "gui-1", reset(limit))
        self.assertEqual((record["removed"], token), (limit, None))
        with self.assertRaisesRegex(self.driver.DriverError, "removed count"):
            self.driver._validate_result("reset", "gui-1", reset(limit + 1))

    def test_python_request_source_is_bounded_and_python_operation_shape_is_exact(self):
        self.assertEqual(
            self.driver._validate_request({"id": 1, "operation": "run_python"}, 1),
            ("run_python", None, None),
        )
        with self.assertRaises(self.driver.DriverError):
            self.driver._validate_request(
                {"id": 1, "operation": "run_python", "source": "pass"}, 1
            )
        with self.assertRaisesRegex(self.driver.DriverError, "byte limit"):
            self.driver._validate_python_source(
                "x" * (self.driver.MAX_PYTHON_SOURCE_BYTES + 1)
            )

    def test_timer_calls_only_allowlisted_builtin_on_owner_thread(self):
        command_text = '{"schema":"blr-scene-commands-v1","objects":[]}'
        self.request({"id": 1, "operation": "create"})
        (self.driver.COMMANDS / "1.json").write_text(command_text)
        owner_thread = threading.get_ident()
        self.assertEqual(self.driver._timer(), self.driver.POLL_SECONDS)
        self.assertEqual(
            self.driver._probe.calls, [("create", owner_thread, command_text)]
        )
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertTrue(response["ok"])
        self.assertEqual(response["identity"]["gpu_backend"], "WEBGPU")
        self.assertEqual(response["result"]["lease_token"], "lease-1")
        self.assertFalse(response["fatal"])
        self.assertFalse((self.driver.REQUESTS / "1.json").exists())
        self.assertFalse((self.driver.COMMANDS / "1.json").exists())

    def test_python_runs_on_owner_thread_and_replaces_active_lease(self):
        self.driver._lease_token = "lease-old"
        self.request({"id": 1, "operation": "run_python"})
        (self.driver.COMMANDS / "1.json").write_text("print('hello')", encoding="utf-8")
        owner_thread = threading.get_ident()
        self.assertEqual(self.driver._timer(), self.driver.POLL_SECONDS)
        self.assertEqual(
            self.driver._probe.calls, [("run_python", owner_thread, "print('hello')")]
        )
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertTrue(response["ok"])
        self.assertEqual(response["result"]["schema"], "blr-python-scene-v2")
        self.assertEqual(response["result"]["stdout"], "hello")
        self.assertEqual(self.driver._lease_token, "lease-python")
        self.assertFalse((self.driver.COMMANDS / "1.json").exists())

    def test_python_error_preserves_lease_and_surfaces_bounded_traceback(self):
        self.driver._lease_token = "lease-old"
        self.driver._probe.python_result = json.dumps(
            {
                "schema": "blr-python-scene-v2",
                "ok": False,
                "scene": None,
                "lease_token": "lease-old",
                "missing": [],
                "stdout": "before error",
                "stderr": "",
                "traceback": "Traceback (most recent call last):\nValueError: bad",
                "relinquished": 0,
            },
            separators=(",", ":"),
        )
        self.request({"id": 1, "operation": "run_python"})
        (self.driver.COMMANDS / "1.json").write_text(
            "raise ValueError('bad')", encoding="utf-8"
        )
        self.driver._timer()
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertTrue(response["ok"])
        self.assertFalse(response["result"]["ok"])
        self.assertIn("ValueError", response["result"]["traceback"])
        self.assertEqual(self.driver._lease_token, "lease-old")

    def test_python_unicode_source_sidecar_obeys_utf8_byte_bound(self):
        source = "print('界')"
        self.request({"id": 1, "operation": "run_python"})
        (self.driver.COMMANDS / "1.json").write_text(source, encoding="utf-8")
        self.assertEqual(self.driver._timer(), self.driver.POLL_SECONDS)
        self.assertEqual(self.driver._probe.calls[0][2], source)

        self.driver._next_request_id = 2
        oversized = "界" * (self.driver.MAX_PYTHON_SOURCE_BYTES // 3 + 1)
        self.request(
            {"id": 2, "operation": "run_python"}, self.driver.REQUESTS / "2.json"
        )
        (self.driver.COMMANDS / "2.json").write_text(oversized, encoding="utf-8")
        self.assertEqual(self.driver._timer(), self.driver.POLL_SECONDS)
        self.assertEqual(len(self.driver._probe.calls), 1)
        response = json.loads((self.driver.RESULTS / "2.json").read_text())
        self.assertFalse(response["ok"])
        self.assertIn("byte limit", response["error"])

    def test_python_unicode_diagnostic_byte_bound_is_enforced(self):
        self.driver._lease_token = "lease-old"
        self.driver._probe.python_result = json.dumps(
            {
                "schema": "blr-python-scene-v2",
                "ok": False,
                "scene": None,
                "lease_token": "lease-old",
                "missing": [],
                "stdout": "界" * (self.driver.MAX_DIAGNOSTIC_BYTES // 3 + 1),
                "stderr": "",
                "traceback": "failed",
                "relinquished": 0,
            },
            ensure_ascii=False,
            separators=(",", ":"),
        )
        self.request({"id": 1, "operation": "run_python"})
        (self.driver.COMMANDS / "1.json").write_text(
            "raise ValueError()", encoding="utf-8"
        )
        self.assertIsNone(self.driver._timer())
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertFalse(response["ok"])
        self.assertTrue(response["fatal"])
        self.assertIn("byte limit", response["error"])
        self.assertEqual(self.driver._lease_token, "lease-old")

    def test_python_invalid_schema_and_success_token_fail_closed(self):
        invalid_results = [
            {
                "schema": "blr-python-scene-v0",
                "ok": True,
                "scene": {"schema": "blr-scene-v1", "objects": []},
                "lease_token": "lease-new",
                "missing": [],
                "stdout": "",
                "stderr": "",
                "traceback": None,
                "relinquished": 0,
            },
            {
                "schema": "blr-python-scene-v2",
                "ok": True,
                "scene": {"schema": "blr-scene-v1", "objects": []},
                "lease_token": None,
                "missing": [],
                "stdout": "",
                "stderr": "",
                "traceback": None,
                "relinquished": 0,
            },
            {
                "schema": "blr-python-scene-v1",
                "ok": True,
                "scene": {"schema": "blr-scene-v1", "objects": []},
                "lease_token": "lease-new",
                "missing": [],
                "stdout": "",
                "stderr": "",
                "traceback": None,
            },
            {
                "schema": "blr-python-scene-v2",
                "ok": True,
                "scene": {"schema": "blr-scene-v1", "objects": []},
                "lease_token": "lease-new",
                "missing": [],
                "stdout": "",
                "stderr": "",
                "traceback": None,
                "relinquished": True,
            },
        ]
        for result in invalid_results:
            with self.subTest(result=result):
                self.driver._probe.python_result = json.dumps(
                    result, separators=(",", ":")
                )
                self.driver._lease_token = None
                self.driver._running = True
                self.driver._next_request_id = 1
                self.request({"id": 1, "operation": "run_python"})
                (self.driver.COMMANDS / "1.json").write_text("pass", encoding="utf-8")
                self.assertIsNone(self.driver._timer())
                response = json.loads((self.driver.RESULTS / "1.json").read_text())
                self.assertFalse(response["ok"])
                self.assertTrue(response["fatal"])
                self.assertIsNone(self.driver._lease_token)

    def test_oversized_command_sidecar_rejected_before_read_and_removed(self):
        self.request({"id": 1, "operation": "create"})
        path = self.driver.COMMANDS / "1.json"
        path.write_bytes(b"x" * (self.driver.MAX_COMMAND_BYTES + 1))
        self.driver._timer()
        self.assertEqual(self.driver._probe.calls, [])
        self.assertFalse(path.exists())
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertFalse(response["ok"])

    def test_duplicate_request_is_rejected_without_builtin_call(self):
        (self.driver.REQUESTS / "1.json").write_bytes(
            b'{"id":1,"\\u0069d":1,"operation":"reset","lease_token":"lease-1"}'
        )
        self.driver._timer()
        self.assertEqual(self.driver._probe.calls, [])
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertFalse(response["ok"])
        self.assertIn("duplicate JSON", response["error"])

    def test_oversized_request_rejected_before_read_and_file_removed(self):
        path = self.driver.REQUESTS / "1.json"
        path.write_bytes(b"x" * (self.driver.MAX_REQUEST_BYTES + 1))
        self.driver._timer()
        self.assertEqual(self.driver._probe.calls, [])
        self.assertFalse(path.exists())
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertFalse(response["ok"])

    def test_document_load_invalidates_lease_on_owner_thread(self):
        self.driver._lease_token = "lease-1"
        self.driver._load_pre(None)
        self.assertIsNone(self.driver._lease_token)
        self.assertFalse(self.driver._document_valid)
        self.assertEqual(
            self.driver._probe.calls, [("invalidate", threading.get_ident())]
        )
        event = json.loads((self.driver.EVENTS / "1.json").read_text())
        self.assertEqual(event, {"id": 1, "type": "document-invalidated"})
        self.driver._load_post(None)
        self.assertTrue(self.driver._document_valid)
        recovery = json.loads((self.driver.EVENTS / "2.json").read_text())
        self.assertEqual(recovery["type"], "document-ready")
        self.assertFalse(recovery["lease_active"])
        self.assertEqual(recovery["identity"]["gpu_backend"], "WEBGPU")

    def test_lifecycle_handlers_persist_with_exact_identity_across_repeated_loads(self):
        handlers = sys.modules["bpy"].app.handlers
        self.driver._install_handlers()
        callbacks = (
            self.driver._load_pre,
            self.driver._load_post,
            self.driver._load_post_fail,
        )
        lists = (handlers.load_pre, handlers.load_post, handlers.load_post_fail)
        self.assertEqual(tuple(items[0] for items in lists), callbacks)
        self.driver._install_handlers()
        self.assertEqual(tuple(items[0] for items in lists), callbacks)

        self.simulate_blender_file_load()
        self.assertTrue(self.driver._document_valid)
        self.assertEqual(tuple(items[0] for items in lists), callbacks)
        self.simulate_blender_file_load()
        self.assertTrue(self.driver._document_valid)
        self.assertEqual(tuple(items[0] for items in lists), callbacks)
        events = [
            json.loads(path.read_text())
            for path in sorted(self.driver.EVENTS.glob("*.json"))
        ]
        self.assertEqual(
            [event["type"] for event in events],
            [
                "document-invalidated",
                "document-ready",
                "document-invalidated",
                "document-ready",
            ],
        )

    def test_failed_file_load_is_fatal_after_persistent_load_post_fail(self):
        handlers = sys.modules["bpy"].app.handlers
        self.driver._install_handlers()
        callbacks = (
            self.driver._load_pre,
            self.driver._load_post,
            self.driver._load_post_fail,
        )
        self.simulate_blender_file_load(failed=True)
        self.assertEqual(
            tuple(
                items[0]
                for items in (
                    handlers.load_pre,
                    handlers.load_post,
                    handlers.load_post_fail,
                )
            ),
            callbacks,
        )
        self.assertFalse(self.driver._document_valid)
        self.assertFalse(self.driver._running)
        events = [
            json.loads(path.read_text())
            for path in sorted(self.driver.EVENTS.glob("*.json"))
        ]
        self.assertEqual(
            [event["type"] for event in events], ["document-invalidated", "fatal"]
        )
        self.assertIn("failed", events[-1]["message"])

    def test_pending_request_is_discarded_before_document_recovery(self):
        command_text = '{"schema":"blr-scene-commands-v1","objects":[]}'
        self.request({"id": 1, "operation": "create"})
        (self.driver.COMMANDS / "1.json").write_text(command_text)
        self.driver._load_pre(None)
        self.assertEqual(self.driver._timer(), self.driver.POLL_SECONDS)
        self.assertEqual(len(self.driver._probe.calls), 1)
        self.driver._load_post(None)
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertFalse(response["ok"])
        self.assertFalse(response["fatal"])
        self.assertIn("document changed", response["error"])
        self.assertFalse((self.driver.COMMANDS / "1.json").exists())
        self.assertEqual(self.driver._next_request_id, 2)
        self.assertTrue(self.driver._document_valid)

    def test_load_post_registration_failure_never_emits_document_ready(self):
        self.driver._load_pre(None)
        sys.modules["bpy"].app.timers.registration_error = RuntimeError(
            "timer registration failed"
        )
        self.driver._load_post(None)
        self.assertFalse(self.driver._document_valid)
        self.assertFalse(self.driver._running)
        events = [
            json.loads(path.read_text())
            for path in sorted(self.driver.EVENTS.glob("*.json"))
        ]
        self.assertEqual(
            [event["type"] for event in events], ["document-invalidated", "fatal"]
        )

    def test_reset_edit_mode_preflight_is_recoverable(self):
        self.driver._lease_token = "lease-1"
        self.driver._probe.reset_error = RuntimeError("reset requires Object Mode")
        self.request({"id": 1, "operation": "reset", "lease_token": "lease-1"})
        self.assertEqual(self.driver._timer(), self.driver.POLL_SECONDS)
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertFalse(response["ok"])
        self.assertFalse(response["fatal"])
        self.assertTrue(self.driver._running)
        self.assertEqual(self.driver._lease_token, "lease-1")

    def test_reset_cleanup_uncertainty_is_fatal_and_stops_dispatch(self):
        self.driver._lease_token = "lease-1"
        self.driver._probe.reset_error = GuiRuntimeUncertainError(
            "cleanup state uncertain"
        )
        self.driver._probe.lease_active = False
        self.request({"id": 1, "operation": "reset", "lease_token": "lease-1"})
        self.assertIsNone(self.driver._timer())
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertFalse(response["ok"])
        self.assertTrue(response["fatal"])
        self.assertFalse(self.driver._running)
        self.assertFalse(self.driver._probe.lease_active)

    def test_reset_reports_relinquished_shared_data_and_keeps_dispatching(self):
        self.driver._lease_token = "lease-1"
        self.driver._probe.reset_relinquished = 2
        self.request({"id": 1, "operation": "reset", "lease_token": "lease-1"})
        self.assertEqual(self.driver._timer(), self.driver.POLL_SECONDS)
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertTrue(response["ok"])
        self.assertFalse(response["fatal"])
        self.assertEqual(response["result"]["schema"], "blr-gui-reset-v2")
        self.assertEqual(response["result"]["relinquished"], 2)
        self.assertTrue(self.driver._running)
        self.assertIsNone(self.driver._lease_token)

    def test_replacements_report_the_retired_lease_relinquished_count(self):
        self.driver._lease_token = "lease-old"
        self.driver._probe.create_result = json.dumps(
            {
                "schema": "blr-gui-scene-v2",
                "lease_token": "lease-1",
                "scene": {"schema": "blr-scene-v1", "objects": []},
                "missing": [],
                "relinquished": 3,
            },
            separators=(",", ":"),
        )
        self.request({"id": 1, "operation": "create"})
        (self.driver.COMMANDS / "1.json").write_text(
            '{"schema":"blr-scene-commands-v1","objects":[]}'
        )
        self.assertEqual(self.driver._timer(), self.driver.POLL_SECONDS)
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertTrue(response["ok"])
        self.assertEqual(response["result"]["relinquished"], 3)
        self.assertEqual(self.driver._lease_token, "lease-1")

        self.driver._probe.python_result = json.dumps(
            {
                "schema": "blr-python-scene-v2",
                "ok": True,
                "scene": {"schema": "blr-scene-v1", "objects": []},
                "lease_token": "lease-python",
                "missing": [],
                "stdout": "",
                "stderr": "",
                "traceback": None,
                "relinquished": 4,
            },
            separators=(",", ":"),
        )
        self.request(
            {"id": 2, "operation": "run_python"}, self.driver.REQUESTS / "2.json"
        )
        (self.driver.COMMANDS / "2.json").write_text("pass", encoding="utf-8")
        self.assertEqual(self.driver._timer(), self.driver.POLL_SECONDS)
        response = json.loads((self.driver.RESULTS / "2.json").read_text())
        self.assertTrue(response["ok"])
        self.assertEqual(response["result"]["relinquished"], 4)
        self.assertEqual(self.driver._lease_token, "lease-python")

    def test_reset_and_create_without_a_valid_relinquished_count_are_fatal(self):
        base_reset = {
            "schema": "blr-gui-reset-v2",
            "lease_token": "lease-1",
            "removed": 1,
            "missing": 0,
        }
        base_create = {
            "schema": "blr-gui-scene-v2",
            "lease_token": "lease-2",
            "scene": {"schema": "blr-scene-v1", "objects": []},
            "missing": [],
        }
        invalid = [
            ("reset", {**base_reset, "schema": "blr-gui-reset-v1"}),
            ("reset", base_reset),
            ("reset", {**base_reset, "relinquished": -1}),
            ("reset", {**base_reset, "relinquished": True}),
            ("reset", {**base_reset, "relinquished": 4097}),
            ("create", {**base_create, "schema": "blr-gui-scene-v1"}),
            ("create", {**base_create, "relinquished": 1.5}),
        ]
        for operation, result in invalid:
            with self.subTest(operation=operation, result=result):
                self.driver._lease_token = "lease-1"
                self.driver._running = True
                self.driver._next_request_id = 1
                raw = json.dumps(result, separators=(",", ":"))
                if operation == "reset":
                    self.driver._probe.reset_result = raw
                    self.request(
                        {"id": 1, "operation": "reset", "lease_token": "lease-1"}
                    )
                else:
                    self.driver._probe.create_result = raw
                    self.request({"id": 1, "operation": "create"})
                    (self.driver.COMMANDS / "1.json").write_text(
                        '{"schema":"blr-scene-commands-v1","objects":[]}'
                    )
                self.assertIsNone(self.driver._timer())
                response = json.loads((self.driver.RESULTS / "1.json").read_text())
                self.assertFalse(response["ok"])
                self.assertTrue(response["fatal"])
                self.assertFalse(self.driver._running)

    def test_snapshot_keeps_the_v1_envelope_without_relinquished(self):
        self.driver._lease_token = "lease-1"
        self.request({"id": 1, "operation": "snapshot", "lease_token": "lease-1"})
        self.assertEqual(self.driver._timer(), self.driver.POLL_SECONDS)
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertTrue(response["ok"])
        self.assertEqual(response["result"]["schema"], "blr-gui-scene-v1")
        self.assertNotIn("relinquished", response["result"])

    def test_invalid_successful_create_response_is_fatal(self):
        command_text = '{"schema":"blr-scene-commands-v1","objects":[]}'
        self.request({"id": 1, "operation": "create"})
        (self.driver.COMMANDS / "1.json").write_text(command_text)
        self.driver._probe.create_result = '{"schema":"invalid"}'
        self.assertIsNone(self.driver._timer())
        response = json.loads((self.driver.RESULTS / "1.json").read_text())
        self.assertFalse(response["ok"])
        self.assertTrue(response["fatal"])
        self.assertTrue(self.driver._probe.lease_active)
        self.assertIsNone(self.driver._lease_token)
        self.assertFalse(self.driver._running)


if __name__ == "__main__":
    unittest.main()
