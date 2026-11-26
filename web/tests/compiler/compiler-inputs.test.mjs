import assert from "node:assert/strict";
import { webcrypto } from "node:crypto";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { clearExampleInputCacheForTest, loadExampleInputs } from "../../site/compiler-inputs.js";
import { compileRust } from "../../site/compiler.js";

const hex = (bytes) => Array.from(bytes, (byte) => byte.toString(16).padStart(2, "0")).join("");

const library = new TextEncoder().encode("verified blr rlib fixture");
const librarySha256 = "dd7ff488e1bb56c93f3a306da22271ce2cbf5e31849356756de6fc630fa163e8";
const authoringLibrary = {
  file: "libblr.rlib",
  bytes: library.byteLength,
  sha256: librarySha256,
  compilerVersion: "rustc 1.83.0-dev",
  target: "wasm32-wasip1",
  rustcAssetSha256: "10f06919521c61f177b432ae7fd08cc3d4547efc3b13c2f547560fb53cf05ca6",
  sysrootAssetSha256: "bf29ba33cbf6267c10a1c1838edfff76d19750287159adfa08ab308db922bfdb",
};

function examplesManifest(helperSha256) {
  return {
    schema: "blr-rust-demo-examples-v2",
    compilerTarget: "wasm32-wasip1",
    helperModule: "blr_demo.rs",
    helperSha256,
    authoringLibrary: { ...authoringLibrary },
    examples: [{ id: "cube", source: "pub fn scene() {}", rustEntryPoint: "scene" }],
  };
}

async function sha256(bytes) {
  return hex(new Uint8Array(await webcrypto.subtle.digest("SHA-256", bytes)));
}

test("Rust compiler rejects guessed entrypoints before loading compiler assets", async () => {
  await assert.rejects(compileRust("fn main() {}", { entryPoint: "guess" }), /entrypoint must be 'main' or 'scene'/);
});

function helperRequest(url) {
  const requestUrl = new URL(url);
  assert.equal(requestUrl.pathname.endsWith("/blr_demo.rs") || requestUrl.pathname.endsWith("/libblr.rlib"), true);
  return requestUrl;
}

test("example manifest and helper are fetched once, verified, and reused from memory", async () => {
  const previousFetch = globalThis.fetch;
  const events = [];
  const helper = new TextEncoder().encode("pub fn helper() {}\n");
  const helperSha256 = hex(new Uint8Array(await webcrypto.subtle.digest("SHA-256", helper)));
  const manifest = {
    schema: "blr-rust-demo-examples-v2",
    compilerTarget: "wasm32-wasip1",
    helperModule: "blr_demo.rs",
    helperSha256,
    authoringLibrary: { ...authoringLibrary },
    examples: [{
      id: "cube",
      source: "pub fn scene() {}",
      rustEntryPoint: "scene",
      pythonSource: "import bpy",
      languages: ["rust", "python"],
    }],
  };
  let fetches = 0;
  const helperRequests = [];
  const libraryRequests = [];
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
    if (requestUrl.pathname.endsWith("/libblr.rlib")) {
      libraryRequests.push({ url: requestUrl, cache: options.cache });
      return new Response(library);
    }
    throw new Error(`unexpected request: ${url}`);
  };
  try {
    const loaded = await loadExampleInputs({ onProgress: (event) => events.push(event) });
    assert.equal(loaded.helperText, "pub fn helper() {}\n");
    assert.deepEqual(loaded.library, library);
    assert.equal(loaded.librarySha256, librarySha256);
    assert.equal(loaded.examples[0].pythonSource, "import bpy");
    assert.deepEqual(loaded.examples[0].languages, ["rust", "python"]);
    assert.equal(helperRequests.length, 1);
    assert.equal(helperRequests[0].url.searchParams.get("v"), helperSha256);
    assert.equal(helperRequests[0].cache, "force-cache");
    assert.equal(libraryRequests.length, 1);
    assert.equal(libraryRequests[0].url.searchParams.get("v"), librarySha256);
    assert.equal(libraryRequests[0].cache, "force-cache");
    assert.equal(events.some((event) => event.phase === "verify" && event.asset === "blr-helper" && event.state === "complete"), true);
    assert.equal(events.some((event) => event.phase === "fetch" && event.asset === "blr-helper" && event.state === "complete"), true);
    assert.equal(fetches, 3);

    const cachedEvents = [];
    assert.equal(await loadExampleInputs({ onProgress: (event) => cachedEvents.push(event) }), loaded);
    assert.equal(fetches, 3);
    assert.deepEqual(cachedEvents.map(({ asset, state, source }) => [asset, state, source]), [
      ["examples-manifest", "complete", "memory-cache"],
      ["blr-helper", "complete", "memory-cache"],
      ["blr-library", "complete", "memory-cache"],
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
    assert.equal(fetches, 3);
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
    schema: "blr-rust-demo-examples-v2",
    compilerTarget: "wasm32-wasip1",
    helperModule: "blr_demo.rs",
    helperSha256: "0".repeat(64),
    authoringLibrary: { ...authoringLibrary },
    examples: [{ id: "cube", source: "pub fn scene() {}", rustEntryPoint: "scene" }],
  };
  clearExampleInputCacheForTest();
  globalThis.fetch = async (url, options = {}) => {
    const requestUrl = new URL(url);
    if (requestUrl.pathname.endsWith("/examples.json")) return new Response(JSON.stringify(manifest));
    helperRequests.push({ url: requestUrl, cache: options.cache });
    return requestUrl.pathname.endsWith("/libblr.rlib") ? new Response(library) : new Response(helper);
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

test("authoring library size and compiler identity are rejected before fetching assets", async (t) => {
  const previousFetch = globalThis.fetch;
  const helper = new TextEncoder().encode("valid helper");
  const validManifest = examplesManifest(await sha256(helper));
  clearExampleInputCacheForTest();
  try {
    for (const scenario of ["oversized", "compiler-identity", "sysroot-identity"]) {
      await t.test(scenario, async () => {
        const manifest = structuredClone(validManifest);
        if (scenario === "oversized") manifest.authoringLibrary.bytes = 16 * 1024 * 1024 + 1;
        if (scenario === "compiler-identity") manifest.authoringLibrary.rustcAssetSha256 = "0".repeat(64);
        if (scenario === "sysroot-identity") manifest.authoringLibrary.sysrootAssetSha256 = "0".repeat(64);
        const assetRequests = [];
        clearExampleInputCacheForTest();
        globalThis.fetch = async (url) => {
          const requestUrl = new URL(url);
          assetRequests.push(requestUrl.pathname);
          return requestUrl.pathname.endsWith("/examples.json")
            ? new Response(JSON.stringify(manifest)) : new Response(library);
        };
        await assert.rejects(loadExampleInputs(), /unsupported schema/);
        assert.deepEqual(assetRequests, [new URL("../../site/examples.json", import.meta.url).pathname]);
      });
    }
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
    if (requestUrl.pathname.endsWith("/libblr.rlib")) return new Response(library);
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
    assert.deepEqual(requestOrder.map(({ path, cache: cacheMode }) => [path.endsWith("/examples.json") ? "manifest" : path.endsWith("/libblr.rlib") ? "library" : "helper", cacheMode]), [
      ["manifest", "no-store"], ["helper", "force-cache"], ["library", "force-cache"],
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
    if (requestUrl.pathname.endsWith("/libblr.rlib")) return new Response(library);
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

test("persistent version mismatch rejects startup and a later manual retry reloads", async () => {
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
    if (requestUrl.pathname.endsWith("/libblr.rlib")) return new Response(library);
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

test("authoring library digest mismatch gets one versioned reload and never caches unverified bytes", async () => {
  const previousFetch = globalThis.fetch;
  const helper = new TextEncoder().encode("valid helper");
  const helperSha256 = await sha256(helper);
  const staleLibrary = library.slice();
  staleLibrary[0] ^= 0xff;
  const manifest = examplesManifest(helperSha256);
  let serveCurrent = false;
  const libraryRequests = [];
  const events = [];
  clearExampleInputCacheForTest();
  globalThis.fetch = async (url, options = {}) => {
    const requestUrl = new URL(url);
    if (requestUrl.pathname.endsWith("/examples.json")) return new Response(JSON.stringify(manifest));
    if (requestUrl.pathname.endsWith("/libblr.rlib")) {
      libraryRequests.push({ url: requestUrl, cache: options.cache });
      return new Response(serveCurrent ? library : staleLibrary);
    }
    return new Response(helper);
  };
  try {
    await assert.rejects(loadExampleInputs({ onProgress: (event) => events.push(event) }), /does not match/);
    assert.deepEqual(libraryRequests.map(({ cache }) => cache), ["force-cache", "reload"]);
    assert.equal(libraryRequests[0].url.href, libraryRequests[1].url.href);
    assert.deepEqual(events.filter((event) => event.asset === "blr-library" && event.phase === "verify").map(({ state }) => state), [
      "start", "error",
    ]);

    serveCurrent = true;
    const loaded = await loadExampleInputs();
    assert.deepEqual(loaded.library, library);
    assert.equal(libraryRequests.length, 3);
    assert.deepEqual(libraryRequests.slice(2).map(({ cache }) => cache), ["force-cache"]);
  } finally {
    clearExampleInputCacheForTest();
    globalThis.fetch = previousFetch;
  }
});

test("authoring library size mismatch fails without cache reload", async () => {
  const previousFetch = globalThis.fetch;
  const helper = new TextEncoder().encode("valid helper");
  const manifest = examplesManifest(await sha256(helper));
  let libraryRequests = 0;
  clearExampleInputCacheForTest();
  globalThis.fetch = async (url) => {
    const requestUrl = new URL(url);
    if (requestUrl.pathname.endsWith("/examples.json")) return new Response(JSON.stringify(manifest));
    if (requestUrl.pathname.endsWith("/libblr.rlib")) {
      libraryRequests += 1;
      return new Response(new Uint8Array(library.byteLength - 1));
    }
    return new Response(helper);
  };
  try {
    await assert.rejects(loadExampleInputs(), /size .* does not match the manifest size/);
    assert.equal(libraryRequests, 1);
  } finally {
    clearExampleInputCacheForTest();
    globalThis.fetch = previousFetch;
  }
});

test("abort during authoring library hashing skips reload and does not cache the input", async () => {
  const previousFetch = globalThis.fetch;
  const previousCrypto = Object.getOwnPropertyDescriptor(globalThis, "crypto");
  const helper = new TextEncoder().encode("valid helper");
  const manifest = examplesManifest(await sha256(helper));
  const controller = new AbortController();
  const events = [];
  let digestCount = 0;
  let libraryRequests = 0;
  let digestFinished;
  const digestFinishedPromise = new Promise((resolve) => { digestFinished = resolve; });
  clearExampleInputCacheForTest();
  try {
    globalThis.fetch = async (url) => {
      const requestUrl = new URL(url);
      if (requestUrl.pathname.endsWith("/examples.json")) return new Response(JSON.stringify(manifest));
      if (requestUrl.pathname.endsWith("/libblr.rlib")) {
        libraryRequests += 1;
        return new Response(library);
      }
      return new Response(helper);
    };
    Object.defineProperty(globalThis, "crypto", {
      configurable: true,
      value: { subtle: { digest(algorithm, bytes) {
        digestCount += 1;
        if (digestCount === 2) controller.abort();
        const operation = webcrypto.subtle.digest(algorithm, bytes);
        return digestCount === 2 ? operation.finally(digestFinished) : operation;
      } } },
    });
    await assert.rejects(loadExampleInputs({ signal: controller.signal, onProgress: (event) => events.push(event) }), { name: "AbortError" });
    await digestFinishedPromise;
    await new Promise((resolve) => setImmediate(resolve));
    assert.equal(libraryRequests, 1);
    assert.deepEqual(events.filter((event) => event.asset === "blr-library" && event.phase === "verify").map(({ state }) => state), [
      "start", "cancelled",
    ]);
    if (previousCrypto) Object.defineProperty(globalThis, "crypto", previousCrypto);
    else delete globalThis.crypto;
    globalThis.fetch = async (url) => {
      const requestUrl = new URL(url);
      if (requestUrl.pathname.endsWith("/examples.json")) return new Response(JSON.stringify(manifest));
      if (requestUrl.pathname.endsWith("/libblr.rlib")) return new Response(library);
      return new Response(helper);
    };
    const loaded = await loadExampleInputs();
    assert.deepEqual(loaded.library, library);
    assert.equal(libraryRequests, 1);
  } finally {
    clearExampleInputCacheForTest();
    globalThis.fetch = previousFetch;
    if (previousCrypto) Object.defineProperty(globalThis, "crypto", previousCrypto);
    else delete globalThis.crypto;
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
          if (requestUrl.pathname.endsWith("/libblr.rlib")) return new Response(library);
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
      if (requestUrl.pathname.endsWith("/libblr.rlib")) return new Response(library);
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
      return requestUrl.pathname.endsWith("/examples.json") ? new Response(JSON.stringify(manifest))
        : requestUrl.pathname.endsWith("/libblr.rlib") ? new Response(library) : new Response(helper);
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
      if (requestUrl.pathname.endsWith("/libblr.rlib")) return new Response(library);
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
      return requestUrl.pathname.endsWith("/examples.json") ? new Response(JSON.stringify(manifest))
        : requestUrl.pathname.endsWith("/libblr.rlib") ? new Response(library) : new Response(helper);
    };
    const loaded = await loadExampleInputs();
    assert.equal(loaded.helperSha256, helperSha256);
  } finally {
    clearExampleInputCacheForTest();
    globalThis.fetch = previousFetch;
  }
});

test("Rust compile results that reach the guest report the compiled module's byte length", async () => {
  const compilerUrl = new URL("../../site/compiler.js", import.meta.url);
  const inputsUrl = new URL("../../site/compiler-inputs.js", import.meta.url);
  const replaced = (await readFile(compilerUrl, "utf8"))
    .replace('import { runWasiTool } from "./compiler/direct-host/index.js";', "const runWasiTool = (options) => globalThis.__wasmSizeFakes.runWasiTool(options);")
    .replace('import { runGuest } from "./compiler/guest/runner.js";', "const runGuest = (bytes, options) => globalThis.__wasmSizeFakes.runGuest(bytes, options);")
    .replace('import { notifyProgress } from "./compiler/asset-loading.js";', "const notifyProgress = () => {};")
    .replace('import { loadExampleInputs, loadPinnedInputs, PINNED_TOOLCHAIN } from "./compiler-inputs.js";',
      `import { loadExampleInputs, PINNED_TOOLCHAIN } from ${JSON.stringify(inputsUrl.href)};\nconst loadPinnedInputs = () => globalThis.__wasmSizeFakes.loadPinnedInputs();`);
  assert.doesNotMatch(replaced, /^import .* from "\.\//m, "every relative import is replaced by a fake");
  const { compileRust: compileWithFakes, PINNED_TOOLCHAIN } = await import(`data:text/javascript;base64,${Buffer.from(replaced).toString("base64")}`);
  const pinnedInputs = {
    manifest: { authoringLibrary: {
      compilerVersion: PINNED_TOOLCHAIN.compilerVersion, target: PINNED_TOOLCHAIN.target,
      rustcAssetSha256: "rustc", sysrootAssetSha256: "sysroot",
    } },
    rustcAssetSha256: "rustc", sysrootAssetSha256: "sysroot",
    sysrootFiles: {}, helper: new Uint8Array(), library: new Uint8Array(), rustcBytes: new Uint8Array(),
  };
  const boundary = { wasmImports: [], memoryMaxBytes: 1024, preopens: 0, workerTerminated: true, termination: "completed" };
  let guest = async () => ({ exitCode: 0, stdout: "BLR_SCENE_COMMANDS {}", stderr: "", guestBoundary: boundary });
  let compiler = async () => ({ exitCode: 0, stdout: "", stderr: "", files: { "/target/main.wasm": new Uint8Array(1234) } });
  globalThis.__wasmSizeFakes = {
    loadPinnedInputs: async () => pinnedInputs,
    runWasiTool: (options) => compiler(options),
    runGuest: (bytes, options) => guest(bytes, options),
  };
  try {
    const completed = await compileWithFakes("fn main() {}");
    assert.equal(completed.stage, "run");
    assert.equal(completed.ok, true);
    assert.equal(completed.wasmByteLength, 1234);
    guest = async () => { throw new Error("guest rejected"); };
    const failedGuest = await compileWithFakes("fn main() {}");
    assert.equal(failedGuest.stage, "run");
    assert.equal(failedGuest.ok, false);
    assert.equal(failedGuest.wasmByteLength, 1234, "a failed guest still ran the compiled module");
    compiler = async () => ({ exitCode: 1, stdout: "", stderr: "error: nope", files: {} });
    const failedCompile = await compileWithFakes("fn main() {}");
    assert.equal(failedCompile.stage, "compile");
    assert.equal("wasmByteLength" in failedCompile, false, "no module, no size");
  } finally {
    delete globalThis.__wasmSizeFakes;
  }
});

test("Rust source size check measures UTF-8 only when the UTF-16 length cannot decide it", async () => {
  const MAX_SOURCE_BYTES = 256 * 1024;
  const NativeTextEncoder = globalThis.TextEncoder;
  const encoded = [];
  globalThis.TextEncoder = class extends NativeTextEncoder {
    encode(input) { encoded.push(String(input).length); return super.encode(input); }
  };
  const tooLarge = /^RangeError: Rust source exceeds 262144 bytes\.$/;
  const passedSizeCheck = /entrypoint must be 'main' or 'scene'/;
  try {
    // More UTF-16 code units than the byte limit: UTF-8 can only be longer, so nothing is encoded.
    await assert.rejects(compileRust("a".repeat(MAX_SOURCE_BYTES + 1), { entryPoint: "guess" }), (error) => tooLarge.test(String(error)));
    assert.deepEqual(encoded, [], "an over-long source is rejected without encoding it");
    // At most a third of the limit in code units always fits: at most three UTF-8 bytes each.
    await assert.rejects(compileRust("€".repeat(MAX_SOURCE_BYTES / 4), { entryPoint: "guess" }), passedSizeCheck);
    assert.deepEqual(encoded, [], "a short source is accepted without encoding it");
    // In between, the exact UTF-8 byte count decides.
    await assert.rejects(compileRust("é".repeat(MAX_SOURCE_BYTES / 2), { entryPoint: "guess" }), passedSizeCheck);
    await assert.rejects(compileRust(`${"é".repeat(MAX_SOURCE_BYTES / 2 - 1)}€`, { entryPoint: "guess" }), (error) => tooLarge.test(String(error)));
    await assert.rejects(compileRust("a".repeat(MAX_SOURCE_BYTES), { entryPoint: "guess" }), passedSizeCheck);
    // A lone surrogate encodes as U+FFFD, three bytes for one code unit.
    await assert.rejects(compileRust(`${"a".repeat(MAX_SOURCE_BYTES / 3)}\ud800`, { entryPoint: "guess" }), passedSizeCheck);
    assert.deepEqual(encoded, [MAX_SOURCE_BYTES / 2, MAX_SOURCE_BYTES / 2, MAX_SOURCE_BYTES, Math.floor(MAX_SOURCE_BYTES / 3) + 1]);
  } finally {
    globalThis.TextEncoder = NativeTextEncoder;
  }
});

test("Rust compile passes the guest module cap to the compiler host's output path", async () => {
  const compilerUrl = new URL("../../site/compiler.js", import.meta.url);
  const inputsUrl = new URL("../../site/compiler-inputs.js", import.meta.url);
  const replaced = (await readFile(compilerUrl, "utf8"))
    .replace('import { runWasiTool } from "./compiler/direct-host/index.js";', "const runWasiTool = (options) => globalThis.__moduleCapFakes.runWasiTool(options);")
    .replace('import { runGuest } from "./compiler/guest/runner.js";', "const runGuest = () => { throw new Error('guest must not run'); };")
    .replace('import { notifyProgress } from "./compiler/asset-loading.js";', "const notifyProgress = () => {};")
    .replace('import { loadExampleInputs, loadPinnedInputs, PINNED_TOOLCHAIN } from "./compiler-inputs.js";',
      `import { loadExampleInputs, PINNED_TOOLCHAIN } from ${JSON.stringify(inputsUrl.href)};\nconst loadPinnedInputs = () => globalThis.__moduleCapFakes.loadPinnedInputs();`);
  assert.doesNotMatch(replaced, /^import .* from "\.\//m, "every relative import is replaced by a fake");
  const { compileRust: compileWithFakes, PINNED_TOOLCHAIN } = await import(`data:text/javascript;base64,${Buffer.from(replaced).toString("base64")}`);
  const pinnedInputs = {
    manifest: { authoringLibrary: {
      compilerVersion: PINNED_TOOLCHAIN.compilerVersion, target: PINNED_TOOLCHAIN.target,
      rustcAssetSha256: "rustc", sysrootAssetSha256: "sysroot",
    } },
    rustcAssetSha256: "rustc", sysrootAssetSha256: "sysroot",
    sysrootFiles: {}, helper: new Uint8Array(), library: new Uint8Array(), rustcBytes: new Uint8Array(),
  };
  const calls = [];
  globalThis.__moduleCapFakes = {
    loadPinnedInputs: async () => pinnedInputs,
    runWasiTool: async (options) => {
      calls.push(options);
      return { exitCode: 1, stdout: "", stderr: "error: linking failed: File too large", files: {} };
    },
  };
  try {
    const result = await compileWithFakes("fn main() {}");
    assert.equal(result.stage, "compile");
    assert.equal(calls.length, 1);
    const [options] = calls;
    const output = options.args[options.args.indexOf("-o") + 1];
    assert.equal(output, "/target/main.wasm");
    assert.deepEqual(options.fileLimits, { [output]: 16 * 1024 * 1024 }, "the host bounds the guest module while it is written");
  } finally {
    delete globalThis.__moduleCapFakes;
  }
});
