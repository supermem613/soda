import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import {
  CHECKOUT_THRESHOLD_FOR_PARALLELISM_CONFIG_KEY,
  CHECKOUT_THRESHOLD_FOR_PARALLELISM_DEFAULT,
  CHECKOUT_WORKERS_CONFIG_KEY,
  CHECKOUT_WORKERS_DEFAULT,
} from "../config/schema.js";
import {
  diffCachedNamesZViaFs,
  diffNameStatusZBetweenViaFs,
  git,
  gitAsync,
  gitBuf,
  gitBufAsync,
  gitStreamAsync,
  lsTreeInfoZBatched,
  lsTreeRecursiveZCached,
  revParse,
  statusBranchV2ZViaFs,
  statusPorcelainV1ZViaFs,
  type GitResult,
} from "./plumbing.js";
import { bootstrapConfigEntry } from "./configCache.js";
import { mainGitDir } from "./head.js";
import { readLoose, readRef, writeLoose } from "./objectdb.js";
import { buildCommit, type CommitIdentity } from "./objects.js";
import { requireGitBackend } from "../platform/proc.js";
import { applyIndexInfoViaFs } from "./indexWrite.js";
import { parseFileLineHistory, type FileLineHistoryRevision } from "./lineHistory.js";

import { fs } from "../platform/hostFs.js";
import { isRuntimeString } from "../domain/runtime-type.js";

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
  nul?: boolean;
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

export interface BlameRevPathParams {
  cwd: string;
  repoRelPath: string;
  rev?: string;
  env?: NodeJS.ProcessEnv;
}

export function blameRevPath(params: BlameRevPathParams): GitResult {
  const args = ["blame", "--line-porcelain"];
  if (params.rev) {
    args.push(params.rev);
  }
  args.push("--", params.repoRelPath);
  return git(args, { cwd: params.cwd, env: params.env });
}

export function readTree(ref: string, opts: IndexOpts): GitResult {
  return git(["read-tree", ref], opts);
}

export function readTreeEmpty(opts: IndexOpts): GitResult {
  return git(["read-tree", "--empty"], opts);
}

export function lsFilesStageZ(opts: IndexOpts): GitResult {
  return git(["ls-files", "--stage", "-z"], opts);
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

export function updateIndexInfo(indexInfo: string | Buffer, opts: IndexOpts): GitResult {
  // Scratch indexes (GIT_INDEX_FILE) stay on real git. The user worktree index
  // refresh path is the hot PRODUCT spawn on finish/heal.
  if (isRuntimeString(indexInfo) && !opts.nul && (!opts.env || opts.env.GIT_INDEX_FILE === undefined)) {
    const viaFs = applyIndexInfoViaFs(opts.cwd, indexInfo);
    if (viaFs) {
      return viaFs;
    }
  }
  const args = ["update-index"];
  if (opts.nul) {
    args.push("-z");
  }
  args.push("--index-info");
  return git(args, { cwd: opts.cwd, env: opts.env, stdin: indexInfo });
}

export function writeTree(opts: IndexOpts): GitResult {
  return git(["write-tree"], opts);
}

export function commitTree(extraArgs: string[], tree: string, message: string, parents: string[], opts: IndexOpts): GitResult {
  const viaFs = commitTreeViaFs(extraArgs, tree, message, parents, opts);
  if (viaFs) {
    return viaFs;
  }
  const args = [...extraArgs, "commit-tree", tree, "-m", message];
  for (const p of parents) {
    args.push("-p", p);
  }
  return git(args, opts);
}

/**
 * Write a commit object loose when identity is fully known from -c overrides,
 * env, or local config. Matches git commit-tree -m (complete trailing newline).
 * MemoryPal and incomplete identity fall through.
 */
function commitTreeViaFs(
  extraArgs: string[],
  tree: string,
  message: string,
  parents: string[],
  opts: IndexOpts,
): GitResult | null {
  if (requireGitBackend().hasRepo?.(opts.cwd) === true) {
    return null;
  }
  if (!/^[0-9a-f]{40}(?:[0-9a-f]{24})?$/i.test(tree)) {
    return null;
  }
  for (const p of parents) {
    if (!/^[0-9a-f]{40}(?:[0-9a-f]{24})?$/i.test(p)) {
      return null;
    }
  }
  try {
    const overrides = parseGitConfigOverrides(extraArgs);
    const env = opts.env ?? process.env;
    const author = resolveCommitIdentity("AUTHOR", overrides, env, opts.cwd);
    const committer = resolveCommitIdentity("COMMITTER", overrides, env, opts.cwd);
    if (!author || !committer) {
      return null;
    }
    let msg = message;
    if (!msg.endsWith("\n")) {
      msg += "\n";
    }
    const { oid, body } = buildCommit({
      tree: tree.toLowerCase(),
      parents: parents.map((p) => p.toLowerCase()),
      author,
      committer,
      message: msg,
    });
    writeLoose(mainGitDir(opts.cwd), oid, "commit", body);
    return { status: 0, stdout: `${oid}\n`, stderr: "" };
  } catch {
    return null;
  }
}

function parseGitConfigOverrides(extraArgs: string[]): Map<string, string> {
  const out = new Map<string, string>();
  for (let i = 0; i < extraArgs.length; i += 1) {
    if (extraArgs[i] !== "-c" || i + 1 >= extraArgs.length) {
      continue;
    }
    i += 1;
    const spec = extraArgs[i]!;
    const eq = spec.indexOf("=");
    if (eq <= 0) {
      continue;
    }
    out.set(spec.slice(0, eq).trim().toLowerCase(), spec.slice(eq + 1));
  }
  return out;
}

function resolveCommitIdentity(
  role: "AUTHOR" | "COMMITTER",
  overrides: Map<string, string>,
  env: NodeJS.ProcessEnv,
  cwd: string,
): CommitIdentity | null {
  const nameEnv = role === "AUTHOR" ? "GIT_AUTHOR_NAME" : "GIT_COMMITTER_NAME";
  const emailEnv = role === "AUTHOR" ? "GIT_AUTHOR_EMAIL" : "GIT_COMMITTER_EMAIL";
  const dateEnv = role === "AUTHOR" ? "GIT_AUTHOR_DATE" : "GIT_COMMITTER_DATE";
  const name =
    (env[nameEnv] && env[nameEnv]!.trim()) ||
    overrides.get("user.name") ||
    bootstrapConfigEntry(cwd, "user.name")?.value?.trim() ||
    "";
  const email =
    (env[emailEnv] && env[emailEnv]!.trim()) ||
    overrides.get("user.email") ||
    bootstrapConfigEntry(cwd, "user.email")?.value?.trim() ||
    "";
  if (!name || !email) {
    return null;
  }
  const stamped = parseGitDateEnv(env[dateEnv]);
  return { name, email, when: stamped.when, tz: stamped.tz };
}

type ParseGitDateEnvResultContract = { when: number; tz: string };
function parseGitDateEnv(raw: string | undefined): ParseGitDateEnvResultContract {
  const now = new Date();
  const localTz = formatGitTz(now);
  if (!raw || raw.trim() === "") {
    return { when: Math.floor(now.getTime() / 1000), tz: localTz };
  }
  const trimmed = raw.trim();
  // "<unix> <±HHMM>" — git's internal format
  const internal = trimmed.match(/^(\d+)\s+([+-]\d{4})$/);
  if (internal) {
    return { when: Number(internal[1]), tz: internal[2]! };
  }
  if (/^\d+$/.test(trimmed)) {
    return { when: Number(trimmed), tz: localTz };
  }
  const parsed = Date.parse(trimmed);
  if (!Number.isNaN(parsed)) {
    const d = new Date(parsed);
    return { when: Math.floor(d.getTime() / 1000), tz: formatGitTz(d) };
  }
  return { when: Math.floor(now.getTime() / 1000), tz: localTz };
}

function formatGitTz(d: Date): string {
  const offsetMin = -d.getTimezoneOffset();
  const sign = offsetMin >= 0 ? "+" : "-";
  const abs = Math.abs(offsetMin);
  const hh = String(Math.floor(abs / 60)).padStart(2, "0");
  const mm = String(abs % 60).padStart(2, "0");
  return `${sign}${hh}${mm}`;
}

export function updateRef(ref: string, sha: string, cwd: string): GitResult {
  return git(["update-ref", ref, sha], { cwd });
}

export function updateRefNoDeref(ref: string, sha: string, cwd: string, expectedOld?: string): GitResult {
  const args = ["update-ref", "--no-deref", ref, sha];
  if (expectedOld) {
    args.push(expectedOld);
  }
  return git(args, { cwd });
}

export function remoteBranchesContaining(sha: string, cwd: string): GitResult {
  return git(["branch", "-r", "--contains", sha], { cwd });
}

export function deleteRef(ref: string, cwd: string, expectedOld?: string): GitResult {
  const viaFs = deleteRefViaFs(ref, cwd, expectedOld);
  if (viaFs) {
    return viaFs;
  }
  const args = ["update-ref", "-d", ref];
  if (expectedOld) {
    args.push(expectedOld);
  }
  return git(args, { cwd });
}

/**
 * Delete a loose ref with optional CAS on the prior tip. Packed-only refs and
 * MemoryPal fall through to git.
 */
function deleteRefViaFs(ref: string, cwd: string, expectedOld?: string): GitResult | null {
  if (requireGitBackend().hasRepo?.(cwd) === true) {
    return null;
  }
  try {
    const gitDir = mainGitDir(cwd);
    const cur = readRef(gitDir, ref);
    if (cur === null) {
      // Match git update-ref -d: missing ref is an error when CAS expected,
      // and also when deleting without expected (git exits nonzero).
      return { status: 1, stdout: "", stderr: `error: cannot lock ref '${ref}': unable to resolve reference '${ref}'` };
    }
    if (expectedOld !== undefined && expectedOld.length > 0 && cur.toLowerCase() !== expectedOld.toLowerCase()) {
      return {
        status: 1,
        stdout: "",
        stderr: `fatal: cannot lock ref '${ref}': is at ${cur} but expected ${expectedOld}`,
      };
    }
    const refPath = join(gitDir, ...ref.split("/"));
    fs.rmSync(refPath, { force: true });
    return { status: 0, stdout: "", stderr: "" };
  } catch {
    return null;
  }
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

export function resetHardAsync(target: string, cwd: string): Promise<GitResult> {
  return gitAsync(["reset", "--hard", target], { cwd });
}

export function mergeFfOnly(target: string, cwd: string): Promise<GitResult> {
  return gitAsync(["merge", "--ff-only", target], { cwd });
}

export function rebaseOnto(newBase: string, oldBase: string, branch: string, cwd: string): GitResult {
  return git(["rebase", "--onto", newBase, oldBase, branch], { cwd });
}

export function rebaseAbort(cwd: string): GitResult {
  return git(["rebase", "--abort"], { cwd });
}

export function worktreeAddDetachArgs(dir: string, ref: string): string[] {
  return [
    "-c",
    `${CHECKOUT_WORKERS_CONFIG_KEY}=${CHECKOUT_WORKERS_DEFAULT}`,
    "-c",
    `${CHECKOUT_THRESHOLD_FOR_PARALLELISM_CONFIG_KEY}=${CHECKOUT_THRESHOLD_FOR_PARALLELISM_DEFAULT}`,
    "worktree",
    "add",
    "--detach",
    dir,
    ref,
  ];
}

export function worktreeAddNoCheckoutArgs(dir: string, ref: string): string[] {
  return ["worktree", "add", "--no-checkout", "--detach", dir, ref];
}

export function worktreeAddDetach(dir: string, ref: string, cwd: string): GitResult {
  return git(worktreeAddDetachArgs(dir, ref), { cwd });
}

export function worktreeAddNoCheckout(dir: string, ref: string, cwd: string): GitResult {
  return git(worktreeAddNoCheckoutArgs(dir, ref), { cwd });
}

export function sparseCheckoutInitCone(cwd: string): GitResult {
  return git(["sparse-checkout", "init", "--cone"], { cwd });
}

export function sparseCheckoutSet(paths: string[], cwd: string): GitResult {
  const sparseResult = git(["sparse-checkout", "set", ...paths], { cwd });
  if (sparseResult.status !== 0) {
    return sparseResult;
  }
  return git(["reset", "--hard", "HEAD"], { cwd });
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
  const viaFs = worktreeListPorcelainViaFs(cwd);
  if (viaFs) {
    return viaFs;
  }
  return git(["worktree", "list", "--porcelain"], { cwd });
}

/**
 * Build `git worktree list --porcelain` bytes from `.git` + `.git/worktrees`
 * without a spawn. Returns null when the layout is unreadable so callers keep
 * the git path. Doctor only needs the `worktree <abs>` lines.
 */
function worktreeListPorcelainViaFs(cwd: string): GitResult | null {
  if (requireGitBackend().hasRepo?.(cwd) === true) {
    return null;
  }
  try {
    const gitDir = mainGitDir(cwd);
    // Main worktree path is parent of the common git dir (not cwd when linked).
    // Do not realpath: lint forbids path-identity realpath; doctor compares
    // path.basename / membership, not resolved spelling.
    const main = dirname(gitDir);
    const blocks: string[] = [];
    const emit = (worktreePath: string, headSha: string | null, branchRef: string | null): void => {
      const lines = [`worktree ${worktreePath}`];
      if (headSha) {
        lines.push(`HEAD ${headSha}`);
      }
      if (branchRef) {
        lines.push(`branch ${branchRef}`);
      } else {
        lines.push("detached");
      }
      blocks.push(lines.join("\n"));
    };
    const mainHeadPath = join(gitDir, "HEAD");
    if (fs.existsSync(mainHeadPath)) {
      const { sha, ref } = readHeadFromGitDir(gitDir);
      emit(main, sha, ref);
    }
    const worktreesDir = join(gitDir, "worktrees");
    if (fs.existsSync(worktreesDir)) {
      for (const ent of fs.readdirSync(worktreesDir, { withFileTypes: true })) {
        if (!ent.isDirectory()) {
          continue;
        }
        const wtGit = join(worktreesDir, ent.name);
        const gitdirFile = join(wtGit, "gitdir");
        if (!fs.existsSync(gitdirFile)) {
          continue;
        }
        const gitdirRaw = fs.readFileSync(gitdirFile, "utf8").trim();
        // gitdir points at <worktree>/.git (a file). Worktree root is its parent.
        const wtPath = dirname(gitdirRaw);
        if (wtPath === main) {
          continue;
        }
        const { sha, ref } = readHeadFromGitDir(wtGit);
        emit(wtPath, sha, ref);
      }
    }
    return { status: 0, stdout: blocks.length > 0 ? `${blocks.join("\n\n")}\n` : "", stderr: "" };
  } catch {
    return null;
  }
}

type ReadHeadFromGitDirResultContract = { sha: string | null; ref: string | null };
function readHeadFromGitDir(gitDir: string): ReadHeadFromGitDirResultContract {
  const head = fs.readFileSync(join(gitDir, "HEAD"), "utf8").trim();
  if (head.startsWith("ref: ")) {
    const ref = head.slice(5).trim();
    const loose = join(gitDir, ...ref.split("/"));
    if (fs.existsSync(loose)) {
      const sha = fs.readFileSync(loose, "utf8").trim();
      return { sha: /^[0-9a-f]{40,64}$/i.test(sha) ? sha : null, ref };
    }
    // Linked worktree HEAD often stores the branch; tip lives in common dir.
    try {
      const commonFile = join(gitDir, "commondir");
      if (fs.existsSync(commonFile)) {
        const commonRel = fs.readFileSync(commonFile, "utf8").trim();
        const common = commonRel.startsWith("/") || /^[A-Za-z]:[\\/]/.test(commonRel)
          ? commonRel
          : join(gitDir, commonRel);
        const commonLoose = join(common, ...ref.split("/"));
        if (fs.existsSync(commonLoose)) {
          const sha = fs.readFileSync(commonLoose, "utf8").trim();
          return { sha: /^[0-9a-f]{40,64}$/i.test(sha) ? sha : null, ref };
        }
      }
    } catch {
      // fall through
    }
    return { sha: null, ref };
  }
  return { sha: /^[0-9a-f]{40,64}$/i.test(head) ? head : null, ref: null };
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
  const viaFs = statusPorcelainV1ZViaFs(cwd);
  if (viaFs && viaFs.status === 0) {
    // v1 -z uses NUL records; plain --porcelain is newline-terminated, same XY path body.
    const lines = viaFs.stdout.split("\0").filter((e) => e.length > 0);
    return { status: 0, stdout: lines.length > 0 ? `${lines.join("\n")}\n` : "", stderr: "" };
  }
  return git(["status", "--porcelain"], { cwd });
}

export function lsTreeNameOnly(ref: string, cwd: string): GitResult {
  const z = lsTreeNameOnlyZ(ref, cwd);
  if (z.status !== 0) {
    return z;
  }
  const names = z.stdout.split("\0").filter((n) => n.length > 0);
  return { status: 0, stdout: names.length > 0 ? `${names.join("\n")}\n` : "", stderr: z.stderr };
}

export function lsTreeNameOnlyZ(ref: string, cwd: string): GitResult {
  // Reuse recursive ls-tree (FS or git) and strip to names: `mode type oid\\tpath\\0`.
  const full = lsTreeRecursiveZCached(ref, cwd);
  if (full.status !== 0) {
    return full;
  }
  if (full.stdout.length === 0) {
    return full;
  }
  const names: string[] = [];
  for (const entry of full.stdout.split("\0")) {
    if (!entry) {
      continue;
    }
    const tab = entry.indexOf("\t");
    if (tab < 0) {
      return git(["ls-tree", "-r", "--name-only", "-z", ref], { cwd });
    }
    names.push(entry.slice(tab + 1));
  }
  return { status: 0, stdout: names.length > 0 ? `${names.join("\0")}\0` : "", stderr: "" };
}

export function lsTreeRecursiveZ(ref: string, cwd: string): GitResult {
  return lsTreeRecursiveZCached(ref, cwd);
}

export function lsTreePath(commit: string, repoRel: string, cwd: string): GitResult {
  // Same loose-object FS path as the batched form (MemoryPal still falls through).
  // Callers parse one `mode type oid\\tpath` line; normalize -z output to that shape.
  const z = lsTreeInfoZBatched(commit, [repoRel], cwd);
  if (z.status !== 0) {
    return z;
  }
  const entry = z.stdout.split("\0").find((e) => e.length > 0) ?? "";
  return { status: 0, stdout: entry.length > 0 ? `${entry}\n` : "", stderr: z.stderr };
}

export function lsTreeInfoZ(commit: string, paths: string[], cwd: string): GitResult {
  return lsTreeInfoZBatched(commit, paths, cwd);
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

export function fileLogPickaxe(params: {
  cwd: string;
  repoRelPath: string;
  text: string;
  max: number;
  follow: boolean;
}): GitResult {
  const args = [
    `-${params.max}`,
    "--pretty=format:%H%x09%s%x09%ad",
    "--date=iso-strict",
    "-S",
    params.text,
    ...(params.follow ? ["--follow"] : []),
    "--",
    params.repoRelPath,
  ];
  return logFormat(args, params.cwd);
}

export type FileLineHistoryResult =
  | {
      ok: true;
      startCl: string;
      revisions: FileLineHistoryRevision[];
    }
  | {
      ok: false;
      status: number;
      error: string;
    };

export function fileLineHistory(params: {
  cwd: string;
  repoRelPath: string;
  start: number;
  end: number;
  max: number;
}): FileLineHistoryResult {
  const head = revParse("HEAD", params.cwd);
  if (!head) {
    return {
      ok: false,
      status: 128,
      error: "cannot resolve HEAD",
    };
  }

  const result = logFormat([
    `-${params.max}`,
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--format=%x00%H%x00%P%x00%aI%x00%s%x00",
    `-L${params.start},${params.end}:${params.repoRelPath}`,
  ], params.cwd);
  if (result.status !== 0) {
    return {
      ok: false,
      status: result.status,
      error: (result.stderr || result.stdout || "unknown git line history error").trim(),
    };
  }

  try {
    return {
      ok: true,
      startCl: head,
      revisions: parseFileLineHistory(result.stdout),
    };
  } catch (error) {
    const detail = error instanceof Error ? error.message : String(error);
    return {
      ok: false,
      status: 128,
      error: `cannot parse git line history: ${detail}`,
    };
  }
}

export function revListParents(sha: string, cwd: string): GitResult {
  return git(["rev-list", "--parents", "-n", "1", sha], { cwd });
}

/** `git rev-list --objects <range>` — oid + optional path lines for reachable objects. */
export function revListObjects(range: string, cwd: string): GitResult {
  return git(["rev-list", "--objects", range], { cwd });
}

/**
 * Size-check many object ids via one `git cat-file --batch-check` spawn.
 * Returns only successfully resolved objects; missing ids are omitted.
 */
export function objectSizes(oids: readonly string[], cwd: string): Map<string, number> {
  const out = new Map<string, number>();
  if (oids.length === 0) {
    return out;
  }
  const unique: string[] = [];
  const seen = new Set<string>();
  for (const oid of oids) {
    if (!oid || seen.has(oid)) {
      continue;
    }
    seen.add(oid);
    unique.push(oid);
  }
  // MemoryPal owns object bytes; never probe the host loose store for those repos.
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    try {
      const gitDir = mainGitDir(cwd);
      let allLoose = true;
      for (const oid of unique) {
        if (!/^[0-9a-f]{40,64}$/i.test(oid)) {
          allLoose = false;
          break;
        }
        const obj = readLoose(gitDir, oid.toLowerCase());
        if (!obj) {
          allLoose = false;
          break;
        }
        out.set(oid, obj.body.length);
      }
      if (allLoose) {
        return out;
      }
      out.clear();
    } catch {
      out.clear();
    }
  }
  const stdin = `${unique.join("\n")}\n`;
  const r = git(["cat-file", "--batch-check"], { cwd, stdin });
  if (r.status !== 0) {
    return out;
  }
  for (const line of r.stdout.split(/\r?\n/)) {
    if (!line || line.endsWith(" missing")) {
      continue;
    }
    const m = line.match(/^([0-9a-f]{40,64}) (\S+) (\d+)$/);
    if (!m) {
      continue;
    }
    out.set(m[1], Number.parseInt(m[3], 10));
  }
  return out;
}

export function diffNameStatusZ(range: string, cwd: string): GitResult {
  // `A..B` / `A...B` with concrete oids → tree walk. Triple-dot merge-base form
  // is approximated as left..right only when both sides are full oids already
  // resolved by the caller (staleCheckout does that).
  const m = range.match(/^([0-9a-f]{40,64})\.{2,3}([0-9a-f]{40,64})$/i);
  if (m) {
    const viaFs = diffNameStatusZBetweenViaFs(m[1], m[2], cwd);
    if (viaFs) {
      return viaFs;
    }
  }
  return git(["diff", "-z", "--name-status", "--no-renames", range], { cwd });
}

export function diffNameStatusZBetween(left: string, right: string, cwd: string): GitResult {
  const viaFs = diffNameStatusZBetweenViaFs(left, right, cwd);
  if (viaFs) {
    return viaFs;
  }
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

// List every path whose index (staged) entry differs from HEAD, NUL separated.
// This is a pure index-vs-HEAD comparison: it never stats the worktree and never
// enumerates untracked files, so it stays cheap as the tree grows. It answers
// the staged-index guard's only question (which opened paths carry a separate
// staged change) without the worktree scan that `status --untracked-files=all`
// pays for. `--no-renames` keeps a rename reported as its delete and add sides,
// matching the guard's per-path check. Omitting an explicit HEAD lets git diff
// against the empty tree on an unborn HEAD instead of failing.
export function diffCachedNamesZ(cwd: string): GitResult {
  const viaFs = diffCachedNamesZViaFs(cwd);
  if (viaFs) {
    return viaFs;
  }
  return git(["diff", "--cached", "--name-only", "-z", "--no-renames", "--ignore-submodules=all"], { cwd });
}

export function catFileType(sha: string, cwd: string): GitResult {
  if (/^[0-9a-f]{40,64}$/i.test(sha)) {
    try {
      const obj = readLoose(mainGitDir(cwd), sha.toLowerCase());
      if (obj) {
        return { status: 0, stdout: `${obj.type}\n`, stderr: "" };
      }
    } catch {
      // Fall through to git for packed objects and exotic layouts.
    }
  }
  return git(["cat-file", "-t", sha], { cwd });
}

export function configShowOrigin(key: string, cwd: string): GitResult {
  return git(["config", "--show-origin", "--get", key], { cwd });
}

// Full commit SHAs are immutable, so repeated merge-base asks for the same
// pair inside one process (divergence + push + reconcile) can share one spawn.
const mergeBaseMemo = new Map<string, GitResult>();

export function mergeBase(a: string, b: string, cwd: string): GitResult {
  let gd: string;
  try {
    gd = mainGitDir(cwd);
  } catch {
    gd = cwd;
  }
  const key = `${gd}\0${a}\0${b}`;
  const hit = mergeBaseMemo.get(key);
  if (hit) {
    return hit;
  }
  // MemoryPal owns the object graph; never walk host loose objects for it.
  if (requireGitBackend().hasRepo?.(cwd) !== true) {
    const viaFs = mergeBaseViaLoose(a, b, gd);
    if (viaFs) {
      mergeBaseMemo.set(key, viaFs);
      return viaFs;
    }
  }
  const result = git(["merge-base", a, b], { cwd });
  mergeBaseMemo.set(key, result);
  return result;
}

/**
 * Best common ancestor when both tips and the connecting graph are loose.
 * BFS from `b` until a commit reachable from `a` is found (git's default
 * single merge-base on simple histories). Returns null when any object is
 * packed/missing so callers keep the git path.
 */
function mergeBaseViaLoose(a: string, b: string, gitDir: string): GitResult | null {
  if (!/^[0-9a-f]{40,64}$/i.test(a) || !/^[0-9a-f]{40,64}$/i.test(b)) {
    return null;
  }
  const left = a.toLowerCase();
  const right = b.toLowerCase();
  if (left === right) {
    return { status: 0, stdout: `${left}\n`, stderr: "" };
  }
  const fromA = new Set<string>();
  const stack = [left];
  while (stack.length > 0) {
    const sha = stack.pop()!;
    if (fromA.has(sha)) {
      continue;
    }
    fromA.add(sha);
    const obj = readLoose(gitDir, sha);
    if (!obj || obj.type !== "commit") {
      return null;
    }
    for (const p of commitParentsFromBody(obj.body)) {
      stack.push(p);
    }
  }
  const seen = new Set<string>();
  const q = [right];
  while (q.length > 0) {
    const sha = q.shift()!;
    if (seen.has(sha)) {
      continue;
    }
    seen.add(sha);
    if (fromA.has(sha)) {
      return { status: 0, stdout: `${sha}\n`, stderr: "" };
    }
    const obj = readLoose(gitDir, sha);
    if (!obj || obj.type !== "commit") {
      return null;
    }
    for (const p of commitParentsFromBody(obj.body)) {
      q.push(p);
    }
  }
  return { status: 1, stdout: "", stderr: "" };
}

function commitParentsFromBody(body: Buffer): string[] {
  const parents: string[] = [];
  for (const line of body.toString("utf8").split(/\r?\n/)) {
    if (line.startsWith("parent ")) {
      parents.push(line.slice(7).trim().toLowerCase());
    }
  }
  return parents;
}

export function statusPorcelainV1Z(cwd: string): GitResult {
  const viaFs = statusPorcelainV1ZViaFs(cwd);
  if (viaFs) {
    return viaFs;
  }
  return git(
    ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
    { cwd },
  );
}

/**
 * Like statusPorcelainV1Z but limited to one or more repo-relative pathspecs.
 * git prunes the worktree walk to the given subtree(s), so a scoped status of a
 * small subdir returns in milliseconds even when the repo root holds a
 * pathological untracked set. With no pathspecs this is identical to the
 * unscoped form. Each pathspec is prefixed with the `:(literal)` magic so that
 * `*`, `[`, `?`, and leading `:` in a real directory name are matched as
 * literal path characters instead of git wildcard or magic syntax. Forward-slash,
 * repo-relative form is expected.
 */
export function statusPorcelainV1ZScoped(cwd: string, pathspecs: readonly string[]): GitResult {
  if (pathspecs.length === 0) {
    return statusPorcelainV1Z(cwd);
  }
  const viaFs = statusPorcelainV1ZViaFs(cwd);
  if (viaFs && viaFs.status === 0) {
    // Filter full status to pathspec prefixes (literal paths and dirs).
    const keep = (rel: string): boolean =>
      pathspecs.some((spec) => rel === spec || rel.startsWith(`${spec.replace(/\/$/, "")}/`));
    const filtered = viaFs.stdout
      .split("\0")
      .filter((entry) => {
        if (!entry) {
          return false;
        }
        // "XY path" or "?? path"
        const pathPart = entry.startsWith("?? ") ? entry.slice(3) : entry.slice(3);
        return keep(pathPart);
      });
    return {
      status: 0,
      stdout: filtered.length > 0 ? `${filtered.join("\0")}\0` : "",
      stderr: "",
    };
  }
  const base = ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"];
  const literal = pathspecs.map((p) => `:(literal)${p}`);
  const args = literal.length > 0 ? [...base, "--", ...literal] : base;
  return git(args, { cwd });
}

export function statusPorcelainWithIgnoreRulesV1Z(cwd: string, pathspecs: readonly string[], includeIgnored: boolean): GitResult {
  const args = ["-c", "core.longpaths=true", "status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"];
  if (includeIgnored) {
    args.push("--ignored");
  }
  if (pathspecs.length > 0) {
    args.push("--", ...pathspecs.map((spec) => `:(literal)${spec}`));
  }
  return git(
    args,
    { cwd },
  );
}

export function statusPorcelainIgnoredV1Z(cwd: string): GitResult {
  return git(
    ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignored", "--ignore-submodules=all"],
    { cwd },
  );
}

export function statusBranchV2Z(cwd: string): GitResult {
  const viaFs = statusBranchV2ZViaFs(cwd);
  if (viaFs) {
    return viaFs;
  }
  return git(
    ["status", "--porcelain=v2", "--branch", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
    { cwd },
  );
}

/**
 * Streaming twin of statusBranchV2Z. Same argv, so the bytes are identical; the
 * caller consumes them incrementally instead of receiving one giant string.
 */
export async function statusBranchV2ZStream(
  cwd: string,
  onText: (text: string) => void,
): Promise<{ status: number; stderr: string }> {
  const viaFs = statusBranchV2ZViaFs(cwd);
  if (viaFs) {
    if (viaFs.stdout) {
      onText(viaFs.stdout);
    }
    return { status: viaFs.status, stderr: viaFs.stderr };
  }
  return gitStreamAsync(
    ["status", "--porcelain=v2", "--branch", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
    { cwd },
    onText,
  );
}

export async function statusPorcelainV1ZStream(
  cwd: string,
  onText: (text: string) => void,
): Promise<{ status: number; stderr: string }> {
  const viaFs = statusPorcelainV1ZViaFs(cwd);
  if (viaFs) {
    if (viaFs.stdout) {
      onText(viaFs.stdout);
    }
    return { status: viaFs.status, stderr: viaFs.stderr };
  }
  return gitStreamAsync(
    ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"],
    { cwd },
    onText,
  );
}

export async function statusPorcelainV1ZScopedStream(
  cwd: string,
  pathspecs: readonly string[],
  onText: (text: string) => void,
): Promise<{ status: number; stderr: string }> {
  if (pathspecs.length === 0) {
    return statusPorcelainV1ZStream(cwd, onText);
  }
  const scoped = statusPorcelainV1ZScoped(cwd, pathspecs);
  // statusPorcelainV1ZScoped already prefers FS when available.
  if (scoped.status === 0 && !scoped.stderr) {
    // When FS path ran, there is no git stderr; still safe to stream the body.
    // If git ran, stdout is complete here too (non-streaming fallback is fine for
    // scoped contracts: pathspecs keep the payload small).
    if (scoped.stdout) {
      onText(scoped.stdout);
    }
    return { status: scoped.status, stderr: scoped.stderr };
  }
  const base = ["status", "--porcelain=v1", "-z", "--no-renames", "--untracked-files=all", "--ignore-submodules=all"];
  const literal = pathspecs.map((p) => `:(literal)${p}`);
  const args = literal.length > 0 ? [...base, "--", ...literal] : base;
  return gitStreamAsync(args, { cwd }, onText);
}

type ShowBlobBufResultContract = { status: number; stdout: Buffer; stderr: string };
export function showBlobBuf(spec: string, cwd: string): ShowBlobBufResultContract {
  const viaFs = showBlobBufViaLoose(spec, cwd);
  if (viaFs) {
    return viaFs;
  }
  return gitBuf(["show", spec], { cwd });
}

/** Resolve `oid` or `commit:path` from loose objects when the graph is unpacked. */
function showBlobBufViaLoose(
  spec: string,
  cwd: string,
): { status: number; stdout: Buffer; stderr: string } | null {
  if (requireGitBackend().hasRepo?.(cwd) === true) {
    return null;
  }
  try {
    const gitDir = mainGitDir(cwd);
    if (/^[0-9a-f]{40,64}$/i.test(spec)) {
      const obj = readLoose(gitDir, spec.toLowerCase());
      if (!obj) {
        return null;
      }
      if (obj.type !== "blob") {
        return { status: 128, stdout: Buffer.alloc(0), stderr: "not a blob\n" };
      }
      return { status: 0, stdout: obj.body, stderr: "" };
    }
    const colon = spec.indexOf(":");
    if (colon <= 0) {
      return null;
    }
    const revRaw = spec.slice(0, colon);
    const repoPath = spec.slice(colon + 1);
    if (repoPath.includes("\0")) {
      return null;
    }
    // HEAD:path and branch:path are the pack/shelf hot path. Resolve the
    // symbolic tip through revParse's FS path, then walk loose trees. Packed
    // graphs still return null here so one `git show` covers the miss.
    const rev =
      /^[0-9a-f]{40,64}$/i.test(revRaw) ? revRaw.toLowerCase() : revParse(revRaw, cwd);
    if (!rev || !/^[0-9a-f]{40,64}$/i.test(rev)) {
      return null;
    }
    const commit = readLoose(gitDir, rev.toLowerCase());
    if (!commit || commit.type !== "commit") {
      return null;
    }
    const treeMatch = commit.body.toString("utf8").match(/^tree ([0-9a-f]{40,64})/m);
    if (!treeMatch) {
      return null;
    }
    const blob = lookupPathInTree(gitDir, treeMatch[1], repoPath.split("/").filter(Boolean));
    if (blob === undefined) {
      return null;
    }
    if (blob === null) {
      return { status: 128, stdout: Buffer.alloc(0), stderr: "path not in tree\n" };
    }
    return { status: 0, stdout: blob, stderr: "" };
  } catch {
    return null;
  }
}

/**
 * Walk a loose tree for a path. undefined = packed/missing; null = path absent.
 * Tree entry hashes are 20 bytes (SHA-1) or 32 bytes (SHA-256); length is taken
 * from the root tree oid hex width.
 */
function lookupPathInTree(gitDir: string, treeOid: string, parts: string[]): Buffer | null | undefined {
  if (parts.length === 0) {
    return undefined;
  }
  const oidHexLen = treeOid.length;
  const oidByteLen = oidHexLen / 2;
  if (oidByteLen !== 20 && oidByteLen !== 32) {
    return undefined;
  }
  let oid = treeOid.toLowerCase();
  for (let i = 0; i < parts.length; i += 1) {
    const tree = readLoose(gitDir, oid);
    if (!tree || tree.type !== "tree") {
      return undefined;
    }
    const want = parts[i];
    let next: { mode: string; hash: string } | null = null;
    let offset = 0;
    const body = tree.body;
    while (offset < body.length) {
      const sp = body.indexOf(0x20, offset);
      if (sp < 0) {
        return undefined;
      }
      const mode = body.toString("utf8", offset, sp);
      const nul = body.indexOf(0, sp + 1);
      if (nul < 0 || nul + 1 + oidByteLen > body.length) {
        return undefined;
      }
      const name = body.toString("utf8", sp + 1, nul);
      const hash = body.subarray(nul + 1, nul + 1 + oidByteLen).toString("hex");
      offset = nul + 1 + oidByteLen;
      if (name === want) {
        next = { mode, hash };
        break;
      }
    }
    if (!next) {
      return null;
    }
    if (i === parts.length - 1) {
      if (!next.mode.startsWith("100")) {
        return null;
      }
      const blob = readLoose(gitDir, next.hash);
      if (!blob || blob.type !== "blob") {
        return undefined;
      }
      return blob.body;
    }
    if (next.mode !== "40000" && next.mode !== "040000") {
      return null;
    }
    oid = next.hash;
  }
  return null;
}

/** Uncapped async twin of showBlobBuf for blobs that may exceed the synchronous git buffer cap. */
export async function showBlobBufAsync(spec: string, cwd: string): Promise<{ status: number; stdout: Buffer; stderr: string }> {
  const viaFs = showBlobBufViaLoose(spec, cwd);
  if (viaFs) {
    return viaFs;
  }
  return gitBufAsync(["show", spec], { cwd });
}
