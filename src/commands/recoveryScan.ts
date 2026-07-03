import { fs } from "../platform/hostFs.js";
import path from "node:path";
import { pal } from "../git/pal.js";
import { mainGitDir } from "../git/head.js";
import { readGlobalSidequests } from "../workspace/globalSidequests.js";
import { listShelves } from "../workspace/shelves-list.js";
import { carryJournalExists } from "../workspace/carryJournal.js";
import { worktreesRoot } from "../workspace/paths.js";
import { repoIdentity, sameRepoIdentity, type RepoIdentity } from "../workspace/repoIdentity.js";
import type { SdContext } from "../context.js";

export interface RecoverySidequest {
  kind: "sidequest";
  name: string;
  state: string;
  path: string;
  stream: string;
  streamTip: string | null;
  worktreeExists: boolean;
  issue: "missing-stream-ref" | "missing-worktree" | null;
  mergedCommit?: string;
}

export interface RecoveryArtifacts {
  sidequests: RecoverySidequest[];
  shelves: Array<{ kind: "shelf"; name: string }>;
  carryJournals: Array<{ kind: "carry-journal"; worktree: string }>;
  count: number;
}

export function scanRecoveryArtifacts(ctx: SdContext): RecoveryArtifacts {
  const hereIdentity = repoIdentity(path.dirname(mainGitDir(ctx.repoRoot)));
  const sidequests = Object.values(readGlobalSidequests(ctx.homeDir).sidequests)
    .filter((entry) =>
      sameRepoIdentity(
        entry.repoIdentity !== undefined ? (entry.repoIdentity as RepoIdentity) : repoIdentity(entry.repoRoot),
        hereIdentity,
      ),
    )
    .map((entry): RecoverySidequest => {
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
        mergedCommit: entry.mergedCommit,
      };
    });
  const shelves = listShelves(ctx.workspaceDir).map((name) => ({ kind: "shelf" as const, name }));
  const carryJournals = listWorktreeNames(ctx.workspaceDir)
    .filter((wtName) => carryJournalExists(ctx.workspaceDir, wtName))
    .map((wtName) => ({ kind: "carry-journal" as const, worktree: wtName }));
  return { sidequests, shelves, carryJournals, count: sidequests.length + shelves.length + carryJournals.length };
}

function listWorktreeNames(workspaceDir: string): string[] {
  const root = worktreesRoot(workspaceDir);
  if (!fs.existsSync(root)) {
    return [];
  }
  return fs.readdirSync(root, { withFileTypes: true }).filter((entry) => entry.isDirectory()).map((entry) => entry.name);
}
