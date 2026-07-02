import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { StructuredResult } from "../domain/StructuredResult.js";
import type { SdGlobalOpts } from "../domain/types.js";
import { SodaError } from "../errors.js";
import { pal } from "../git/pal.js";
import { mainGitDir } from "../git/head.js";
import { runCommand } from "../runtime.js";
import { readGlobalSidequests } from "../workspace/globalSidequests.js";
import { listShelves } from "../workspace/shelves-list.js";
import { carryJournalExists } from "../workspace/carryJournal.js";
import { worktreesRoot } from "../workspace/paths.js";
import type { SdContext } from "../context.js";

export function registerOrphan(globals: SdGlobalOpts) {
  return async (op: string | undefined) => {
    return runCommand("orphan", globals, async (ctx) => {
      if ((op ?? "scan") !== "scan") {
        throw new SodaError({ sdMessage: `soda: unknown orphan operation "${op ?? ""}".`, hint: "Use: sd orphan scan." });
      }
      return new StructuredResult("orphan", scanOrphans(ctx));
    });
  };
}

export function scanOrphans(ctx: SdContext): { sidequests: unknown[]; shelves: unknown[]; carryJournals: unknown[]; count: number } {
  const mainRepoRoot = path.dirname(mainGitDir(ctx.repoRoot));
  const sidequests = Object.values(readGlobalSidequests(ctx.homeDir).sidequests)
    .filter((entry) => samePath(entry.repoRoot, mainRepoRoot))
    .map((entry) => {
      const streamTip = pal.history.revParse(`refs/sd/streams/${entry.stream}`, entry.repoRoot);
      return {
        kind: "sidequest",
        name: entry.name,
        state: entry.state,
        path: entry.path,
        stream: entry.stream,
        streamTip,
        worktreeExists: fs.existsSync(entry.path),
        issue: streamTip === null ? "missing-stream-ref" : fs.existsSync(entry.path) ? null : "missing-worktree",
      };
    });
  const shelves = listShelves(ctx.workspaceDir).map((name) => ({ kind: "shelf", name }));
  const carryJournals = listWorktreeNames(ctx.workspaceDir)
    .filter((wtName) => carryJournalExists(ctx.workspaceDir, wtName))
    .map((wtName) => ({ kind: "carry-journal", worktree: wtName }));
  return { sidequests, shelves, carryJournals, count: sidequests.length + shelves.length + carryJournals.length };
}

function listWorktreeNames(workspaceDir: string): string[] {
  const root = worktreesRoot(workspaceDir);
  if (!fs.existsSync(root)) {
    return [];
  }
  return fs.readdirSync(root, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => entry.name);
}

function samePath(a: string, b: string): boolean {
  return path.resolve(a).toLowerCase() === path.resolve(b).toLowerCase();
}
