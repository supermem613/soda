import { tmpdir } from "node:os";
import { join } from "node:path";
import { git, gitBuf, type GitResult } from "./plumbing.js";

import { fs } from "../platform/hostFs.js";

/**
 * Sanctioned typed git operations. Commands must call these (via the pal facade)
 * instead of building git argv inline. Keeping argv assembly confined to a small
 * set of sanctioned modules is what lets the bypass guard prove no command file
 * spawns git directly. Each op is intentionally narrow: there is no open-ended
 * passthrough beyond the existing config/commit-tree arg lists callers already own.
 */

export interface IndexOpts {
  cwd: string;
  env?: NodeJS.ProcessEnv;
}

export interface BlamePorcelainParams {
  cwd: string;
  content: string;
  repoRelPath: string;
  env?: NodeJS.ProcessEnv;
}

export function blamePorcelain(params: BlamePorcelainParams): GitResult {
  const tempDir = fs.mkdtempSync(join(tmpdir(), "sd-blame-"));
  const tempPath = join(tempDir, "content.txt");
  try {
    fs.writeFileSync(tempPath, params.content, "utf8");
    return git(["blame", "--line-porcelain", "--contents", tempPath, "--", params.repoRelPath], {
      cwd: params.cwd,
      env: params.env,
    });
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
}

export function readTree(ref: string, opts: IndexOpts): GitResult {
  return git(["read-tree", ref], opts);
}

export function updateIndexCacheinfo(mode: string, blob: string, repoRel: string, opts: IndexOpts): GitResult {
  return git(["update-index", "--add", "--cacheinfo", `${mode},${blob},${repoRel}`], opts);
}

export function updateIndexForceRemove(repoRel: string, opts: IndexOpts): GitResult {
  return git(["update-index", "--force-remove", repoRel], opts);
}

export function updateIndexForceRemovePathspec(repoRel: string, opts: IndexOpts): GitResult {
  return git(["update-index", "--force-remove", "--", repoRel], opts);
}

/**
 * Batched index write. Applies many index entries in ONE `git update-index
 * --index-info` spawn instead of one spawn per path, so submit cost does not
 * scale with per-file index rewrites. Each line is an upsert `${mode} ${oid}\t${repoRel}`
 * or a removal `0 ${zeroOid}\t${repoRel}`. Callers build the lines. Empty input runs no spawn.
 */
export function updateIndexInfo(lines: string[], opts: IndexOpts): GitResult {
  if (lines.length === 0) {
    return { status: 0, stdout: "", stderr: "" };
  }
  return git(["update-index", "--index-info"], { cwd: opts.cwd, env: opts.env, stdin: lines.join("\n") + "\n" });
}

/**
 * Resolve mode+oid for many paths at a commit in ONE `git ls-tree` spawn.
 * Returns the raw NUL-delimited `<mode> blob <oid>\t<path>` lines; callers parse.
 * Replaces per-path ls-tree in the submit index refresh. Empty input runs no spawn.
 */
export function lsTreeInfoZ(commit: string, paths: string[], opts: IndexOpts): GitResult {
  if (paths.length === 0) {
    return { status: 0, stdout: "", stderr: "" };
  }
  return git(["ls-tree", "-r", "-z", commit, "--", ...paths], opts);
}

export function writeTree(opts: IndexOpts): GitResult {
  return git(["write-tree"], opts);
}

export function commitTree(extraArgs: string[], tree: string, message: string, parents: string[], opts: IndexOpts): GitResult {
  const args = [...extraArgs, "commit-tree", tree, "-m", message];
  for (const p of parents) {
    args.push("-p", p);
  }
  return git(args, opts);
}

export function updateRef(ref: string, sha: string, cwd: string): GitResult {
  return git(["update-ref", ref, sha], { cwd });
}

export function updateRefNoDeref(ref: string, sha: string, cwd: string): GitResult {
  return git(["update-ref", "--no-deref", ref, sha], { cwd });
}

export function remoteBranchesContaining(sha: string, cwd: string): GitResult {
  return git(["branch", "-r", "--contains", sha], { cwd });
}

export function deleteRef(ref: string, cwd: string, expectedOld?: string): GitResult {
  const args = ["update-ref", "-d", ref];
  if (expectedOld) {
    args.push(expectedOld);
  }
  return git(args, { cwd });
}

export function checkout(target: string, cwd: string): GitResult {
  return git(["checkout", target], { cwd });
}

export function checkoutDetach(target: string, cwd: string): GitResult {
  return git(["checkout", "--detach", target], { cwd });
}

export function checkoutPath(ref: string, repoRel: string, cwd: string): GitResult {
  return git(["checkout", ref, "--", repoRel], { cwd });
}

export function resetHard(target: string, cwd: string): GitResult {
  return git(["reset", "--hard", target], { cwd });
}

export function mergeFfOnly(target: string, cwd: string): GitResult {
  return git(["merge", "--ff-only", target], { cwd });
}

export function rebaseOnto(newBase: string, oldBase: string, branch: string, cwd: string): GitResult {
  return git(["rebase", "--onto", newBase, oldBase, branch], { cwd });
}

export function rebaseAbort(cwd: string): GitResult {
  return git(["rebase", "--abort"], { cwd });
}

export function worktreeAddDetach(dir: string, ref: string, cwd: string): GitResult {
  return git(["worktree", "add", "--detach", dir, ref], { cwd });
}

export function worktreeRemoveForce(dir: string, cwd: string): GitResult {
  return git(["worktree", "remove", "--force", dir], { cwd });
}

export function worktreeMove(from: string, to: string, cwd: string): GitResult {
  return git(["worktree", "move", from, to], { cwd });
}

export function worktreePrune(cwd: string): GitResult {
  return git(["worktree", "prune"], { cwd });
}

export function worktreeListPorcelain(cwd: string): GitResult {
  return git(["worktree", "list", "--porcelain"], { cwd });
}

export function tagCreate(name: string, cwd: string): GitResult {
  return git(["tag", name], { cwd });
}

export function tagAnnotated(name: string, message: string, cwd: string): GitResult {
  return git(["tag", "-a", name, "-m", message], { cwd });
}

export function tagList(pattern: string | undefined, cwd: string): GitResult {
  return git(pattern ? ["tag", "--list", pattern] : ["tag", "--list"], { cwd });
}

export function tagDelete(name: string, cwd: string): GitResult {
  return git(["tag", "-d", name], { cwd });
}

export function statusPorcelain(cwd: string): GitResult {
  return git(["status", "--porcelain"], { cwd });
}

export function lsTreeNameOnly(ref: string, cwd: string): GitResult {
  return git(["ls-tree", "-r", "--name-only", ref], { cwd });
}

export function lsTreeRecursiveZ(ref: string, cwd: string): GitResult {
  return git(["ls-tree", "-r", "-z", ref], { cwd });
}

export function lsTreePath(commit: string, repoRel: string, cwd: string): GitResult {
  return git(["ls-tree", commit, "--", repoRel], { cwd });
}

export function mkTree(cwd: string): GitResult {
  return git(["mktree"], { cwd, stdin: "" });
}

export function show(args: string[], cwd: string): GitResult {
  return git(["show", ...args], { cwd });
}

export function logFormat(args: string[], cwd: string): GitResult {
  return git(["log", ...args], { cwd });
}

export function revListParents(sha: string, cwd: string): GitResult {
  return git(["rev-list", "--parents", "-n", "1", sha], { cwd });
}

export function diffNameStatusZ(range: string, cwd: string): GitResult {
  return git(["diff", "-z", "--name-status", "--no-renames", range], { cwd });
}

export function diffNameStatusZBetween(left: string, right: string, cwd: string): GitResult {
  return git(["diff", "-z", "--name-status", "--no-renames", left, right], { cwd });
}

export function diffNoIndex(left: string, right: string, cwd: string): GitResult {
  return git(["diff", "--no-index", "--no-color", "--", left, right], { cwd });
}

export function diffUnmergedNames(cwd: string): GitResult {
  return git(["diff", "--name-only", "--diff-filter=U"], { cwd });
}

export function diffCachedQuiet(repoRel: string, cwd: string): GitResult {
  return git(["diff", "--cached", "--quiet", "HEAD", "--", repoRel], { cwd });
}

export function catFileType(sha: string, cwd: string): GitResult {
  return git(["cat-file", "-t", sha], { cwd });
}

export function configShowOrigin(key: string, cwd: string): GitResult {
  return git(["config", "--show-origin", "--get", key], { cwd });
}

export function mergeBase(a: string, b: string, cwd: string): GitResult {
  return git(["merge-base", a, b], { cwd });
}

export function statusPorcelainV1Z(cwd: string): GitResult {
  return git(
    ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
    { cwd },
  );
}

export function statusBranchV2Z(cwd: string): GitResult {
  return git(
    ["status", "--porcelain=v2", "--branch", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
    { cwd },
  );
}

export function showBlobBuf(spec: string, cwd: string): { status: number; stdout: Buffer; stderr: string } {
  return gitBuf(["show", spec], { cwd });
}
