import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/platform/installRoot.ts
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
function findSodaRoot(startDir) {
  let dir = startDir;
  for (; ; ) {
    const pkgPath = join(dir, "package.json");
    if (fs.existsSync(pkgPath)) {
      try {
        const parsed = (
          /* SAFETY: asserted as { name?: string }. */
          JSON.parse(fs.readFileSync(pkgPath, "utf8"))
        );
        if (parsed.name === "soda") {
          return dir;
        }
      } catch {
      }
    }
    const parent = dirname(dir);
    if (parent === dir) {
      throw new Error(`Unable to locate the soda install root from ${startDir}`);
    }
    dir = parent;
  }
}
function moduleDir(moduleUrl) {
  return dirname(fileURLToPath(moduleUrl));
}
function readSodaVersion(startDir) {
  const root = findSodaRoot(startDir);
  const pkg = (
    /* SAFETY: asserted as { version: string }. */
    JSON.parse(fs.readFileSync(join(root, "package.json"), "utf8"))
  );
  return pkg.version;
}

export {
  findSodaRoot,
  moduleDir,
  readSodaVersion
};
