# Live Blender tests

## Fluid simulation

The live suite skips [`physics_fluid`](../../crates/blr/tests/physics_fluid.rs). It could terminate
Blender 5.2.2 and has not been requalified on Blender 5.3.0. Keep its
[quarantine entry](../live_quarantine.txt) until the test and the full live suite pass on the target
Blender version. The [runner fixture](../live_runner_fixture_test.sh) checks that entries name
existing tests.

## Document changes

Start document loads after Blender callbacks return. Discard handles from a replaced document.
A library load reports `BlError::StaleDocument` when its source document changes.
