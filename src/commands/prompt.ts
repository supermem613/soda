import fs from "node:fs";

import { ResultSet } from "../domain/ResultSet.js";
import { formatErrorJson, formatResult } from "../formatters/index.js";
import { SodaError } from "../errors.js";
import { ensureSdExcluded, findRepoRoot, promptCachePath, repoWorkspaceDir } from "../workspace/paths.js";
import { readHeadDirect, worktreeName } from "../git/head.js";
import { git } from "../git/plumbing.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { readPending, writeJsonAtomic } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { listShelves } from "../workspace/shelves.js";
import { DEFAULT_STREAM } from "../domain/types.js";
import type { OpenedFile, PendingState } from "../domain/types.js";

interface PromptView {
  schemaVersion: 1;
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
  cache: "hit" | "miss" | "refresh" | "bypass";
}

interface PromptCache {
  version: 1;
  capturedAt: string;
  repoRoot: string;
  wtName: string;
  view: Omit<PromptView, "cache">;
}

interface PromptOptions {
  refresh?: boolean;
  cache?: boolean;
}

export function registerPrompt() {
  return async (cmdOpts: PromptOptions) => {
    try {
      const view = runPrompt(cmdOpts);
      const rs = new ResultSet("prompt");
      rs.addRecord([
        { tag: "schemaVersion", value: view.schemaVersion },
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
        { tag: "cache", value: view.cache },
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

function runPrompt(opts: PromptOptions): PromptView {
  const repoRoot = findRepoRoot(process.cwd());
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  const cachePath = promptCachePath(workspaceDir, wtName);

  const noCache = opts.cache === false;

  if (!opts.refresh && !noCache) {
    const cached = readPromptCache(cachePath, repoRoot, wtName);
    if (cached) {
      return { ...cached.view, cache: "hit" };
    }
  }

  const view = buildPromptView(repoRoot, workspaceDir, wtName, noCache ? "bypass" : opts.refresh ? "refresh" : "miss");
  if (!noCache) {
    ensureSdExcluded(repoRoot);
    writeJsonAtomic(cachePath, {
      version: 1,
      capturedAt: new Date().toISOString(),
      repoRoot,
      wtName,
      view: withoutCacheField(view),
    } satisfies PromptCache);
  }
  return view;
}

function buildPromptView(
  repoRoot: string,
  workspaceDir: string,
  wtName: string,
  cache: PromptView["cache"],
): PromptView {
  const head = readHeadDirect(repoRoot);
  const branch = head.ref ? head.ref.replace(/^refs\/heads\//, "") : "(detached)";
  const stream = currentStream(readStreams(workspaceDir), wtName);
  const upstream = detectUpstream(repoRoot);
  const { ahead, behind } = upstream ? aheadBehind(repoRoot, upstream) : { ahead: 0, behind: 0 };
  const pending = readPending(workspaceDir, wtName);
  const conflicts = readConflicts(workspaceDir, wtName).conflicts.length;
  const pendingFiles = Object.values(pending.changelists).flatMap((ch) => ch.files);
  const discovered = readOnlyDiscover(repoRoot, pending);
  const defaultOpened = (pending.changelists.default?.files.length ?? 0) + discovered.length;
  const namedChangelists = Object.entries(pending.changelists).filter(([cl, ch]) => cl !== "default" && ch.files.length > 0).length;
  const changelists = namedChangelists + (defaultOpened > 0 ? 1 : 0);
  const opened = pendingFiles.length + discovered.length;
  const actions = countActions([...pendingFiles, ...discovered]);
  const shelves = listShelves(workspaceDir).length;
  const clean = opened === 0 && conflicts === 0;

  return {
    schemaVersion: 1,
    kind: "prompt",
    branch,
    stream: stream === DEFAULT_STREAM ? "default" : stream,
    head: head.sha ?? "",
    upstream: upstream ?? "",
    ahead,
    behind,
    clean,
    changelists,
    defaultOpened,
    opened,
    added: actions.added,
    changed: actions.changed,
    deleted: actions.deleted,
    conflicts,
    shelves,
    cache,
  };
}

function readPromptCache(path: string, repoRoot: string, wtName: string): PromptCache | null {
  if (!fs.existsSync(path)) {
    return null;
  }
  try {
    const cache = JSON.parse(fs.readFileSync(path, "utf8")) as PromptCache;
    if (cache.version !== 1 || cache.repoRoot !== repoRoot || cache.wtName !== wtName) {
      return null;
    }
    return cache;
  } catch (err) {
    process.stderr.write(`warning: prompt cache ${path} unreadable (${(err as Error).message}); refreshing.\n`);
    return null;
  }
}

function withoutCacheField(view: PromptView): Omit<PromptView, "cache"> {
  return {
    schemaVersion: view.schemaVersion,
    kind: view.kind,
    branch: view.branch,
    stream: view.stream,
    head: view.head,
    upstream: view.upstream,
    ahead: view.ahead,
    behind: view.behind,
    clean: view.clean,
    changelists: view.changelists,
    defaultOpened: view.defaultOpened,
    opened: view.opened,
    added: view.added,
    changed: view.changed,
    deleted: view.deleted,
    conflicts: view.conflicts,
    shelves: view.shelves,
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

function readOnlyDiscover(repoRoot: string, pending: PendingState): Array<Pick<OpenedFile, "action"> & { path: string }> {
  const alreadyOpened = new Set(
    Object.values(pending.changelists)
      .flatMap((ch) => ch.files)
      .map((file) => file.workspacePath.split("\\").join("/").toLowerCase()),
  );
  const r = git(
    [
      "status",
      "--porcelain=v1",
      "-z",
      "--no-renames",
      "--untracked-files=all",
      "--ignore-submodules=all",
    ],
    { cwd: repoRoot },
  );
  if (r.status !== 0) {
    return [];
  }

  const out: Array<Pick<OpenedFile, "action"> & { path: string }> = [];
  for (const entry of r.stdout.split("\0")) {
    if (!entry) {
      continue;
    }
    const rel = entry.slice(3).split("\\").join("/");
    if (rel === ".sd" || rel.startsWith(".sd/")) {
      continue;
    }
    const absKey = `${repoRoot.split("\\").join("/")}/${rel}`.toLowerCase();
    if (alreadyOpened.has(absKey)) {
      continue;
    }
    out.push({ action: classifyStatusAction(entry), path: rel });
  }
  return out;
}

function classifyStatusAction(entry: string): "add" | "edit" | "delete" {
  const x = entry[0];
  const y = entry[1];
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

function detectUpstream(repoRoot: string): string | null {
  const r = git(["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{upstream}"], { cwd: repoRoot });
  if (r.status !== 0) {
    return null;
  }
  const v = r.stdout.trim();
  return v || null;
}

function aheadBehind(repoRoot: string, upstream: string): { ahead: number; behind: number } {
  const r = git(["rev-list", "--left-right", "--count", `${upstream}...HEAD`], { cwd: repoRoot });
  if (r.status !== 0) {
    return { ahead: 0, behind: 0 };
  }
  const [behindStr, aheadStr] = r.stdout.trim().split(/\s+/);
  return { ahead: parseInt(aheadStr, 10) || 0, behind: parseInt(behindStr, 10) || 0 };
}
