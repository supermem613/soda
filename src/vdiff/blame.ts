import type { GitResult } from "../git/plumbing.js";
import { pal } from "../git/pal.js";
import { parsePorcelainBlame, type BlameRecord } from "../git/blame.js";
import type { VdiffRecord } from "../review/records.js";
import { isRuntimeString } from "../domain/runtime-type.js";

export type { BlameRecord } from "../git/blame.js";
export { parsePorcelainBlame } from "../git/blame.js";

export interface BlamePorcelainCall {
  cwd: string;
  content: string;
  repoRelPath: string;
  env?: NodeJS.ProcessEnv;
}

export type BlameRunner = (call: BlamePorcelainCall) => GitResult;

export interface BlameRenderedContentOpts {
  cwd: string;
  repoRelPath: string;
  runner?: BlameRunner;
  env?: NodeJS.ProcessEnv;
}

function defaultRunner(call: BlamePorcelainCall): GitResult {
  return pal.blame.porcelain(call);
}

export function selectBlameContent(record: VdiffRecord, side: string): string | undefined {
  const normalizedSide = side.trim().toLowerCase();
  if (normalizedSide === "target") {
    return isRuntimeString(record.newContent) ? record.newContent : undefined;
  }
  if (normalizedSide === "old" || normalizedSide === "base") {
    return isRuntimeString(record.oldContent) ? record.oldContent : undefined;
  }
  if (normalizedSide === "new" || normalizedSide === "current" || normalizedSide === "worktree") {
    return isRuntimeString(record.newContent) ? record.newContent : undefined;
  }
  return undefined;
}

export function blameRenderedContent(content: string, opts: BlameRenderedContentOpts): BlameRecord[] {
  const runner = opts.runner ?? defaultRunner;
  const result = runner({
    cwd: opts.cwd,
    content,
    repoRelPath: opts.repoRelPath,
    env: opts.env,
  });
  if (result.status !== 0) {
    const detail = result.stderr || result.stdout || "unknown git blame error";
    throw new Error(`git blame failed: ${detail}`);
  }
  return parsePorcelainBlame(result.stdout);
}
