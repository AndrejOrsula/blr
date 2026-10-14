import assert from "node:assert/strict";
import test from "node:test";
import {
  assertLineLimitFixtureFailure,
  assertOutputLimitFixtureFailure,
  assertPanicFixtureFailure,
} from "./failure-oracle.mjs";

const panicFailure = {
  message: "guest failed: unreachable",
  boundary: { termination: "error", workerTerminated: true },
  output: [{ stream: "stderr", text: "BLR_WASI_PANIC=expected\n" }],
};
const outputLimitFailure = {
  message: "guest failed: guest rejected: output limit exceeded (524288 bytes)",
  boundary: { termination: "output-limit", workerTerminated: true },
};
const lineLimitFailure = {
  message: "guest failed: guest rejected: stdout line exceeds 262144 bytes",
  boundary: { termination: "output-limit", workerTerminated: true },
};

test("panic oracle requires both the fixture marker and its trap", () => {
  assert.doesNotThrow(() => assertPanicFixtureFailure(panicFailure));
  assert.throws(() => assertPanicFixtureFailure({
    ...panicFailure,
    output: [],
  }), /panic fixture must emit its marker/);
  assert.throws(() => assertPanicFixtureFailure({
    ...panicFailure,
    message: "guest failed: unrelated worker error",
  }), /panic fixture must trap at unreachable/);
});

test("output and line fixtures require their distinct diagnostics", () => {
  assert.doesNotThrow(() => assertOutputLimitFixtureFailure(outputLimitFailure));
  assert.doesNotThrow(() => assertLineLimitFixtureFailure(lineLimitFailure));
  assert.throws(() => assertOutputLimitFixtureFailure(lineLimitFailure), /aggregate output bound/);
  assert.throws(() => assertLineLimitFixtureFailure(outputLimitFailure), /per-line bound/);
});
