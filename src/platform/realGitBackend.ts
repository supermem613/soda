// The production git backend: git and HEAD reads run for real. It is installed
// explicitly at CLI startup so the git boundary (see proc.ts requireGitBackend)
// never has to guess. A null backend is an initialization bug that fails loud
// instead of silently spawning git. MemoryPal binds its own backend for tests.
import type { GitBackend, GitStreamResult, ProcResult, ProcRunOpts } from "./proc.js";
import { realGitRun, realGitRunAsync, realGitRunStreamAsync, realUserGitRun, setGitBackend } from "./proc.js";
import { readHeadShaRef } from "../git/head.js";

export class RealGitBackend implements GitBackend {
  run(args: string[], opts: ProcRunOpts): ProcResult {
    return realGitRun(args, opts);
  }

  runAsync(args: string[], opts: ProcRunOpts): Promise<ProcResult> {
    return realGitRunAsync(args, opts);
  }

  runStreamAsync(
    args: string[],
    opts: ProcRunOpts,
    onChunk: (chunk: Buffer) => void,
  ): Promise<GitStreamResult> {
    return realGitRunStreamAsync(args, opts, onChunk);
  }

  runUserGit(args: string[], opts: ProcRunOpts): ProcResult {
    return realUserGitRun(args, opts);
  }

  readHead(repoRoot: string): { sha: string | null; ref: string | null } {
    return readHeadShaRef(repoRoot);
  }
}

/** Install the real git backend as this process's active backend. */
export function installRealGitBackend(): RealGitBackend {
  const backend = new RealGitBackend();
  setGitBackend(backend);
  return backend;
}
