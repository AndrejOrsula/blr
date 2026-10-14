import assert from "node:assert/strict";
import { webcrypto } from "node:crypto";
import test from "node:test";
import { clearExampleInputCacheForTest, loadExampleInputs } from "../../site/compiler-inputs.js";

const hex = (bytes) => Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");

function examplesManifest(helperSha256) {
  return {
    schema: "blr-rust-demo-examples-v1",
    compilerTarget: "wasm32-wasip1",
    helperModule: "blr_demo.rs",
    helperSha256,
    examples: [{ id: "cube", source: "fn main() {}" }],
  };
}

async function sha256(bytes) {
  return hex(new Uint8Array(await webcrypto.subtle.digest("SHA-256", bytes)));
}

function helperRequest(url) {
  const requestUrl = new URL(url);
  assert.equal(requestUrl.pathname.endsWith("/blr_demo.rs"), true);
  return requestUrl;
}

test("example manifest and helper are fetched once, verified, and reused from memory", async () => {
  const previousFetch = globalThis.fetch;
  const events = [];
  const helper = new TextEncoder().encode("pub fn helper() {}\n");
  const helperSha256 = hex(new Uint8Array(await webcrypto.subtle.digest("SHA-256", helper)));
  const manifest = {
    schema: "blr-rust-demo-examples-v1",
    compilerTarget: "wasm32-wasip1",
    helperModule: "blr_demo.rs",
    helperSha256,
    examples: [{
      id: "cube",
      source: "fn main() {}",
      pythonSource: "import bpy",
      languages: ["rust", "python"],
    }],
  };
  let fetches = 0;
  const helperRequests = [];
  clearExampleInputCacheForTest();
  globalThis.fetch = async (url, options = {}) => {
    fetches += 1;
    const requestUrl = new URL(url);
    if (requestUrl.pathname.endsWith("/examples.json")) {
      return new Response(JSON.stringify(manifest), { headers: { "content-type": "application/json" } });
    }
    if (requestUrl.pathname.endsWith("/blr_demo.rs")) {
      helperRequests.push({ url: requestUrl, cache: options.cache });
      return new Response(helper);
    }
    throw new Error(`unexpected request: ${url}`);
  };
  try {
    const loaded = await loadExampleInputs({ onProgress: (event) => events.push(event) });
    assert.equal(loaded.helperText, "pub fn helper() {}\n");
    assert.equal(loaded.examples[0].pythonSource, "import bpy");
    assert.deepEqual(loaded.examples[0].languages, ["rust", "python"]);
    assert.equal(helperRequests.length, 1);
    assert.equal(helperRequests[0].url.searchParams.get("v"), helperSha256);
    assert.equal(helperRequests[0].cache, "force-cache");
    assert.equal(events.some((event) => event.phase === "verify" && event.asset === "blr-helper" && event.state === "complete"), true);
    assert.equal(events.some((event) => event.phase === "fetch" && event.asset === "blr-helper" && event.state === "complete"), true);
    assert.equal(fetches, 2);

    const cachedEvents = [];
    assert.equal(await loadExampleInputs({ onProgress: (event) => cachedEvents.push(event) }), loaded);
    assert.equal(fetches, 2);
    assert.deepEqual(cachedEvents.map(({ asset, state, source }) => [asset, state, source]), [
      ["examples-manifest", "complete", "memory-cache"],
      ["blr-helper", "complete", "memory-cache"],
    ]);

    const controller = new AbortController();
    const abortedEvents = [];
    await assert.rejects(loadExampleInputs({
      signal: controller.signal,
      onProgress(event) {
        abortedEvents.push(event);
        controller.abort();
      },
    }), { name: "AbortError" });
    assert.deepEqual(abortedEvents.map((event) => event.asset), ["examples-manifest"]);
    assert.equal(fetches, 2);
  } finally {
    clearExampleInputCacheForTest();
    globalThis.fetch = previousFetch;
  }
});

test("helper pin mismatch is a verification error and never enters the memory cache", async () => {
  const previousFetch = globalThis.fetch;
  const events = [];
  const helper = new TextEncoder().encode("untrusted helper");
  const helperRequests = [];
  const manifest = {
    schema: "blr-rust-demo-examples-v1",
    compilerTarget: "wasm32-wasip1",
    helperModule: "blr_demo.rs",
    helperSha256: "0".repeat(64),
    examples: [{ id: "cube", source: "fn main() {}" }],
  };
  clearExampleInputCacheForTest();
  globalThis.fetch = async (url, options = {}) => {
    const requestUrl = new URL(url);
    if (requestUrl.pathname.endsWith("/examples.json")) return new Response(JSON.stringify(manifest));
    helperRequests.push({ url: requestUrl, cache: options.cache });
    return new Response(helper);
  };
  try {
    await assert.rejects(loadExampleInputs({ onProgress: (event) => events.push(event) }), /does not match/);
    assert.equal(helperRequests.length, 2);
    assert.deepEqual(helperRequests.map(({ cache }) => cache), ["force-cache", "reload"]);
    assert.equal(helperRequests[0].url.href, helperRequests[1].url.href);
    const verification = events.filter((event) => event.asset === "blr-helper" && event.phase === "verify");
    assert.deepEqual(verification.map((event) => event.state), ["start", "error"]);
    assert.equal(events.some((event) => event.asset === "blr-helper" && event.phase === "verify" && event.state === "error"), true);
    assert.equal(events.some((event) => event.asset === "blr-helper" && event.phase === "fetch" && event.state === "complete"), false);
  } finally {
    clearExampleInputCacheForTest();
    globalThis.fetch = previousFetch;
  }
});

test("digest URL avoids a stale unversioned cached helper", async () => {
  const previousFetch = globalThis.fetch;
  const helper = new TextEncoder().encode("current helper");
  const oldCachedHelper = new TextEncoder().encode("previous public helper");
  const helperSha256 = await sha256(helper);
  const manifest = examplesManifest(helperSha256);
  const bareHelperUrl = new URL("../../site/blr_demo.rs", import.meta.url);
  const cache = new Map([[bareHelperUrl.pathname, oldCachedHelper]]);
  const helperRequests = [];
  const requestOrder = [];
  clearExampleInputCacheForTest();
  globalThis.fetch = async (url, options = {}) => {
    const requestUrl = new URL(url);
    requestOrder.push({ path: requestUrl.pathname, cache: options.cache });
    if (requestUrl.pathname.endsWith("/examples.json")) return new Response(JSON.stringify(manifest));
    const helperUrl = helperRequest(requestUrl);
    helperRequests.push({ url: helperUrl, cache: options.cache });
    if (!helperUrl.search) {
      const cachedHelper = cache.get(helperUrl.pathname);
      assert.notEqual(cachedHelper, undefined, "the unversioned URL must resolve to the seeded stale cache entry");
      return new Response(cachedHelper);
    }
    assert.equal(helperUrl.searchParams.get("v"), helperSha256);
    return new Response(helper);
  };
  try {
    const loaded = await loadExampleInputs();
    assert.equal(loaded.helperSha256, helperSha256);
    assert.deepEqual(helperRequests.map(({ url, cache: cacheMode }) => [url.search, cacheMode]), [
      [`?v=${helperSha256}`, "force-cache"],
    ]);
    assert.deepEqual(requestOrder.map(({ path, cache: cacheMode }) => [path.endsWith("/examples.json") ? "manifest" : "helper", cacheMode]), [
      ["manifest", "no-store"], ["helper", "force-cache"],
    ]);
    assert.deepEqual(cache.get(bareHelperUrl.pathname), oldCachedHelper);
    assert.notEqual(await sha256(cache.get(bareHelperUrl.pathname)), helperSha256,
      "the baseline unversioned request receives bytes that fail the current manifest digest");
    assert.deepEqual(loaded.helper, helper);
  } finally {
    clearExampleInputCacheForTest();
    globalThis.fetch = previousFetch;
  }
});

test("one cache reload recovers a wrong versioned body and reports one verification result", async () => {
  const previousFetch = globalThis.fetch;
  const helper = new TextEncoder().encode("current helper");
  const staleHelper = new TextEncoder().encode("old body cached under current version URL");
  const helperSha256 = await sha256(helper);
  const manifest = examplesManifest(helperSha256);
  const helperRequests = [];
  const events = [];
  clearExampleInputCacheForTest();
  globalThis.fetch = async (url, options = {}) => {
    const requestUrl = new URL(url);
    if (requestUrl.pathname.endsWith("/examples.json")) return new Response(JSON.stringify(manifest));
    helperRequests.push({ url: helperRequest(requestUrl), cache: options.cache });
    return new Response(options.cache === "reload" ? helper : staleHelper);
  };
  try {
    const loaded = await loadExampleInputs({ onProgress: (event) => events.push(event) });
    assert.equal(loaded.helperSha256, helperSha256);
    assert.deepEqual(helperRequests.map(({ url, cache }) => [url.href, cache]), [
      [helperRequests[0].url.href, "force-cache"],
      [helperRequests[0].url.href, "reload"],
    ]);
    assert.equal(helperRequests[0].url.searchParams.get("v"), helperSha256);
    assert.deepEqual(events.filter((event) => event.asset === "blr-helper" && event.phase === "verify").map((event) => event.state), [
      "start", "complete",
    ]);
  } finally {
    clearExampleInputCacheForTest();
    globalThis.fetch = previousFetch;
  }
});

test("persistent versioned mismatch fails closed and a later manual retry reloads", async () => {
  const previousFetch = globalThis.fetch;
  const helper = new TextEncoder().encode("current helper");
  const staleHelper = new TextEncoder().encode("persistently stale helper");
  const helperSha256 = await sha256(helper);
  const manifest = examplesManifest(helperSha256);
  let serveCurrent = false;
  let manifestRequests = 0;
  const helperRequests = [];
  const events = [];
  clearExampleInputCacheForTest();
  globalThis.fetch = async (url, options = {}) => {
    const requestUrl = new URL(url);
    if (requestUrl.pathname.endsWith("/examples.json")) {
      manifestRequests += 1;
      return new Response(JSON.stringify(manifest));
    }
    helperRequests.push({ url: helperRequest(requestUrl), cache: options.cache });
    return new Response(serveCurrent ? helper : staleHelper);
  };
  try {
    await assert.rejects(loadExampleInputs({ onProgress: (event) => events.push(event) }), /does not match/);
    assert.deepEqual(helperRequests.map(({ cache }) => cache), ["force-cache", "reload"]);
    assert.deepEqual(events.filter((event) => event.asset === "blr-helper" && event.phase === "verify").map((event) => event.state), [
      "start", "error",
    ]);

    serveCurrent = true;
    const loaded = await loadExampleInputs();
    assert.equal(loaded.helperSha256, helperSha256);
    assert.equal(manifestRequests, 2);
    assert.deepEqual(helperRequests.map(({ cache }) => cache), ["force-cache", "reload", "force-cache"]);
  } finally {
    clearExampleInputCacheForTest();
    globalThis.fetch = previousFetch;
  }
});

test("helper network, HTTP, size, retry, and UTF-8 failures stay bounded", async (t) => {
  const previousFetch = globalThis.fetch;
  clearExampleInputCacheForTest();
  try {
    for (const scenario of ["network", "http", "size", "retry-network", "retry-size", "utf8"]) {
      await t.test(scenario, async () => {
        const validHelper = new TextEncoder().encode("current helper");
        const invalidUtf8 = new Uint8Array([0xff]);
        const oversized = new Uint8Array(128 * 1024 + 1);
        const expectedBytes = scenario === "size" ? oversized : scenario === "utf8" ? invalidUtf8 : validHelper;
        const manifest = examplesManifest(await sha256(expectedBytes));
        let helperRequests = 0;
        const events = [];
        clearExampleInputCacheForTest();
        globalThis.fetch = async (url, options = {}) => {
          const requestUrl = new URL(url);
          if (requestUrl.pathname.endsWith("/examples.json")) return new Response(JSON.stringify(manifest));
          helperRequest(requestUrl);
          helperRequests += 1;
          if (scenario === "network" || (scenario === "retry-network" && options.cache === "reload")) {
            throw new Error("synthetic helper network failure");
          }
          if (scenario === "http") return new Response("unavailable", { status: 503 });
          if (scenario === "retry-size" && options.cache === "reload") return new Response(oversized);
          if (scenario === "retry-network" || (scenario === "retry-size" && options.cache === "force-cache")) {
            return new Response(new TextEncoder().encode("stale versioned bytes"));
          }
          return new Response(expectedBytes);
        };
        const expectedError = scenario === "network" || scenario === "retry-network"
          ? /synthetic helper network failure/
          : scenario === "http" ? /HTTP 503/
            : scenario === "size" || scenario === "retry-size" ? /exceeds 131072 bytes/ : /encoded data/;
        await assert.rejects(loadExampleInputs({ onProgress: (event) => events.push(event) }), expectedError);
        assert.equal(helperRequests, scenario === "retry-network" || scenario === "retry-size" ? 2 : 1);
        const verification = events.filter((event) => event.asset === "blr-helper" && event.phase === "verify");
        assert.deepEqual(verification.map((event) => event.state), scenario === "retry-network" || scenario === "retry-size" ? ["start", "error"]
          : scenario === "utf8" ? ["start", "error"] : []);
      });
    }
  } finally {
    clearExampleInputCacheForTest();
    globalThis.fetch = previousFetch;
  }
});

test("abort during helper hashing skips reload and allows a later manual retry", async () => {
  const previousFetch = globalThis.fetch;
  const previousCrypto = Object.getOwnPropertyDescriptor(globalThis, "crypto");
  const helper = new TextEncoder().encode("current helper");
  const helperSha256 = await sha256(helper);
  const manifest = examplesManifest(helperSha256);
  const controller = new AbortController();
  let helperRequests = 0;
  let digestFinished;
  const digestFinishedPromise = new Promise((resolve) => { digestFinished = resolve; });
  const events = [];
  clearExampleInputCacheForTest();
  try {
    globalThis.fetch = async (url) => {
      const requestUrl = new URL(url);
      if (requestUrl.pathname.endsWith("/examples.json")) return new Response(JSON.stringify(manifest));
      helperRequest(requestUrl);
      helperRequests += 1;
      return new Response(helper);
    };
    Object.defineProperty(globalThis, "crypto", {
      configurable: true,
      value: { subtle: { digest(algorithm, bytes) {
        controller.abort();
        return webcrypto.subtle.digest(algorithm, bytes).finally(digestFinished);
      } } },
    });
    await assert.rejects(loadExampleInputs({ signal: controller.signal, onProgress: (event) => events.push(event) }), { name: "AbortError" });
    await digestFinishedPromise;
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(helperRequests, 1);
    assert.deepEqual(events.filter((event) => event.asset === "blr-helper" && event.phase === "verify").map((event) => event.state), [
      "start", "cancelled",
    ]);
    if (previousCrypto) Object.defineProperty(globalThis, "crypto", previousCrypto);
    else delete globalThis.crypto;
    globalThis.fetch = async (url) => {
      const requestUrl = new URL(url);
      return requestUrl.pathname.endsWith("/examples.json") ? new Response(JSON.stringify(manifest)) : new Response(helper);
    };
    const loaded = await loadExampleInputs();
    assert.equal(loaded.helperSha256, helperSha256);
  } finally {
    clearExampleInputCacheForTest();
    globalThis.fetch = previousFetch;
    if (previousCrypto) Object.defineProperty(globalThis, "crypto", previousCrypto);
    else delete globalThis.crypto;
  }
});

test("abort during the reload request emits one terminal cancellation and permits retry", async () => {
  const previousFetch = globalThis.fetch;
  const helper = new TextEncoder().encode("current helper");
  const staleHelper = new TextEncoder().encode("stale helper");
  const helperSha256 = await sha256(helper);
  const manifest = examplesManifest(helperSha256);
  const controller = new AbortController();
  let helperRequests = 0;
  const events = [];
  clearExampleInputCacheForTest();
  try {
    globalThis.fetch = async (url, options = {}) => {
      const requestUrl = new URL(url);
      if (requestUrl.pathname.endsWith("/examples.json")) return new Response(JSON.stringify(manifest));
      helperRequest(requestUrl);
      helperRequests += 1;
      return new Response(options.cache === "reload" ? helper : staleHelper);
    };
    await assert.rejects(loadExampleInputs({ signal: controller.signal, onProgress(event) {
      events.push(event);
      if (event.asset === "blr-helper" && event.phase === "fetch" && event.state === "start" && helperRequests === 2) {
        controller.abort();
      }
    } }), { name: "AbortError" });
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(helperRequests, 2);
    assert.deepEqual(events.filter((event) => event.asset === "blr-helper" && event.phase === "verify").map((event) => event.state), [
      "start", "cancelled",
    ]);
    globalThis.fetch = async (url) => {
      const requestUrl = new URL(url);
      return requestUrl.pathname.endsWith("/examples.json") ? new Response(JSON.stringify(manifest)) : new Response(helper);
    };
    const loaded = await loadExampleInputs();
    assert.equal(loaded.helperSha256, helperSha256);
  } finally {
    clearExampleInputCacheForTest();
    globalThis.fetch = previousFetch;
  }
});
