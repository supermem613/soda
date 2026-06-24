import { ResultSet } from "../domain/ResultSet.js";
import { formatErrorJson, formatResult } from "../formatters/index.js";
import { SodaError } from "../errors.js";
import { findRepoRoot, repoWorkspaceDir } from "../workspace/paths.js";
import { readHeadDirect, worktreeName } from "../git/head.js";
import { git } from "../git/plumbing.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { readPending } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { listShelves } from "../workspace/shelves.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { OpenedFile, PendingState } from "../domain/types.js";

interface PromptView {
  kind: "prompt";
  branch: string;
  stream: string;
  head: string;
  upstream: string;
  ahead: number;
  behind: number;
  clean: boolean;
  changelists: number;
  defaultOpened: number;
  opened: number;
  added: number;
  changed: number;
  deleted: number;
  conflicts: number;
  shelves: number;
}

export function registerPrompt() {
  return async () => {
    try {
      const view = runPrompt();
      const rs = new ResultSet("prompt");
      rs.addRecord([
        { tag: "kind", value: view.kind },
        { tag: "branch", value: view.branch },
        { tag: "stream", value: view.stream },
        { tag: "head", value: view.head },
        { tag: "upstream", value: view.upstream },
        { tag: "ahead", value: view.ahead },
        { tag: "behind", value: view.behind },
        { tag: "clean", value: view.clean },
        { tag: "changelists", value: view.changelists },
        { tag: "defaultOpened", value: view.defaultOpened },
        { tag: "opened", value: view.opened },
        { tag: "added", value: view.added },
        { tag: "changed", value: view.changed },
        { tag: "deleted", value: view.deleted },
        { tag: "conflicts", value: view.conflicts },
        { tag: "shelves", value: view.shelves },
      ]);
      process.stdout.write(formatResult(rs));
    } catch (err) {
      if (err instanceof SodaError) {
        process.stdout.write(formatErrorJson("prompt", err));
        process.exitCode = err.exitCode;
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      process.stderr.write(`soda: internal error: ${msg}\n`);
      process.exitCode = 2;
    }
  };
}

function runPrompt(): PromptView {
  const repoRoot = findRepoRoot(process.cwd());
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  return buildPromptView(repoRoot, workspaceDir, wtName);
}

function buildPromptView(
  repoRoot: string,
  workspaceDir: string,
  wtName: string,
): PromptView {
  const head = readHeadDirect(repoRoot);
  const branch = head.ref ? head.ref.replace(/^refs\/heads\//, "") : "(detached)";
  const stream = currentStream(readStreams(workspaceDir), wtName);
  const pending = readPending(workspaceDir, wtName);
  const conflicts = readConflicts(workspaceDir, wtName).conflicts.length;
  const pendingFiles = Object.values(pending.changelists).flatMap((ch) => ch.files);
  const gitStatus = readPromptGitStatus(repoRoot, pending);
  const discovered = gitStatus.discovered;
  const defaultOpened = (pending.changelists.default?.files.length ?? 0) + discovered.length;
  const namedChangelists = Object.entries(pending.changelists).filter(([cl, ch]) => cl !== "default" && ch.files.length > 0).length;
  const changelists = namedChangelists + (defaultOpened > 0 ? 1 : 0);
  const opened = pendingFiles.length + discovered.length;
  const actions = countActions([...pendingFiles, ...discovered]);
  const shelves = listShelves(workspaceDir).length;
  const clean = opened === 0 && conflicts === 0;

  return {
    kind: "prompt",
    branch,
    stream: stream === DEFAULT_STREAM ? "default" : stream,
    head: head.sha ?? "",
    upstream: gitStatus.upstream,
    ahead: gitStatus.ahead,
    behind: gitStatus.behind,
    clean,
    changelists,
    defaultOpened,
    opened,
    added: actions.added,
    changed: actions.changed,
    deleted: actions.deleted,
    conflicts,
    shelves,
  };
}

function countActions(files: Array<{ action: string }>): { added: number; changed: number; deleted: number } {
  let added = 0;
  let changed = 0;
  let deleted = 0;
  for (const file of files) {
    if (file.action === "add") {
      added += 1;
    } else if (file.action === "delete") {
      deleted += 1;
    } else {
      changed += 1;
    }
  }
  return { added, changed, deleted };
}

interface PromptGitStatus {
  upstream: string;
  ahead: number;
  behind: number;
  discovered: Array<Pick<OpenedFile, "action"> & { path: string }>;
}

function readPromptGitStatus(repoRoot: string, pending: PendingState): PromptGitStatus {
  const alreadyOpened = new Set(
    Object.values(pending.changelists)
      .flatMap((ch) => ch.files)
      .map((file) => file.workspacePath.split("\\").join("/").toLowerCase()),
  );
  const r = git(
    [
      "status",
      "--porcelain=v2",
      "--branch",
      "-z",
      "--no-renames",
      "--untracked-files=all",
      "--ignore-submodules=all",
    ],
    { cwd: repoRoot },
  );
  if (r.status !== 0) {
    return { upstream: "", ahead: 0, behind: 0, discovered: [] };
  }

  let upstream = "";
  let ahead = 0;
  let behind = 0;
  const discovered: Array<Pick<OpenedFile, "action"> & { path: string }> = [];
  for (const entry of r.stdout.split("\0")) {
    if (!entry) {
      continue;
    }
    if (entry.startsWith("# ")) {
      const [key, ...rest] = entry.slice(2).split(" ");
      const value = rest.join(" ");
      if (key === "branch.upstream") {
        upstream = value;
      } else if (key === "branch.ab") {
        const [aheadStr, behindStr] = value.split(/\s+/);
        ahead = parseSignedCount(aheadStr);
        behind = parseSignedCount(behindStr);
      }
      continue;
    }

    const parsed = parseStatusV2Entry(entry);
    if (!parsed) {
      continue;
    }
    const rel = parsed.path.split("\\").join("/");
    if (rel === ".sd" || rel.startsWith(".sd/")) {
      continue;
    }
    const absKey = `${repoRoot.split("\\").join("/")}/${rel}`.toLowerCase();
    if (alreadyOpened.has(absKey)) {
      continue;
    }
    discovered.push({ action: classifyStatusAction(parsed.xy), path: rel });
  }
  return { upstream, ahead, behind, discovered };
}

function parseStatusV2Entry(entry: string): { xy: string; path: string } | null {
  if (entry.startsWith("? ")) {
    return { xy: "??", path: entry.slice(2) };
  }
  if (entry.startsWith("1 ")) {
    const parts = entry.split(" ");
    if (parts.length < 9) {
      return null;
    }
    return { xy: parts[1], path: parts.slice(8).join(" ") };
  }
  return null;
}

function parseSignedCount(value: string | undefined): number {
  if (!value) {
    return 0;
  }
  return parseInt(value.replace(/^[+-]/, ""), 10) || 0;
}

function classifyStatusAction(xy: string): "add" | "edit" | "delete" {
  const x = xy[0];
  const y = xy[1];
  if (x === "?" && y === "?") {
    return "add";
  }
  if (x === "D" || y === "D") {
    return "delete";
  }
  if (x === "A") {
    return "add";
  }
  return "edit";
}
