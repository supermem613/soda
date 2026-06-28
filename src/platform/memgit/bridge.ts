// Shadow-sync bridge between the in-memory git store and a real on-disk .git.
//
// Remote operations (push/fetch/pull/ls-remote/clone) speak git's wire protocol
// against real repositories the tests create outside soda. Reimplementing that
// protocol in memory would be a large, low-fidelity effort. Instead the bridge
// flushes the in-memory objects, refs, and HEAD into the worktree's real .git as
// loose objects (the in-memory object bytes are already git's exact
// `<type> <len>\0<body>` envelope), lets real git perform the transfer, then
// re-imports any objects and refs the transfer produced. Real git owns the
// protocol, so fidelity is exact; the in-memory store stays the source of truth
// for every non-remote operation.

import { spawnSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";
import zlib from "node:zlib";
import { MemGitRepo } from "./repo.js";
import type { GitObjectType } from "./objects.js";

const MAX_BUFFER = 256 * 1024 * 1024;

/** Write the in-memory objects, refs, and HEAD into the real .git at repoRoot. */
export function flushToDisk(repo: MemGitRepo, repoRoot: string): void {
  const gitDir = path.join(repoRoot, ".git");
  const objectsDir = path.join(gitDir, "objects");
  for (const { oid, type, body } of repo.objectEntries()) {
    const dir = path.join(objectsDir, oid.slice(0, 2));
    const file = path.join(dir, oid.slice(2));
    if (fs.existsSync(file)) {
      continue;
    }
    const stored = Buffer.concat([Buffer.from(`${type} ${body.length}\0`, "utf8"), body]);
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(file, zlib.deflateSync(stored));
  }
  for (const { name, oid } of repo.listRefs("")) {
    const file = path.join(gitDir, name);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, `${oid}\n`);
  }
  const head = repo.headRaw();
  fs.writeFileSync(path.join(gitDir, "HEAD"), head.endsWith("\n") ? head : `${head}\n`);
}

/** Import every object and ref from the real .git at repoRoot back into memory. */
export function importFromDisk(repo: MemGitRepo, repoRoot: string): void {
  const dump = spawnSync("git", ["cat-file", "--batch-all-objects", "--batch"], {
    cwd: repoRoot,
    maxBuffer: MAX_BUFFER,
  });
  if (dump.status === 0 && dump.stdout) {
    importBatch(dump.stdout, repo);
  }
  const refs = spawnSync("git", ["for-each-ref", "--format=%(objectname) %(refname)"], { cwd: repoRoot });
  if (refs.status === 0) {
    for (const line of refs.stdout.toString("utf8").split("\n")) {
      const m = line.match(/^([0-9a-f]{40}) (.+)$/);
      if (m) {
        repo.setRef(m[2], m[1]);
      }
    }
  }
  // FETCH_HEAD is not a for-each-ref ref, but soda reads it after a bare fetch.
  const fetchHead = path.join(repoRoot, ".git", "FETCH_HEAD");
  if (fs.existsSync(fetchHead)) {
    const first = fs.readFileSync(fetchHead, "utf8").split("\n")[0] ?? "";
    const m = first.match(/^([0-9a-f]{40})/);
    if (m) {
      repo.setRef("FETCH_HEAD", m[1]);
    }
  }
}

/**
 * Parse `git cat-file --batch-all-objects --batch` output and store any objects
 * not already in memory. Each record is `<oid> <type> <size>\n<body>\n`.
 */
function importBatch(buf: Buffer, repo: MemGitRepo): void {
  let i = 0;
  while (i < buf.length) {
    const nl = buf.indexOf(0x0a, i);
    if (nl === -1) {
      break;
    }
    const header = buf.toString("utf8", i, nl);
    const m = header.match(/^([0-9a-f]{40}) (blob|tree|commit|tag) (\d+)$/);
    if (!m) {
      break;
    }
    const type = m[2] as GitObjectType | "tag";
    const size = parseInt(m[3], 10);
    const bodyStart = nl + 1;
    const body = buf.subarray(bodyStart, bodyStart + size);
    if (type !== "tag" && !repo.hasObject(m[1])) {
      repo.writeObject(type, Buffer.from(body));
    }
    i = bodyStart + size + 1;
  }
}

/**
 * Run a remote git verb against the real .git: flush in-memory state out, run
 * real git, and for fetching verbs re-import what came back. Returns the real
 * git result so soda sees byte-identical remote output.
 */
export function runRemote(
  repo: MemGitRepo,
  args: string[],
  cwd: string,
  stdin?: Buffer,
): { status: number; stdout: Buffer; stderr: string } {
  flushToDisk(repo, cwd);
  const r = spawnSync("git", args, { cwd, input: stdin, maxBuffer: MAX_BUFFER });
  const verb = args[0];
  if (verb === "fetch" || verb === "pull" || verb === "clone") {
    importFromDisk(repo, cwd);
  }
  return {
    status: r.status ?? -1,
    stdout: r.stdout ?? Buffer.alloc(0),
    stderr: r.stderr?.toString("utf8") ?? "",
  };
}

/** True when the real .git is mid-rebase (conflict or interactive stop). */
export function rebaseInProgress(cwd: string): boolean {
  const g = path.join(cwd, ".git");
  return fs.existsSync(path.join(g, "rebase-merge")) || fs.existsSync(path.join(g, "rebase-apply"));
}

/**
 * Run a rebase against the real .git with full real-git conflict detection.
 * soda cleans the worktree before rebasing, so flushing then a hard reset to
 * HEAD gives real git a clean tree to replay onto. On a clean finish the
 * rewritten history is imported; on a conflict the real .git is left mid-rebase
 * so the follow-up `diff --diff-filter=U` and `rebase --abort` operate on it,
 * and the post-abort state is imported once the rebase is no longer in progress.
 */
export function runRebase(
  repo: MemGitRepo,
  args: string[],
  cwd: string,
): { status: number; stdout: Buffer; stderr: string } {
  const starting = !args.includes("--abort") && !args.includes("--continue") && !args.includes("--skip");
  if (starting) {
    flushToDisk(repo, cwd);
    spawnSync("git", ["reset", "-q", "--hard", "HEAD"], { cwd, maxBuffer: MAX_BUFFER });
  }
  const r = spawnSync("git", args, { cwd, maxBuffer: MAX_BUFFER });
  if (!rebaseInProgress(cwd)) {
    importFromDisk(repo, cwd);
    importHead(repo, cwd);
  }
  return {
    status: r.status ?? -1,
    stdout: r.stdout ?? Buffer.alloc(0),
    stderr: r.stderr?.toString("utf8") ?? "",
  };
}

/** Read the real .git HEAD into memory and sync the index to its tree. */
function importHead(repo: MemGitRepo, cwd: string): void {
  const headFile = path.join(cwd, ".git", "HEAD");
  if (!fs.existsSync(headFile)) {
    return;
  }
  repo.setHead(fs.readFileSync(headFile, "utf8").trim());
  const c = repo.resolveHead();
  if (c) {
    repo.readTree(repo.parseCommit(c).tree);
  }
}

/** Real `git diff` against the real .git, used while a rebase is in progress. */
export function runDiffReal(
  cwd: string,
  args: string[],
): { status: number; stdout: Buffer; stderr: string } {
  const r = spawnSync("git", args, { cwd, maxBuffer: MAX_BUFFER });
  return {
    status: r.status ?? -1,
    stdout: r.stdout ?? Buffer.alloc(0),
    stderr: r.stderr?.toString("utf8") ?? "",
  };
}
