import { fs } from "../platform/hostFs.js";
import { metaPath, ensureDir } from "./paths.js";
import type { RepoMeta } from "../domain/types.js";

function readJsonSafe<T>(p: string, fallback: T): T {
  try {
    if (!fs.existsSync(p)) {
      return fallback;
    }
    return /* SAFETY: asserted as T. */ JSON.parse(fs.readFileSync(p, "utf8")) as T;
  } catch {
    return fallback;
  }
}

function writeJsonAtomic<TUnparsed>(p: string, value: TUnparsed): void {
  const tmp = `${p}.tmp.${process.pid}.${Date.now()}`;
  fs.writeFileSync(tmp, JSON.stringify(value, null, 2) + "\n", "utf8");
  fs.renameSync(tmp, p);
}

export function readMeta(workspaceDir: string): RepoMeta | null {
  return readJsonSafe<RepoMeta | null>(metaPath(workspaceDir), null);
}

export function writeMeta(workspaceDir: string, meta: RepoMeta): void {
  ensureDir(workspaceDir);
  writeJsonAtomic(metaPath(workspaceDir), meta);
}
