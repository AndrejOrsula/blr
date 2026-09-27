import { createHash } from "node:crypto";
import validator from "gltf-validator";

export const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");

export async function validateGLB(bytes, name) {
  const result = await validator.validateBytes(new Uint8Array(bytes), {
    uri: name,
    format: "glb",
    writeTimestamp: false,
    maxIssues: 100,
    severityOverrides: { UNSUPPORTED_EXTENSION: 0 },
    externalResourceFunction: async () => {
      throw new Error("External resources are not allowed in recipe GLBs");
    },
  });
  return { sha256: sha256(bytes), validatorVersion: validator.version(), result };
}

export function valid(report) {
  const issues = report.result.issues;
  return issues.numErrors === 0 && issues.numWarnings === 0 && !issues.truncated;
}
