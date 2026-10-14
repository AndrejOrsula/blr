import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import { test } from "node:test";

const modulePath = fileURLToPath(new URL("../site/scene-viewer.js", import.meta.url));
const source = await readFile(modulePath, "utf8");
const { createSceneGlb } = await import(`data:text/javascript;base64,${Buffer.from(source).toString("base64")}`);

const scene = {
  schema: "blr-scene-v1",
  objects: [
    {
      name: "Blender XY square",
      positions: [[0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0]],
      triangles: [[0, 1, 2], [0, 2, 3]],
      color: [0.2, 0.4, 0.8, 1],
    },
    {
      name: "Raised triangle",
      positions: [[0, 0, 2], [1, 0, 2], [0, 1, 2]],
      triangles: [[0, 1, 2]],
      color: [1, 0.5, 0.1, 0.75],
    },
  ],
};

function parseGlb(blob) {
  return blob.arrayBuffer().then((buffer) => {
    const view = new DataView(buffer);
    assert.equal(view.getUint32(0, true), 0x46546c67, "GLB magic");
    assert.equal(view.getUint32(4, true), 2, "GLB version");
    assert.equal(view.getUint32(8, true), buffer.byteLength, "GLB declared length");
    const jsonLength = view.getUint32(12, true);
    assert.equal(view.getUint32(16, true), 0x4e4f534a, "JSON chunk type");
    const json = JSON.parse(new TextDecoder().decode(new Uint8Array(buffer, 20, jsonLength)).trim());
    const binOffset = 20 + jsonLength;
    if (binOffset === buffer.byteLength) return { buffer, json, binary: new Uint8Array() };
    const binLength = view.getUint32(binOffset, true);
    assert.equal(view.getUint32(binOffset + 4, true), 0x004e4942, "BIN chunk type");
    assert.equal(binOffset + 8 + binLength, buffer.byteLength, "BIN chunk end");
    return { buffer, json, binary: new Uint8Array(buffer, binOffset + 8, binLength) };
  });
}

function accessorValues(glb, accessorIndex) {
  const accessor = glb.json.accessors[accessorIndex];
  const view = glb.json.bufferViews[accessor.bufferView];
  const count = accessor.count * (accessor.type === "VEC3" ? 3 : 1);
  const bytes = new Uint8Array(glb.binary.buffer, glb.binary.byteOffset + view.byteOffset, view.byteLength);
  const typed = accessor.componentType === 5126
    ? new Float32Array(bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength))
    : new Uint32Array(bytes.buffer.slice(bytes.byteOffset, bytes.byteOffset + bytes.byteLength));
  return Array.from(typed.slice(0, count));
}

test("GLB retains Blender mesh identity, Z-up placement, triangle indices, normals, and linear material values", async () => {
  const { blob, summary } = createSceneGlb(scene);
  assert.equal(blob.type, "model/gltf-binary");
  assert.deepEqual(summary, { objects: 2, vertices: 7, triangles: 3, names: ["Blender XY square", "Raised triangle"] });
  const glb = await parseGlb(blob);
  assert.equal(glb.json.nodes.length, 2);
  assert.deepEqual(glb.json.nodes.map(({ name }) => name), ["Blender XY square", "Raised triangle"]);
  assert.deepEqual(accessorValues(glb, 0), [0, 0, 0, 1, 0, 0, 1, 0, -1, 0, 0, -1]);
  assert.deepEqual(accessorValues(glb, 2), [0, 1, 2, 0, 2, 3]);
  assert.deepEqual(accessorValues(glb, 1), [0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0]);
  assert.deepEqual(accessorValues(glb, 3), [0, 2, 0, 1, 2, 0, 0, 2, -1]);
  assert.deepEqual(glb.json.materials[0].pbrMetallicRoughness.baseColorFactor, [0.2, 0.4, 0.8, 1]);
  assert.equal(glb.json.materials[1].alphaMode, "BLEND");
});

test("empty Blender output produces a valid JSON-only GLB and a zero-count summary", async () => {
  const { blob, summary } = createSceneGlb({ schema: "blr-scene-v1", objects: [] });
  assert.deepEqual(summary, { objects: 0, vertices: 0, triangles: 0, names: [] });
  const glb = await parseGlb(blob);
  assert.equal("scenes" in glb.json, false);
  assert.equal("nodes" in glb.json, false);
  assert.equal("buffers" in glb.json, false);
  assert.equal(glb.binary.byteLength, 0);
});

test("scene validation rejects malformed, unbounded, and non-finite data", () => {
  const invalidScenes = [
    { ...scene, schema: "wrong" },
    { ...scene, objects: [{ ...scene.objects[0], positions: [[0, 0, NaN]] }] },
    { ...scene, objects: [{ ...scene.objects[0], positions: [[0, 0, 0], [1000001, 0, 0], [0, 1, 0]] }] },
    { ...scene, objects: [{ ...scene.objects[0], triangles: [[0, 1, 9]] }] },
    { ...scene, objects: [{ ...scene.objects[0], color: [1, 0, 0, 1.1] }] },
    { ...scene, objects: [{ ...scene.objects[0], triangles: [[0, 0, 1]] }] },
    { ...scene, objects: [{ ...scene.objects[0], positions: [], triangles: [] }] },
  ];
  for (const invalidScene of invalidScenes) assert.throws(() => createSceneGlb(invalidScene), TypeError);
});

test("accepts the finalized object, vertex, and triangle ceilings", () => {
  const triangle = { name: "one", positions: [[0, 0, 0], [1, 0, 0], [0, 1, 0]], triangles: [[0, 1, 2]], color: [1, 1, 1, 1] };
  const sixtyFour = { schema: "blr-scene-v1", objects: Array.from({ length: 64 }, (_, index) => ({ ...triangle, name: `object-${index}` })) };
  assert.equal(createSceneGlb(sixtyFour).summary.objects, 64);
  assert.throws(() => createSceneGlb({ ...sixtyFour, objects: [...sixtyFour.objects, { ...triangle, name: "object-64" }] }), /objects must contain 0 to 64/);

  const ringCount = 99_999;
  const positions = [[0, 0, 0], ...Array.from({ length: ringCount }, (_, index) => {
    const angle = 2 * Math.PI * index / ringCount;
    return [Math.cos(angle), Math.sin(angle), 0];
  })];
  const fan = Array.from({ length: ringCount - 1 }, (_, index) => [0, index + 1, index + 2]);
  fan.push([0, ringCount, 1]);
  const vertexCeiling = createSceneGlb({ schema: "blr-scene-v1", objects: [{ ...triangle, positions, triangles: fan }] });
  assert.equal(vertexCeiling.summary.vertices, 100_000);
  assert.equal(vertexCeiling.summary.triangles, 99_999);

  const triangleCeiling = createSceneGlb({ schema: "blr-scene-v1", objects: [{ ...triangle, triangles: Array.from({ length: 200_000 }, () => [0, 1, 2]) }] });
  assert.equal(triangleCeiling.summary.triangles, 200_000);
});

test("degenerate geometry fails instead of emitting invalid zero normals", () => {
  const degenerate = {
    schema: "blr-scene-v1",
    objects: [{ name: "line", positions: [[0, 0, 0], [1, 0, 0], [2, 0, 0]], triangles: [[0, 1, 2]], color: [1, 1, 1, 1] }],
  };
  assert.throws(() => createSceneGlb(degenerate), /degenerate triangle/);
});

test("finite sub-nanometer triangles are not rejected by an arbitrary world-unit area floor", () => {
  const tiny = {
    schema: "blr-scene-v1",
    objects: [{ name: "tiny", positions: [[0, 0, 0], [1e-12, 0, 0], [0, 1e-12, 0]], triangles: [[0, 1, 2]], color: [1, 1, 1, 1] }],
  };
  const { blob, summary } = createSceneGlb(tiny);
  assert.equal(summary.vertices, 3);
  assert.equal(summary.triangles, 1);
  assert.ok(blob.size > 0);
});

test("mirrored world-space snapshots preserve the bridge-corrected triangle winding", async () => {
  const mirrored = {
    schema: "blr-scene-v1",
    objects: [{ name: "mirrored", positions: [[0, 0, 0], [-1, 0, 0], [0, 1, 0]], triangles: [[0, 2, 1]], color: [1, 1, 1, 1] }],
  };
  const glb = await parseGlb(createSceneGlb(mirrored).blob);
  assert.deepEqual(accessorValues(glb, 0), [0, 0, 0, -1, 0, 0, 0, 0, -1]);
  assert.deepEqual(accessorValues(glb, 2), [0, 2, 1]);
  assert.deepEqual(accessorValues(glb, 1), [0, 1, 0, 0, 1, 0, 0, 1, 0]);
});
