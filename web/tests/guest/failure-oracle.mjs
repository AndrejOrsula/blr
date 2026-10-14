import assert from "node:assert/strict";

export function assertPanicFixtureFailure(failure) {
  assert.equal(failure.message, "guest failed: unreachable", "panic fixture must trap at unreachable");
  assert.equal(failure.boundary?.termination, "error", "panic trap must be reported as an error");
  assert.equal(failure.boundary?.workerTerminated, true, "panic worker must be terminated");
  assert.ok(
    failure.output?.some(chunk => chunk.stream === "stderr" && chunk.text.includes("BLR_WASI_PANIC=expected")),
    "panic fixture must emit its marker on stderr before trapping",
  );
}

export function assertOutputLimitFixtureFailure(failure) {
  assert.equal(
    failure.message,
    "guest failed: guest rejected: output limit exceeded (524288 bytes)",
    "output-limit fixture must hit the aggregate output bound",
  );
  assert.equal(failure.boundary?.termination, "output-limit");
  assert.equal(failure.boundary?.workerTerminated, true);
}

export function assertLineLimitFixtureFailure(failure) {
  assert.equal(
    failure.message,
    "guest failed: guest rejected: stdout line exceeds 262144 bytes",
    "line-limit fixture must hit the per-line bound",
  );
  assert.equal(failure.boundary?.termination, "output-limit");
  assert.equal(failure.boundary?.workerTerminated, true);
}
