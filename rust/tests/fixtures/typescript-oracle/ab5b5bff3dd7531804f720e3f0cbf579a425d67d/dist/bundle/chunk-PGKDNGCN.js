import{createRequire as __sdCreateRequire}from"module";const require=__sdCreateRequire(import.meta.url);
import {
  withLock
} from "./chunk-EV4QPXXP.js";
import {
  counterPath,
  ensureDir
} from "./chunk-5OFI3CXK.js";
import {
  fs
} from "./chunk-3HOS3ZNI.js";

// src/workspace/counter.ts
import path from "node:path";
async function nextCl(workspaceDir, clonePrefix) {
  return withLock(workspaceDir, async () => {
    const p = counterPath(workspaceDir);
    ensureDir(path.dirname(p));
    let seq = 1;
    if (fs.existsSync(p)) {
      const raw = fs.readFileSync(p, "utf8").trim();
      const n = parseInt(raw, 10);
      if (Number.isFinite(n) && n >= 1) {
        seq = n;
      }
    }
    fs.writeFileSync(p, String(seq + 1) + "\n", "utf8");
    return `${clonePrefix}.${seq}`;
  });
}

export {
  nextCl
};
