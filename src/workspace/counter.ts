import fs from "node:fs";
import path from "node:path";
import { withLock } from "./locks.js";
import { counterPath, ensureDir } from "./paths.js";

/**
 * Salted CL counter. CL id = "<clonePrefix>.<seq>". Counter file holds the
 * next available seq for this repo. Lazily initialized to 1 on first use.
 * "default" is the special un-numbered CL and does not consume from this seq.
 */

export async function nextCl(workspaceDir: string, clonePrefix: string): Promise<string> {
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
