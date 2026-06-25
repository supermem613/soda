import { SodaError } from "../errors.js";
import { findRepoRoot, repoWorkspaceDir, submitAtomicDir } from "../workspace/paths.js";
import { readHeadDirect, worktreeName } from "../git/head.js";
import fs from "node:fs";
import { git } from "../git/plumbing.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { readPending, normalizePath } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { listShelves } from "../workspace/shelves-list.js";
import { withLock } from "../workspace/locks.js";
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
      const view = await runPrompt();
      process.stdout.write(JSON.stringify({ ok: true, command: "prompt", data: [view] }) + "\n");
    } catch (err) {
      if (err instanceof SodaError) {
        process.stdout.write(JSON.stringify({ ok: false, command: "prompt", error: err.sdMessage, hint: err.hint }) + "\n");
        process.exitCode = err.exitCode;
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      process.stderr.write(`soda: internal error: ${msg}\n`);
      process.exitCode = 2;
    }
  };
}

async function runPrompt(): Promise<PromptView> {
  const repoRoot = findRepoRoot(process.cwd());
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  return withLock(submitAtomicDir(workspaceDir, wtName), async () =>
    buildPromptView(repoRoot, workspaceDir, wtName),
  );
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
  const gitStatus = readPromptGitStatus(repoRoot, pending);
  const pendingFiles = currentPromptPendingFiles(pending, gitStatus.changedPaths);
  const discovered = gitStatus.discovered;
  const defaultOpened = currentPromptDefaultOpened(pending, gitStatus.changedPaths) + discovered.length;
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
  changedPaths: Set<string> | null;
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
    return { upstream: "", ahead: 0, behind: 0, changedPaths: null, discovered: [] };
  }

  let upstream = "";
  let ahead = 0;
  let behind = 0;
  const changedPaths = new Set<string>();
  const discovered = new Map<string, Pick<OpenedFile, "action"> & { path: string }>();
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
    const absKey = normalizePath(`${repoRoot}/${rel}`);
    changedPaths.add(absKey);
    if (alreadyOpened.has(absKey)) {
      continue;
    }
    const next = { action: classifyStatusAction(parsed.xy), path: rel };
    const prev = discovered.get(absKey);
    discovered.set(absKey, prev ? mergePromptActions(repoRoot, rel, prev, next) : next);
  }
  return { upstream, ahead, behind, changedPaths, discovered: [...discovered.values()] };
}

function mergePromptActions(
  repoRoot: string,
  rel: string,
  prev: Pick<OpenedFile, "action"> & { path: string },
  next: Pick<OpenedFile, "action"> & { path: string },
): Pick<OpenedFile, "action"> & { path: string } {
  if (prev.action === next.action) {
    return prev;
  }
  return {
    action: fs.existsSync(`${repoRoot}/${rel}`) ? "edit" : "delete",
    path: rel,
  };
}

function currentPromptPendingFiles(pending: PendingState, changedPaths: Set<string> | null): OpenedFile[] {
  const files: OpenedFile[] = [];
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    for (const file of ch.files) {
      if (changedPaths && cl === "default" && file.auto && !changedPaths.has(normalizePath(file.workspacePath))) {
        continue;
      }
      files.push(file);
    }
  }
  return files;
}

function currentPromptDefaultOpened(pending: PendingState, changedPaths: Set<string> | null): number {
  let count = 0;
  for (const file of pending.changelists.default?.files ?? []) {
    if (changedPaths && file.auto && !changedPaths.has(normalizePath(file.workspacePath))) {
      continue;
    }
    count += 1;
  }
  return count;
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
