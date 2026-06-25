import fs from "node:fs";
import crypto from "node:crypto";
import path from "node:path";

import { ResultSet } from "../domain/ResultSet.js";
import { formatErrorJson, formatResult } from "../formatters/index.js";
import { findRepoRoot, repoWorkspaceDir } from "../workspace/paths.js";
import { git } from "../git/plumbing.js";
import { readHeadDirect, worktreeName } from "../git/head.js";
import { normalizePath, readPending } from "../workspace/pending.js";
import { readConflicts } from "../workspace/conflicts.js";
import { readStreams, currentStream } from "../workspace/streams.js";
import { listShelves } from "../workspace/shelves-list.js";
import { DEFAULT_CL, DEFAULT_STREAM } from "../domain/types.js";
import type { CarryConflict } from "../domain/types.js";
import type { PendingState, SdGlobalOpts } from "../domain/types.js";

/**
 * sd status — soda's canonical local snapshot. It is deliberately not routed
 * through buildContext: status is the cheap read primitive for prompts, VS Code,
 * vdiff, and agents, so observing it must never mutate pending state, run a
 * network-risk operation, or materialize full diffs.
 *
 * The JSON `data` array is self-describing: each record carries a `kind`
 * discriminator (`branch` for the summary, `file` for an opened file) so an
 * agent can consume the mixed array without positional assumptions.
 */
export function registerStatus(globals: SdGlobalOpts) {
  return async () => {
    try {
      const rs = buildStatus(globals);
      process.stdout.write(formatResult(rs));
    } catch (err) {
      if (err instanceof Error && "sdMessage" in err) {
        process.stdout.write(formatErrorJson("status", err as Parameters<typeof formatErrorJson>[1]));
        process.exitCode = 1;
        return;
      }
      const msg = err instanceof Error ? err.message : String(err);
      process.stderr.write(`soda: internal error: ${msg}\n`);
      process.exitCode = 2;
    }
  };
}

interface StatusGitState {
  upstream: string;
  ahead: number;
  behind: number;
  changedPaths: Set<string> | null;
  discovered: StatusFile[];
  token: string;
}

interface StatusFile {
  cl: string;
  action: string;
  path: string;
  workspacePath: string;
  type: string;
  auto: boolean;
}

function buildStatus(globals: SdGlobalOpts): ResultSet {
  const repoRoot = findRepoRoot(globals.workingDir ?? process.cwd());
  const workspaceDir = repoWorkspaceDir(repoRoot);
  const wtName = worktreeName(repoRoot);
  const head = readHeadDirect(repoRoot);
  const branch = head.ref ? head.ref.replace(/^refs\/heads\//, "") : "(detached)";
  const streamsState = readStreams(workspaceDir);
  const stream = currentStream(streamsState, wtName);
  const onStream = stream !== DEFAULT_STREAM;
  const binding = onStream ? streamsState.streams[stream] : undefined;
  const pending = readPending(workspaceDir, wtName);
  const gitState = readStatusGitState(repoRoot, pending);
  const files = currentStatusFiles(repoRoot, pending, gitState.changedPaths, gitState.discovered);
  const carried = readConflicts(workspaceDir, wtName).conflicts;
  const conflicts = carried.length;
  const defaultOpened = files.filter((file) => file.cl === DEFAULT_CL).length;
  const namedChangelists = new Set(files.filter((file) => file.cl !== DEFAULT_CL).map((file) => file.cl));
  const changelists = namedChangelists.size + (defaultOpened > 0 ? 1 : 0);
  const actions = countActions(files);
  const shelves = listShelves(workspaceDir).length;
  const clean = files.length === 0 && conflicts === 0;
  const upstream = binding?.remoteBranch ? `${binding.remote ?? "origin"}/${binding.remoteBranch}` : gitState.upstream;
  const sodaStateToken = hashJson({
    pending: files.map((file) => [file.cl, file.action, file.path, file.type, file.auto]),
    conflicts: carried.map((conflict) => [conflict.path, conflict.cls]),
    shelves,
    stream,
    remoteBranch: binding?.remoteBranch ?? "",
  });
  const snapshotToken = hashJson({
    head: head.sha ?? "",
    gitState: gitState.token,
    sodaState: sodaStateToken,
  });

  const rs = new ResultSet("status");
  const summaryLines: string[] = [];
  summaryLines.push(onStream ? `On stream ${stream}` : `On branch ${branch}`);
  summaryLines.push(`HEAD ${head.sha ? head.sha.slice(0, 12) : "<unborn>"}`);
  if (files.length > 0) {
    summaryLines.push(`${files.length} file(s) opened.`);
  }
  if (conflicts > 0) {
    summaryLines.push(`${conflicts} carried conflict(s) — see 'sd conflicts'.`);
  }
  if (clean) {
    summaryLines.push("Working tree clean.");
  }
  rs.addRecord(
    [
      { tag: "kind", value: "branch" },
      { tag: "schemaVersion", value: 2 },
      { tag: "repoRoot", value: repoRoot },
      { tag: "worktree", value: wtName },
      { tag: "branch", value: branch },
      { tag: "stream", value: stream },
      { tag: "remoteBranch", value: binding?.remoteBranch ?? "" },
      { tag: "head", value: head.sha ?? "" },
      { tag: "upstream", value: upstream },
      { tag: "ahead", value: gitState.ahead },
      { tag: "behind", value: gitState.behind },
      { tag: "clean", value: clean },
      { tag: "changelists", value: changelists },
      { tag: "defaultOpened", value: defaultOpened },
      { tag: "opened", value: files.length },
      { tag: "added", value: actions.added },
      { tag: "changed", value: actions.changed },
      { tag: "deleted", value: actions.deleted },
      { tag: "conflicts", value: conflicts },
      { tag: "shelves", value: shelves },
      { tag: "snapshotToken", value: snapshotToken },
      { tag: "gitStateToken", value: gitState.token },
      { tag: "sodaStateToken", value: sodaStateToken },
    ],
    summaryLines.join("\n"),
  );

  for (const file of files) {
    rs.addRecord(
      [
        { tag: "kind", value: "file" },
        { tag: "cl", value: file.cl },
        { tag: "action", value: file.action },
        { tag: "path", value: file.path },
        { tag: "type", value: file.type },
        { tag: "auto", value: file.auto },
      ],
      `  ${file.action}\t${file.path}\t(${file.cl})`,
    );
  }

  addStatusConflictRecords(rs, carried, files);
  return rs;
}

function currentStatusFiles(
  repoRoot: string,
  pending: PendingState,
  changedPaths: Set<string> | null,
  discovered: StatusFile[],
): StatusFile[] {
  const files: StatusFile[] = [];
  for (const [cl, ch] of Object.entries(pending.changelists)) {
    for (const file of ch.files) {
      const key = normalizePath(file.workspacePath);
      if (changedPaths && cl === DEFAULT_CL && file.auto && !changedPaths.has(key)) {
        continue;
      }
      files.push({
        cl,
        action: file.action,
        path: path.relative(repoRoot, file.workspacePath).split(path.sep).join("/"),
        workspacePath: file.workspacePath,
        type: file.type,
        auto: file.auto === true,
      });
    }
  }
  return [...files, ...discovered].sort((left, right) =>
    left.cl.localeCompare(right.cl) || left.path.localeCompare(right.path),
  );
}

function readStatusGitState(repoRoot: string, pending: PendingState): StatusGitState {
  const alreadyOpened = new Set(
    Object.values(pending.changelists)
      .flatMap((ch) => ch.files)
      .map((file) => normalizePath(file.workspacePath)),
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
    return { upstream: "", ahead: 0, behind: 0, changedPaths: null, discovered: [], token: "git-status-unavailable" };
  }

  let upstream = "";
  let ahead = 0;
  let behind = 0;
  const changedPaths = new Set<string>();
  const discovered = new Map<string, StatusFile>();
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
    const workspacePath = path.resolve(repoRoot, rel);
    const key = normalizePath(workspacePath);
    changedPaths.add(key);
    if (alreadyOpened.has(key)) {
      continue;
    }
    const next: StatusFile = {
      cl: DEFAULT_CL,
      action: classifyStatusAction(parsed.xy),
      path: rel,
      workspacePath,
      type: "unknown",
      auto: true,
    };
    const prev = discovered.get(key);
    discovered.set(key, prev ? mergeStatusActions(repoRoot, rel, prev, next) : next);
  }
  return {
    upstream,
    ahead,
    behind,
    changedPaths,
    discovered: [...discovered.values()],
    token: hashJson({ stdout: r.stdout }),
  };
}

function mergeStatusActions(repoRoot: string, rel: string, prev: StatusFile, next: StatusFile): StatusFile {
  if (prev.action === next.action) {
    return prev;
  }
  return {
    ...prev,
    action: fs.existsSync(path.join(repoRoot, rel)) ? "edit" : "delete",
  };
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
    return { xy: parts[1] ?? "", path: parts.slice(8).join(" ") };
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

function addStatusConflictRecords(rs: ResultSet, conflicts: CarryConflict[], files: StatusFile[]): void {
  for (const conflict of conflicts) {
    const owners = liveConflictOwners(files, conflict.path);
    const cls = owners.length > 0 ? owners : conflict.cls;
    rs.addRecord(
      [
        { tag: "kind", value: "conflict" },
        { tag: "path", value: conflict.path },
        ...cls.map((cl) => ({ tag: "cl", value: cl })),
      ],
      `  conflict\t${conflict.path}\t(${cls.join(", ")})`,
    );
  }
}

function liveConflictOwners(files: StatusFile[], conflictPath: string): string[] {
  return files
    .filter((file) => file.path === conflictPath)
    .map((file) => file.cl);
}

function hashJson(value: unknown): string {
  return crypto.createHash("sha256").update(JSON.stringify(value)).digest("hex");
}
