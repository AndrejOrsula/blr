# Live-suite quarantine reproductions

Minimal, self-contained reproductions backing the entries in
[`scripts/live_quarantine.txt`](../live_quarantine.txt). Each script demonstrates that the
quarantined failure is an **upstream Blender** defect, not a `blr` defect, using pure `bpy`
with no `blr` code involved. They run only under the repository's Docker `bpy` image
(Blender 5.2, built from source by the top-level `Dockerfile`).

| Reproduction | Quarantined binary | Expected on Blender 5.2 |
| --- | --- | --- |
| `mantaflow_fluid_crash.py` | `crates/blr/tests/physics_fluid.rs` | Process crash during Fluid Domain evaluation (mantaflow `'LevelsetGrid' object has no attribute 'setConst'`; segfault, exit 139) |

Run inside the image:

```bash
"$PYO3_PYTHON" scripts/quarantine/mantaflow_fluid_crash.py
```

A reproduction that prints `SURVIVED` (exit 0) means the upstream bug is fixed: remove the
corresponding quarantine entry, delete the reproduction, and let the live suite cover the test
again.
