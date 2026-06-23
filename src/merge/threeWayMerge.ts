import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import { gitBuf } from "../git/plumbing.js";

/**
 * 3-way merge of `ours` and `theirs` over `base`, via `git merge-file`. This is
 * the shared blob spine the whole merge engine is built on: every conflict
 * shape ultimately reduces to a three-side blob merge here.
 *
 * The result bytes carry standard `<<<<<<<` / `=======` / `>>>>>>>` markers when
 * the merge is not clean, so the caller can either persist them as the
 * materialized conflict view or, when clean, write the merged content directly.
 */
export function threeWayMergeBlob(
  repoRoot: string,
  ours: Buffer,
  base: Buffer,
  theirs: Buffer,
): { clean: boolean; bytes: Buffer } {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), "sd-carry-"));
  try {
    const ourPath = path.join(dir, "ours");
    const basePath = path.join(dir, "base");
    const theirPath = path.join(dir, "theirs");
    fs.writeFileSync(ourPath, ours);
    fs.writeFileSync(basePath, base);
    fs.writeFileSync(theirPath, theirs);
    // git merge-file exit code: 0 clean, >0 number of conflicts, <0 error.
    const r = gitBuf(["merge-file", "-p", ourPath, basePath, theirPath], { cwd: repoRoot });
    return { clean: r.status === 0, bytes: r.stdout };
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
}
