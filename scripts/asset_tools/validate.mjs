import { readFile } from "node:fs/promises";
import { basename } from "node:path";
import { validateGLB, valid } from "./validation.mjs";

const paths = process.argv.slice(2);
if (paths.length === 0) {
  console.error("Usage: node scripts/asset_tools/validate.mjs FILE.glb [...]");
  process.exitCode = 2;
} else {
  for (const path of paths) {
    try {
      const bytes = await readFile(path);
      const report = await validateGLB(bytes, basename(path));
      console.log(JSON.stringify({ path, ...report }));
      if (!valid(report)) {
        process.exitCode = 1;
      }
    } catch (error) {
      console.error(`${path}: ${error instanceof Error ? error.message : String(error)}`);
      process.exitCode = 1;
    }
  }
}
