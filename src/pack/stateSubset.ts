import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { SodaError } from "../errors.js";
import { readHeadDirect, mainGitDir } from "../git/head.js";
import { readArchive, writeArchive } from "./zip.js";

const MANIFEST = "manifest.json";
const SIDEQUESTS = "sidequests.json";
const WORKSPACE_PREFIX = "workspace/";
const WORKTREE_PREFIX = "worktree/";

export interface StateSubsetContext {
  repoRoot: string;
  workspaceDir: string;
  wtName: string;
}

export function assertSafeArchivePath(rel: string): void {
  if (rel === "" || rel.includes("\0") || path.isAbsolute(rel) || path.win32.parse(rel).root !== "" ||
    rel.split(/[\\/]/).includes("..")) {
    throw new SodaError({ sdMessage: `soda: unsafe state archive path ${JSON.stringify(rel)}.` });
  }
}

export async function writeVerifiedStateSubset(
  ctx: StateSubsetContext,
  out: string,
  entries: ReadonlyMap<string, Buffer>,
  reason: string,
): Promise<void> {
  const snapshot = new Map<string, Buffer>();
  for (const [name, data] of entries) {
    assertSafeArchivePath(name);
    if (name === MANIFEST || name === SIDEQUESTS) {
      throw new SodaError({ sdMessage: `soda: reserved state archive entry ${name}.` });
    }
    snapshot.set(name, Buffer.from(data));
  }
  const head = readHeadDirect(ctx.repoRoot);
  snapshot.set(MANIFEST, Buffer.from(JSON.stringify({
    kind: "soda-state-export",
    version: 1,
    exportedAt: new Date().toISOString(),
    repoRoot: path.dirname(mainGitDir(ctx.repoRoot)),
    worktree: ctx.wtName,
    head: head.sha,
    ref: head.ref,
    workspaceFiles: [...snapshot.keys()].filter((name) => name.startsWith(WORKSPACE_PREFIX)).length,
    worktreeFiles: [...snapshot.keys()].filter((name) => name.startsWith(WORKTREE_PREFIX)).length,
    sidequests: 0,
    reason,
  }, null, 2) + "\n", "utf8"));
  fs.mkdirSync(path.dirname(out), { recursive: true });
  await writeArchive(out, [...snapshot].map(([name, data]) => ({ name, data })));
  const actual = await readArchive(out);
  if (actual.size !== snapshot.size || [...snapshot].some(([name, data]) => !actual.get(name)?.equals(data))) {
    throw new SodaError({
      code: "STATE_ARCHIVE_INVALID",
      sdMessage: `soda: state archive verification failed for ${out}.`,
      hint: "Keep the original pending state. Run sd doctor and inspect the archive before retrying.",
      detail: { code: "STATE_ARCHIVE_INVALID", archive: out },
    });
  }
}
