import assert from "node:assert/strict";
import test from "node:test";
import { readBoundedJson, readBoundedResponse, runWithAssetLoadBounds } from "../../site/compiler/asset-loading.js";

test("bounded response reader rejects an oversized stream and cancels its reader", async () => {
  let cancelled = false;
  const body = new ReadableStream({
    start(controller) {
      controller.enqueue(new Uint8Array(4));
      controller.enqueue(new Uint8Array(4));
    },
    cancel() { cancelled = true; },
  });
  await assert.rejects(readBoundedResponse(new Response(body), { limit: 6, label: "decoder" }), /decoder exceeds 6 bytes/);
  assert.equal(cancelled, true);
});

test("bounded response reader collects chunks up to the exact cap", async () => {
  const response = new Response(new ReadableStream({
    start(controller) {
      controller.enqueue(Uint8Array.of(1, 2));
      controller.enqueue(Uint8Array.of(3));
      controller.close();
    },
  }));
  assert.deepEqual(await readBoundedResponse(response, { limit: 3, label: "asset" }), Uint8Array.of(1, 2, 3));
});

test("bounded response progress reports response-body chunks without guessing completion", async () => {
  const events = [];
  const response = new Response(new ReadableStream({
    start(controller) {
      controller.enqueue(Uint8Array.of(1, 2));
      controller.enqueue(Uint8Array.of(3, 4));
      controller.close();
    },
  }));
  await readBoundedResponse(response, {
    limit: 4,
    label: "asset",
    onProgress: (event) => events.push(event),
    progress: { phase: "fetch", asset: "tool", totalBytes: 4, source: "network-or-cache" },
  });
  assert.deepEqual(events.map(({ state, loadedBytes, totalBytes, source }) => [state, loadedBytes, totalBytes, source]), [
    ["start", 0, 4, "network-or-cache"],
    ["update", 2, 4, "network-or-cache"],
    ["update", 4, 4, "network-or-cache"],
  ]);
  assert.equal(events.every((event) => Object.keys(event).sort().join(",")
    === "asset,error,loadedBytes,phase,source,state,totalBytes"), true);
});

test("JSON parse failures terminate verification and throwing observers stay advisory", async () => {
  const events = [];
  await assert.rejects(readBoundedJson(new Response("not json"), {
    limit: 32,
    label: "manifest",
    onProgress(event) { events.push(event); throw new Error("observer failure"); },
    progress: { phase: "fetch", asset: "manifest", source: "network-or-cache" },
  }), /manifest contains invalid JSON/);
  assert.equal(events.at(-1).phase, "verify");
  assert.equal(events.at(-1).state, "error");
  assert.match(events.at(-1).error, /invalid JSON/);
});

test("abort during a streamed update emits one terminal cancellation and no stale updates", async () => {
  const controller = new AbortController();
  const events = [];
  const pending = readBoundedResponse(new Response(new ReadableStream({
    start(stream) { stream.enqueue(Uint8Array.of(1)); },
  })), {
    limit: 10,
    label: "asset",
    signal: controller.signal,
    onProgress(event) {
      events.push(event);
      if (event.state === "update") controller.abort();
    },
    progress: { phase: "fetch", asset: "tool", totalBytes: 10, source: "network-or-cache" },
  });
  await assert.rejects(pending, { name: "AbortError" });
  assert.deepEqual(events.map((event) => event.state), ["start", "update", "cancelled"]);
});

test("oversized chunked manifest fails before parsing, cancels, and retries with bounded JSON", async () => {
  let attempts = 0;
  let cancelled = false;
  const fetchManifest = async () => {
    attempts += 1;
    if (attempts === 1) {
      return new Response(new ReadableStream({
        start(controller) {
          controller.enqueue(new TextEncoder().encode("x".repeat(20)));
          controller.enqueue(new TextEncoder().encode("y".repeat(20)));
        },
        cancel() { cancelled = true; },
      }));
    }
    return new Response(new ReadableStream({
      start(controller) {
        controller.enqueue(new TextEncoder().encode('{"schema":'));
        controller.enqueue(new TextEncoder().encode('"v1"}'));
        controller.close();
      },
    }));
  };
  const loadManifest = () => runWithAssetLoadBounds(async (signal) => readBoundedJson(await fetchManifest(), {
    signal,
    limit: 32,
    label: "Compiler asset manifest",
  }));

  await assert.rejects(loadManifest(), /Compiler asset manifest exceeds 32 bytes/);
  assert.equal(cancelled, true);
  assert.deepEqual(await loadManifest(), { schema: "v1" });
  assert.equal(attempts, 2, "failed manifest attempt must not poison a later retry");
});

test("stalled sibling loads time out and receive cancellation", async () => {
  const cancelled = [];
  await assert.rejects(runWithAssetLoadBounds(async (signal) => Promise.all([
    new Promise((_, reject) => signal.addEventListener("abort", () => { cancelled.push("compiler"); reject(new DOMException("aborted", "AbortError")); }, { once: true })),
    new Promise((_, reject) => signal.addEventListener("abort", () => { cancelled.push("sysroot"); reject(new DOMException("aborted", "AbortError")); }, { once: true })),
  ]), { timeoutMs: 15 }), { name: "TimeoutError" });
  assert.deepEqual(cancelled.sort(), ["compiler", "sysroot"]);
});

test("one failed asset cancels its sibling and a later attempt can retry", async () => {
  let siblingCancelled = false;
  await assert.rejects(runWithAssetLoadBounds(async (signal) => Promise.all([
    Promise.reject(new Error("asset returned HTTP 503")),
    new Promise((_, reject) => signal.addEventListener("abort", () => { siblingCancelled = true; reject(new DOMException("aborted", "AbortError")); }, { once: true })),
  ])), /HTTP 503/);
  assert.equal(siblingCancelled, true);
  assert.equal(await runWithAssetLoadBounds(async () => "loaded"), "loaded");
});

test("caller cancellation rejects immediately and cancels active asset work", async () => {
  const controller = new AbortController();
  let siblingCancelled = false;
  const pending = runWithAssetLoadBounds(async (signal) => new Promise((_, reject) => {
    signal.addEventListener("abort", () => { siblingCancelled = true; reject(new DOMException("aborted", "AbortError")); }, { once: true });
  }), { signal: controller.signal, timeoutMs: 1_000 });
  await Promise.resolve();
  controller.abort();
  await assert.rejects(pending, { name: "AbortError" });
  assert.equal(siblingCancelled, true);
});
