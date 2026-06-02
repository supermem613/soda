import fs from "node:fs";
import path from "node:path";
import { withLock } from "./locks.js";
import { revmapPath, repoDir, ensureDir } from "./paths.js";
import type { RevmapState } from "../domain/types.js";

const EMPTY: RevmapState = {
  version: 1,
  clToSha: {},
  shaToCl: {},
};

function readJson<T>(p: string, fallback: T): T {
  try {
    if (!fs.existsSync(p)) {
      return fallback;
    }
    return JSON.parse(fs.readFileSync(p, "utf8")) as T;
  } catch {
    return fallback;
  }
}

function writeJsonAtomic(p: string, value: unknown): void {
  ensureDir(path.dirname(p));
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

export function readRevmap(repoId: string): RevmapState {
  return readJson<RevmapState>(revmapPath(repoId), structuredClone(EMPTY));
}

export async function recordSubmit(repoId: string, cl: string, sha: string): Promise<void> {
  return withLock(repoDir(repoId), async () => {
    const r = readRevmap(repoId);
    r.clToSha[cl] = sha;
    r.shaToCl[sha] = cl;
    writeJsonAtomic(revmapPath(repoId), r);
  });
}

export async function mintLazy(repoId: string, clonePrefix: string, sha: string): Promise<string> {
  return withLock(repoDir(repoId), async () => {
    const r = readRevmap(repoId);
    const existing = r.shaToCl[sha];
    if (existing) {
      return existing;
    }
    // Pick next seq from existing CLs in revmap (we don't touch cl-counter
    // for lazy mints — those are display-time only and shouldn't consume
    // user-facing CL numbers reserved for explicit submits).
    let max = 0;
    for (const cl of Object.keys(r.clToSha)) {
      const m = cl.match(/^[^.]+\.(\d+)$/);
      if (m) {
        const n = parseInt(m[1], 10);
        if (n > max) {
          max = n;
        }
      }
    }
    const cl = `${clonePrefix}.${max + 1}`;
    r.clToSha[cl] = sha;
    r.shaToCl[sha] = cl;
    writeJsonAtomic(revmapPath(repoId), r);
    return cl;
  });
}

export function clForSha(repoId: string, sha: string): string | null {
  const r = readRevmap(repoId);
  return r.shaToCl[sha] ?? null;
}

export function shaForCl(repoId: string, cl: string): string | null {
  const r = readRevmap(repoId);
  return r.clToSha[cl] ?? null;
}
